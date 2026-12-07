//! Streaming de chunks de terreno (spec §7.6, contrato M3 sección C).
//!
//! Cada frame el dueño (editor o juego) calcula el conjunto deseado de chunks
//! (`(ChunkKey, TransitionFaces)`, p. ej. con `omega_terrain::lod::select_chunks`) y llama a
//! [`Streamer::update`]. El streamer:
//!
//! 1. **Cancela** los jobs y resultados que ya no se quieren (clave fuera del conjunto o caras
//!    de transición distintas: la identidad de una malla es `(clave, transiciones)`).
//! 2. **Recoge** los jobs terminados.
//! 3. **Integra** resultados, como mucho [`StreamParams::max_integrations_per_frame`] por
//!    frame, en orden de prioridad y **sin huecos**: un chunk viejo que ya no se quiere solo
//!    desaparece en el mismo frame en que *todos* los chunks deseados que cubren su volumen
//!    están listos. Por eso los reemplazos se integran en grupo (p. ej. los 8 hijos de un
//!    padre a la vez) y nunca hay solape ni hueco visibles.
//! 4. **Descarga con histéresis**: un chunk fuera del conjunto que no tiene reemplazo (se
//!    salió del radio) se mantiene [`StreamParams::unload_delay_frames`] frames antes de
//!    descargarse; si vuelve a quererse antes, no se reconstruye.
//! 5. **Lanza** jobs para lo que falta, ordenados por distancia a la cámara y dirección de
//!    vista, hasta [`StreamParams::max_in_flight`] jobs en vuelo. La prioridad se traduce
//!    además a [`omega_jobs::Priority`] por bandas de distancia.
//!
//! Los cambios para el render salen por [`Streamer::drain_events`]: `Loaded` es un *upsert*
//! (puede repetirse para la misma clave si cambió su malla) y `Unloaded` quita la malla. Los
//! chunks vacíos (sin superficie) cuentan como cargados para la cobertura pero no generan
//! `Loaded`.
//!
//! Determinismo: con el mismo conjunto deseado estable, el conjunto final cargado (claves,
//! transiciones y mallas) no depende del número de hilos ni de los presupuestos; solo el
//! orden temporal de los eventos puede variar.

mod overlap;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::sync::Arc;

use omega_core::math::DVec3;
use omega_core::voxel::{ChunkKey, TerrainMesh, TransitionFaces};
use omega_jobs::{CancelToken, JobError, JobHandle, JobSystem, Priority};
use thiserror::Error;

pub use overlap::{contains, overlaps};

/// Error de un [`ChunkPipeline`].
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PipelineError {
    /// El job vio su [`CancelToken`] activado y abandonó el trabajo.
    #[error("construcción del chunk cancelada")]
    Cancelled,
    /// Fallo al generar o mallar el chunk. No se reintenta hasta que cambie lo deseado.
    #[error("fallo construyendo el chunk: {0}")]
    Failed(String),
}

/// Construye la malla de un chunk (hoy etapas Density + Mesh, ver [`Stage`]).
///
/// Se llama desde hilos del [`JobSystem`]; debe ser determinista y consultar `cancel` en
/// trabajos largos.
pub trait ChunkPipeline: Send + Sync {
    /// Malla del chunk `key` con celdas de transición en `transitions`; `Ok(None)` si el chunk
    /// no tiene superficie.
    ///
    /// # Errors
    /// [`PipelineError::Cancelled`] si se canceló; [`PipelineError::Failed`] si falló.
    fn build(
        &self,
        key: ChunkKey,
        transitions: TransitionFaces,
        cancel: &CancelToken,
    ) -> Result<Option<TerrainMesh>, PipelineError>;
}

/// Etapas del pipeline por chunk de la spec (§7.6). De momento [`ChunkPipeline::build`]
/// cubre `Density` y `Mesh`; el resto queda preparado para colisión y población.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage {
    Density,
    Mesh,
    Collision,
    Population,
    Active,
}

impl Stage {
    /// Todas las etapas en orden.
    pub const ALL: [Self; 5] = [
        Self::Density,
        Self::Mesh,
        Self::Collision,
        Self::Population,
        Self::Active,
    ];

    /// Etapa siguiente (`None` tras `Active`).
    #[must_use]
    pub fn next(self) -> Option<Self> {
        match self {
            Self::Density => Some(Self::Mesh),
            Self::Mesh => Some(Self::Collision),
            Self::Collision => Some(Self::Population),
            Self::Population => Some(Self::Active),
            Self::Active => None,
        }
    }

