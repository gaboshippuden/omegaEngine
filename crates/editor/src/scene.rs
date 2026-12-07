//! Escena del editor: el `World` del ECS, la selección, el undo y los editores que lo
//! muestran (Outliner y Propiedades).
//!
//! Los comandos de undo no guardan `Entity` (cambia de generación al rehacer un borrado),
//! sino un [`EditorId`] estable que se resuelve buscando la entidad que lo lleva.

use std::collections::BTreeSet;

use egui::{Button, CollapsingHeader, ScrollArea, TextEdit, Ui};
use omega_ecs::{Entity, Name, World};
use omega_reflect::Reflect;
use omega_world::Transform;

use crate::inspector::inspect;
use crate::undo::{Command, SetValue, UndoError, UndoStack};

/// Identificador estable de una entidad creada desde el editor (sobrevive a undo/redo).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EditorId(pub u64);

/// Busca la entidad viva con `id`.
#[must_use]
pub fn find_entity(world: &World, id: EditorId) -> Option<Entity> {
    world
        .entities()
        .find(|&e| world.get::<EditorId>(e).is_some_and(|x| *x == id))
}

/// Edición en curso en Propiedades: valor antes del gesto.
struct PendingEdit {
    id: EditorId,
    type_name: &'static str,
    before: Box<dyn Reflect>,
}

/// Mundo editable + estado del editor sobre él.
pub struct EditorScene {
    world: World,
    undo: UndoStack<World>,
    next_id: u64,
    selected: Option<EditorId>,
    filter: String,
    hidden: BTreeSet<EditorId>,
    locked: BTreeSet<EditorId>,
    pending: Option<PendingEdit>,
    message: Option<String>,
}

impl Default for EditorScene {
    fn default() -> Self {
        Self::new()
    }
}

impl EditorScene {
    /// Mundo vacío con los componentes genéricos registrados para reflexión.
    #[must_use]
    pub fn new() -> Self {
        let mut world = World::new();
        world.register_reflect::<Name>();
        world.register_reflect::<Transform>();
        Self {
            world,
            undo: UndoStack::new(),
            next_id: 1,
            selected: None,
            filter: String::new(),
            hidden: BTreeSet::new(),
            locked: BTreeSet::new(),
            pending: None,
            message: None,
        }
    }

    #[must_use]
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Acceso directo al mundo (sin undo). Para registrar componentes del proyecto.
    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    #[must_use]
    pub fn undo_stack(&self) -> &UndoStack<World> {
        &self.undo
    }

    #[must_use]
    pub fn selected(&self) -> Option<EditorId> {
        self.selected
    }

    pub fn select(&mut self, id: Option<EditorId>) {
        self.selected = id;
    }

    #[must_use]
    pub fn entity_count(&self) -> usize {
        self.world.entity_count()
    }

    /// Mensaje para la barra de estado (se consume).
    pub fn take_message(&mut self) -> Option<String> {
        self.message.take()
    }

    // ------------------------------------------------------------------ acciones

    /// Crea una entidad con `Name` y `Transform` (deshacible) y la selecciona.
    pub fn create_entity(&mut self) -> EditorId {
        let id = EditorId(self.next_id);
        self.next_id += 1;
        let name = format!("Entidad {}", id.0);
        let cmd = SpawnEntity { id, name };
        self.run(Box::new(cmd));
        self.selected = Some(id);
        id
    }

    /// Borra la entidad seleccionada (deshacible).
    pub fn delete_selected(&mut self) {
        if let Some(id) = self.selected.take() {
            self.run(Box::new(DeleteEntity {
                id,
                snapshot: Vec::new(),
            }));
        }
    }

    pub fn undo(&mut self) {
        self.pending = None;
        let label = self.undo.undo_label().map(str::to_owned);
        match self.undo.undo(&mut self.world) {
            Ok(true) => self.say(format!("Deshecho: {}", label.unwrap_or_default())),
            Ok(false) => self.say("Nada que deshacer"),
            Err(e) => self.say(format!("Error al deshacer: {e}")),
        }
        self.fix_selection();
    }

