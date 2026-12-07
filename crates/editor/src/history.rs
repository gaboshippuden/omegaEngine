//! Deshacer/rehacer global del editor (spec §8.4): ordena las acciones de varios dominios
//! (escena ECS y ediciones de terreno), cada uno con su propia pila, para que Ctrl+Z deshaga
//! siempre la última acción, sea del dominio que sea.
//!
//! La escena apila sus comandos por su cuenta; [`EditorHistory::sync_scene`] detecta los
//! nuevos comparando la longitud de su pila cada frame. Los trazos de terreno entran por
//! [`EditorHistory::push_terrain`].

use egui::{Button, Ui};

use crate::scene::EditorScene;
use crate::sculpt::{StrokeCommand, StrokeDone};
use crate::undo::UndoStack;
use crate::worldgen::WorldGenState;

/// Dominio de una acción.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Domain {
    Scene,
    Terrain,
}

/// Historial global.
#[derive(Debug, Default)]
pub struct EditorHistory {
    undo_order: Vec<Domain>,
    redo_order: Vec<Domain>,
    terrain: UndoStack<WorldGenState>,
    scene_len: usize,
    message: Option<String>,
}

impl EditorHistory {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Mensaje para la barra de estado tras deshacer/rehacer.
    pub fn take_message(&mut self) -> Option<String> {
        self.message.take()
    }

    /// Registra un trazo de terreno ya aplicado.
    pub fn push_terrain(&mut self, stroke: StrokeDone, scene: &mut EditorScene) {
        self.terrain
            .push_applied(Box::new(StrokeCommand::new(stroke)));
        self.terrain.seal();
        self.new_action(Domain::Terrain, scene);
    }

    /// Detecta acciones nuevas de la escena (llamar una vez por frame, tras la UI).
    pub fn sync_scene(&mut self, scene: &mut EditorScene) {
        let len = scene.undo_stack().undo_len();
        if len > self.scene_len {
            for _ in self.scene_len..len {
                self.new_action(Domain::Scene, scene);
            }
        } else if len < self.scene_len {
            // La pila recortó por límite o se vació: quitar entradas antiguas de la escena.
            let mut excess = self.scene_len - len;
            self.undo_order.retain(|d| {
                if *d == Domain::Scene && excess > 0 {
                    excess -= 1;
                    false
                } else {
                    true
                }
            });
        }
        self.scene_len = len;
    }

    fn new_action(&mut self, domain: Domain, scene: &mut EditorScene) {
        self.undo_order.push(domain);
        if !self.redo_order.is_empty() {
            self.redo_order.clear();
            scene.clear_redo();
            self.terrain.clear_redo();
        }
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo_order.is_empty()
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo_order.is_empty()
    }

    /// Deshace la última acción global.
    pub fn undo(&mut self, scene: &mut EditorScene, worldgen: Option<&mut WorldGenState>) {
        let Some(domain) = self.undo_order.pop() else {
            self.message = Some("Nada que deshacer".into());
            return;
        };
        match domain {
            Domain::Scene => {
                scene.undo();
                self.scene_len = scene.undo_stack().undo_len();
            }
            Domain::Terrain => {
                let Some(worldgen) = worldgen else { return };
                match self.terrain.undo(worldgen) {
                    Ok(_) => self.message = Some("Deshecho: Esculpir".into()),
                    Err(e) => self.message = Some(format!("Error al deshacer: {e}")),
                }
            }
        }
        self.redo_order.push(domain);
    }

    /// Rehace la última acción deshecha.
    pub fn redo(&mut self, scene: &mut EditorScene, worldgen: Option<&mut WorldGenState>) {
        let Some(domain) = self.redo_order.pop() else {
            self.message = Some("Nada que rehacer".into());
            return;
        };
        match domain {
            Domain::Scene => {
                scene.redo();
                self.scene_len = scene.undo_stack().undo_len();
            }
            Domain::Terrain => {
                let Some(worldgen) = worldgen else { return };
                match self.terrain.redo(worldgen) {
                    Ok(_) => self.message = Some("Rehecho: Esculpir".into()),
                    Err(e) => self.message = Some(format!("Error al rehacer: {e}")),
                }
            }
        }
        self.undo_order.push(domain);
    }

    /// Vacía todo (p. ej. al abrir otro mundo).
    pub fn clear_terrain(&mut self) {
        self.terrain.clear();
        self.undo_order.retain(|d| *d != Domain::Terrain);
        self.redo_order.retain(|d| *d != Domain::Terrain);
    }

    /// Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y. Llamar antes que los atajos de la escena (los consume).
    pub fn handle_shortcuts(
        &mut self,
        ctx: &egui::Context,
        scene: &mut EditorScene,
        worldgen: Option<&mut WorldGenState>,
    ) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let redo_shift = KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
        let redo_y = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);
        let undo = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
        let (redo, undo) = ctx.input_mut(|i| {
            let redo = i.consume_shortcut(&redo_shift) || i.consume_shortcut(&redo_y);
            let undo = !redo && i.consume_shortcut(&undo);
            (redo, undo)
        });
        if redo {
            self.redo(scene, worldgen);
        } else if undo {
            self.undo(scene, worldgen);
        }
    }

    /// Entradas Deshacer/Rehacer del menú Editar.
    pub fn menu_items(
        &mut self,
        ui: &mut Ui,
        scene: &mut EditorScene,
        worldgen: Option<&mut WorldGenState>,
    ) {
        let undo = ui
            .add_enabled(
                self.can_undo(),
                Button::new("Deshacer").shortcut_text("Ctrl+Z"),
            )
            .clicked();
        let redo = ui
            .add_enabled(
                self.can_redo(),
                Button::new("Rehacer").shortcut_text("Ctrl+Shift+Z"),
            )
            .clicked();
        if undo {
            self.undo(scene, worldgen);
        } else if redo {
            self.redo(scene, worldgen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sculpt::{SculptMode, SculptTool};
    use omega_core::math::DVec3;

    #[test]
    fn interleaved_scene_and_terrain_undo_in_order() {
        let mut scene = EditorScene::new();
        let mut world = WorldGenState::new().unwrap_or_else(|e| panic!("{e}"));
        let mut h = EditorHistory::new();
        let mut tool = SculptTool::default();
        tool.mode = SculptMode::Dig;

        // 1) Entidad, 2) trazo, 3) entidad.
        scene.create_entity();
        h.sync_scene(&mut scene);
        let e = tool.edit_at(DVec3::ZERO, false);
        world.push_edits(&[e]);
        h.push_terrain(
            StrokeDone {
                base_len: 0,
                edits: vec![e],
            },
            &mut scene,
        );
        scene.create_entity();
        h.sync_scene(&mut scene);
        assert_eq!(scene.entity_count(), 2);

        h.undo(&mut scene, Some(&mut world));
        assert_eq!(scene.entity_count(), 1);
        assert_eq!(world.edits().len(), 1);
        h.undo(&mut scene, Some(&mut world));
        assert_eq!(world.edits().len(), 0);
        assert_eq!(scene.entity_count(), 1);
        h.undo(&mut scene, Some(&mut world));
        assert_eq!(scene.entity_count(), 0);

        h.redo(&mut scene, Some(&mut world));
        h.redo(&mut scene, Some(&mut world));
        assert_eq!(scene.entity_count(), 1);
        assert_eq!(world.edits().len(), 1);

        // Acción nueva: se pierde el redo pendiente en ambos dominios.
        scene.create_entity();
        h.sync_scene(&mut scene);
        assert!(!h.can_redo());
    }
}
