//! Terreno procedural en el Viewport 3D: streaming por LOD alrededor de la cámara y render
//! con origen flotante.
//!
//! [`TerrainView`] une las piezas de M3: el grafo compilado de [`WorldGenState`]
//! (`omega_procgen`), el mallado Transvoxel (`omega_terrain`), el [`Streamer`]
//! (`omega_world`) y el [`TerrainRenderer`] (`omega_render`). Cuando cambia la revisión del
//! estado de generación (grafo o semilla) se reconstruye el pipeline y se descarga todo.

use std::sync::Arc;

use omega_core::math::{DVec3, Mat4, Vec3};
use omega_core::voxel::{ChunkKey, ChunkSamples, DensityField, TerrainMesh, TransitionFaces};
use omega_jobs::{CancelToken, JobSystem};
use omega_procgen::graph::CompiledGraph;
use omega_render::{
    Gpu, MaterialColor, RenderTarget, TARGET_COLOR_FORMAT, TARGET_DEPTH_FORMAT, TerrainLighting,
    TerrainRenderer, wgpu,
};
use omega_terrain::{EditLog, LodParams, apply_edits, mesh_chunk, select_chunks};
use omega_world::{ChunkPipeline, PipelineError, StreamEvent, StreamParams, StreamStats, Streamer};

use crate::map2d::surface_height;
use crate::viewport::ViewportCamera;
use crate::worldgen::WorldGenState;

/// Tamaño de la rejilla del origen flotante en metros (la cámara siempre queda a menos de
/// esto del origen con el que se dibuja).
const ORIGIN_GRID: f64 = 1024.0;
/// Distancia que debe moverse la cámara para recalcular el conjunto de chunks deseados.
const RESELECT_DISTANCE: f64 = 4.0;

/// Pipeline de chunks del editor: muestrea el grafo compilado y malla con Transvoxel.
struct ProcgenPipeline {
    field: Arc<CompiledGraph>,
    edits: Arc<EditLog>,
}

impl ChunkPipeline for ProcgenPipeline {
    fn build(
        &self,
        key: ChunkKey,
        transitions: TransitionFaces,
        cancel: &CancelToken,
    ) -> Result<Option<TerrainMesh>, PipelineError> {
        if cancel.is_cancelled() {
            return Err(PipelineError::Cancelled);
        }
        let mut samples = ChunkSamples::new();
        self.field.sample_chunk(key, &mut samples);
        let edits = self.edits.affecting(key);
        if !edits.is_empty() {
            apply_edits(key, &mut samples, &edits);
        }
        if samples.is_uniform() {
            return Ok(None);
        }
        if cancel.is_cancelled() {
            return Err(PipelineError::Cancelled);
        }
        let mesh = mesh_chunk(key, &samples, transitions);
        Ok((!mesh.is_empty()).then_some(mesh))
    }
}

/// Pipeline vacío mientras no hay grafo compilado.
struct EmptyPipeline;

impl ChunkPipeline for EmptyPipeline {
    fn build(
        &self,
        _key: ChunkKey,
        _transitions: TransitionFaces,
        _cancel: &CancelToken,
    ) -> Result<Option<TerrainMesh>, PipelineError> {
        Ok(None)
    }
}

/// Parámetros de LOD del editor (≈4 km de radio con `max_lod` 6).
#[must_use]
pub fn editor_lod_params() -> LodParams {
    LodParams {
        max_lod: 6,
        lod0_radius_chunks: 2.0,
        // Sin cuevas no hay nada que ver muy por debajo de la llanura.
        y_min: -64.0,
        y_max: 512.0,
    }
}

