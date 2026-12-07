//! Binario del editor. M0: abre una ventana y la limpia con wgpu.

use std::sync::Arc;

use omega_platform::winit::window::Window;
use omega_platform::{App, FrameContext, FrameOutcome, WindowConfig};
use omega_render::wgpu;
use omega_render::{Gpu, RenderError};

/// Gris oscuro tipo Blender (lineal; la superficie es sRGB).
const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.017,
    g: 0.017,
    b: 0.020,
    a: 1.0,
};

#[derive(Default)]
struct EditorApp {
    gpu: Option<Gpu>,
}

impl App for EditorApp {
    type Error = RenderError;

    fn init(&mut self, window: Arc<Window>) -> Result<(), Self::Error> {
        let size = window.inner_size();
        self.gpu = Some(Gpu::new(window, size.width, size.height)?);
        Ok(())
    }

    fn resize(&mut self, width: u32, height: u32) {
        if let Some(gpu) = &mut self.gpu {
            gpu.resize(width, height);
        }
    }

    fn frame(&mut self, _ctx: &FrameContext<'_>) -> Result<FrameOutcome, Self::Error> {
        if let Some(gpu) = &mut self.gpu {
            gpu.clear(CLEAR)?;
        }
        Ok(FrameOutcome::Continue)
    }
}

fn main() -> anyhow::Result<()> {
    omega_core::log::init()?;
    omega_core::profiling::set_enabled(true);
    tracing::info!("omegaEngine editor");
    let config = WindowConfig {
        title: "omegaEngine — Editor".to_owned(),
        ..WindowConfig::default()
    };
    omega_platform::run(config, EditorApp::default())?;
    Ok(())
}
