//! Dispositivo wgpu, render graph, materiales, GPU culling e instancing.
//!
//! - `gpu` (M1): dispositivo, superficie y API de frame con varios pases.
//! - `target` (M1): render targets offscreen color + profundidad.
//! - `graph` (M3): render graph mínimo (pases con recursos declarados, orden topológico).
//! - `terrain` (M3): render forward de chunks de terreno con origen flotante (ADR 0007).

pub mod gpu;
pub mod graph;
pub mod target;
pub mod terrain;

pub use gpu::{Frame, FrameStatus, Gpu, RenderError, clear_pass};
pub use graph::{GraphError, PassFn, RenderGraph};
pub use target::{RenderTarget, TARGET_COLOR_FORMAT, TARGET_DEPTH_FORMAT};
pub use terrain::{
    MaterialColor, TERRAIN_WGSL, TerrainLighting, TerrainRenderError, TerrainRenderer,
    default_palette,
};
pub use wgpu;
