//! La aplicación del editor completa (ventana, GPU, egui, gestor de proyectos y sesión).
//!
//! El binario `apps/editor` solo inicializa el logging y llama a [`run`]. Sin proyecto
//! abierto se muestra el [`ProjectManager`]; al abrir uno se crea una [`Session`] con su
//! shell (layout del proyecto), escena, mundo y herramientas, y al cerrarlo se descarta.
//! GPU, egui, job system y viewports viven toda la ejecución (ADR 0008).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use egui::{Button, Context};
use omega_core::math::DVec3;
use omega_editor_ui::{DEFAULT_THEME_PATH, EguiIntegration, Theme};
use omega_jobs::JobSystem;
use omega_platform::winit::event::WindowEvent;
use omega_platform::winit::window::Window;
use omega_platform::{App, FrameContext, FrameOutcome, PlatformError, WindowConfig};
use omega_render::{Gpu, RenderError, wgpu};

use crate::area::EditorType;
use crate::history::EditorHistory;
use crate::layout;
use crate::map2d::{Map2d, surface_height};
use crate::project::{PROJECT_EXTENSION, Project};
use crate::project_manager::{ManagerAction, ProjectManager};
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
/// Título de la ventana sin proyecto.
const BASE_TITLE: &str = "omegaEngine — Editor";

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
    /// Acción de proyecto pedida desde el menú Archivo (se ejecuta tras la UI).
    project_request: Option<ProjectRequest>,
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

