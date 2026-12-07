//! Dispositivo wgpu, render graph, materiales, GPU culling e instancing.
//!
//! M1: `gpu` (dispositivo, superficie y API de frame con varios pases) y `target`
//! (render targets offscreen color + profundidad).

pub mod gpu;
pub mod target;

pub use gpu::{Frame, FrameStatus, Gpu, RenderError, clear_pass};
pub use target::{RenderTarget, TARGET_COLOR_FORMAT, TARGET_DEPTH_FORMAT};
pub use wgpu;
