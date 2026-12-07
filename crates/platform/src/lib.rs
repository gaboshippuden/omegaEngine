//! Ventana, input, tiempo y bucle principal sobre `winit`.
//!
//! Cada binario implementa [`App`] y llama a [`run`]. La plataforma no sabe nada de render:
//! entrega un `Arc<Window>` en [`App::init`] y la app crea su superficie gráfica.

mod input;
mod runner;
mod time;

pub use input::Input;
pub use runner::{App, FrameContext, FrameOutcome, PlatformError, WindowConfig, run};
pub use time::Time;
pub use winit;
