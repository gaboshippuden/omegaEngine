//! Render de terreno por chunks (forward, ADR 0007).
//!
//! - [`TerrainRenderer::upsert`] / [`TerrainRenderer::remove`] mantienen un buffer de vértices
//!   e índices por chunk (en un `BTreeMap`: orden de dibujo determinista). Los buffers se
//!   reutilizan si la nueva malla cabe.
//! - [`TerrainRenderer::render`] dibuja todos los chunks con **origen flotante**: cada chunk
//!   recibe `offset = key.origin_f64() - camera_origin` (resta en `f64`, luego `f32`) en un
//!   uniform con offset dinámico, así que `view_proj` debe estar en el mismo espacio relativo
//!   a `camera_origin`. Las posiciones de la malla ya son relativas al origen del chunk.
//! - El pase usa `LoadOp::Load` en color y profundidad: **no limpia**. Quien lo llame debe
//!   haber limpiado antes el target (en el editor, el pase del grid).
//! - Varias vistas por frame (varios viewports en el mismo encoder): llamar a
//!   [`TerrainRenderer::begin_frame`] una vez por frame antes de la primera vista; cada
//!   `render` usa sus propias ranuras de uniforms, así que las vistas no se pisan.

use std::collections::BTreeMap;
use std::num::NonZeroU64;

use omega_core::math::{DVec3, Mat4, Vec3, Vec4};
use omega_core::voxel::{ChunkKey, TerrainMesh};
use thiserror::Error;

use crate::gpu::Gpu;

/// Código WGSL del terreno.
pub const TERRAIN_WGSL: &str = include_str!("terrain.wgsl");

/// Materiales en la paleta (índices `0..MAX_MATERIALS`; `TerrainMesh::materials` es `u8`).
pub const MAX_MATERIALS: usize = 256;

/// Periodo (m) del patrón procedural; debe coincidir con `PERIOD` en `terrain.wgsl`.
pub const PATTERN_PERIOD: i64 = 1024;

/// Bytes por vértice: posición `f32x3`, normal `f32x3`, material `u32`.
pub const VERTEX_STRIDE: u64 = VERTEX_SIZE as u64;
const VERTEX_SIZE: usize = 28;

const FRAME_UNIFORM_SIZE: u64 = (16 + 6 * 4) * 4;
const PALETTE_SIZE: u64 = (MAX_MATERIALS as u64) * 2 * 16;
const CHUNK_UNIFORM_SIZE: u64 = 2 * 16;
/// Vistas por frame antes de reciclar ranuras si nadie llama a `begin_frame`.
const MAX_VIEWS_PER_FRAME: usize = 16;

/// Errores del render de terreno.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TerrainRenderError {
    #[error("malla inválida: {0}")]
    InvalidMesh(&'static str),
}

/// Colores de un material (RGB lineal).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialColor {
    /// Caras orientadas hacia arriba (proyección triplanar Y).
    pub top: [f32; 3],
    /// Caras laterales y hacia abajo (proyecciones X/Z).
    pub side: [f32; 3],
}

/// Paleta por defecto: 0 hierba/tierra, 1 roca, 2 arena, 3 nieve, 4 tierra oscura.
#[must_use]
pub fn default_palette() -> Vec<MaterialColor> {
    vec![
        MaterialColor {
            top: [0.16, 0.30, 0.07],
            side: [0.24, 0.17, 0.10],
        },
        MaterialColor {
            top: [0.30, 0.29, 0.27],
            side: [0.22, 0.21, 0.20],
        },
        MaterialColor {
            top: [0.62, 0.53, 0.36],
            side: [0.50, 0.42, 0.29],
        },
        MaterialColor {
            top: [0.85, 0.88, 0.92],
            side: [0.55, 0.57, 0.62],
        },
        MaterialColor {
            top: [0.12, 0.08, 0.05],
            side: [0.10, 0.07, 0.05],
        },
    ]
}