/// Acciones del menú Archivo sobre proyectos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProjectRequest {
    /// Volver al gestor para crear uno nuevo.
    New,
    /// Elegir un `.oeproj` con el diálogo y abrirlo.
    Open,
    /// Volver al gestor.
    Close,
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
    fn viewport_3d(&mut self, ui: &mut egui::Ui, area: AreaId) {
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

    fn editor_area(&mut self, ui: &mut egui::Ui, area: AreaId, editor: EditorType) -> bool {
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

    fn file_menu(&mut self, ui: &mut egui::Ui) -> bool {
        for (label, request) in [
            ("Nuevo proyecto…", ProjectRequest::New),
            ("Abrir proyecto…", ProjectRequest::Open),
            ("Cerrar proyecto", ProjectRequest::Close),
        ] {
            if ui.button(label).clicked() {
                self.tools.project_request = Some(request);
            }
        }
        ui.separator();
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

    fn edit_menu(&mut self, ui: &mut egui::Ui) -> bool {
        self.tools
            .history
            .menu_items(ui, self.scene, self.worldgen.as_deref_mut());
        ui.separator();
        self.scene.delete_menu_item(ui);
        true
    }

    fn world_menu(&mut self, ui: &mut egui::Ui) -> bool {
        self.scene.world_menu(ui);
        true
    }
}

/// Ctrl+S / Ctrl+Shift+S / Ctrl+O (salvo si un campo de texto tiene el foco).
fn file_shortcut(ctx: &Context) -> Option<FileRequest> {
    use egui::{Key, KeyboardShortcut, Modifiers};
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
    project: &Project,
) -> Option<String> {
    use omega_world::save::{SAVE_EXTENSION, load_from, save_to};
    let dialog = || {
        rfd::FileDialog::new()
            .add_filter("omegaEngine file (.oef)", &[SAVE_EXTENSION])
            .set_file_name(format!("mundo.{SAVE_EXTENSION}"))
            .set_directory(project.worlds_dir())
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

/// Marca de "guardado": versión del grafo/semilla y de las ediciones.
fn world_marker(worldgen: Option<&WorldGenState>) -> (u64, u64) {
    worldgen.map_or((0, 0), |w| (w.revision(), w.edit_generation()))
}

/// Proyecto abierto y todo lo que depende de él.
struct Session {
    project: Project,
    shell: EditorShell,
    scene: EditorScene,
    /// Grafo de generación y semilla compartidos (viewport, nodos, mapa, semillas).
    worldgen: Option<WorldGenState>,
    tools: WorldTools,
    /// [`world_marker`] del último guardado o carga.
    saved: (u64, u64),
}

impl Session {
    /// Abre `project`: layout, mundo por defecto y terreno del viewport.
    fn open(project: Project, jobs: Option<&Arc<JobSystem>>, host: &mut ViewportHost) -> Self {
        let (workspaces, warning) = layout::load_or_default(&project.layout_path());
        let mut shell = EditorShell::new(workspaces);
        let mut message = format!("Proyecto {} abierto", project.name());
        if let Some(w) = warning {
            tracing::warn!(warning = %w, "layout");
            message = w;
        }
        let mut tools = WorldTools::default();
        tools.nodes.graph_path = project.default_graph_path();
        let mut worldgen = match WorldGenState::new() {
            Ok(w) => Some(w),
            Err(e) => {
                tracing::error!(error = %e, "grafo de generación por defecto inválido");
                message = format!("WorldGen: {e}");
                None
            }
        };
        if let Some(state) = worldgen.as_mut() {
            let path = project.default_world_path();
            let loaded = omega_world::save::load_from(&path)
                .map_err(|e| e.to_string())
                .and_then(|save| world_file::apply_save(state, save));
            match loaded {
                Ok(()) => tools.world_path = Some(path),
                Err(e) => message = format!("No se pudo abrir {}: {e}", path.display()),
            }
        }
        shell.set_message(message);

        host.clear_terrain();
        let mut camera = ViewportCamera::default();
        if let (Some(jobs), Some(state)) = (jobs, &worldgen) {
            place_camera_above(&mut camera, state, 0.0, 0.0);
            host.set_terrain(TerrainView::new(Arc::clone(jobs)));
        }
        host.set_default_camera(camera);
        host.reset_cameras();
        tools.last_seed = worldgen.as_ref().map(WorldGenState::seed);
        Self {
            saved: world_marker(worldgen.as_ref()),
            project,
            shell,
            scene: EditorScene::new(),
            worldgen,
            tools,
        }
    }

    /// `true` si el mundo cambió desde la última carga o guardado.
    fn is_dirty(&self) -> bool {
        world_marker(self.worldgen.as_ref()) != self.saved
    }

    fn save_layout(&self, reason: SaveRequest) -> Option<String> {
        match layout::save(&self.project.layout_path(), self.shell.workspaces()) {
            Ok(()) if reason == SaveRequest::User => Some("Layout guardado".to_owned()),
            Ok(()) => None,
            Err(e) => {
                tracing::error!(error = %e, "no se pudo guardar el layout");
                Some(e.to_string())
            }
        }
    }

    /// Guarda el mundo en su archivo. `true` si quedó guardado.
    fn save_world(&mut self) -> bool {
        let Some(worldgen) = self.worldgen.as_mut() else {
            return true;
        };
        let msg = run_file_request(FileRequest::Save, worldgen, &mut self.tools, &self.project);
        let ok = msg.as_deref().is_some_and(|m| m.starts_with("Guardado"));
        if ok {
            self.saved = world_marker(self.worldgen.as_ref());
        }
        if let Some(msg) = msg {
            self.shell.set_message(msg);
        }
        ok
    }

    /// UI del frame con el proyecto abierto.
    fn ui(
        &mut self,
        ctx: &Context,
        host: &mut ViewportHost,
        jobs: Option<&JobSystem>,
        stats: &FrameStats,
    ) {
        let Self {
            shell,
            scene,
            worldgen,
            tools,
            ..
        } = self;
        tools
            .history
            .handle_shortcuts(ctx, scene, worldgen.as_mut());
        if let Some(request) = file_shortcut(ctx) {
            tools.file_request = Some(request);
        }
        scene.handle_shortcuts(ctx);
        let mut editor_host = Host {
            viewport: host,
            scene,
            worldgen: worldgen.as_mut(),
            jobs,
            tools,
        };
        shell.ui(ctx, &mut editor_host, stats);
    }

    /// Trabajo tras la UI: archivos, historial, mensajes, cámaras y terreno.
    fn after_ui(&mut self, host: &mut ViewportHost) {
        if let (Some(request), Some(worldgen)) =
            (self.tools.file_request.take(), self.worldgen.as_mut())
        {
            let msg = run_file_request(request, worldgen, &mut self.tools, &self.project);
            if matches!(
                request,
                FileRequest::Open | FileRequest::Save | FileRequest::SaveAs
            ) && msg
                .as_deref()
                .is_some_and(|m| m.starts_with("Guardado") || m.starts_with("Abierto"))
            {
                self.saved = world_marker(self.worldgen.as_ref());
            }
            if let Some(msg) = msg {
                self.shell.set_message(msg);
            }
        }
        let Self {
            shell,
            scene,
            worldgen,
            tools,
            ..
        } = self;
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
    }
}

/// Qué hacer al salir del proyecto actual.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Leave {
    /// Volver al gestor.
    ToManager,
    /// Abrir otro proyecto.
    Open(PathBuf),
}

/// Estado que existe una vez creada la ventana.
struct Running {
    gpu: Gpu,
    egui: EguiIntegration,
    host: ViewportHost,
    /// Pool de trabajo largo; `None` si no se pudo crear (el editor sigue funcionando).
    jobs: Option<Arc<JobSystem>>,
    manager: ProjectManager,
    session: Option<Session>,
    /// Salida del proyecto pendiente de confirmar (hay cambios sin guardar).
    confirm: Option<Leave>,
    title: String,
    frame_secs: f32,
}

impl Running {
    /// Abre `project` (sustituye la sesión actual, que ya debe estar cerrada).
    fn enter(&mut self, project: Project) {
        self.manager.remember(project.manifest_path());
        self.manager.error = None;
        self.session = Some(Session::open(project, self.jobs.as_ref(), &mut self.host));
    }

    /// Abre el proyecto de `path` o deja el error en el gestor.
    fn open_path(&mut self, path: &std::path::Path) {
        match Project::open(path) {
            Ok(project) => self.enter(project),
            Err(e) => {
                self.manager.error = Some(format!("No se pudo abrir {}: {e}", path.display()));
            }
        }
    }

    /// Cierra la sesión (guardando su layout) y hace `leave`.
    fn leave(&mut self, leave: Leave) {
        if let Some(session) = self.session.take() {
            let _ = session.save_layout(SaveRequest::Changed);
        }
        self.host.clear_terrain();
        match leave {
            Leave::ToManager => {}
            Leave::Open(path) => self.open_path(&path),
        }
    }

    /// Pide salir del proyecto: directo si no hay cambios, si no con confirmación.
    fn request_leave(&mut self, leave: Leave) {
        if self.session.as_ref().is_some_and(Session::is_dirty) {
            self.confirm = Some(leave);
        } else {
            self.leave(leave);
        }
    }

    fn run_manager_action(&mut self, action: ManagerAction) {
        match action {
            ManagerAction::Open(path) => self.open_path(&path),
            ManagerAction::Browse => {
                if let Some(path) = pick_project_file() {
                    self.open_path(&path);
                }
            }
            ManagerAction::ChooseFolder => {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_directory(&self.manager.parent)
                    .pick_folder()
                {
                    self.manager.parent = dir;
                }
            }
            ManagerAction::Create { parent, name } => match Project::create(&parent, &name) {
                Ok(project) => self.enter(project),
                Err(e) => self.manager.error = Some(format!("No se pudo crear el proyecto: {e}")),
            },
        }
    }

    /// Peticiones de proyecto del menú y respuesta a la confirmación (tras la UI).
    fn handle_requests(&mut self, confirm_choice: Option<ConfirmChoice>) {
        let project_request = self
            .session
            .as_mut()
            .and_then(|s| s.tools.project_request.take());
        match project_request {
            Some(ProjectRequest::New | ProjectRequest::Close) => {
                self.request_leave(Leave::ToManager);
            }
            Some(ProjectRequest::Open) => {
                if let Some(path) = pick_project_file() {
                    self.request_leave(Leave::Open(path));
                }
            }
            None => {}
        }
        if let Some(choice) = confirm_choice {
            let leave = self.confirm.take();
            match (choice, leave) {
                (ConfirmChoice::Save, Some(leave)) => {
                    if self.session.as_mut().is_none_or(Session::save_world) {
                        self.leave(leave);
                    }
                }
                (ConfirmChoice::Discard, Some(leave)) => self.leave(leave),
                _ => {}
            }
        }
    }

    fn desired_title(&self) -> String {
        self.session.as_ref().map_or_else(
            || BASE_TITLE.to_owned(),
            |s| {
                let dirty = if s.is_dirty() { " *" } else { "" };
                format!("{}{dirty} — omegaEngine", s.project.name())
            },
        )
    }
}

/// Diálogo para elegir un `.oeproj`.
fn pick_project_file() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Proyecto de omegaEngine (.oeproj)", &[PROJECT_EXTENSION])
        .pick_file()
}

/// Ventana modal "cambios sin guardar". Devuelve la elección.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfirmChoice {
    Save,
    Discard,
    Cancel,
}

fn confirm_ui(ctx: &Context) -> Option<ConfirmChoice> {
    let mut choice = None;
    // Modal: bloquea el resto de la UI (y el viewport) mientras está abierto.
    egui::Modal::new(egui::Id::unique("omega_unsaved_changes")).show(ctx, |ui| {
        ui.heading("Cambios sin guardar");
        ui.label("El mundo tiene cambios sin guardar.");
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Guardar y continuar").clicked() {
                choice = Some(ConfirmChoice::Save);
            }
            if ui.button("Descartar").clicked() {
                choice = Some(ConfirmChoice::Discard);
            }
            if ui.button("Cancelar").clicked() {
                choice = Some(ConfirmChoice::Cancel);
            }
        });
    });
    choice
}