    pub fn redo(&mut self) {
        self.pending = None;
        let label = self.undo.redo_label().map(str::to_owned);
        match self.undo.redo(&mut self.world) {
            Ok(true) => self.say(format!("Rehecho: {}", label.unwrap_or_default())),
            Ok(false) => self.say("Nada que rehacer"),
            Err(e) => self.say(format!("Error al rehacer: {e}")),
        }
        self.fix_selection();
    }

    /// Vacía el redo de la escena (acción nueva en otro dominio, ver `history`).
    pub fn clear_redo(&mut self) {
        self.undo.clear_redo();
    }

    fn run(&mut self, cmd: Box<dyn Command<World>>) {
        if let Err(e) = self.undo.push_and_apply(cmd, &mut self.world) {
            self.say(format!("Error: {e}"));
        }
        self.undo.seal();
    }

    fn say(&mut self, message: impl Into<String>) {
        self.message = Some(message.into());
    }

    fn fix_selection(&mut self) {
        if let Some(id) = self.selected
            && find_entity(&self.world, id).is_none()
        {
            self.selected = None;
        }
    }

    // ------------------------------------------------------------------ atajos y menús

    /// Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y / Supr. No actúa si un campo de texto tiene el foco.
    pub fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let redo_shift = KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
        let redo_y = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);
        let undo = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
        let (redo, undo, delete) = ctx.input_mut(|i| {
            let redo = i.consume_shortcut(&redo_shift) || i.consume_shortcut(&redo_y);
            let undo = !redo && i.consume_shortcut(&undo);
            let delete = i.consume_key(Modifiers::NONE, Key::Delete);
            (redo, undo, delete)
        });
        if redo {
            self.redo();
        } else if undo {
            self.undo();
        }
        if delete {
            self.delete_selected();
        }
    }

    /// Entradas del menú Editar.
    pub fn edit_menu(&mut self, ui: &mut Ui) {
        let undo_text = match self.undo.undo_label() {
            Some(l) => format!("Deshacer {l}"),
            None => "Deshacer".to_owned(),
        };
        let redo_text = match self.undo.redo_label() {
            Some(l) => format!("Rehacer {l}"),
            None => "Rehacer".to_owned(),
        };
        if ui
            .add_enabled(
                self.undo.can_undo(),
                Button::new(undo_text).shortcut_text("Ctrl+Z"),
            )
            .clicked()
        {
            self.undo();
        }
        if ui
            .add_enabled(
                self.undo.can_redo(),
                Button::new(redo_text).shortcut_text("Ctrl+Shift+Z"),
            )
            .clicked()
        {
            self.redo();
        }
        ui.separator();
        if ui
            .add_enabled(
                self.selected.is_some(),
                Button::new("Borrar entidad").shortcut_text("Supr"),
            )
            .clicked()
        {
            self.delete_selected();
        }
    }

    /// Entrada "Borrar entidad" del menú Editar (el deshacer global lo pone `history`).
    pub fn delete_menu_item(&mut self, ui: &mut Ui) {
        if ui
            .add_enabled(
                self.selected.is_some(),
                Button::new("Borrar entidad").shortcut_text("Supr"),
            )
            .clicked()
        {
            self.delete_selected();
        }
    }

    /// Entradas del menú Mundo.
    pub fn world_menu(&mut self, ui: &mut Ui) {
        if ui.button("Crear entidad").clicked() {
            let id = self.create_entity();
            self.say(format!("Creada Entidad {}", id.0));
        }
        ui.separator();
        ui.add_enabled(false, Button::new("Cambiar semilla…"));
        ui.add_enabled(false, Button::new("Regenerar mundo"));
    }

    // ------------------------------------------------------------------ Outliner

    /// Lista de entidades con búsqueda, selección, visibilidad y bloqueo.
    pub fn outliner_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(&mut self.filter)
                    .hint_text("Buscar…")
                    .desired_width(ui.available_width() - 28.0),
            );
            if ui.button("+").on_hover_text("Crear entidad").clicked() {
                self.create_entity();
            }
        });
        ui.separator();

        let filter = self.filter.to_lowercase();
        let rows: Vec<(EditorId, String)> = self
            .world
            .entities()
            .filter_map(|e| {
                let id = *self.world.get::<EditorId>(e)?;
                let name = self
                    .world
                    .get::<Name>(e)
                    .map_or_else(|| format!("Entidad {}", id.0), |n| n.0.clone());
                Some((id, name))
            })
            .filter(|(_, name)| filter.is_empty() || name.to_lowercase().contains(&filter))
            .collect();

        if rows.is_empty() {
            ui.weak(if self.filter.is_empty() {
                "Sin entidades. Mundo > Crear entidad"
            } else {
                "Sin resultados"
            });
            return;
        }

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (id, name) in rows {
                    ui.horizontal(|ui| {
                        let mut visible = !self.hidden.contains(&id);
                        if ui
                            .toggle_value(&mut visible, "V")
                            .on_hover_text("Visible")
                            .changed()
                        {
                            toggle(&mut self.hidden, id);
                        }
                        let mut locked = self.locked.contains(&id);
                        if ui
                            .toggle_value(&mut locked, "L")
                            .on_hover_text("Bloqueada (no editable)")
                            .changed()
                        {
                            toggle(&mut self.locked, id);
                        }
                        let selected = self.selected == Some(id);
                        let text = if visible {
                            egui::RichText::new(name)
                        } else {
                            egui::RichText::new(name).weak()
                        };
                        if ui.selectable_label(selected, text).clicked() {
                            self.selected = Some(id);
                        }
                    });
                }
            });
    }

    // ------------------------------------------------------------------ Propiedades

    /// Inspector de los componentes reflejados de la entidad seleccionada.
    pub fn properties_ui(&mut self, ui: &mut Ui) {
        let Some(id) = self.selected else {
            ui.weak("Nada seleccionado");
            return;
        };
        let Some(entity) = find_entity(&self.world, id) else {
            self.selected = None;
            return;
        };
        let locked = self.locked.contains(&id);
        ui.horizontal(|ui| {
            ui.strong(format!("Entidad {}", id.0));
            ui.weak(format!("({entity})"));
            if locked {
                ui.weak("(bloqueada)");
            }
        });
        ui.separator();

        let infos = self.world.reflect_components(entity);
        let mut remove: Option<&'static str> = None;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for info in &infos {
                    let type_name = info.type_name;
                    CollapsingHeader::new(info.short_name)
                        .id_salt(("omega_props", type_name))
                        .default_open(true)
                        .show(ui, |ui| {
                            ui.add_enabled_ui(!locked, |ui| {
                                self.component_ui(ui, id, entity, type_name);
                                if ui.small_button("Quitar componente").clicked() {
                                    remove = Some(type_name);
                                }
                            });
                        });
                }
                ui.separator();
                ui.add_enabled_ui(!locked, |ui| {
                    self.add_component_menu(ui, id, &infos);
                });
            });

        if let Some(type_name) = remove {
            self.run(Box::new(RemoveComponent {
                id,
                type_name,
                value: None,
            }));
        }
    }

    fn component_ui(&mut self, ui: &mut Ui, id: EditorId, entity: Entity, type_name: &'static str) {
        let Some(value) = self.world.reflect_component_mut(entity, type_name) else {
            return;
        };
        let frame_before = value.clone_value();
        let response = inspect(ui, type_name, value);
        if response.edit_started && self.pending.is_none() {
            self.pending = Some(PendingEdit {
                id,
                type_name,
                before: frame_before.clone_value(),
            });
        }
        if response.edit_finished {
            let after = value.clone_value();
            let before = match self.pending.take() {
                Some(p) if p.id == id && p.type_name == type_name => p.before,
                _ => frame_before,
            };
            let short = after.type_info().short_name;
            let cmd = SetValue::new(
                format!("editar {short}"),
                format!("{}/{type_name}", id.0),
                before,
                after,
                move |world: &mut World| {
                    let e = find_entity(world, id)?;
                    world.reflect_component_mut(e, type_name)
                },
            );
            self.undo.push_applied(Box::new(cmd));
            self.undo.seal();
        }
    }

    fn add_component_menu(
        &mut self,
        ui: &mut Ui,
        id: EditorId,
        present: &[&'static omega_reflect::TypeInfo],
    ) {
        let missing: Vec<&'static str> = self
            .world
            .type_registry()
            .iter()
            .map(|r| r.info.type_name)
            .filter(|n| !present.iter().any(|p| p.type_name == *n))
            .collect();
        ui.add_enabled_ui(!missing.is_empty(), |ui| {
            ui.menu_button("Añadir componente", |ui| {
                for type_name in missing {
                    let short = type_name.rsplit("::").next().unwrap_or(type_name);
                    if ui.button(short).clicked() {
                        self.run(Box::new(AddComponent { id, type_name }));
                        ui.close();
                    }
                }
            });
        });
    }
}

