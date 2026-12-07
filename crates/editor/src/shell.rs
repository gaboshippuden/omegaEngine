//! Shell del editor estilo Blender dibujado con egui: barra superior (menús + tabs de
//! workspace), árbol de áreas en el centro y barra de estado.
//!
//! La UI no modifica el estado directamente: produce [`ShellAction`]s que se aplican
//! al final del frame con [`EditorShell::apply`] (también usable desde atajos o tests).
//! La única excepción es el arrastre de bordes, que cambia la proporción en vivo.

use egui::{
    Align, Align2, Button, CursorIcon, FontId, Id, Key, Layout, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2,
};

use crate::area::{AreaNode, EditorType, SplitAxis, clamp_ratio};
use crate::workspace::{WorkspaceError, Workspaces};
use crate::{AreaId, EditorHost, FrameStats};

/// Alto de la cabecera de cada área.
const HEADER_HEIGHT: f32 = 22.0;
/// Grosor del borde entre áreas (zona de arrastre para redimensionar).
const BORDER: f32 = 3.0;
/// Tamaño mínimo en píxeles de un área al redimensionar.
const MIN_AREA_PX: f32 = 48.0;
/// Lado de la zona de esquina (arriba-izquierda) para dividir/unir arrastrando.
const CORNER: f32 = 12.0;
/// Distancia mínima de arrastre desde la esquina para que cuente como gesto.
const CORNER_DRAG_THRESHOLD: f32 = 16.0;

/// Por qué el shell pide guardar el layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveRequest {
    /// El usuario eligió "Archivo > Guardar layout".
    User,
    /// El layout cambió (áreas, workspaces, proporciones): autoguardado.
    Changed,
}

/// Acción del shell. La UI las genera y [`EditorShell::apply`] las ejecuta.
#[derive(Debug, Clone, PartialEq)]
pub enum ShellAction {
    /// Divide un área del workspace activo; `ratio` es lo que conserva la original.
    SplitArea {
        area: AreaId,
        axis: SplitAxis,
        ratio: f32,
    },
    /// Elimina un área; su hermana ocupa el espacio.
    JoinArea(AreaId),
    /// `keep` absorbe a su vecina `remove` (gesto de esquina).
    JoinInto {
        keep: AreaId,
        remove: AreaId,
    },
    /// Cambia el tipo de editor de un área.
    SetEditor {
        area: AreaId,
        editor: EditorType,
    },
    /// Se soltó un borde tras redimensionar.
    AreasResized,
    ActivateWorkspace(usize),
    CreateWorkspace,
    StartRename(usize),
    CommitRename {
        index: usize,
        name: String,
    },
    CancelRename,
    DuplicateWorkspace(usize),
    MoveWorkspaceLeft(usize),
    MoveWorkspaceRight(usize),
    DeleteWorkspace(usize),
    /// "Ver > Restaurar layout por defecto".
    RestoreDefaultLayout,
    /// "Archivo > Guardar layout".
    SaveLayout,
    /// "Archivo > Salir".
    Quit,
    /// Muestra un mensaje en la barra de estado.
    Message(String),
}

#[derive(Debug, Clone)]
struct RenameState {
    index: usize,
    text: String,
    focus_requested: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct CornerDrag {
    area: AreaId,
    origin: Pos2,
    current: Pos2,
}

/// El shell del editor: estado de UI y workspaces.
#[derive(Debug)]
pub struct EditorShell {
    workspaces: Workspaces,
    message: String,
    dirty: bool,
    save_requested: bool,
    quit_requested: bool,
    rename: Option<RenameState>,
    corner_drag: Option<CornerDrag>,
}

impl Default for EditorShell {
    fn default() -> Self {
        Self::new(Workspaces::defaults())
    }
}

impl EditorShell {
    /// Shell con los workspaces dados (p. ej. de [`crate::layout::load_or_default`]).
    #[must_use]
    pub fn new(workspaces: Workspaces) -> Self {
        Self {
            workspaces,
            message: String::from("Listo"),
            dirty: false,
            save_requested: false,
            quit_requested: false,
            rename: None,
            corner_drag: None,
        }
    }

