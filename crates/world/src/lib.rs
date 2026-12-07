//! Streaming de chunks, sectores, origen flotante y prioridades.
//!
//! - [`Transform`]: componente de escena genérico que comparten editor y juego.
//! - [`streaming`]: carga/descarga de chunks de terreno con jobs, prioridad, presupuesto,
//!   histéresis y transiciones de LOD sin huecos.

pub mod save;
pub mod streaming;
mod transform;

pub use streaming::{
    ChunkPipeline, PipelineError, Stage, StreamEvent, StreamParams, StreamStats, Streamer,
};
pub use transform::Transform;