fn toggle(set: &mut BTreeSet<EditorId>, id: EditorId) {
    if !set.remove(&id) {
        set.insert(id);
    }
}

fn lookup(world: &World, id: EditorId) -> Result<Entity, UndoError> {
    find_entity(world, id).ok_or_else(|| UndoError::TargetNotFound(format!("entidad {}", id.0)))
}

// ---------------------------------------------------------------------- comandos

/// Crear entidad con `Name` + `Transform`.
struct SpawnEntity {
    id: EditorId,
    name: String,
}

impl Command<World> for SpawnEntity {
    fn label(&self) -> &'static str {
        "crear entidad"
    }

    fn apply(&mut self, world: &mut World) -> Result<(), UndoError> {
        world.spawn((self.id, Name::new(self.name.clone()), Transform::default()));
        Ok(())
    }

    fn revert(&mut self, world: &mut World) -> Result<(), UndoError> {
        let e = lookup(world, self.id)?;
        world.despawn(e);
        Ok(())
    }
}

/// Borrar entidad guardando sus componentes reflejados para restaurarla.
struct DeleteEntity {
    id: EditorId,
    snapshot: Vec<Box<dyn Reflect>>,
}

impl Command<World> for DeleteEntity {
    fn label(&self) -> &'static str {
        "borrar entidad"
    }

    fn apply(&mut self, world: &mut World) -> Result<(), UndoError> {
        let e = lookup(world, self.id)?;
        self.snapshot = world
            .reflect_components(e)
            .iter()
            .filter_map(|info| world.reflect_component(e, info.type_name))
            .map(Reflect::clone_value)
            .collect();
        world.despawn(e);
        Ok(())
    }

    fn revert(&mut self, world: &mut World) -> Result<(), UndoError> {
        let e = world.spawn((self.id,));
        for value in &self.snapshot {
            world
                .insert_reflect(e, value.clone_value())
                .map_err(|err| UndoError::Failed(err.to_string()))?;
        }
        Ok(())
    }
}