/// Luz y niebla del terreno (colores en RGB lineal).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainLighting {
    /// Dirección hacia el sol (se normaliza).
    pub sun_direction: Vec3,
    /// Color por intensidad del sol.
    pub sun_color: Vec3,
    /// Ambiente del cielo (caras hacia arriba).
    pub sky_ambient: Vec3,
    /// Fracción del ambiente que reciben las caras hacia abajo.
    pub ground_ambient_factor: f32,
    pub fog_color: Vec3,
    /// Densidad de la niebla exponencial cuadrática (1/m). 0 = sin niebla.
    pub fog_density: f32,
    /// Distancia (m) a la que empieza la niebla.
    pub fog_start: f32,
    /// Exponente de los pesos triplanares (más alto = transiciones más duras).
    pub triplanar_sharpness: f32,
    /// Fuerza de la variación procedural de color (0..1).
    pub variation: f32,
}

impl Default for TerrainLighting {
    fn default() -> Self {
        Self {
            sun_direction: Vec3::new(0.4, 0.8, 0.3),
            sun_color: Vec3::new(1.0, 0.95, 0.85) * 2.2,
            sky_ambient: Vec3::new(0.28, 0.33, 0.42),
            ground_ambient_factor: 0.35,
            fog_color: Vec3::new(0.55, 0.62, 0.72),
            fog_density: 0.0012,
            fog_start: 50.0,
            triplanar_sharpness: 4.0,
            variation: 0.18,
        }
    }
}

/// Offset de dibujo de un chunk respecto al origen flotante (resta en `f64`).
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn chunk_offset(key: ChunkKey, camera_origin: DVec3) -> Vec3 {
    (key.origin_f64() - camera_origin).as_vec3()
}

/// Origen del chunk módulo [`PATTERN_PERIOD`] (metros, enteros exactos) para el patrón
/// procedural: no depende de lo lejos que esté el chunk del origen del mundo.
#[must_use]
#[allow(clippy::cast_precision_loss)] // valores < PATTERN_PERIOD: exactos en f32
pub fn wrapped_origin(key: ChunkKey) -> Vec3 {
    let extent = 32_i64 << key.lod.min(omega_core::voxel::MAX_LOD);
    let axis = |c: i64| (c.rem_euclid(PATTERN_PERIOD) * extent).rem_euclid(PATTERN_PERIOD) as f32;
    Vec3::new(axis(key.coord.x), axis(key.coord.y), axis(key.coord.z))
}

/// Posición del ojo en el espacio de `view_proj` (para la niebla). Para perspectiva es exacta;
/// para ortográfica (ojo en el infinito) devuelve el centro del plano cercano.
#[must_use]
pub fn eye_from_view_proj(view_proj: Mat4) -> Vec3 {
    let inv = view_proj.inverse();
    let h = inv * Vec4::new(0.0, 0.0, 1.0, 0.0);
    if h.w.abs() > 1e-12 && h.is_finite() {
        return h.truncate() / h.w;
    }
    let near = inv * Vec4::new(0.0, 0.0, 0.0, 1.0);
    if near.w.abs() > 1e-12 {
        near.truncate() / near.w
    } else {
        Vec3::ZERO
    }
}

fn align_up(value: u64, alignment: u64) -> u64 {
    value.div_ceil(alignment.max(1)) * alignment.max(1)
}

fn push_f32s(out: &mut Vec<u8>, values: &[f32]) {
    for v in values {
        out.extend_from_slice(&v.to_ne_bytes());
    }
}

/// Bytes de vértices intercalados de `mesh` (layout de [`VERTEX_STRIDE`]).
///
/// # Errors
/// Si los arrays de la malla no tienen la misma longitud o hay índices fuera de rango.
pub fn write_vertices(mesh: &TerrainMesh, out: &mut Vec<u8>) -> Result<(), TerrainRenderError> {
    let n = mesh.positions.len();
    if mesh.normals.len() != n || mesh.materials.len() != n {
        return Err(TerrainRenderError::InvalidMesh(
            "posiciones, normales y materiales con longitudes distintas",
        ));
    }
    if !mesh.indices.len().is_multiple_of(3) {
        return Err(TerrainRenderError::InvalidMesh("índices no múltiplo de 3"));
    }
    if mesh
        .indices
        .iter()
        .any(|&i| usize::try_from(i).map_or(true, |i| i >= n))
    {
        return Err(TerrainRenderError::InvalidMesh("índice fuera de rango"));
    }
    out.clear();
    out.reserve(n * VERTEX_SIZE);
    for ((p, nrm), m) in mesh
        .positions
        .iter()
        .zip(&mesh.normals)
        .zip(&mesh.materials)
    {
        push_f32s(out, p);
        push_f32s(out, nrm);
        out.extend_from_slice(&u32::from(*m).to_ne_bytes());
    }
    Ok(())
}