    /// `true` si la etapa la ejecuta hoy [`ChunkPipeline::build`].
    #[must_use]
    pub fn in_build(self) -> bool {
        matches!(self, Self::Density | Self::Mesh)
    }
}

/// Cambio para el render.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    /// Insertar o reemplazar la malla del chunk (upsert).
    Loaded(ChunkKey, Arc<TerrainMesh>),
    /// Quitar la malla del chunk.
    Unloaded(ChunkKey),
}

/// Parámetros del streamer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StreamParams {
    /// Jobs de construcción en vuelo como mucho.
    pub max_in_flight: usize,
    /// Resultados integrados por frame como mucho (mínimo 1). Un grupo de reemplazo sin
    /// huecos (p. ej. 8 hijos) se integra entero aunque supere el resto del presupuesto.
    pub max_integrations_per_frame: usize,
    /// Un chunk fuera del conjunto y sin reemplazo se descarga en la `N`-ésima llamada
    /// consecutiva a `update` en que sigue fuera (0 = en la primera).
    pub unload_delay_frames: u32,
    /// Peso de la dirección de cámara: un chunk justo detrás puntúa como si estuviera
    /// `1 + direction_weight` veces más lejos.
    pub direction_weight: f64,
    /// Distancias (m) que separan `Critical | High | Normal | Low` en el job system.
    pub priority_bands: [f64; 3],
}

impl Default for StreamParams {
    fn default() -> Self {
        Self {
            max_in_flight: 16,
            max_integrations_per_frame: 8,
            unload_delay_frames: 60,
            direction_weight: 1.0,
            priority_bands: [64.0, 256.0, 1024.0],
        }
    }
}

/// Estadísticas del streamer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StreamStats {
    /// Chunks cargados (incluidos vacíos y los que esperan descarga).
    pub loaded: usize,
    /// Jobs en vuelo.
    pub in_flight: usize,
    /// Chunks deseados sin job todavía (por el presupuesto de jobs).
    pub queued: usize,
    /// Resultados listos esperando integración (presupuesto o grupo sin huecos incompleto).
    pub ready: usize,
    /// Chunks deseados cuya construcción falló.
    pub failed: usize,
}

type BuildResult = Result<Option<Arc<TerrainMesh>>, PipelineError>;

struct LoadedChunk {
    transitions: TransitionFaces,
    mesh: Option<Arc<TerrainMesh>>,
    /// Llamadas consecutivas a `update` fuera del conjunto deseado.
    unwanted_frames: u32,
    /// Invalidado (p. ej. por una edición): se reconstruye conservando la malla actual
    /// hasta que llegue la nueva.
    stale: bool,
}

struct InFlight {
    transitions: TransitionFaces,
    handle: JobHandle<BuildResult>,
}

struct ReadyChunk {
    transitions: TransitionFaces,
    mesh: Option<Arc<TerrainMesh>>,
}

/// Streamer de chunks. Ver la documentación del módulo.
pub struct Streamer {
    jobs: Arc<JobSystem>,
    pipeline: Arc<dyn ChunkPipeline>,
    params: StreamParams,
    camera: DVec3,
    forward: DVec3,
    wanted: BTreeMap<ChunkKey, TransitionFaces>,
    loaded: BTreeMap<ChunkKey, LoadedChunk>,
    in_flight: BTreeMap<ChunkKey, InFlight>,
    ready: BTreeMap<ChunkKey, ReadyChunk>,
    failed: BTreeMap<ChunkKey, TransitionFaces>,
    events: Vec<StreamEvent>,
    queued: usize,
    // Memoria reutilizada entre frames.
    scored: Vec<(f64, ChunkKey)>,
    keys: Vec<ChunkKey>,
    overlap_a: Vec<ChunkKey>,
    overlap_b: Vec<ChunkKey>,
    group: Vec<ChunkKey>,
    visited: Vec<ChunkKey>,
}

