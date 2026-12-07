//! Dispositivo wgpu y superficie de la ventana.
//!
//! Módulo marcado para `unsafe` (spec §3.7); por ahora no lo necesita.

use thiserror::Error;
use wgpu::wgt::WgpuHasDisplayHandle;

/// Errores del render.
#[derive(Debug, Error)]
pub enum RenderError {
    #[error("no se pudo crear la superficie: {0}")]
    CreateSurface(#[from] wgpu::CreateSurfaceError),
    #[error("no hay adapter gráfico compatible: {0}")]
    RequestAdapter(#[from] wgpu::RequestAdapterError),
    #[error("no se pudo crear el dispositivo: {0}")]
    RequestDevice(#[from] wgpu::RequestDeviceError),
    #[error("la superficie no es compatible con el adapter")]
    UnsupportedSurface,
    #[error("error de validación al adquirir la textura de la superficie")]
    SurfaceValidation,
}

/// Resultado de intentar dibujar un frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameStatus {
    /// Se presentó el frame.
    Presented,
    /// Se saltó el frame (minimizado, timeout, superficie reconfigurada). Reintentar el siguiente.
    Skipped,
}

/// Frame en curso: encoder y vistas de la textura de la superficie.
///
/// Se obtiene con [`Gpu::begin_frame`]; cada sistema graba sus pases en `encoder`, en orden,
/// y al final se entrega a [`Gpu::end_frame`], que envía los comandos y presenta.
pub struct Frame {
    /// Encoder del frame: todos los pases se graban aquí, en orden.
    pub encoder: wgpu::CommandEncoder,
    /// Vista de la superficie en su formato nativo (sRGB si el adapter lo ofrece).
    pub view: wgpu::TextureView,
    /// Vista de la superficie sin sufijo sRGB (formato [`Gpu::ui_format`]), para UI que mezcla
    /// en espacio gamma como egui. Si la superficie no es sRGB es la misma que `view`.
    pub ui_view: wgpu::TextureView,
    /// Command buffers que se envían antes que `encoder` (p. ej. los de egui).
    pre_commands: Vec<wgpu::CommandBuffer>,
    surface_texture: wgpu::SurfaceTexture,
}

impl Frame {
    /// Añade command buffers que se envían antes que el encoder principal del frame.
    pub fn push_command_buffers(&mut self, buffers: impl IntoIterator<Item = wgpu::CommandBuffer>) {
        self.pre_commands.extend(buffers);
    }

    /// Tamaño físico de la textura de la superficie.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        let size = self.surface_texture.texture.size();
        (size.width, size.height)
    }
}

type SurfaceFactory =
    Box<dyn Fn(&wgpu::Instance) -> Result<wgpu::Surface<'static>, wgpu::CreateSurfaceError>>;

/// Dispositivo gráfico y superficie de la ventana principal.
pub struct Gpu {
    instance: wgpu::Instance,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    /// Recrea la superficie para la misma ventana (tras `Lost`).
    make_surface: SurfaceFactory,
    /// La última adquisición fue `Suboptimal`: reconfigurar al presentar.
    reconfigure_after_present: bool,
}

impl Gpu {
    /// Crea el dispositivo y la superficie para `window` con tamaño físico `width`×`height`.
    ///
    /// # Errors
    /// Falla si no hay adapter/dispositivo compatible o no se puede crear la superficie.
    pub fn new<W>(window: W, width: u32, height: u32) -> Result<Self, RenderError>
    where
        W: wgpu::WindowHandle + WgpuHasDisplayHandle + Clone,
    {
        omega_core::profile_function!();
        let instance = wgpu::Instance::new(
            wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(window.clone())),
        );
        let make_surface: SurfaceFactory =
            Box::new(move |instance: &wgpu::Instance| instance.create_surface(window.clone()));
        let surface = make_surface(&instance)?;
        let adapter =
            omega_core::task::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: Some(&surface),
                ..Default::default()
            }))?;
        let info = adapter.get_info();
        tracing::info!(name = %info.name, backend = ?info.backend, "adapter gráfico");

        let (device, queue) =
            omega_core::task::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("omega_device"),
                ..Default::default()
            }))?;

        let mut config = surface
            .get_default_config(&adapter, width.max(1), height.max(1))
            .ok_or(RenderError::UnsupportedSurface)?;
        // Preferimos un formato sRGB para que los colores lineales se vean correctos.
        let caps = surface.get_capabilities(&adapter);
        if let Some(format) = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
        {
            config.format = format;
        }
        config.present_mode = wgpu::PresentMode::AutoVsync;
        // Vista adicional sin sRGB para la UI (egui mezcla en espacio gamma).
        let ui_format = config.format.remove_srgb_suffix();
        if ui_format != config.format {
            config.view_formats = vec![ui_format];
        }
        surface.configure(&device, &config);

        Ok(Self {
            instance,
            device,
            queue,
            surface,
            config,
            make_surface,
            reconfigure_after_present: false,
        })
    }

    #[must_use]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    #[must_use]
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    #[must_use]
    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    /// Formato de [`Frame::ui_view`]: el de la superficie sin sufijo sRGB.
    #[must_use]
    pub fn ui_format(&self) -> wgpu::TextureFormat {
        self.config.format.remove_srgb_suffix()
    }

    /// Tamaño físico actual de la superficie.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Reconfigura la superficie. Un tamaño 0 (ventana minimizada) se ignora.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    /// Recrea la superficie tras `Lost` para la misma ventana.
    fn recreate_surface(&mut self) -> Result<(), RenderError> {
        self.surface = (self.make_surface)(&self.instance)?;
        self.surface.configure(&self.device, &self.config);
        Ok(())
    }

    /// Empieza un frame: adquiere la textura de la superficie y crea el encoder.
    ///
    /// Devuelve `None` si hay que saltar este frame (minimizado, timeout, superficie
    /// reconfigurada o recreada); reintentar en el siguiente.
    ///
    /// # Errors
    /// Solo errores no recuperables de la superficie.
    pub fn begin_frame(&mut self) -> Result<Option<Frame>, RenderError> {
        omega_core::profile_function!();
        let Some(surface_texture) = self.acquire()? else {
            return Ok(None);
        };
        let view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let ui_format = self.ui_format();
        let ui_view = if ui_format == self.config.format {
            view.clone()
        } else {
            surface_texture
                .texture
                .create_view(&wgpu::TextureViewDescriptor {
                    label: Some("surface_ui_view"),
                    format: Some(ui_format),
                    ..Default::default()
                })
        };
        let encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        Ok(Some(Frame {
            encoder,
            view,
            ui_view,
            pre_commands: Vec::new(),
            surface_texture,
        }))
    }

    /// Termina el frame: envía los command buffers (primero los añadidos con
    /// [`Frame::push_command_buffers`], luego el encoder) y presenta.
    pub fn end_frame(&mut self, frame: Frame) {
        omega_core::profile_function!();
        let Frame {
            encoder,
            pre_commands,
            surface_texture,
            ..
        } = frame;
        self.queue
            .submit(pre_commands.into_iter().chain([encoder.finish()]));
        self.queue.present(surface_texture);
        if self.reconfigure_after_present {
            self.reconfigure_after_present = false;
            self.surface.configure(&self.device, &self.config);
        }
    }

    /// Limpia la pantalla con `color` y presenta.
    ///
    /// # Errors
    /// Solo errores no recuperables; los transitorios devuelven [`FrameStatus::Skipped`].
    pub fn clear(&mut self, color: wgpu::Color) -> Result<FrameStatus, RenderError> {
        omega_core::profile_function!();
        let Some(mut frame) = self.begin_frame()? else {
            return Ok(FrameStatus::Skipped);
        };
        clear_pass(&mut frame.encoder, &frame.view, color);
        self.end_frame(frame);
        Ok(FrameStatus::Presented)
    }

    /// Adquiere la textura del frame; `None` si hay que saltar este frame.
    fn acquire(&mut self) -> Result<Option<wgpu::SurfaceTexture>, RenderError> {
        use wgpu::CurrentSurfaceTexture as Cst;
        match self.surface.get_current_texture() {
            Cst::Success(frame) => Ok(Some(frame)),
            Cst::Suboptimal(frame) => {
                // Se puede usar este frame; reconfiguramos tras presentarlo (configurar con
                // una textura adquirida es un error de validación).
                self.reconfigure_after_present = true;
                Ok(Some(frame))
            }
            Cst::Timeout | Cst::Occluded => Ok(None),
            Cst::Outdated => {
                self.surface.configure(&self.device, &self.config);
                Ok(None)
            }
            Cst::Lost => {
                tracing::warn!("superficie perdida; recreando");
                self.recreate_surface()?;
                Ok(None)
            }
            Cst::Validation => Err(RenderError::SurfaceValidation),
        }
    }
}

/// Graba un pase que solo limpia `view` con `color`.
pub fn clear_pass(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    color: wgpu::Color,
) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(color),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
}
