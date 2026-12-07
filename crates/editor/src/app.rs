//! La aplicación del editor completa (ventana, GPU, egui, shell, escena y herramientas).
//!
//! El binario `apps/editor` solo inicializa el logging y llama a [`run`]. Que la app viva
//! en este crate permite añadir el gestor de proyectos y la carga de la lógica de cada
//! proyecto sin tocar el binario (ADR 0008).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use omega_core::math::DVec3;
use omega_editor_ui::{DEFAULT_THEME_PATH, EguiIntegration, Theme};
use omega_jobs::JobSystem;
use omega_platform::winit::event::WindowEvent;
use omega_platform::winit::window::Window;
use omega_platform::{App, FrameContext, FrameOutcome, PlatformError, WindowConfig};
use omega_render::{Gpu, RenderError, wgpu};

use crate::area::EditorType;
use crate::history::EditorHistory;
use crate::layout::{self, LAYOUT_FILE_NAME};
use crate::map2d::{Map2d, surface_height};
use crate::project::{Project, RecentProjects};
use crate::scene::EditorScene;
use crate::sculpt::{SculptTool, StrokeDone};
use crate::seeds::SeedBrowser;
use crate::shell::{EditorShell, SaveRequest};
use crate::terrain_view::{TerrainView, place_camera_above};
use crate::viewport::{ViewportCamera, ViewportHost};
use crate::world_file;
use crate::worldgen::WorldGenState;
use crate::worldgen_ui::WorldGenEditor;
use crate::{AreaId, EditorHost, FrameStats};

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
    tools: WorldTools,
    frame_secs: f32,
}

/// Editores de generación de mundo (estado de UI por área).
#[derive(Default)]
struct WorldTools {
    nodes: WorldGenEditor,
    sculpt: SculptTool,
    history: EditorHistory,
    /// Trazo de esculpido terminado en este frame (va al historial tras la UI).
    stroke: Option<StrokeDone>,
    /// Acción de archivo pedida desde el menú o un atajo (se ejecuta tras la UI).
    file_request: Option<FileRequest>,
    /// Archivo del mundo abierto (para "Guardar").
    world_path: Option<PathBuf>,
    maps: BTreeMap<AreaId, Map2d>,
    seeds: BTreeMap<AreaId, SeedBrowser>,
    /// Semilla vista en el último frame (al cambiar se recoloca la cámara sobre el suelo).
    last_seed: Option<u64>,
    /// Destino pedido desde un mapa (se aplica a las cámaras tras el pase de UI).
    jump: Option<DVec3>,
}

/// Acciones del menú Archivo sobre mundos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileRequest {
    New,
    Open,
    Save,
    SaveAs,
}

/// Une viewport (GPU), escena (ECS) y generación de mundo bajo el contrato
/// [`EditorHost`] del shell.
struct Host<'a> {
    viewport: &'a mut ViewportHost,
    scene: &'a mut EditorScene,
    worldgen: Option<&'a mut WorldGenState>,
    jobs: Option<&'a JobSystem>,
    tools: &'a mut WorldTools,
}

impl EditorHost for Host<'_> {
    fn viewport_3d(&mut self, ui: &mut omega_editor_ui::egui::Ui, area: AreaId) {
        let Some(worldgen) = self.worldgen.as_deref_mut() else {
            self.viewport.viewport_3d(ui, area);
            return;
        };
        let sculpt = &mut self.tools.sculpt;
        let stroke = &mut self.tools.stroke;
        self.viewport
            .viewport_3d_with(ui, area, &mut |ui, response, camera, rect| {
                if let Some(done) = sculpt.viewport_ui(ui, response, camera, rect, worldgen) {
                    *stroke = Some(done);
                }
            });
    }

    fn editor_area(
        &mut self,
        ui: &mut omega_editor_ui::egui::Ui,
        area: AreaId,
        editor: EditorType,
    ) -> bool {
        match editor {
            EditorType::Outliner => self.scene.outliner_ui(ui),
            EditorType::Properties => self.scene.properties_ui(ui),
            EditorType::NodeEditor => {
                let Some(worldgen) = self.worldgen.as_deref_mut() else {
                    return false;
                };
                self.tools.nodes.ui(ui, worldgen);
            }
            EditorType::Map2d => {
                let (Some(worldgen), Some(jobs)) = (self.worldgen.as_deref(), self.jobs) else {
                    return false;
                };
                let map = self.tools.maps.entry(area).or_default();
                map.set_marker(self.viewport.primary_camera().map(|c| c.eye().as_dvec3()));
                if let Some(target) = map.ui(ui, worldgen, jobs) {
                    self.tools.jump = Some(target);
                }
            }
            EditorType::SeedBrowser => {
                let (Some(worldgen), Some(jobs)) = (self.worldgen.as_deref_mut(), self.jobs) else {
                    return false;
                };
                self.tools
                    .seeds
                    .entry(area)
                    .or_default()
                    .ui(ui, worldgen, jobs);
            }
            _ => return false,
        }
        true
    }

    fn file_menu(&mut self, ui: &mut omega_editor_ui::egui::Ui) -> bool {
        use omega_editor_ui::egui::Button;
        let enabled = self.worldgen.is_some();
        for (label, shortcut, request) in [
            ("Nuevo mundo", "", FileRequest::New),
            ("Abrir mundo…", "Ctrl+O", FileRequest::Open),
            ("Guardar mundo", "Ctrl+S", FileRequest::Save),
            ("Guardar mundo como…", "Ctrl+Shift+S", FileRequest::SaveAs),
        ] {
            if ui
                .add_enabled(enabled, Button::new(label).shortcut_text(shortcut))
                .clicked()
            {
                self.tools.file_request = Some(request);
            }
        }
        true
    }

    fn edit_menu(&mut self, ui: &mut omega_editor_ui::egui::Ui) -> bool {
        self.tools
            .history
            .menu_items(ui, self.scene, self.worldgen.as_deref_mut());
        ui.separator();
        self.scene.delete_menu_item(ui);
        true
    }

    fn world_menu(&mut self, ui: &mut omega_editor_ui::egui::Ui) -> bool {
        self.scene.world_menu(ui);
        true
    }
}

