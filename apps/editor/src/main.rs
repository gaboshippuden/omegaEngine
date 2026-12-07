//! Binario del editor: shell estilo Blender (áreas, workspaces) sobre egui + wgpu.

use std::path::PathBuf;
use std::sync::Arc;

use omega_editor::area::EditorType;
use omega_editor::layout::{self, LAYOUT_FILE_NAME};
use omega_editor::scene::EditorScene;
use omega_editor::shell::{EditorShell, SaveRequest};
use omega_editor::terrain_view::{TerrainView, place_camera_above};
use omega_editor::viewport::{ViewportCamera, ViewportHost};
use omega_editor::worldgen::WorldGenState;
use omega_editor::{AreaId, EditorHost, FrameStats};
use omega_editor_ui::{DEFAULT_THEME_PATH, EguiIntegration, Theme};
use omega_jobs::JobSystem;
use omega_platform::winit::event::WindowEvent;
use omega_platform::winit::window::Window;
use omega_platform::{App, FrameContext, FrameOutcome, WindowConfig};
use omega_render::{Gpu, RenderError, wgpu};

/// Suavizado exponencial del FPS mostrado en la barra de estado.
const FPS_SMOOTHING: f32 = 0.1;

/// Estado que existe una vez creada la ventana.
struct Running {
    gpu: Gpu,
    egui: EguiIntegration,
    host: ViewportHost,
    shell: EditorShell,
    scene: EditorScene,
    /// Pool de trabajo largo; `None` si no se pudo crear (el editor sigue funcionando).
    jobs: Option<Arc<JobSystem>>,
    /// Grafo de generación y semilla compartidos (viewport, nodos, mapa, semillas).
    worldgen: Option<WorldGenState>,
    frame_secs: f32,
}

/// Une el viewport (GPU) y la escena (ECS) bajo el contrato [`EditorHost`] del shell.
struct Host<'a> {
    viewport: &'a mut ViewportHost,
    scene: &'a mut EditorScene,
}

impl EditorHost for Host<'_> {
    fn viewport_3d(&mut self, ui: &mut omega_editor_ui::egui::Ui, area: AreaId) {
        self.viewport.viewport_3d(ui, area);
    }

    fn editor_area(
        &mut self,
        ui: &mut omega_editor_ui::egui::Ui,
        _area: AreaId,
        editor: EditorType,
    ) -> bool {
        match editor {
            EditorType::Outliner => self.scene.outliner_ui(ui),
            EditorType::Properties => self.scene.properties_ui(ui),
            _ => return false,
        }
        true
    }

    fn edit_menu(&mut self, ui: &mut omega_editor_ui::egui::Ui) -> bool {
        self.scene.edit_menu(ui);
        true
    }

    fn world_menu(&mut self, ui: &mut omega_editor_ui::egui::Ui) -> bool {
        self.scene.world_menu(ui);
        true
    }
}

struct EditorApp {
    /// Layout por proyecto: de momento, el directorio de trabajo.
    layout_path: PathBuf,
    running: Option<Running>,
}

impl EditorApp {
    fn new() -> Self {
        Self {
            layout_path: PathBuf::from(LAYOUT_FILE_NAME),
            running: None,
        }
    }

    fn save_layout(&self, reason: SaveRequest) -> Option<String> {
        let running = self.running.as_ref()?;
        match layout::save(&self.layout_path, running.shell.workspaces()) {
            Ok(()) if reason == SaveRequest::User => Some("Layout guardado".to_owned()),
            Ok(()) => None,
            Err(e) => {
                tracing::error!(error = %e, "no se pudo guardar el layout");
                Some(e.to_string())
            }
        }
    }
}

impl App for EditorApp {
    type Error = RenderError;