impl std::fmt::Debug for Streamer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Streamer")
            .field("params", &self.params)
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl Streamer {
    #[must_use]
    pub fn new(
        jobs: Arc<JobSystem>,
        pipeline: Arc<dyn ChunkPipeline>,
        params: StreamParams,
    ) -> Self {
        Self {
            jobs,
            pipeline,
            params,
            camera: DVec3::ZERO,
            forward: DVec3::ZERO,
            wanted: BTreeMap::new(),
            loaded: BTreeMap::new(),
            in_flight: BTreeMap::new(),
            ready: BTreeMap::new(),
            failed: BTreeMap::new(),
            events: Vec::new(),
            queued: 0,
            scored: Vec::new(),
            keys: Vec::new(),
            overlap_a: Vec::new(),
            overlap_b: Vec::new(),
            group: Vec::new(),
            visited: Vec::new(),
        }
    }

    #[must_use]
    pub fn params(&self) -> &StreamParams {
        &self.params
    }

    pub fn set_params(&mut self, params: StreamParams) {
        self.params = params;
    }

    /// Avanza un frame. `wanted`: conjunto deseado (sin solapes entre claves; si una clave se
    /// repite gana la última). `camera`: posición absoluta en metros. `forward`: dirección de
    /// vista (no hace falta normalizarla; cero = sin preferencia de dirección).
    pub fn update(
        &mut self,
        wanted: &[(ChunkKey, TransitionFaces)],
        camera: DVec3,
        forward: DVec3,
    ) {
        omega_core::profile_function!();
        self.camera = camera;
        self.forward = forward.try_normalize().unwrap_or(DVec3::ZERO);
        self.wanted.clear();
        self.wanted.extend(wanted.iter().copied());
        self.cancel_unwanted();
        self.poll_jobs();
        self.integrate_ready();
        self.settle_unwanted();
        self.schedule();
    }

    /// Eventos para el render desde la última llamada, en orden.
    pub fn drain_events(&mut self) -> Vec<StreamEvent> {
        std::mem::take(&mut self.events)
    }

    #[must_use]
    pub fn stats(&self) -> StreamStats {
        StreamStats {
            loaded: self.loaded.len(),
            in_flight: self.in_flight.len(),
            queued: self.queued,
            ready: self.ready.len(),
            failed: self.failed.len(),
        }
    }

    /// `true` si no queda trabajo pendiente para el conjunto deseado actual (lo que falte
    /// es por fallos o por chunks esperando histéresis).
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.in_flight.is_empty() && self.ready.is_empty() && self.queued == 0
    }

    /// Chunks cargados (incluidos vacíos) con sus transiciones, en orden de clave.
    pub fn loaded(&self) -> impl Iterator<Item = (ChunkKey, TransitionFaces)> + '_ {
        self.loaded.iter().map(|(k, c)| (*k, c.transitions))
    }

    /// Malla cargada de `key` (`None` si no está cargado o está vacío).
    #[must_use]
    pub fn mesh(&self, key: ChunkKey) -> Option<&Arc<TerrainMesh>> {
        self.loaded.get(&key).and_then(|c| c.mesh.as_ref())
    }

    /// Etapa alcanzada por `key`: `Density` mientras se construye, `Active` cargado.
    #[must_use]
    pub fn stage(&self, key: ChunkKey) -> Option<Stage> {
        if self.loaded.contains_key(&key) {
            Some(Stage::Active)
        } else if self.in_flight.contains_key(&key) || self.ready.contains_key(&key) {
            Some(Stage::Density)
        } else {
            None
        }
    }

    /// Cancela todo y descarga todo (p. ej. al cambiar la semilla o el pipeline). Emite
    /// `Unloaded` para cada chunk con malla. Aquí sí puede haber huecos.
    pub fn clear(&mut self) {
        omega_core::profile_function!();
        for job in self.in_flight.values() {
            job.handle.cancel();
        }
        self.in_flight.clear();
        self.ready.clear();
        self.failed.clear();
        self.queued = 0;
        for (key, chunk) in std::mem::take(&mut self.loaded) {
            if chunk.mesh.is_some() {
                self.events.push(StreamEvent::Unloaded(key));
            }
        }
    }

    /// Cambia el pipeline sin descargar nada (p. ej. tras una edición, junto con
    /// [`Streamer::invalidate`] de la zona afectada). Los jobs en vuelo siguen con el
    /// pipeline anterior.
    pub fn replace_pipeline(&mut self, pipeline: Arc<dyn ChunkPipeline>) {
        self.pipeline = pipeline;
    }

    /// Marca para reconstruir los chunks cuyas muestras tocan la caja `[min, max]` (metros
    /// absolutos), en todos los LOD. Los cargados conservan su malla hasta que llega la
    /// nueva (sin parpadeo); los que estaban en construcción se cancelan y se relanzan.
    pub fn invalidate(&mut self, min: DVec3, max: DVec3) {
        omega_core::profile_function!();
        let hit = |key: &ChunkKey| {
            let (lo, hi) = chunk_sample_bounds(*key);
            lo.cmple(max).all() && min.cmple(hi).all()
        };
        for (key, chunk) in &mut self.loaded {
            if hit(key) {
                chunk.stale = true;
            }
        }
        self.in_flight.retain(|key, job| {
            let keep = !hit(key);
            if !keep {
                job.handle.cancel();
            }
            keep
        });
        self.ready.retain(|key, _| !hit(key));
        self.failed.retain(|key, _| !hit(key));
    }

    /// Cambia el pipeline (implica [`Streamer::clear`]).
    pub fn set_pipeline(&mut self, pipeline: Arc<dyn ChunkPipeline>) {
        self.clear();
        self.pipeline = pipeline;
    }

    /// Puntuación de prioridad de `key` (menor = antes): distancia de la cámara a la caja del
    /// chunk, penalizada si queda fuera de la dirección de vista.
    #[must_use]
    pub fn priority_score(&self, key: ChunkKey) -> f64 {
        score(key, self.camera, self.forward, self.params.direction_weight)
    }

    fn cancel_unwanted(&mut self) {
        omega_core::profile_scope!("stream_cancel");
        let wanted = &self.wanted;
        self.in_flight.retain(|key, job| {
            let keep = wanted.get(key) == Some(&job.transitions);
            if !keep {
                // Soltar el handle también cancela; lo hacemos explícito.
                job.handle.cancel();
            }
            keep
        });
        self.ready
            .retain(|key, r| wanted.get(key) == Some(&r.transitions));
        self.failed.retain(|key, t| wanted.get(key) == Some(t));
    }

    fn poll_jobs(&mut self) {
        omega_core::profile_scope!("stream_poll");
        let ready = &mut self.ready;
        let failed = &mut self.failed;
        self.in_flight.retain(|key, job| {
            let Some(result) = job.handle.try_take() else {
                return true;
            };
            match result {
                Ok(Ok(mesh)) => {
                    ready.insert(
                        *key,
                        ReadyChunk {
                            transitions: job.transitions,
                            mesh,
                        },
                    );
                }
                // Cancelado: si aún se quiere, `schedule` lo relanza.
                Ok(Err(PipelineError::Cancelled)) | Err(JobError::Cancelled) => {}
                Ok(Err(PipelineError::Failed(msg)))
                | Err(JobError::Panicked(msg) | JobError::PoolBuild(msg)) => {
                    tracing::warn!(?key, %msg, "fallo construyendo chunk");
                    failed.insert(*key, job.transitions);
                }
            }
            false
        });
    }

    fn integrate_ready(&mut self) {
        omega_core::profile_scope!("stream_integrate");
        if self.ready.is_empty() {
            return;
        }
        let mut order = std::mem::take(&mut self.scored);
        order.clear();
        order.extend(self.ready.keys().map(|k| (self.priority_score(*k), *k)));
        sort_scored(&mut order);
        let budget = self.params.max_integrations_per_frame.max(1);
        let mut integrated = 0;
        for &(_, key) in &order {
            if integrated >= budget {
                break;
            }
            if !self.ready.contains_key(&key) || !self.collect_group(key) {
                continue;
            }
            let group = std::mem::take(&mut self.group);
            for &k in &group {
                self.integrate_one(k);
                integrated += 1;
            }
            self.group = group;
            // Lo que el grupo deja sin uso (los chunks viejos) sale en `settle_unwanted`,
            // en esta misma llamada a `update`: sin frame con solape ni hueco.
        }
        self.scored = order;
    }

    /// Rellena `self.group` con `key` y todos los resultados listos que deben integrarse a la
    /// vez para retirar sin huecos los chunks viejos que solapan. `false` si falta alguno.
    fn collect_group(&mut self, key: ChunkKey) -> bool {
        self.group.clear();
        self.group.push(key);
        self.visited.clear();
        let mut i = 0;
        while let Some(&k) = self.group.get(i) {
            i += 1;
            overlap::overlapping(&self.loaded, k, &mut self.overlap_a);
            for &old in &self.overlap_a {
                if self.wanted.contains_key(&old) || self.visited.contains(&old) {
                    continue;
                }
                self.visited.push(old);
                overlap::overlapping(&self.wanted, old, &mut self.overlap_b);
                for &w in &self.overlap_b {
                    if self.loaded.contains_key(&w) || self.group.contains(&w) {
                        continue;
                    }
                    if self.ready.contains_key(&w) {
                        self.group.push(w);
                    } else {
                        return false;
                    }
                }
            }
        }
        true
    }

    fn integrate_one(&mut self, key: ChunkKey) {
        let Some(ready) = self.ready.remove(&key) else {
            return;
        };
        let had_mesh = self.loaded.get(&key).is_some_and(|c| c.mesh.is_some());
        match &ready.mesh {
            Some(mesh) => self.events.push(StreamEvent::Loaded(key, Arc::clone(mesh))),
            None if had_mesh => self.events.push(StreamEvent::Unloaded(key)),
            None => {}
        }
        self.loaded.insert(
            key,
            LoadedChunk {
                transitions: ready.transitions,
                mesh: ready.mesh,
                unwanted_frames: 0,
                stale: false,
            },
        );
    }

    /// Retira chunks fuera del conjunto: ya reemplazados (todos los deseados que los cubren
    /// están cargados) o, sin reemplazo, tras la histéresis.
    fn settle_unwanted(&mut self) {
        omega_core::profile_scope!("stream_settle");
        self.keys.clear();
        for (key, chunk) in &mut self.loaded {
            if self.wanted.contains_key(key) {
                chunk.unwanted_frames = 0;
            } else {
                self.keys.push(*key);
            }
        }
        let keys = std::mem::take(&mut self.keys);
        for &key in &keys {
            overlap::overlapping(&self.wanted, key, &mut self.overlap_a);
            let remove = if self.overlap_a.is_empty() {
                let delay = self.params.unload_delay_frames;
                self.loaded.get_mut(&key).is_some_and(|c| {
                    c.unwanted_frames = c.unwanted_frames.saturating_add(1);
                    c.unwanted_frames >= delay
                })
            } else {
                // Se queda (sin huecos) hasta que todos sus reemplazos estén cargados.
                self.overlap_a.iter().all(|w| self.loaded.contains_key(w))
            };
            if remove
                && let Some(chunk) = self.loaded.remove(&key)
                && chunk.mesh.is_some()
            {
                self.events.push(StreamEvent::Unloaded(key));
            }
        }
        self.keys = keys;
    }

    fn schedule(&mut self) {
        omega_core::profile_scope!("stream_schedule");
        let mut pending = std::mem::take(&mut self.scored);
        pending.clear();
        for (key, transitions) in &self.wanted {
            let up_to_date = self
                .loaded
                .get(key)
                .is_some_and(|c| c.transitions == *transitions && !c.stale);
            if up_to_date
                || self.in_flight.contains_key(key)
                || self.ready.contains_key(key)
                || self.failed.get(key) == Some(transitions)
            {
                continue;
            }
            pending.push((self.priority_score(*key), *key));
        }
        sort_scored(&mut pending);
        let free = self
            .params
            .max_in_flight
            .saturating_sub(self.in_flight.len());
        let mut spawned = 0;
        for &(score, key) in pending.iter().take(free) {
            let Some(&transitions) = self.wanted.get(&key) else {
                continue;
            };
            let pipeline = Arc::clone(&self.pipeline);
            let priority = job_priority(score, &self.params.priority_bands);
            let handle = self.jobs.spawn(priority, move |cancel| {
                omega_core::profile_scope!("chunk_build");
                pipeline
                    .build(key, transitions, cancel)
                    .map(|mesh| mesh.filter(|m| !m.is_empty()).map(Arc::new))
            });
            self.in_flight.insert(
                key,
                InFlight {
                    transitions,
                    handle,
                },
            );
            spawned += 1;
        }
        self.queued = pending.len() - spawned;
        self.scored = pending;
    }
}