    /// Workspaces actuales (para guardarlos).
    #[must_use]
    pub const fn workspaces(&self) -> &Workspaces {
        &self.workspaces
    }

    /// Sustituye los workspaces (p. ej. tras cargar). No marca el layout como cambiado.
    pub fn set_workspaces(&mut self, workspaces: Workspaces) {
        self.workspaces = workspaces;
        self.rename = None;
        self.corner_drag = None;
    }

    /// Mensaje de la barra de estado.
    pub fn set_message(&mut self, message: impl Into<String>) {
        self.message = message.into();
    }

    /// Mensaje actual de la barra de estado.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// ¿Cambió el layout desde el último [`Self::take_save_request`]?
    #[must_use]
    pub const fn layout_dirty(&self) -> bool {
        self.dirty
    }

    /// Devuelve si hay que guardar el layout (y por qué) y limpia la petición.
    /// `User` tiene prioridad sobre `Changed`.
    pub fn take_save_request(&mut self) -> Option<SaveRequest> {
        let request = if self.save_requested {
            Some(SaveRequest::User)
        } else if self.dirty {
            Some(SaveRequest::Changed)
        } else {
            None
        };
        self.save_requested = false;
        self.dirty = false;
        request
    }

    /// ¿Eligió el usuario "Archivo > Salir"? Limpia la petición.
    pub fn take_quit_request(&mut self) -> bool {
        std::mem::take(&mut self.quit_requested)
    }

    /// Dibuja el shell completo usando la `Ui` raíz del contexto.
    ///
    /// Llamar dentro de `Context::run_pass` (o entre `begin_pass`/`end_pass`), **no**
    /// dentro de `Context::run_ui`: ahí la `Ui` raíz ya está prestada; usa
    /// [`Self::ui_in`] con esa `Ui`.
    pub fn ui(&mut self, ctx: &egui::Context, host: &mut dyn EditorHost, stats: &FrameStats) {
        ctx.root_ui(|ui| self.ui_in(ui, host, stats));
    }

    /// Dibuja el shell completo dentro de `ui` (normalmente la `Ui` raíz).
    pub fn ui_in(&mut self, ui: &mut Ui, host: &mut dyn EditorHost, stats: &FrameStats) {
        omega_core::profile_function!();
        let mut actions = Vec::new();
        egui::Panel::top("omega_editor_top_bar")
            .resizable(false)
            .show(ui, |ui| self.top_bar(ui, host, &mut actions));
        egui::Panel::bottom("omega_editor_status_bar")
            .resizable(false)
            .show(ui, |ui| self.status_bar(ui, stats));
        egui::CentralPanel::no_frame().show(ui, |ui| self.areas(ui, host, &mut actions));
        for action in actions {
            self.apply(action);
        }
    }

    /// Ejecuta una acción. Los errores se muestran en la barra de estado.
    pub fn apply(&mut self, action: ShellAction) {
        match self.apply_inner(action) {
            Ok(Some(message)) => self.message = message,
            Ok(None) => {}
            Err(err) => {
                tracing::debug!("acción del shell rechazada: {err}");
                self.message = err.to_string();
            }
        }
    }