    fn init(&mut self, window: Arc<Window>) -> Result<(), Self::Error> {
        let size = window.inner_size();
        let gpu = Gpu::new(Arc::clone(&window), size.width, size.height)?;
        let egui = EguiIntegration::new(&window, &gpu);
        let theme = Theme::load_or_default(std::path::Path::new(DEFAULT_THEME_PATH));
        theme.apply(egui.context());
        let mut host = ViewportHost::new(theme.viewport_bg);

        let (workspaces, warning) = layout::load_or_default(&self.layout_path);
        let mut shell = EditorShell::new(workspaces);
        if let Some(w) = warning {
            tracing::warn!(warning = %w, "layout");
            shell.set_message(w);
        }
        let jobs = match JobSystem::new(0) {
            Ok(j) => Some(Arc::new(j)),
            Err(e) => {
                tracing::error!(error = %e, "no se pudo crear el job system");
                None
            }
        };
        let worldgen = match WorldGenState::new() {
            Ok(w) => Some(w),
            Err(e) => {
                tracing::error!(error = %e, "grafo de generación por defecto inválido");
                shell.set_message(format!("WorldGen: {e}"));
                None
            }
        };
        if let (Some(jobs), Some(worldgen)) = (&jobs, &worldgen) {
            let mut camera = ViewportCamera::default();
            place_camera_above(&mut camera, worldgen, 0.0, 0.0);
            host.set_default_camera(camera);
            host.set_terrain(TerrainView::new(Arc::clone(jobs)));
        }
        self.running = Some(Running {
            gpu,
            egui,
            host,
            shell,
            scene: EditorScene::new(),
            jobs,
            worldgen,
            frame_secs: 1.0 / 60.0,
        });
        Ok(())
    }

    fn resize(&mut self, width: u32, height: u32) {
        if let Some(r) = &mut self.running {
            r.gpu.resize(width, height);
        }
    }

    fn window_event(&mut self, window: &Window, event: &WindowEvent) -> bool {
        self.running
            .as_mut()
            .is_some_and(|r| r.egui.on_window_event(window, event))
    }

    fn frame(&mut self, ctx: &FrameContext<'_>) -> Result<FrameOutcome, Self::Error> {
        let Some(r) = &mut self.running else {
            return Ok(FrameOutcome::Continue);
        };
        omega_core::profile_scope!("editor_frame");

        let dt = ctx.time.delta_secs();
        if dt > 0.0 {
            r.frame_secs += (dt - r.frame_secs) * FPS_SMOOTHING;
        }
        let stats = FrameStats {
            fps: if r.frame_secs > 0.0 {
                1.0 / r.frame_secs
            } else {
                0.0
            },
            frame_ms: r.frame_secs * 1000.0,
            seed: r.worldgen.as_ref().map_or(0, WorldGenState::seed),
            entities: r.scene.entity_count(),
            jobs_queued: r.jobs.as_deref().map_or(0, JobSystem::queued),
            jobs_running: r.jobs.as_deref().map_or(0, JobSystem::running),
        };

        let Running {
            gpu,
            egui,
            host,
            shell,
            scene,
            ..
        } = r;
        let output = egui.run(ctx.window, |ui_ctx| {
            scene.handle_shortcuts(ui_ctx);
            let mut editor_host = Host {
                viewport: host,
                scene,
            };
            shell.ui(ui_ctx, &mut editor_host, &stats);
        });
        if let Some(msg) = scene.take_message() {
            shell.set_message(msg);
        }

        if let (Some(terrain), Some(worldgen)) = (host.terrain_mut(), r.worldgen.as_ref()) {
            terrain.sync(worldgen);
        }
        if let Some(mut frame) = gpu.begin_frame()? {
            host.render(gpu, &mut frame.encoder, egui);
            egui.paint(gpu, &mut frame, output, Some(wgpu::Color::BLACK));
            gpu.end_frame(frame);
        }

        let save = r.shell.take_save_request();
        let quit = r.shell.take_quit_request();
        if let Some(reason) = save
            && let Some(msg) = self.save_layout(reason)
            && let Some(r) = &mut self.running
        {
            r.shell.set_message(msg);
        }
        Ok(if quit {
            FrameOutcome::Exit
        } else {
            FrameOutcome::Continue
        })
    }

    fn exiting(&mut self) {
        // Guardado final del layout (también cubre cerrar con la X de la ventana).
        let _ = self.save_layout(SaveRequest::Changed);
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
    omega_platform::run(config, EditorApp::new())?;
    Ok(())
}