/// App del editor para [`omega_platform::run`].
pub struct EditorApp {
    /// Proyecto pedido por línea de comandos (se abre en `init`).
    initial: Option<PathBuf>,
    running: Option<Running>,
}

impl Default for EditorApp {
    fn default() -> Self {
        Self::new(None)
    }
}

impl EditorApp {
    /// App que abre `project` (un `.oeproj` o su carpeta) al arrancar, o el gestor.
    #[must_use]
    pub fn new(project: Option<PathBuf>) -> Self {
        Self {
            initial: project,
            running: None,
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
        let jobs = match JobSystem::new(0) {
            Ok(j) => Some(Arc::new(j)),
            Err(e) => {
                tracing::error!(error = %e, "no se pudo crear el job system");
                None
            }
        };
        let mut running = Running {
            gpu,
            egui,
            host: ViewportHost::new(theme.viewport_bg),
            jobs,
            manager: ProjectManager::load_default(),
            session: None,
            confirm: None,
            title: BASE_TITLE.to_owned(),
            frame_secs: 1.0 / 60.0,
        };
        if let Some(path) = self.initial.take() {
            running.open_path(&path);
        }
        self.running = Some(running);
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
            seed: r
                .session
                .as_ref()
                .and_then(|s| s.worldgen.as_ref())
                .map_or(0, WorldGenState::seed),
            entities: r.session.as_ref().map_or(0, |s| s.scene.entity_count()),
            jobs_queued: r.jobs.as_deref().map_or(0, JobSystem::queued),
            jobs_running: r.jobs.as_deref().map_or(0, JobSystem::running),
        };

        let mut manager_action = None;
        let mut confirm_choice = None;
        let Running {
            egui,
            host,
            jobs,
            manager,
            session,
            confirm,
            ..
        } = r;
        let output = egui.run(ctx.window, |ui_ctx| {
            match session.as_mut() {
                Some(session) => session.ui(ui_ctx, host, jobs.as_deref(), &stats),
                None => manager_action = manager.ui(ui_ctx),
            }
            if confirm.is_some() {
                confirm_choice = confirm_ui(ui_ctx);
            }
        });

        if let Some(session) = r.session.as_mut() {
            session.after_ui(&mut r.host);
        }
        if let Some(action) = manager_action {
            r.run_manager_action(action);
        }
        r.handle_requests(confirm_choice);

        let title = r.desired_title();
        if title != r.title {
            ctx.window.set_title(&title);
            r.title = title;
        }

        if let Some(mut frame) = r.gpu.begin_frame()? {
            r.host.render(&r.gpu, &mut frame.encoder, &mut r.egui);
            r.egui
                .paint(&r.gpu, &mut frame, output, Some(wgpu::Color::BLACK));
            r.gpu.end_frame(frame);
        }

        let mut quit = false;
        if let Some(session) = r.session.as_mut() {
            let save = session.shell.take_save_request();
            quit = session.shell.take_quit_request();
            if let Some(reason) = save
                && let Some(msg) = session.save_layout(reason)
            {
                session.shell.set_message(msg);
            }
        }
        Ok(if quit {
            FrameOutcome::Exit
        } else {
            FrameOutcome::Continue
        })
    }

    fn exiting(&mut self) {
        // Guardado final del layout (también cubre cerrar con la X de la ventana).
        if let Some(session) = self.running.as_ref().and_then(|r| r.session.as_ref()) {
            if session.is_dirty() {
                tracing::warn!("se cierra el editor con cambios del mundo sin guardar");
            }
            let _ = session.save_layout(SaveRequest::Changed);
        }
    }
}

/// Abre la ventana del editor y corre el bucle hasta cerrarla. `project_path` (un
/// `.oeproj` o su carpeta) abre ese proyecto directamente; sin él, o si falla, se muestra
/// el gestor de proyectos.
///
/// # Errors
/// [`PlatformError`] si no se pudo crear la ventana o el bucle falló.
pub fn run(project_path: Option<PathBuf>) -> Result<(), PlatformError> {
    let config = WindowConfig {
        title: BASE_TITLE.to_owned(),
        ..WindowConfig::default()
    };
    omega_platform::run(config, EditorApp::new(project_path))
}