    fn apply_inner(&mut self, action: ShellAction) -> Result<Option<String>, WorkspaceError> {
        let ws = &mut self.workspaces;
        let message = match action {
            ShellAction::SplitArea { area, axis, ratio } => {
                ws.split_area_at(area, axis, ratio)?;
                None
            }
            ShellAction::JoinArea(area) => {
                ws.join_area(area)?;
                None
            }
            ShellAction::JoinInto { keep, remove } => {
                ws.join_area_into(keep, remove)?;
                None
            }
            ShellAction::SetEditor { area, editor } => {
                ws.set_editor(area, editor)?;
                None
            }
            ShellAction::AreasResized => None,
            ShellAction::ActivateWorkspace(index) => {
                if ws.active_index() == index {
                    return Ok(None);
                }
                ws.set_active(index)?;
                None
            }
            ShellAction::CreateWorkspace => {
                let name = ws.unique_name("Workspace");
                ws.create(&name)?;
                Some(format!("Workspace '{name}' creado"))
            }
            ShellAction::StartRename(index) => {
                let name = ws
                    .list()
                    .get(index)
                    .ok_or(WorkspaceError::OutOfRange(index))?
                    .name
                    .clone();
                self.rename = Some(RenameState {
                    index,
                    text: name,
                    focus_requested: false,
                });
                return Ok(None);
            }
            ShellAction::CommitRename { index, name } => {
                self.rename = None;
                if ws.list().get(index).is_some_and(|w| w.name == name.trim()) {
                    return Ok(None);
                }
                ws.rename(index, &name)?;
                None
            }
            ShellAction::CancelRename => {
                self.rename = None;
                return Ok(None);
            }
            ShellAction::DuplicateWorkspace(index) => {
                let new = ws.duplicate(index)?;
                Some(format!(
                    "Workspace duplicado: '{}'",
                    ws.list().get(new).map_or("", |w| w.name.as_str())
                ))
            }
            ShellAction::MoveWorkspaceLeft(index) => {
                ws.move_left(index)?;
                None
            }
            ShellAction::MoveWorkspaceRight(index) => {
                ws.move_right(index)?;
                None
            }
            ShellAction::DeleteWorkspace(index) => {
                let removed = ws.delete(index)?;
                Some(format!("Workspace '{}' borrado", removed.name))
            }
            ShellAction::RestoreDefaultLayout => {
                *ws = Workspaces::defaults();
                Some(String::from("Layout por defecto restaurado"))
            }
            ShellAction::SaveLayout => {
                self.save_requested = true;
                return Ok(None);
            }
            ShellAction::Quit => {
                self.quit_requested = true;
                return Ok(None);
            }
            ShellAction::Message(message) => return Ok(Some(message)),
        };
        // Cualquier cambio estructural invalida un renombrado o gesto en curso.
        self.dirty = true;
        self.rename = None;
        self.corner_drag = None;
        Ok(message)
    }

    // ------------------------------------------------------------------ barra superior