/// Paleta (RGB lineal) para los ids de material de `assets/worldgen/default.ron`:
/// 1 roca, 2 hierba, 3 tierra, 4 arena, 5 nieve, 6 suelo de bosque, 7 tundra, 8 arenisca,
/// 9 sabana (0 sin uso).
#[must_use]
pub fn editor_palette() -> Vec<MaterialColor> {
    let c = |top: [f32; 3], side: [f32; 3]| MaterialColor { top, side };
    vec![
        c([0.30, 0.30, 0.30], [0.25, 0.25, 0.25]),
        c([0.28, 0.27, 0.25], [0.20, 0.19, 0.18]),
        c([0.13, 0.26, 0.06], [0.22, 0.16, 0.09]),
        c([0.24, 0.16, 0.09], [0.20, 0.14, 0.08]),
        c([0.55, 0.47, 0.32], [0.45, 0.38, 0.26]),
        c([0.80, 0.83, 0.88], [0.55, 0.58, 0.63]),
        c([0.07, 0.16, 0.04], [0.16, 0.11, 0.06]),
        c([0.30, 0.30, 0.22], [0.24, 0.22, 0.18]),
        c([0.50, 0.32, 0.18], [0.42, 0.27, 0.15]),
        c([0.42, 0.38, 0.14], [0.30, 0.24, 0.12]),
    ]
}

/// Terreno del viewport: streaming + renderer.
pub struct TerrainView {
    streamer: Streamer,
    renderer: Option<TerrainRenderer>,
    lod: LodParams,
    /// Revisión de [`WorldGenState`] con la que se construyó el pipeline.
    revision: Option<u64>,
    /// Generación de ediciones con la que se construyó el pipeline.
    edit_generation: Option<u64>,
    /// Chunks deseados y el punto desde el que se calcularon.
    wanted: Vec<(ChunkKey, TransitionFaces)>,
    selected_from: Option<DVec3>,
    visible: bool,
}

impl TerrainView {
    /// Crea la vista con el pool de jobs compartido.
    #[must_use]
    pub fn new(jobs: Arc<JobSystem>) -> Self {
        Self {
            streamer: Streamer::new(jobs, Arc::new(EmptyPipeline), StreamParams::default()),
            renderer: None,
            lod: editor_lod_params(),
            revision: None,
            edit_generation: None,
            wanted: Vec::new(),
            selected_from: None,
            visible: true,
        }
    }

    /// Si se dibuja el terreno.
    #[must_use]
    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Color del cielo: el de la niebla con el mismo tonemap y codificación que el shader,
    /// para que el horizonte se funda con el fondo.
    #[must_use]
    pub fn sky_color(&self) -> wgpu::Color {
        let fog = self.renderer.as_ref().map_or_else(
            || TerrainLighting::default().fog_color,
            |r| r.lighting().fog_color,
        );
        let channel = |c: f32| srgb_encode(aces(f64::from(c)));
        wgpu::Color {
            r: channel(fog.x),
            g: channel(fog.y),
            b: channel(fog.z),
            a: 1.0,
        }
    }

    /// Estadísticas del streaming.
    #[must_use]
    pub fn stats(&self) -> StreamStats {
        self.streamer.stats()
    }

    /// Chunks y triángulos en GPU.
    #[must_use]
    pub fn gpu_counts(&self) -> (usize, usize) {
        self.renderer
            .as_ref()
            .map_or((0, 0), |r| (r.chunk_count(), r.triangle_count()))
    }

    /// Sigue los cambios de `worldgen`: grafo o semilla nuevos regeneran todo; ediciones
    /// nuevas remallan solo las zonas sucias (sin parpadeo).
    pub fn sync(&mut self, worldgen: &mut WorldGenState) {
        let full = self.revision != Some(worldgen.revision());
        let edited = self.edit_generation != Some(worldgen.edit_generation());
        if !full && !edited {
            return;
        }
        self.revision = Some(worldgen.revision());
        self.edit_generation = Some(worldgen.edit_generation());
        let pipeline: Arc<dyn ChunkPipeline> = match worldgen.compiled() {
            Some(field) => Arc::new(ProcgenPipeline {
                field: Arc::clone(field),
                edits: Arc::clone(worldgen.edits()),
            }),
            None => Arc::new(EmptyPipeline),
        };
        let dirty = worldgen.take_dirty();
        if full {
            self.streamer.set_pipeline(pipeline);
        } else {
            self.streamer.replace_pipeline(pipeline);
            for (min, max) in dirty {
                self.streamer.invalidate(min, max);
            }
        }
    }

