//! Capa sobre egui: integración winit/wgpu, tema y widgets del editor.

mod integration;
pub mod theme;

pub use egui;
pub use integration::{EguiIntegration, EguiOutput};
pub use theme::{DEFAULT_THEME_PATH, Theme, ThemeError};