    fn top_bar(&mut self, ui: &mut Ui, host: &mut dyn EditorHost, actions: &mut Vec<ShellAction>) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("Archivo", |ui| {
                if host.file_menu(ui) {
                    ui.separator();
                }
                if ui.button("Guardar layout").clicked() {
                    actions.push(ShellAction::SaveLayout);
                }
                ui.separator();
                if ui.button("Salir").clicked() {
                    actions.push(ShellAction::Quit);
                }
            });
            ui.menu_button("Editar", |ui| {
                if !host.edit_menu(ui) {
                    ui.add_enabled(false, Button::new("Deshacer"));
                    ui.add_enabled(false, Button::new("Rehacer"));
                }
            });
            ui.menu_button("Ver", |ui| {
                if ui.button("Restaurar layout por defecto").clicked() {
                    actions.push(ShellAction::RestoreDefaultLayout);
                }
            });
            ui.menu_button("Mundo", |ui| {
                if !host.world_menu(ui) {
                    ui.add_enabled(false, Button::new("Cambiar semilla…"));
                    ui.add_enabled(false, Button::new("Regenerar mundo"));
                }
            });
            ui.menu_button("Ayuda", |ui| {
                if ui.button("Acerca de omegaEngine").clicked() {
                    actions.push(ShellAction::Message(String::from(
                        "omegaEngine: motor procedural genérico (M2, núcleo)",
                    )));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.workspace_tabs(ui, actions);
            });
        });
    }

    /// Tabs de workspace. Se pintan de derecha a izquierda: "+" primero.
    fn workspace_tabs(&mut self, ui: &mut Ui, actions: &mut Vec<ShellAction>) {
        if ui.button("+").on_hover_text("Nuevo workspace").clicked() {
            actions.push(ShellAction::CreateWorkspace);
        }
        let Self {
            workspaces, rename, ..
        } = self;
        let len = workspaces.len();
        let active = workspaces.active_index();
        for (index, ws) in workspaces.list().iter().enumerate().rev() {
            if let Some(state) = rename.as_mut().filter(|r| r.index == index) {
                let response =
                    ui.add(egui::TextEdit::singleline(&mut state.text).desired_width(110.0));
                if !state.focus_requested {
                    response.request_focus();
                    state.focus_requested = true;
                }
                if ui.ctx().input(|i| i.key_pressed(Key::Escape)) {
                    actions.push(ShellAction::CancelRename);
                } else if response.lost_focus() {
                    actions.push(ShellAction::CommitRename {
                        index,
                        name: state.text.clone(),
                    });
                }
                continue;
            }
            let response = ui.selectable_label(index == active, ws.name.as_str());
            if response.double_clicked() {
                actions.push(ShellAction::StartRename(index));
            } else if response.clicked() {
                actions.push(ShellAction::ActivateWorkspace(index));
            }
            response.context_menu(|ui| {
                if ui.button("Renombrar").clicked() {
                    actions.push(ShellAction::StartRename(index));
                }
                if ui.button("Duplicar").clicked() {
                    actions.push(ShellAction::DuplicateWorkspace(index));
                }
                if ui
                    .add_enabled(index > 0, Button::new("Mover a la izquierda"))
                    .clicked()
                {
                    actions.push(ShellAction::MoveWorkspaceLeft(index));
                }
                if ui
                    .add_enabled(index + 1 < len, Button::new("Mover a la derecha"))
                    .clicked()
                {
                    actions.push(ShellAction::MoveWorkspaceRight(index));
                }
                ui.separator();
                if ui.add_enabled(len > 1, Button::new("Borrar")).clicked() {
                    actions.push(ShellAction::DeleteWorkspace(index));
                }
            });
        }
    }

    // ------------------------------------------------------------------ barra de estado

    fn status_bar(&self, ui: &mut Ui, stats: &FrameStats) {
        ui.horizontal(|ui| {
            ui.label(self.message.as_str());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(format!(
                    "Jobs: {} / {}",
                    stats.jobs_running, stats.jobs_queued
                ))
                .on_hover_text("En ejecución / en cola");
                ui.separator();
                ui.label(format!("Entidades: {}", stats.entities));
                ui.separator();
                ui.label("Mem: —");
                ui.separator();
                ui.label(format!("{:.0} FPS · {:.2} ms", stats.fps, stats.frame_ms));
                ui.separator();
                ui.label(format!("Seed: {}", stats.seed));
            });
        });
    }

    // ------------------------------------------------------------------ áreas

    fn areas(&mut self, ui: &mut Ui, host: &mut dyn EditorHost, actions: &mut Vec<ShellAction>) {
        omega_core::profile_function!();
        let rect = ui.available_rect_before_wrap();
        ui.painter()
            .rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);
        let Some(ws) = self.workspaces.active_mut() else {
            return;
        };
        let mut pass = AreaPass {
            host,
            actions,
            leaf_rects: Vec::new(),
            single_leaf: ws.root.leaf_count() == 1,
            drag: self.corner_drag,
            finished_drag: None,
        };
        draw_node(
            ui,
            &mut ws.root,
            rect,
            ui.scope_id().with("omega_area_tree"),
            &mut pass,
        );

        if let Some(drag) = pass.drag {
            if ui.ctx().input(|i| i.pointer.primary_down()) {
                let outcome =
                    resolve_corner_drag(&pass.leaf_rects, drag.area, drag.origin, drag.current);
                paint_corner_preview(ui, &ws.root, &pass.leaf_rects, outcome.as_ref());
            } else {
                // El widget de esquina desapareció sin recibir el fin del arrastre.
                pass.drag = None;
            }
        }
        if let Some(drag) = pass.finished_drag
            && let Some(action) =
                resolve_corner_drag(&pass.leaf_rects, drag.area, drag.origin, drag.current)
        {
            pass.actions.push(action);
        }
        self.corner_drag = pass.drag;
        ui.allocate_rect(rect, Sense::hover());
    }
}

