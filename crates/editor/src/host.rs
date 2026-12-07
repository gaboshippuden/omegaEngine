//! Contrato entre el shell del editor (áreas, barras) y lo que depende de GPU (viewport).

use serde::{Deserialize, Serialize};

/// Identificador estable de un área. Se persiste en `editor_layout.ron`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AreaId(pub u64);

/// Datos del frame que muestra la barra de estado.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameStats {
    pub fps: f32,
    pub frame_ms: f32,
    pub seed: u64,
}

/// Lo que el shell necesita del exterior para pintar editores que usan GPU.
pub trait EditorHost {
    /// Pinta el Viewport 3D del área `area` ocupando todo el espacio disponible de `ui`
    /// y procesa el input de cámara cuando el puntero está sobre él.
    fn viewport_3d(&mut self, ui: &mut egui::Ui, area: AreaId);
}