    /// Avanza el streaming hacia la cámara y sube a GPU lo terminado. Una vez por frame.
    pub fn update(&mut self, gpu: &Gpu, eye: DVec3, forward: DVec3) {
        omega_core::profile_function!();
        let moved = self
            .selected_from
            .is_none_or(|from| from.distance(eye) > RESELECT_DISTANCE);
        if moved {
            self.wanted = select_chunks(eye, &self.lod);
            self.selected_from = Some(eye);
        }
        self.streamer.update(&self.wanted, eye, forward);
        let renderer = self.renderer.get_or_insert_with(|| {
            let mut r = TerrainRenderer::new(gpu, TARGET_COLOR_FORMAT, TARGET_DEPTH_FORMAT);
            r.set_palette(&editor_palette());
            // Menos niebla que la de juego: en el editor se quiere ver a varios km.
            r.set_lighting(TerrainLighting {
                fog_density: 0.0003,
                fog_start: 200.0,
                ..TerrainLighting::default()
            });
            r
        });
        for event in self.streamer.drain_events() {
            match event {
                StreamEvent::Loaded(key, mesh) => {
                    if let Err(e) = renderer.upsert(key, &mesh) {
                        tracing::warn!(error = %e, ?key, "no se pudo subir el chunk");
                    }
                }
                StreamEvent::Unloaded(key) => renderer.remove(key),
            }
        }
        renderer.begin_frame();
    }

    /// Dibuja el terreno en `target` visto desde `camera` (tras el grid, sin limpiar).
    pub fn draw(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &RenderTarget,
        camera: &ViewportCamera,
    ) {
        if !self.visible {
            return;
        }
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let (origin, view_proj) = relative_view_proj(camera, target.aspect());
        renderer.render(
            encoder,
            target.color_view(),
            target.depth_view(),
            view_proj,
            origin,
        );
    }
}

/// Tonemap ACES aproximado (Narkowicz), igual que `terrain.wgsl`.
fn aces(c: f64) -> f64 {
    ((c * (2.51 * c + 0.03)) / (c * (2.43 * c + 0.59) + 0.14)).clamp(0.0, 1.0)
}

/// Lineal a sRGB (gamma), igual que `terrain.wgsl`.
fn srgb_encode(c: f64) -> f64 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Origen flotante (rejilla de [`ORIGIN_GRID`]) y `view_proj` relativo a él.
#[allow(clippy::cast_possible_truncation)] // offset < ORIGIN_GRID, exacto en f32
fn relative_view_proj(camera: &ViewportCamera, aspect: f32) -> (DVec3, Mat4) {
    let eye = camera.eye().as_dvec3();
    let origin = (eye / ORIGIN_GRID).floor() * ORIGIN_GRID;
    let mut local = *camera;
    let shift = origin.as_vec3();
    local.target -= shift;
    (origin, local.view_projection(aspect))
}

/// Coloca la cámara sobre el terreno en `(x, z)` mirando hacia abajo en diagonal.
pub fn place_camera_above(camera: &mut ViewportCamera, worldgen: &WorldGenState, x: f64, z: f64) {
    let ground = worldgen
        .compiled()
        .and_then(|f| surface_height(f.as_ref(), x, z))
        .unwrap_or(0.0);
    #[allow(clippy::cast_possible_truncation)]
    {
        camera.target = Vec3::new(x as f32, ground as f32, z as f32);
    }
    camera.distance = 150.0;
    camera.pitch = 25.0_f32.to_radians();
    camera.far = camera.far.max(20_000.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_is_grid_aligned_and_near_eye() {
        let camera = ViewportCamera {
            target: Vec3::new(5000.5, 30.0, -2100.0),
            ..ViewportCamera::default()
        };
        let (origin, _) = relative_view_proj(&camera, 1.5);
        let eye = camera.eye().as_dvec3();
        assert!((eye - origin).abs().max_element() < ORIGIN_GRID);
        assert_eq!(origin.x % ORIGIN_GRID, 0.0);
    }

    #[test]
    fn default_graph_has_surface_near_origin() {
        let state = WorldGenState::new().expect("grafo por defecto");
        let field = state.compiled().expect("compilado");
        let h = surface_height(field.as_ref(), 0.0, 0.0);
        assert!(h.is_some());
    }
}