/// Estado compartido mientras se recorre el árbol en un frame.
struct AreaPass<'a> {
    host: &'a mut dyn EditorHost,
    actions: &'a mut Vec<ShellAction>,
    leaf_rects: Vec<(AreaId, Rect)>,
    single_leaf: bool,
    drag: Option<CornerDrag>,
    finished_drag: Option<CornerDrag>,
}

fn draw_node(ui: &mut Ui, node: &mut AreaNode, rect: Rect, path: Id, pass: &mut AreaPass<'_>) {
    match node {
        AreaNode::Leaf { id, editor } => draw_leaf(ui, *id, *editor, rect, pass),
        AreaNode::Split { axis, ratio, a, b } => {
            let (rect_a, border, rect_b) = split_rects(rect, *axis, *ratio, BORDER);
            draw_node(ui, a, rect_a, path.with(0u8), pass);
            draw_node(ui, b, rect_b, path.with(1u8), pass);
            let cursor = match axis {
                SplitAxis::LeftRight => CursorIcon::ResizeHorizontal,
                SplitAxis::TopBottom => CursorIcon::ResizeVertical,
            };
            let response = ui
                .interact(border.expand(1.0), path.with("border"), Sense::drag())
                .on_hover_cursor(cursor);
            if response.dragged()
                && let Some(pos) = response.interact_pointer_pos()
            {
                *ratio = ratio_from_pointer(rect, *axis, pos, BORDER, MIN_AREA_PX);
            }
            if response.drag_stopped() {
                pass.actions.push(ShellAction::AreasResized);
            }
            if response.hovered() || response.dragged() {
                ui.painter()
                    .rect_filled(border, 0.0, ui.visuals().selection.bg_fill);
            }
        }
    }
}

