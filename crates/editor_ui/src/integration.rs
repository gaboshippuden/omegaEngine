//! Integración de egui con la ventana (`egui-winit`) y el render (`egui-wgpu`).

use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use egui_winit::winit::event::WindowEvent;
use egui_winit::winit::window::Window;
use omega_render::{Frame, Gpu, wgpu};

/// Salida de un pase de egui lista para pintar con [`EguiIntegration::paint`].
///
/// Se puede descartar sin pintar (p. ej. si se salta el frame): los cambios de texturas se
/// guardan en la integración y se aplican en el siguiente `paint`.
pub struct EguiOutput {
    paint_jobs: Vec<egui::ClippedPrimitive>,
    pixels_per_point: f32,
}

/// Estado de egui para una ventana: contexto, input de winit y renderer wgpu.
pub struct EguiIntegration {
    ctx: egui::Context,
    state: egui_winit::State,
    renderer: Renderer,
    /// Cambios de texturas de egui aún no subidos a la GPU.
    pending_textures: egui::TexturesDelta,
}

impl Drop for EguiIntegration {
    fn drop(&mut self) {
        // egui comprueba en debug que ningún delta se descarte sin aplicar.
        self.pending_textures.clear();
    }
}

impl EguiIntegration {
    /// Crea la integración para `window`, pintando en el formato [`Gpu::ui_format`].
    #[must_use]
    pub fn new(window: &Window, gpu: &Gpu) -> Self {
        omega_core::profile_function!();
        let ctx = egui::Context::default();
        let max_texture_side =
            usize::try_from(gpu.device().limits().max_texture_dimension_2d).unwrap_or(2048);
        let state = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            window,
            Some(window_scale_factor(window)),
            window.theme(),
            Some(max_texture_side),
        );
        let renderer = Renderer::new(gpu.device(), gpu.ui_format(), RendererOptions::default());
        Self {
            ctx,
            state,
            renderer,
            pending_textures: egui::TexturesDelta::default(),
        }
    }

    /// Contexto de egui (barato de clonar).
    #[must_use]
    pub fn context(&self) -> &egui::Context {
        &self.ctx
    }

    /// Pasa un evento de ventana a egui. Devuelve `true` si egui lo consumió (no debe llegar
    /// al input del juego ni a la cámara).
    pub fn on_window_event(&mut self, window: &Window, event: &WindowEvent) -> bool {
        self.state.on_window_event(window, event).consumed
    }

    /// Ejecuta un pase de UI con `ui` y prepara la salida para pintar.
    pub fn run(&mut self, window: &Window, ui: impl FnMut(&egui::Context)) -> EguiOutput {
        omega_core::profile_function!();
        let raw_input = self.state.take_egui_input(window);
        let mut full_output = self.ctx.run_pass(raw_input, ui);
        self.pending_textures
            .append(std::mem::take(&mut full_output.textures_delta));
        self.state
            .handle_platform_output(window, std::mem::take(&mut full_output.platform_output));
        let paint_jobs = {
            omega_core::profile_scope!("egui_tessellate");
            self.ctx.tessellate(
                std::mem::take(&mut full_output.shapes),
                full_output.pixels_per_point,
            )
        };
        EguiOutput {
            paint_jobs,
            pixels_per_point: full_output.pixels_per_point,
        }
    }

    /// Pinta `output` sobre [`Frame::ui_view`]. Si `clear` es `Some`, limpia antes con ese
    /// color; si es `None`, pinta encima de lo que ya haya.
    pub fn paint(
        &mut self,
        gpu: &Gpu,
        frame: &mut Frame,
        output: EguiOutput,
        clear: Option<wgpu::Color>,
    ) {
        omega_core::profile_function!();
        let EguiOutput {
            paint_jobs,
            pixels_per_point,
        } = output;
        let mut textures_delta = std::mem::take(&mut self.pending_textures);
        let (width, height) = frame.size();
        let screen = ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point,
        };
        for (id, deltas) in &textures_delta.set {
            for delta in deltas {
                self.renderer
                    .update_texture(gpu.device(), gpu.queue(), *id, delta);
            }
        }
        let callback_buffers = self.renderer.update_buffers(
            gpu.device(),
            gpu.queue(),
            &mut frame.encoder,
            &paint_jobs,
            &screen,
        );
        frame.push_command_buffers(callback_buffers);
        {
            let load = clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear);
            let mut pass = frame
                .encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &frame.ui_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            self.renderer.render(&mut pass, &paint_jobs, &screen);
        }
        for id in &textures_delta.free {
            self.renderer.free_texture(id);
        }
        // Todo aplicado; egui comprueba en debug que no se descarten deltas pendientes.
        textures_delta.clear();
    }

    /// Registra una textura propia (p. ej. un [`omega_render::RenderTarget`]) para mostrarla
    /// en egui. La textura debe ser `Rgba8Unorm` con valores en espacio gamma.
    pub fn register_native_texture(
        &mut self,
        gpu: &Gpu,
        view: &wgpu::TextureView,
        filter: wgpu::FilterMode,
    ) -> egui::TextureId {
        self.renderer
            .register_native_texture(gpu.device(), view, filter)
    }

    /// Apunta un `TextureId` ya registrado a otra vista (p. ej. tras redimensionar un target).
    pub fn update_native_texture(
        &mut self,
        gpu: &Gpu,
        view: &wgpu::TextureView,
        filter: wgpu::FilterMode,
        id: egui::TextureId,
    ) {
        self.renderer
            .update_egui_texture_from_wgpu_texture(gpu.device(), view, filter, id);
    }

    /// Libera una textura registrada.
    pub fn free_texture(&mut self, id: egui::TextureId) {
        self.renderer.free_texture(&id);
    }
}

#[allow(clippy::cast_possible_truncation)] // factores de escala pequeños
fn window_scale_factor(window: &Window) -> f32 {
    window.scale_factor() as f32
}