/// Ctrl+S / Ctrl+Shift+S / Ctrl+O (salvo si un campo de texto tiene el foco).
fn file_shortcut(ctx: &omega_editor_ui::egui::Context) -> Option<FileRequest> {
    use omega_editor_ui::egui::{Key, KeyboardShortcut, Modifiers};
    if ctx.egui_wants_keyboard_input() {
        return None;
    }
    let save_as = KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::S);
    let save = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
    let open = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
    ctx.input_mut(|i| {
        if i.consume_shortcut(&save_as) {
            Some(FileRequest::SaveAs)
        } else if i.consume_shortcut(&save) {
            Some(FileRequest::Save)
        } else if i.consume_shortcut(&open) {
            Some(FileRequest::Open)
        } else {
            None
        }
    })
}

/// Ejecuta una acción de archivo (los diálogos son modales). Devuelve el mensaje de estado.
fn run_file_request(
    request: FileRequest,
    worldgen: &mut WorldGenState,
    tools: &mut WorldTools,
    project: Option<&Project>,
) -> Option<String> {
    use omega_world::save::{SAVE_EXTENSION, load_from, save_to};
    let dialog = || {
        let d = rfd::FileDialog::new()
            .add_filter("omegaEngine file (.oef)", &[SAVE_EXTENSION])
            .set_file_name(format!("mundo.{SAVE_EXTENSION}"));
        match project {
            Some(p) => d.set_directory(p.worlds_dir()),
            None => d,
        }
    };
    match request {
        FileRequest::New => match world_file::new_world(worldgen) {
            Ok(()) => {
                tools.world_path = None;
                tools.history.clear_terrain();
                Some("Mundo nuevo".into())
            }
            Err(e) => Some(format!("No se pudo crear el mundo: {e}")),
        },
        FileRequest::Open => {
            let path = dialog().pick_file()?;
            let result = load_from(&path)
                .map_err(|e| e.to_string())
                .and_then(|save| world_file::apply_save(worldgen, save));
            match result {
                Ok(()) => {
                    tools.history.clear_terrain();
                    let msg = format!("Abierto {}", path.display());
                    tools.world_path = Some(path);
                    Some(msg)
                }
                Err(e) => Some(format!("No se pudo abrir {}: {e}", path.display())),
            }
        }
        FileRequest::Save | FileRequest::SaveAs => {
            let path = if let (Some(p), FileRequest::Save) = (&tools.world_path, request) {
                p.clone()
            } else {
                let mut p = dialog().save_file()?;
                if p.extension().is_none() {
                    p.set_extension(SAVE_EXTENSION);
                }
                p
            };
            let result = world_file::to_save(worldgen)
                .and_then(|save| save_to(&path, &save).map_err(|e| e.to_string()));
            match result {
                Ok(()) => {
                    let msg = format!(
                        "Guardado {} ({} ediciones)",
                        path.display(),
                        worldgen.edits().len()
                    );
                    tools.world_path = Some(path);
                    Some(msg)
                }
                Err(e) => Some(format!("No se pudo guardar {}: {e}", path.display())),
            }
        }
    }
}

