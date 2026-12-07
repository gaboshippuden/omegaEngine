//! Dispositivo wgpu, render graph, materiales, GPU culling e instancing.
//!
//! M0: solo `gpu` (dispositivo y superficie) y un pase de clear.

pub mod gpu;

pub use gpu::{Gpu, RenderError};
pub use wgpu;