fn draw_leaf(ui: &mut Ui, id: AreaId, editor: EditorType, rect: Rect, pass: &mut AreaPass<'_>) {
    pass.leaf_rects.push((id, rect));
    let header = Rect::from_min_max(
        rect.min,
        pos2(rect.max.x, (rect.min.y + HEADER_HEIGHT).min(rect.max.y)),
    );
    let content = Rect::from_min_max(pos2(rect.min.x, header.max.y), rect.max);
    let clip = ui.clip_rect();

    // Cabecera: fondo con menú contextual y, encima, selector de tipo + menú de área.
    ui.painter_at(rect)
        .rect_filled(header, 0.0, ui.visuals().faint_bg_color);
    let header_response = ui.interact(
        header,
        ui.scope_id().with(("omega_area_header", id.0)),
        Sense::click(),
    );
    header_response.context_menu(|ui| area_menu(ui, id, pass.single_leaf, pass.actions));

    let widgets_rect =
        Rect::from_min_max(pos2(header.min.x + CORNER + 2.0, header.min.y), header.max);
    if widgets_rect.width() > 0.0 {
        let mut header_ui = ui.new_child(
            UiBuilder::new()
                .id_salt(("omega_area_header_ui", id.0))
                .max_rect(widgets_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        header_ui.set_clip_rect(header.intersect(clip));
        egui::ComboBox::from_id_salt(("omega_editor_type", id.0))
            .selected_text(editor.label())
            .show_ui(&mut header_ui, |ui| {
                for kind in EditorType::ALL {
                    if ui.selectable_label(kind == editor, kind.label()).clicked() && kind != editor
                    {
                        pass.actions.push(ShellAction::SetEditor {
                            area: id,
                            editor: kind,
                        });
                    }
                }
            });
        header_ui.menu_button("Área", |ui| {
            area_menu(ui, id, pass.single_leaf, pass.actions);
        });
    }

    // Contenido.
    if content.height() > 0.0 {
        let mut content_ui = ui.new_child(
            UiBuilder::new()
                .id_salt(("omega_area_content", id.0))
                .max_rect(content)
                .layout(Layout::top_down(Align::Min)),
        );
        content_ui.set_clip_rect(content.intersect(clip));
        if editor == EditorType::Viewport3d {
            pass.host.viewport_3d(&mut content_ui, id);
        } else if !pass.host.editor_area(&mut content_ui, id, editor) {
            paint_placeholder(&content_ui, content, editor);
        }
    }

    corner_handle(ui, id, rect, pass);
}

/// Menú de área (cabecera y botón "Área").
fn area_menu(ui: &mut Ui, id: AreaId, single_leaf: bool, actions: &mut Vec<ShellAction>) {
    if ui
        .button("Dividir vertical (izquierda | derecha)")
        .clicked()
    {
        actions.push(ShellAction::SplitArea {
            area: id,
            axis: SplitAxis::LeftRight,
            ratio: 0.5,
        });
    }
    if ui.button("Dividir horizontal (arriba / abajo)").clicked() {
        actions.push(ShellAction::SplitArea {
            area: id,
            axis: SplitAxis::TopBottom,
            ratio: 0.5,
        });
    }
    ui.separator();
    if ui
        .add_enabled(!single_leaf, Button::new("Unir (cerrar esta área)"))
        .clicked()
    {
        actions.push(ShellAction::JoinArea(id));
    }
}

fn paint_placeholder(ui: &Ui, rect: Rect, editor: EditorType) {
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    painter.rect_filled(rect, 0.0, visuals.panel_fill);
    let center = rect.center();
    painter.text(
        center - vec2(0.0, 9.0),
        Align2::CENTER_CENTER,
        editor.label(),
        FontId::proportional(15.0),
        visuals.text_color(),
    );
    painter.text(
        center + vec2(0.0, 10.0),
        Align2::CENTER_CENTER,
        "pendiente",
        FontId::proportional(12.0),
        visuals.weak_text_color(),
    );
}

/// Zona de esquina arriba-izquierda: arrastrar hacia dentro divide, sobre una vecina une.
fn corner_handle(ui: &Ui, id: AreaId, rect: Rect, pass: &mut AreaPass<'_>) {
    let corner = Rect::from_min_size(rect.min, Vec2::splat(CORNER)).intersect(rect);
    let response = ui
        .interact(
            corner,
            ui.scope_id().with(("omega_area_corner", id.0)),
            Sense::drag(),
        )
        .on_hover_cursor(CursorIcon::Crosshair)
        .on_hover_text("Arrastra hacia dentro para dividir, sobre un área vecina para unir");
    let active = response.hovered() || response.dragged();
    let color = if active {
        ui.visuals().selection.stroke.color
    } else {
        ui.visuals().weak_text_color()
    };
    let painter = ui.painter_at(corner);
    for step in [4.0, 8.0] {
        painter.line_segment(
            [corner.min + vec2(step, 1.0), corner.min + vec2(1.0, step)],
            Stroke::new(1.0, color),
        );
    }

    if response.drag_started() {
        let origin = ui
            .ctx()
            .input(|i| i.pointer.press_origin())
            .or_else(|| response.interact_pointer_pos())
            .unwrap_or(corner.center());
        pass.drag = Some(CornerDrag {
            area: id,
            origin,
            current: origin,
        });
    }
    if response.dragged()
        && let Some(pos) = response.interact_pointer_pos()
        && let Some(drag) = pass.drag.as_mut().filter(|d| d.area == id)
    {
        drag.current = pos;
    }
    if response.drag_stopped()
        && let Some(drag) = pass.drag.filter(|d| d.area == id)
    {
        pass.drag = None;
        pass.finished_drag = Some(drag);
    }
}

fn paint_corner_preview(
    ui: &Ui,
    root: &AreaNode,
    leaf_rects: &[(AreaId, Rect)],
    outcome: Option<&ShellAction>,
) {
    let painter = ui.painter();
    let selection = ui.visuals().selection;
    let rect_of = |id: AreaId| leaf_rects.iter().find(|(l, _)| *l == id).map(|(_, r)| *r);
    match outcome {
        Some(ShellAction::SplitArea { area, axis, ratio }) => {
            if let Some(rect) = rect_of(*area) {
                let (a, _, _) = split_rects(rect, *axis, *ratio, BORDER);
                let line = match axis {
                    SplitAxis::LeftRight => [pos2(a.max.x, rect.min.y), pos2(a.max.x, rect.max.y)],
                    SplitAxis::TopBottom => [pos2(rect.min.x, a.max.y), pos2(rect.max.x, a.max.y)],
                };
                painter.line_segment(line, Stroke::new(2.0, selection.stroke.color));
            }
        }
        Some(ShellAction::JoinInto { keep, remove }) => {
            let ok = root.clone().join_into(*keep, *remove).is_ok();
            if let Some(rect) = rect_of(*remove) {
                let color = if ok {
                    selection.bg_fill.gamma_multiply(0.5)
                } else {
                    ui.visuals().error_fg_color.gamma_multiply(0.3)
                };
                painter.rect_filled(rect, 0.0, color);
                painter.rect_stroke(
                    rect,
                    0.0,
                    Stroke::new(2.0, selection.stroke.color),
                    StrokeKind::Inside,
                );
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------- geometría pura

/// Rectángulos de un `Split`: (`a`, borde, `b`). `ratio` reparte el espacio sin el borde.
#[must_use]
pub fn split_rects(rect: Rect, axis: SplitAxis, ratio: f32, gap: f32) -> (Rect, Rect, Rect) {
    let ratio = clamp_ratio(ratio);
    match axis {
        SplitAxis::LeftRight => {
            let avail = (rect.width() - gap).max(0.0);
            let x = rect.min.x + avail * ratio;
            let gap = gap.min(rect.width());
            (
                Rect::from_min_max(rect.min, pos2(x, rect.max.y)),
                Rect::from_min_max(pos2(x, rect.min.y), pos2(x + gap, rect.max.y)),
                Rect::from_min_max(pos2(x + gap, rect.min.y), rect.max),
            )
        }
        SplitAxis::TopBottom => {
            let avail = (rect.height() - gap).max(0.0);
            let y = rect.min.y + avail * ratio;
            let gap = gap.min(rect.height());
            (
                Rect::from_min_max(rect.min, pos2(rect.max.x, y)),
                Rect::from_min_max(pos2(rect.min.x, y), pos2(rect.max.x, y + gap)),
                Rect::from_min_max(pos2(rect.min.x, y + gap), rect.max),
            )
        }
    }
}

/// Proporción para un borde arrastrado hasta `pos`, respetando `min_px` por lado cuando
/// cabe y el rango de [`clamp_ratio`].
#[must_use]
pub fn ratio_from_pointer(rect: Rect, axis: SplitAxis, pos: Pos2, gap: f32, min_px: f32) -> f32 {
    let (offset, len) = match axis {
        SplitAxis::LeftRight => (pos.x - rect.min.x, rect.width()),
        SplitAxis::TopBottom => (pos.y - rect.min.y, rect.height()),
    };
    let avail = len - gap;
    if avail <= 0.0 {
        return 0.5;
    }
    let ratio = (offset - gap * 0.5) / avail;
    let min_ratio = (min_px / avail).min(0.5);
    clamp_ratio(ratio.clamp(min_ratio, 1.0 - min_ratio))
}

/// Resultado del gesto de esquina que empezó en el área `area`.
///
/// - Si el puntero sigue dentro del área y se movió lo suficiente: dividir. El eje es
///   la dirección dominante del arrastre y la división cae donde está el puntero.
/// - Si el puntero está sobre otra área: `area` absorbe a esa (unir).
#[must_use]
pub fn resolve_corner_drag(
    leaf_rects: &[(AreaId, Rect)],
    area: AreaId,
    origin: Pos2,
    current: Pos2,
) -> Option<ShellAction> {
    let delta = current - origin;
    if delta.length() < CORNER_DRAG_THRESHOLD {
        return None;
    }
    let (_, rect) = leaf_rects.iter().find(|(id, _)| *id == area)?;
    if rect.contains(current) {
        let (axis, ratio) = if delta.x.abs() >= delta.y.abs() {
            (
                SplitAxis::LeftRight,
                (current.x - rect.min.x) / rect.width().max(1.0),
            )
        } else {
            (
                SplitAxis::TopBottom,
                (current.y - rect.min.y) / rect.height().max(1.0),
            )
        };
        return Some(ShellAction::SplitArea {
            area,
            axis,
            ratio: clamp_ratio(ratio),
        });
    }
    leaf_rects
        .iter()
        .find(|(id, r)| *id != area && r.contains(current))
        .map(|(target, _)| ShellAction::JoinInto {
            keep: area,
            remove: *target,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(pos2(x0, y0), pos2(x1, y1))
    }

    #[test]
    fn split_rects_partition_the_rect() {
        let rect = r(0.0, 0.0, 103.0, 50.0);
        let (a, border, b) = split_rects(rect, SplitAxis::LeftRight, 0.5, 3.0);
        assert!((a.width() - 50.0).abs() < 1e-4);
        assert!((border.width() - 3.0).abs() < 1e-4);
        assert!((b.width() - 50.0).abs() < 1e-4);
        assert!((b.max.x - rect.max.x).abs() < 1e-4);
        let (a, _, b) = split_rects(rect, SplitAxis::TopBottom, 0.2, 0.0);
        assert!((a.height() - 10.0).abs() < 1e-4);
        assert!((b.height() - 40.0).abs() < 1e-4);
    }

    #[test]
    fn ratio_from_pointer_respects_min_px() {
        let rect = r(0.0, 0.0, 400.0, 400.0);
        let mid = ratio_from_pointer(rect, SplitAxis::LeftRight, pos2(200.0, 10.0), 0.0, 48.0);
        assert!((mid - 0.5).abs() < 1e-4);
        let low = ratio_from_pointer(rect, SplitAxis::TopBottom, pos2(0.0, -50.0), 0.0, 48.0);
        assert!((low - 0.12).abs() < 1e-4);
        let high = ratio_from_pointer(rect, SplitAxis::TopBottom, pos2(0.0, 999.0), 0.0, 48.0);
        assert!((high - 0.88).abs() < 1e-4);
        let tiny = r(0.0, 0.0, 2.0, 2.0);
        assert!(
            (ratio_from_pointer(tiny, SplitAxis::LeftRight, pos2(1.0, 1.0), 3.0, 48.0) - 0.5).abs()
                < 1e-4
        );
    }

    #[test]
    fn corner_drag_inside_splits_and_onto_neighbour_joins() {
        let rects = [
            (AreaId(0), r(0.0, 0.0, 100.0, 100.0)),
            (AreaId(1), r(103.0, 0.0, 200.0, 100.0)),
        ];
        let origin = pos2(2.0, 2.0);
        assert_eq!(
            resolve_corner_drag(&rects, AreaId(0), origin, pos2(5.0, 5.0)),
            None
        );
        assert_eq!(
            resolve_corner_drag(&rects, AreaId(0), origin, pos2(60.0, 10.0)),
            Some(ShellAction::SplitArea {
                area: AreaId(0),
                axis: SplitAxis::LeftRight,
                ratio: 0.6
            })
        );
        assert_eq!(
            resolve_corner_drag(&rects, AreaId(0), origin, pos2(10.0, 30.0)),
            Some(ShellAction::SplitArea {
                area: AreaId(0),
                axis: SplitAxis::TopBottom,
                ratio: 0.3
            })
        );
        assert_eq!(
            resolve_corner_drag(&rects, AreaId(0), origin, pos2(150.0, 50.0)),
            Some(ShellAction::JoinInto {
                keep: AreaId(0),
                remove: AreaId(1)
            })
        );
        assert_eq!(
            resolve_corner_drag(&rects, AreaId(0), origin, pos2(500.0, 500.0)),
            None
        );
    }
}