/// Añadir un componente registrado con su valor por defecto.
struct AddComponent {
    id: EditorId,
    type_name: &'static str,
}

impl Command<World> for AddComponent {
    fn label(&self) -> &'static str {
        "añadir componente"
    }

    fn apply(&mut self, world: &mut World) -> Result<(), UndoError> {
        let e = lookup(world, self.id)?;
        let value = world
            .type_registry()
            .default_value(self.type_name)
            .map_err(UndoError::Reflect)?;
        world
            .insert_reflect(e, value)
            .map_err(|err| UndoError::Failed(err.to_string()))
    }

    fn revert(&mut self, world: &mut World) -> Result<(), UndoError> {
        let e = lookup(world, self.id)?;
        world.remove_reflect(e, self.type_name);
        Ok(())
    }
}

/// Quitar un componente guardando su valor.
struct RemoveComponent {
    id: EditorId,
    type_name: &'static str,
    value: Option<Box<dyn Reflect>>,
}

impl Command<World> for RemoveComponent {
    fn label(&self) -> &'static str {
        "quitar componente"
    }

    fn apply(&mut self, world: &mut World) -> Result<(), UndoError> {
        let e = lookup(world, self.id)?;
        self.value = world.remove_reflect(e, self.type_name);
        if self.value.is_none() {
            return Err(UndoError::TargetNotFound(self.type_name.to_owned()));
        }
        Ok(())
    }

    fn revert(&mut self, world: &mut World) -> Result<(), UndoError> {
        let e = lookup(world, self.id)?;
        let value = self
            .value
            .take()
            .ok_or_else(|| UndoError::Failed("sin valor guardado".to_owned()))?;
        world
            .insert_reflect(e, value)
            .map_err(|err| UndoError::Failed(err.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omega_core::math::Vec3;

    fn transform(scene: &EditorScene, id: EditorId) -> Option<Transform> {
        let e = find_entity(scene.world(), id)?;
        scene.world().get::<Transform>(e).copied()
    }

    #[test]
    fn create_undo_redo_keeps_id() {
        let mut s = EditorScene::new();
        let id = s.create_entity();
        assert_eq!(s.entity_count(), 1);
        s.undo();
        assert_eq!(s.entity_count(), 0);
        assert_eq!(s.selected(), None);
        s.redo();
        assert!(find_entity(s.world(), id).is_some());
    }

    #[test]
    fn edit_through_set_value_is_undoable() {
        let mut s = EditorScene::new();
        let id = s.create_entity();
        let e = find_entity(s.world(), id).unwrap_or_else(|| unreachable!());
        let before = s
            .world()
            .reflect_component(e, Transform::static_type_name())
            .map_or_else(|| unreachable!(), Reflect::clone_value);
        let after = Transform::from_translation(Vec3::new(1.0, 2.0, 3.0));
        let tn = Transform::static_type_name();
        let cmd = SetValue::new(
            "editar",
            "k",
            before,
            Box::new(after),
            move |w: &mut World| {
                let e = find_entity(w, id)?;
                w.reflect_component_mut(e, tn)
            },
        );
        s.run(Box::new(cmd));
        assert_eq!(transform(&s, id).map(|t| t.translation.x), Some(1.0));
        s.undo();
        assert_eq!(transform(&s, id).map(|t| t.translation.x), Some(0.0));
        s.redo();
        assert_eq!(transform(&s, id).map(|t| t.translation.z), Some(3.0));
    }

    #[test]
    fn delete_restores_components_on_undo() {
        let mut s = EditorScene::new();
        let id = s.create_entity();
        let e = find_entity(s.world(), id).unwrap_or_else(|| unreachable!());
        if let Some(t) = s.world_mut().get_mut::<Transform>(e) {
            t.scale = Vec3::splat(2.0);
        }
        s.delete_selected();
        assert_eq!(s.entity_count(), 0);
        s.undo();
        assert_eq!(transform(&s, id).map(|t| t.scale), Some(Vec3::splat(2.0)));
        let e = find_entity(s.world(), id).unwrap_or_else(|| unreachable!());
        assert_eq!(
            s.world().get::<Name>(e).map(Name::as_str),
            Some("Entidad 1")
        );
    }

    #[test]
    fn remove_and_add_component_roundtrip() {
        let mut s = EditorScene::new();
        let id = s.create_entity();
        let tn = Transform::static_type_name();
        s.run(Box::new(RemoveComponent {
            id,
            type_name: tn,
            value: None,
        }));
        assert!(transform(&s, id).is_none());
        s.undo();
        assert!(transform(&s, id).is_some());
        s.redo();
        s.run(Box::new(AddComponent { id, type_name: tn }));
        assert_eq!(transform(&s, id), Some(Transform::default()));
    }

    #[test]
    fn properties_and_outliner_draw_headless() {
        let mut s = EditorScene::new();
        s.create_entity();
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            s.outliner_ui(ui);
            s.properties_ui(ui);
            s.edit_menu(ui);
        })
        .drop_without_applying_deltas();
        assert_eq!(s.entity_count(), 1);
    }

    trait StaticName {
        fn static_type_name() -> &'static str;
    }

    impl StaticName for Transform {
        fn static_type_name() -> &'static str {
            <Transform as omega_reflect::Typed>::static_info().type_name
        }
    }
}