/// Caja (m) que cubren las muestras de un chunk, con un voxel extra de margen a cada lado
/// (borde de normales y suavizado).
fn chunk_sample_bounds(key: ChunkKey) -> (DVec3, DVec3) {
    let step = key.voxel_size();
    let origin = key.origin_f64();
    let margin = DVec3::splat(2.0 * step);
    (
        origin - margin,
        origin + DVec3::splat(key.extent()) + margin,
    )
}

/// Ordena por puntuación y, a igualdad, por clave (determinista).
fn sort_scored(v: &mut [(f64, ChunkKey)]) {
    v.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
}

/// Puntuación de prioridad (menor = antes). Ver [`Streamer::priority_score`].
#[must_use]
pub fn score(key: ChunkKey, camera: DVec3, forward: DVec3, direction_weight: f64) -> f64 {
    let min = key.origin_f64();
    let extent = key.extent();
    let max = min + DVec3::splat(extent);
    let dist = (camera.clamp(min, max) - camera).length();
    let to_center = min + DVec3::splat(extent * 0.5) - camera;
    let facing = match to_center.try_normalize() {
        Some(dir) if forward != DVec3::ZERO => forward.dot(dir),
        _ => 1.0,
    };
    dist * (1.0 + direction_weight.max(0.0) * (1.0 - facing) * 0.5)
}

/// Banda de prioridad del job system para una puntuación.
#[must_use]
pub fn job_priority(score: f64, bands: &[f64; 3]) -> Priority {
    if score < bands[0] {
        Priority::Critical
    } else if score < bands[1] {
        Priority::High
    } else if score < bands[2] {
        Priority::Normal
    } else {
        Priority::Low
    }
}