/// Buffer de uniforms con ranuras de offset dinámico, reservadas linealmente por frame.
struct DynamicUniforms {
    label: &'static str,
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    stride: u64,
    capacity: usize,
    cursor: usize,
}

impl DynamicUniforms {
    fn create_buffer(
        device: &wgpu::Device,
        label: &str,
        stride: u64,
        capacity: usize,
    ) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: stride * capacity as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Reserva `count` ranuras consecutivas y devuelve la primera. Si no caben, crea un buffer
    /// mayor (los pases ya grabados siguen usando el anterior, que wgpu mantiene vivo).
    fn reserve(
        &mut self,
        device: &wgpu::Device,
        count: usize,
        make_bind_group: impl FnOnce(&wgpu::Buffer) -> wgpu::BindGroup,
    ) -> usize {
        if self.cursor + count > self.capacity {
            let capacity = (self.cursor + count)
                .max(self.capacity * 2)
                .next_power_of_two();
            self.buffer = Self::create_buffer(device, self.label, self.stride, capacity);
            self.bind_group = make_bind_group(&self.buffer);
            self.capacity = capacity;
            self.cursor = 0;
        }
        let first = self.cursor;
        self.cursor += count;
        first
    }

    fn offset(&self, slot: usize) -> u64 {
        self.stride * slot as u64
    }
}

struct GpuChunk {
    vertices: wgpu::Buffer,
    vertex_bytes: u64,
    indices: wgpu::Buffer,
    index_count: u32,
    triangles: usize,
}

/// Render de terreno por chunks. Ver la documentación del módulo.
pub struct TerrainRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    frame_layout: wgpu::BindGroupLayout,
    chunk_layout: wgpu::BindGroupLayout,
    palette: wgpu::Buffer,
    frame_uniforms: DynamicUniforms,
    chunk_uniforms: DynamicUniforms,
    chunks: BTreeMap<ChunkKey, GpuChunk>,
    lighting: TerrainLighting,
    views_this_frame: usize,
    scratch: Vec<u8>,
}

impl std::fmt::Debug for TerrainRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerrainRenderer")
            .field("chunks", &self.chunks.len())
            .field("lighting", &self.lighting)
            .finish_non_exhaustive()
    }
}

impl TerrainRenderer {
    /// Crea el renderer para targets de formato `color_format` (debe ser no-sRGB, se codifica
    /// a gamma en el shader, p. ej. [`crate::TARGET_COLOR_FORMAT`]) y `depth_format`
    /// (p. ej. [`crate::TARGET_DEPTH_FORMAT`]; comparación `LessEqual`, profundidad 0..1).
    #[must_use]
    pub fn new(
        gpu: &Gpu,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
    ) -> Self {
        Self::from_device(gpu.device(), gpu.queue(), color_format, depth_format)
    }

