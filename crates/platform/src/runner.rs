//! Bucle principal sobre `winit::application::ApplicationHandler`.

use std::error::Error as StdError;
use std::sync::Arc;
use std::time::Instant;

use thiserror::Error;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::error::{EventLoopError, OsError};
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::{Input, Time};

type BoxError = Box<dyn StdError + Send + Sync + 'static>;

/// Errores de la plataforma.
#[derive(Debug, Error)]
pub enum PlatformError {
    /// No se pudo crear o correr el bucle de eventos.
    #[error("bucle de eventos: {0}")]
    EventLoop(#[from] EventLoopError),
    /// El sistema operativo rechazó crear la ventana.
    #[error("no se pudo crear la ventana: {0}")]
    CreateWindow(#[from] OsError),
    /// La app devolvió un error y el bucle se detuvo.
    #[error("la aplicación falló: {0}")]
    App(#[source] BoxError),
}

/// Configuración de la ventana principal.
#[derive(Debug, Clone)]
pub struct WindowConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: "omegaEngine".to_owned(),
            width: 1600,
            height: 900,
        }
    }
}

/// Qué hacer tras un frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameOutcome {
    Continue,
    Exit,
}

/// Datos que la plataforma entrega a la app en cada frame.
pub struct FrameContext<'a> {
    pub time: &'a Time,
    pub input: &'a Input,
    pub window: &'a Window,
}

/// Lo que implementa cada binario (editor, juego).
pub trait App {
    type Error: StdError + Send + Sync + 'static;

    /// La ventana ya existe. Aquí se crea la superficie gráfica.
    ///
    /// # Errors
    /// Cualquier error de inicialización detiene el bucle y lo devuelve [`run`].
    fn init(&mut self, window: Arc<Window>) -> Result<(), Self::Error>;

    /// Nuevo tamaño físico de la ventana en píxeles (puede ser 0 al minimizar).
    fn resize(&mut self, width: u32, height: u32);

    /// Un frame: actualizar y dibujar.
    ///
    /// # Errors
    /// Un error detiene el bucle y lo devuelve [`run`].
    fn frame(&mut self, ctx: &FrameContext<'_>) -> Result<FrameOutcome, Self::Error>;

    /// Eventos de ventana crudos, antes de que la plataforma los procese (p. ej. para la UI).
    ///
    /// Devuelve `true` si la app consumió el evento (la UI lo capturó): entonces la plataforma
    /// no lo pasa a [`Input`]. Cerrar, redimensionar, redibujar, perder el foco y soltar teclas
    /// se procesan siempre. Por defecto no se consume nada.
    fn window_event(&mut self, _window: &Window, _event: &WindowEvent) -> bool {
        false
    }

    /// El bucle va a terminar (ventana cerrada o [`FrameOutcome::Exit`]). Último momento para
    /// guardar estado. Por defecto no hace nada.
    fn exiting(&mut self) {}
}

struct Runner<A: App> {
    config: WindowConfig,
    app: A,
    window: Option<Arc<Window>>,
    time: Time,
    input: Input,
    error: Option<PlatformError>,
}

impl<A: App> Runner<A> {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: PlatformError) {
        tracing::error!(%error, "deteniendo el bucle principal");
        if self.error.is_none() {
            self.error = Some(error);
        }
        event_loop.exit();
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let Some(window) = self.window.clone() else {
            return;
        };
        omega_core::profiling::new_frame();
        omega_core::profile_scope!("frame");
        self.time.advance(Instant::now());
        let ctx = FrameContext {
            time: &self.time,
            input: &self.input,
            window: &window,
        };
        match self.app.frame(&ctx) {
            Ok(FrameOutcome::Continue) => {}
            Ok(FrameOutcome::Exit) => event_loop.exit(),
            Err(e) => self.fail(event_loop, PlatformError::App(Box::new(e))),
        }
        self.input.end_frame();
    }
}

impl<A: App> ApplicationHandler for Runner<A> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title(self.config.title.clone())
            .with_inner_size(LogicalSize::new(self.config.width, self.config.height));
        let window = match event_loop.create_window(attributes) {
            Ok(w) => Arc::new(w),
            Err(e) => return self.fail(event_loop, e.into()),
        };
        if let Err(e) = self.app.init(Arc::clone(&window)) {
            return self.fail(event_loop, PlatformError::App(Box::new(e)));
        }
        self.time = Time::new(Instant::now());
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(window) = self.window.clone() else {
            return;
        };
        if window.id() != id {
            return;
        }
        let consumed = self.app.window_event(&window, &event);
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => self.app.resize(size.width, size.height),
            // Las teclas soltadas pasan siempre: si no, una tecla pulsada antes de que la UI
            // capturase el foco se quedaría pulsada para siempre.
            WindowEvent::KeyboardInput { event, .. }
                if !consumed || event.state == ElementState::Released =>
            {
                self.input.on_key(&event);
            }
            WindowEvent::Focused(false) => self.input.clear(),
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            _ => {}
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.app.exiting();
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}

/// Crea la ventana y corre el bucle principal hasta que se cierra.
///
/// # Errors
/// Devuelve el primer error de la plataforma o de la app.
pub fn run<A: App>(config: WindowConfig, app: A) -> Result<(), PlatformError> {
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut runner = Runner {
        config,
        app,
        window: None,
        time: Time::new(Instant::now()),
        input: Input::default(),
        error: None,
    };
    event_loop.run_app(&mut runner)?;
    runner.error.map_or(Ok(()), Err)
}
