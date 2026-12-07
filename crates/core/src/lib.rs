//! Tipos base, ids, matemáticas extra, coordenadas, errores, logging y profiling.
//!
//! Regla de arquitectura: `omega_core` no depende de ningún otro crate del workspace.

pub mod coords;
pub mod error;
pub mod log;
pub mod profiling;
pub mod task;
pub mod voxel;

pub use error::CoreError;

/// Re-export de `glam` para que todo el motor use la misma versión.
pub use glam as math;