    /// Como [`TerrainRenderer::new`] con un dispositivo y cola cualesquiera (tests, headless).
    #[must_use]
    pub fn from_device(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
    ) -> Self {
        omega_core::profile_function!();
        let uniform_entry =
            |binding: u32, visibility: wgpu::ShaderStages, dynamic: bool, size: u64| {
                wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: dynamic,
                        min_binding_size: NonZeroU64::new(size),
                    },
                    count: None,
                }
            };
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain_frame"),
            entries: &[
                uniform_entry(0, both, true, FRAME_UNIFORM_SIZE),
                uniform_entry(1, wgpu::ShaderStages::FRAGMENT, false, PALETTE_SIZE),
            ],
        });
        let chunk_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain_chunk"),
            entries: &[uniform_entry(
                0,
                wgpu::ShaderStages::VERTEX,
                true,
                CHUNK_UNIFORM_SIZE,
            )],
        });
        let pipeline = create_pipeline(
            device,
            &frame_layout,
            &chunk_layout,
            color_format,
            depth_format,
        );

        let palette = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("terrain_palette"),
            size: PALETTE_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let frame_stride = align_up(FRAME_UNIFORM_SIZE, alignment);
        let chunk_stride = align_up(CHUNK_UNIFORM_SIZE, alignment);
        let frame_buffer = DynamicUniforms::create_buffer(device, "terrain_frame", frame_stride, 2);
        let frame_bind_group =
            make_frame_bind_group(device, &frame_layout, &frame_buffer, &palette);
        let chunk_buffer =
            DynamicUniforms::create_buffer(device, "terrain_chunks", chunk_stride, 64);
        let chunk_bind_group = make_chunk_bind_group(device, &chunk_layout, &chunk_buffer);

        let mut renderer = Self {
            device: device.clone(),
            queue: queue.clone(),
            pipeline,
            frame_layout,
            chunk_layout,
            palette,
            frame_uniforms: DynamicUniforms {
                label: "terrain_frame",
                buffer: frame_buffer,
                bind_group: frame_bind_group,
                stride: frame_stride,
                capacity: 2,
                cursor: 0,
            },
            chunk_uniforms: DynamicUniforms {
                label: "terrain_chunks",
                buffer: chunk_buffer,
                bind_group: chunk_bind_group,
                stride: chunk_stride,
                capacity: 64,
                cursor: 0,
            },
            chunks: BTreeMap::new(),
            lighting: TerrainLighting::default(),
            views_this_frame: 0,
            scratch: Vec::new(),
        };
        renderer.set_palette(&default_palette());
        renderer
    }

    /// Cambia la paleta (hasta [`MAX_MATERIALS`]; el resto queda gris).
    pub fn set_palette(&mut self, colors: &[MaterialColor]) {
        omega_core::profile_function!();
        self.scratch.clear();
        let gray = MaterialColor {
            top: [0.5, 0.5, 0.5],
            side: [0.4, 0.4, 0.4],
        };
        for i in 0..MAX_MATERIALS {
            let c = colors.get(i).copied().unwrap_or(gray);
            push_f32s(&mut self.scratch, &[c.top[0], c.top[1], c.top[2], 1.0]);
            push_f32s(&mut self.scratch, &[c.side[0], c.side[1], c.side[2], 1.0]);
        }
        self.queue.write_buffer(&self.palette, 0, &self.scratch);
    }

    #[must_use]
    pub fn lighting(&self) -> &TerrainLighting {
        &self.lighting
    }

    pub fn set_lighting(&mut self, lighting: TerrainLighting) {
        self.lighting = lighting;
    }

    /// Chunks con malla en GPU.
    #[must_use]
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Triángulos totales en GPU.
    #[must_use]
    pub fn triangle_count(&self) -> usize {
        self.chunks.values().map(|c| c.triangles).sum()
    }

    #[must_use]
    pub fn contains(&self, key: ChunkKey) -> bool {
        self.chunks.contains_key(&key)
    }

    /// Inserta o reemplaza la malla de `key`. Una malla vacía equivale a [`Self::remove`].
    /// Reutiliza los buffers del chunk si la nueva malla cabe.
    ///
    /// # Errors
    /// [`TerrainRenderError::InvalidMesh`] si la malla es incoherente (no se toca el chunk).
    pub fn upsert(&mut self, key: ChunkKey, mesh: &TerrainMesh) -> Result<(), TerrainRenderError> {
        omega_core::profile_function!();
        if mesh.is_empty() {
            self.remove(key);
            return Ok(());
        }
        write_vertices(mesh, &mut self.scratch)?;
        let index_count = u32::try_from(mesh.indices.len())
            .map_err(|_| TerrainRenderError::InvalidMesh("demasiados índices"))?;
        let vertex_bytes = self.scratch.len() as u64;
        let index_bytes = u64::from(index_count) * 4;

        let reuse = self
            .chunks
            .get(&key)
            .is_some_and(|c| c.vertices.size() >= vertex_bytes && c.indices.size() >= index_bytes);
        if !reuse {
            let vertices = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("terrain_chunk_vertices"),
                size: vertex_bytes,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let indices = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("terrain_chunk_indices"),
                size: index_bytes,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.chunks.insert(
                key,
                GpuChunk {
                    vertices,
                    vertex_bytes,
                    indices,
                    index_count,
                    triangles: mesh.triangle_count(),
                },
            );
        }
        let Some(chunk) = self.chunks.get_mut(&key) else {
            return Ok(());
        };
        chunk.vertex_bytes = vertex_bytes;
        chunk.index_count = index_count;
        chunk.triangles = mesh.triangle_count();
        self.queue.write_buffer(&chunk.vertices, 0, &self.scratch);
        self.scratch.clear();
        for i in &mesh.indices {
            self.scratch.extend_from_slice(&i.to_ne_bytes());
        }
        self.queue.write_buffer(&chunk.indices, 0, &self.scratch);
        Ok(())
    }

    /// Quita el chunk (sin efecto si no estaba).
    pub fn remove(&mut self, key: ChunkKey) {
        self.chunks.remove(&key);
    }

    /// Quita todos los chunks.
    pub fn clear(&mut self) {
        self.chunks.clear();
    }

    /// Empieza un frame: libera las ranuras de uniforms de las vistas del frame anterior.
    /// Llamar una vez por frame (antes de la primera `render`) si se dibuja más de una vista
    /// por encoder/submit.
    pub fn begin_frame(&mut self) {
        self.views_this_frame = 0;
        self.frame_uniforms.cursor = 0;
        self.chunk_uniforms.cursor = 0;
    }

    /// Dibuja todos los chunks sobre `color_view`/`depth_view` con `LoadOp::Load` (no limpia).
    ///
    /// `view_proj` está en el espacio relativo a `camera_origin` (metros absolutos, `f64`):
    /// normalmente `camera_origin` es el origen del sector de la cámara
    /// (`FloatingOrigin::sector * SECTOR_SIZE`) o cualquier punto cercano a ella.
    pub fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_proj: Mat4,
        camera_origin: DVec3,
    ) {
        omega_core::profile_function!();
        if self.chunks.is_empty() {
            return;
        }
        if self.views_this_frame >= MAX_VIEWS_PER_FRAME {
            tracing::warn!("TerrainRenderer: demasiadas vistas sin begin_frame; reciclando");
            self.begin_frame();
        }
        self.views_this_frame += 1;

        // Uniforms de la vista.
        let device = &self.device;
        let (frame_layout, palette) = (&self.frame_layout, &self.palette);
        let frame_slot = self.frame_uniforms.reserve(device, 1, |buffer| {
            make_frame_bind_group(device, frame_layout, buffer, palette)
        });
        // Offsets por chunk (origen flotante) en ranuras consecutivas.
        let count = self.chunks.len();
        let chunk_layout = &self.chunk_layout;
        let first = self.chunk_uniforms.reserve(device, count, |buffer| {
            make_chunk_bind_group(device, chunk_layout, buffer)
        });
        self.write_frame_uniforms(view_proj, frame_slot);
        self.write_chunk_uniforms(camera_origin, first);

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("terrain"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        let Ok(frame_offset) = u32::try_from(self.frame_uniforms.offset(frame_slot)) else {
            return;
        };
        pass.set_bind_group(0, &self.frame_uniforms.bind_group, &[frame_offset]);
        for (i, chunk) in self.chunks.values().enumerate() {
            let Ok(offset) = u32::try_from(self.chunk_uniforms.offset(first + i)) else {
                break;
            };
            pass.set_bind_group(1, &self.chunk_uniforms.bind_group, &[offset]);
            pass.set_vertex_buffer(0, chunk.vertices.slice(..chunk.vertex_bytes));
            pass.set_index_buffer(
                chunk.indices.slice(..u64::from(chunk.index_count) * 4),
                wgpu::IndexFormat::Uint32,
            );
            pass.draw_indexed(0..chunk.index_count, 0, 0..1);
        }
    }

    fn write_frame_uniforms(&mut self, view_proj: Mat4, slot: usize) {
        let l = &self.lighting;
        let eye = eye_from_view_proj(view_proj);
        let sun = l.sun_direction.try_normalize().unwrap_or(Vec3::Y);
        self.scratch.clear();
        push_f32s(&mut self.scratch, &view_proj.to_cols_array());
        push_f32s(&mut self.scratch, &[eye.x, eye.y, eye.z, 1.0]);
        push_f32s(&mut self.scratch, &[sun.x, sun.y, sun.z, 0.0]);
        push_f32s(
            &mut self.scratch,
            &[l.sun_color.x, l.sun_color.y, l.sun_color.z, 0.0],
        );
        push_f32s(
            &mut self.scratch,
            &[
                l.sky_ambient.x,
                l.sky_ambient.y,
                l.sky_ambient.z,
                l.ground_ambient_factor,
            ],
        );
        push_f32s(
            &mut self.scratch,
            &[
                l.fog_color.x,
                l.fog_color.y,
                l.fog_color.z,
                l.fog_density.max(0.0),
            ],
        );
        push_f32s(
            &mut self.scratch,
            &[
                l.triplanar_sharpness.max(1.0),
                l.variation.clamp(0.0, 1.0),
                l.fog_start,
                0.0,
            ],
        );
        self.queue.write_buffer(
            &self.frame_uniforms.buffer,
            self.frame_uniforms.offset(slot),
            &self.scratch,
        );
    }

    fn write_chunk_uniforms(&mut self, camera_origin: DVec3, first: usize) {
        let stride = usize::try_from(self.chunk_uniforms.stride).unwrap_or(256);
        self.scratch.clear();
        self.scratch.resize(stride * self.chunks.len(), 0);
        for (i, key) in self.chunks.keys().enumerate() {
            let offset = chunk_offset(*key, camera_origin);
            let wrapped = wrapped_origin(*key);
            #[allow(clippy::cast_possible_truncation)] // potencia de dos <= 2^16: exacta
            let voxel = key.voxel_size() as f32;
            let values = [
                offset.x, offset.y, offset.z, 0.0, wrapped.x, wrapped.y, wrapped.z, voxel,
            ];
            let base = i * stride;
            for (j, v) in values.iter().enumerate() {
                let at = base + j * 4;
                if let Some(dst) = self.scratch.get_mut(at..at + 4) {
                    dst.copy_from_slice(&v.to_ne_bytes());
                }
            }
        }
        self.queue.write_buffer(
            &self.chunk_uniforms.buffer,
            self.chunk_uniforms.offset(first),
            &self.scratch,
        );
    }
}

fn create_pipeline(
    device: &wgpu::Device,
    frame_layout: &wgpu::BindGroupLayout,
    chunk_layout: &wgpu::BindGroupLayout,
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("terrain"),
        source: wgpu::ShaderSource::Wgsl(TERRAIN_WGSL.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("terrain"),
        bind_group_layouts: &[Some(frame_layout), Some(chunk_layout)],
        immediate_size: 0,
    });
    let attributes = [
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 0,
            shader_location: 0,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 12,
            shader_location: 1,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Uint32,
            offset: 24,
            shader_location: 2,
        },
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("terrain"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: VERTEX_STRIDE,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            })],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: Some(wgpu::Face::Back),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth_format,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn make_frame_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame: &wgpu::Buffer,
    palette: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("terrain_frame"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: frame,
                    offset: 0,
                    size: NonZeroU64::new(FRAME_UNIFORM_SIZE),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: palette.as_entire_binding(),
            },
        ],
    })
}

fn make_chunk_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("terrain_chunk"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset: 0,
                size: NonZeroU64::new(CHUNK_UNIFORM_SIZE),
            }),
        }],
    })
}

#[cfg(test)]
mod tests;
