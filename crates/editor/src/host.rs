//! Contrato entre el shell del editor (áreas, barras) y lo que depende de GPU (viewport).

use serde::{Deserialize, Serialize};

use crate::area::EditorType;

/// Identificador estable de un área. Se persiste en `editor_layout.ron`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AreaId(pub u64);

/// Datos del frame que muestra la barra de estado.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameStats {
    pub fps: f32,
    pub frame_ms: f32,
    pub seed: u64,
    /// Entidades vivas en el mundo del editor.
    pub entities: usize,
    /// Jobs en cola y en ejecución.
    pub jobs_queued: usize,
    pub jobs_running: usize,
}

/// Lo que el shell necesita del exterior para pintar editores que usan GPU.
pub trait EditorHost {
    /// Pinta el Viewport 3D del área `area` ocupando todo el espacio disponible de `ui`
    /// y procesa el input de cámara cuando el puntero está sobre él.
    fn viewport_3d(&mut self, ui: &mut egui::Ui, area: AreaId);

    /// Pinta el contenido de un editor que no es el viewport (Outliner, Propiedades...).
    /// Devuelve `false` si el host no lo implementa (el shell pinta un placeholder).
    fn editor_area(&mut self, _ui: &mut egui::Ui, _area: AreaId, _editor: EditorType) -> bool {
        false
    }

    /// Entradas propias al principio del menú Archivo (p. ej. mundos). `false` = ninguna.
    fn file_menu(&mut self, _ui: &mut egui::Ui) -> bool {
        false
    }

    /// Contenido del menú Editar. `false` = el shell pinta entradas deshabilitadas.
    fn edit_menu(&mut self, _ui: &mut egui::Ui) -> bool {
        false
    }

    /// Contenido del menú Mundo. `false` = el shell pinta entradas deshabilitadas.
    fn world_menu(&mut self, _ui: &mut egui::Ui) -> bool {
        false
    }
}