/// App del editor para [`omega_platform::run`].
pub struct EditorApp {
    /// `editor_layout.ron` del proyecto (sin proyecto: el del directorio de trabajo).
    layout_path: PathBuf,
    project: Option<Project>,
    running: Option<Running>,
}

impl Default for EditorApp {
    fn default() -> Self {
        Self::new(None)
    }
}

impl EditorApp {
    /// App con `project` abierto (o sin proyecto).
    #[must_use]
    pub fn new(project: Option<Project>) -> Self {
        Self {
            layout_path: project
                .as_ref()
                .map_or_else(|| PathBuf::from(LAYOUT_FILE_NAME), Project::layout_path),
            project,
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
        let mut worldgen = worldgen;
        let mut tools = WorldTools::default();
        if let (Some(project), Some(state)) = (&self.project, worldgen.as_mut()) {
            tools.nodes.graph_path = project.default_graph_path();
            let path = project.default_world_path();
            let loaded = omega_world::save::load_from(&path)
                .map_err(|e| e.to_string())
                .and_then(|save| world_file::apply_save(state, save));
            match loaded {
                Ok(()) => {
                    shell.set_message(format!("Proyecto {} abierto", project.name()));
                    tools.world_path = Some(path);
                }
                Err(e) => shell.set_message(format!("No se pudo abrir {}: {e}", path.display())),
            }
        }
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
            tools,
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
            worldgen,
            jobs,
            tools,
            ..
        } = r;
        let output = egui.run(ctx.window, |ui_ctx| {
            tools
                .history
                .handle_shortcuts(ui_ctx, scene, worldgen.as_mut());
            if let Some(request) = file_shortcut(ui_ctx) {
                tools.file_request = Some(request);
            }
            scene.handle_shortcuts(ui_ctx);
            let mut editor_host = Host {
                viewport: host,
                scene,
                worldgen: worldgen.as_mut(),
                jobs: jobs.as_deref(),
                tools,
            };
            shell.ui(ui_ctx, &mut editor_host, &stats);
        });
        if let (Some(request), Some(worldgen)) = (tools.file_request.take(), worldgen.as_mut())
            && let Some(msg) = run_file_request(request, worldgen, tools, self.project.as_ref())
        {
            shell.set_message(msg);
        }
        if let Some(stroke) = tools.stroke.take() {
            tools.history.push_terrain(stroke, scene);
        }
        tools.history.sync_scene(scene);
        if let Some(msg) = scene.take_message() {
            shell.set_message(msg);
        }
        if let Some(msg) = tools.history.take_message() {
            shell.set_message(msg);
        }

        if let Some(target) = tools.jump.take() {
            host.jump_to(target);
        }
        if let Some(worldgen) = worldgen.as_ref() {
            let seed = worldgen.seed();
            if tools.last_seed.is_some_and(|s| s != seed) {
                // El suelo cambia bajo la cámara: subirla para no quedar enterrada.
                if let Some(eye) = host.primary_camera().map(|c| c.target.as_dvec3()) {
                    let ground = worldgen
                        .compiled()
                        .and_then(|f| surface_height(f.as_ref(), eye.x, eye.z))
                        .unwrap_or(eye.y);
                    host.jump_to(DVec3::new(eye.x, ground, eye.z));
                }
            }
            tools.last_seed = Some(seed);
        }
        if let (Some(terrain), Some(worldgen)) = (host.terrain_mut(), worldgen.as_mut()) {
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

/// Abre la ventana del editor y corre el bucle hasta cerrarla. `project_path` (un
/// `.oeproj` o su carpeta) abre ese proyecto directamente; si falla se arranca sin él.
///
/// # Errors
/// [`PlatformError`] si no se pudo crear la ventana o el bucle falló.
pub fn run(project_path: Option<PathBuf>) -> Result<(), PlatformError> {
    let project = project_path.and_then(|path| match Project::open(&path) {
        Ok(p) => Some(p),
        Err(e) => {
            tracing::error!(error = %e, path = %path.display(), "no se pudo abrir el proyecto");
            None
        }
    });
    if let (Some(p), Some(recent_path)) = (&project, RecentProjects::default_path()) {
        let mut recent = RecentProjects::load(&recent_path);
        recent.touch(p.manifest_path());
        if let Err(e) = recent.save(&recent_path) {
            tracing::warn!(error = %e, "no se pudo guardar la lista de recientes");
        }
    }
    let title = project.as_ref().map_or_else(
        || "omegaEngine — Editor".to_owned(),
        |p| format!("{} — omegaEngine", p.name()),
    );
    let config = WindowConfig {
        title,
        ..WindowConfig::default()
    };
    omega_platform::run(config, EditorApp::new(project))
}
