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

/// Dispositivo gráfico y superficie de la ventana principal.
type SurfaceFactory =
    Box<dyn Fn(&wgpu::Instance) -> Result<wgpu::Surface<'static>, wgpu::CreateSurfaceError>>;

pub struct Gpu {
    instance: wgpu::Instance,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    /// Recrea la superficie para la misma ventana (tras `Lost`).
    make_surface: SurfaceFactory,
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
        surface.configure(&device, &config);

        Ok(Self {
            instance,
            device,
            queue,
            surface,
            config,
            make_surface,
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

    /// Limpia la pantalla con `color` y presenta.
    ///
    /// # Errors
    /// Solo errores no recuperables; los transitorios devuelven [`FrameStatus::Skipped`].
    pub fn clear(&mut self, color: wgpu::Color) -> Result<FrameStatus, RenderError> {
        omega_core::profile_function!();
        let Some(frame) = self.acquire()? else {
            return Ok(FrameStatus::Skipped);
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("clear"),
            });
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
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
        self.queue.submit([encoder.finish()]);
        self.queue.present(frame);
        Ok(FrameStatus::Presented)
    }

    /// Adquiere la textura del frame; `None` si hay que saltar este frame.
    fn acquire(&mut self) -> Result<Option<wgpu::SurfaceTexture>, RenderError> {
        use wgpu::CurrentSurfaceTexture as Cst;
        match self.surface.get_current_texture() {
            Cst::Success(frame) => Ok(Some(frame)),
            Cst::Suboptimal(frame) => {
                // Se puede usar este frame; reconfiguramos para el siguiente.
                self.surface.configure(&self.device, &self.config);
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
