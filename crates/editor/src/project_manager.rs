//! Gestor de proyectos: la pantalla que muestra el editor sin proyecto abierto (spec §7.12).
//!
//! Solo dibuja y devuelve la acción elegida ([`ManagerAction`]); abrir, crear y los
//! diálogos de archivo los ejecuta la app tras el pase de UI.

use std::path::{Path, PathBuf};

use egui::{Align, Button, Layout, RichText, ScrollArea, TextEdit, Ui};

use crate::project::{RecentProjects, default_projects_dir, is_valid_name};

/// Lo que el usuario pidió en el gestor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagerAction {
    /// Abrir el proyecto de este `.oeproj` (o carpeta).
    Open(PathBuf),
    /// Elegir un `.oeproj` con el diálogo del sistema.
    Browse,
    /// Elegir la carpeta donde se crean proyectos nuevos.
    ChooseFolder,
    /// Crear `parent/name` desde la plantilla y abrirlo.
    Create { parent: PathBuf, name: String },
}

/// Estado de la pantalla del gestor.
#[derive(Debug, Clone)]
pub struct ProjectManager {
    recent: RecentProjects,
    /// Dónde se guarda la lista de recientes (`None`: no se persiste).
    recent_path: Option<PathBuf>,
    /// Nombre del proyecto nuevo.
    pub name: String,
    /// Carpeta donde se crea el proyecto nuevo.
    pub parent: PathBuf,
    /// Último error (abrir o crear), mostrado en rojo.
    pub error: Option<String>,
}

impl Default for ProjectManager {
    fn default() -> Self {
        Self::new(None)
    }
}

impl ProjectManager {
    /// Gestor con la lista de recientes de `recent_path` (si hay).
    #[must_use]
    pub fn new(recent_path: Option<PathBuf>) -> Self {
        let recent = recent_path
            .as_deref()
            .map_or_else(RecentProjects::default, RecentProjects::load);
        Self {
            recent,
            recent_path,
            name: "MiJuego".to_owned(),
            parent: default_projects_dir(),
            error: None,
        }
    }

    /// Gestor con la lista de recientes del usuario.
    #[must_use]
    pub fn load_default() -> Self {
        Self::new(RecentProjects::default_path())
    }

    #[must_use]
    pub fn recent(&self) -> &RecentProjects {
        &self.recent
    }

    /// Anota `manifest` como el proyecto más reciente y guarda la lista.
    pub fn remember(&mut self, manifest: &Path) {
        self.recent.touch(manifest);
        self.persist();
    }

    /// Quita `manifest` de recientes y guarda la lista.
    pub fn forget(&mut self, manifest: &Path) {
        self.recent.remove(manifest);
        self.persist();
    }

    fn persist(&self) {
        if let Some(path) = &self.recent_path
            && let Err(e) = self.recent.save(path)
        {
            tracing::warn!(error = %e, "no se pudo guardar la lista de recientes");
        }
    }

    /// Pantalla completa del gestor.
    pub fn ui(&mut self, ctx: &egui::Context) -> Option<ManagerAction> {
        let mut action = None;
        ctx.root_ui(|ui| action = self.ui_in(ui));
        action
    }

    /// Dibuja el gestor dentro de `ui`.
    pub fn ui_in(&mut self, ui: &mut Ui) -> Option<ManagerAction> {
        let mut action = None;
        egui::CentralPanel::default().show(ui, |ui| {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.heading(RichText::new("omegaEngine").size(28.0));
                ui.weak(format!("Editor {}", env!("CARGO_PKG_VERSION")));
            });
            ui.add_space(16.0);
            if let Some(error) = &self.error {
                ui.vertical_centered(|ui| {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                });
                ui.add_space(8.0);
            }
            ui.columns(2, |cols| {
                if let Some(a) = self.new_project_ui(&mut cols[0]) {
                    action = Some(a);
                }
                if let Some(a) = self.open_project_ui(&mut cols[1]) {
                    action = Some(a);
                }
            });
        });
        action
    }

    fn new_project_ui(&mut self, ui: &mut Ui) -> Option<ManagerAction> {
        let mut action = None;
        ui.group(|ui| {
            ui.heading("Nuevo proyecto");
            ui.add_space(6.0);
            ui.label("Nombre");
            ui.add(
                TextEdit::singleline(&mut self.name)
                    .id_salt("project_manager_name")
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(4.0);
            ui.label("Carpeta");
            ui.horizontal(|ui| {
                if ui.button("Cambiar…").clicked() {
                    action = Some(ManagerAction::ChooseFolder);
                }
                ui.weak(self.parent.display().to_string());
            });
            ui.add_space(6.0);
            let valid = is_valid_name(&self.name);
            if valid {
                ui.weak(format!(
                    "Se creará {}",
                    self.parent.join(&self.name).display()
                ));
            } else {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Nombre no válido (sin espacios al borde ni < > : \" / \\ | ? *)",
                );
            }
            ui.add_space(6.0);
            if ui
                .add_enabled(valid, Button::new("Crear proyecto"))
                .clicked()
            {
                action = Some(ManagerAction::Create {
                    parent: self.parent.clone(),
                    name: self.name.clone(),
                });
            }
        });
        action
    }

    fn open_project_ui(&mut self, ui: &mut Ui) -> Option<ManagerAction> {
        let mut action = None;
        let mut forget = None;
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.heading("Abrir");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Abrir proyecto…").clicked() {
                        action = Some(ManagerAction::Browse);
                    }
                });
            });
            ui.add_space(6.0);
            ui.label("Recientes");
            if self.recent.paths.is_empty() {
                ui.weak("Todavía no hay proyectos recientes.");
            }
            ScrollArea::vertical()
                .id_salt("project_manager_recent")
                .max_height(360.0)
                .show(ui, |ui| {
                    for path in &self.recent.paths {
                        let exists = path.is_file();
                        let name = path
                            .file_stem()
                            .map_or_else(|| "?".to_owned(), |s| s.to_string_lossy().into_owned());
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(exists, Button::new(RichText::new(&name).strong()))
                                .on_hover_text(path.display().to_string())
                                .clicked()
                            {
                                action = Some(ManagerAction::Open(path.clone()));
                            }
                            let dir = path.parent().unwrap_or(path);
                            if exists {
                                ui.weak(dir.display().to_string());
                            } else {
                                ui.weak(format!("{} (no existe)", dir.display()));
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .small_button("Quitar")
                                    .on_hover_text("Quitar de recientes")
                                    .clicked()
                                {
                                    forget = Some(path.clone());
                                }
                            });
                        });
                    }
                });
        });
        if let Some(path) = forget {
            self.forget(&path);
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(
        ctx: &egui::Context,
        m: &mut ProjectManager,
        events: Vec<egui::Event>,
    ) -> Option<ManagerAction> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            events,
            ..Default::default()
        };
        let mut action = None;
        ctx.run_ui(input, |ui| action = m.ui_in(ui))
            .drop_without_applying_deltas();
        action
    }

    #[test]
    fn draws_without_panic_and_lists_recent() {
        let ctx = egui::Context::default();
        let mut m = ProjectManager::new(None);
        m.remember(Path::new("no/existe/Juego.oeproj"));
        assert_eq!(m.recent().paths.len(), 1);
        for _ in 0..2 {
            assert_eq!(frame(&ctx, &mut m, Vec::new()), None);
        }
        m.forget(Path::new("no/existe/Juego.oeproj"));
        assert_eq!(m.recent().paths.len(), 0);
    }

    #[test]
    fn invalid_name_disables_create() {
        let ctx = egui::Context::default();
        let mut m = ProjectManager::new(None);
        m.name = "mal/nombre".to_owned();
        assert!(!is_valid_name(&m.name));
        assert_eq!(frame(&ctx, &mut m, Vec::new()), None);
    }
}
