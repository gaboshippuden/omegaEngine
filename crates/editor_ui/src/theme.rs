//! Tema del editor: oscuro tipo Blender 4.x, configurable en RON.
//!
//! Se carga de `assets/editor/theme.ron`; si falta o no es válido se usa el tema por defecto
//! (con un aviso en el log, sin pánico). Los campos ausentes toman el valor por defecto.

use std::path::Path;

use egui::{Color32, CornerRadius, FontId, Stroke, TextStyle};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Color sRGB de 8 bits por canal, `(r, g, b)` en RON.
pub type Rgb = [u8; 3];

/// Ruta por defecto del tema, relativa al directorio de trabajo.
pub const DEFAULT_THEME_PATH: &str = "assets/editor/theme.ron";

/// Errores al cargar un tema.
#[derive(Debug, Error)]
pub enum ThemeError {
    #[error("no se pudo leer el tema: {0}")]
    Io(#[from] std::io::Error),
    #[error("tema RON inválido: {0}")]
    Parse(#[from] ron::error::SpannedError),
}

/// Colores y medidas del editor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Theme {
    /// Fondo entre áreas y de campos de texto (Blender: `#1d1d1d`).
    pub window_bg: Rgb,
    /// Fondo de paneles y áreas (Blender: `#303030`).
    pub panel_bg: Rgb,
    /// Fondo de cabeceras de área y barras (algo más claro que los paneles).
    pub header_bg: Rgb,
    /// Fondo de menús, popups y ventanas flotantes.
    pub popup_bg: Rgb,
    /// Fondo del viewport 3D.
    pub viewport_bg: Rgb,
    /// Botones y widgets en reposo (Blender: `#545454`).
    pub widget_bg: Rgb,
    /// Widgets con el puntero encima.
    pub widget_hover: Rgb,
    /// Bordes de widgets y separadores.
    pub border: Rgb,
    /// Texto normal.
    pub text: Rgb,
    /// Texto secundario.
    pub text_weak: Rgb,
    /// Acento: selección, widget activo (Blender: `#4772b3`).
    pub accent: Rgb,
    pub warning: Rgb,
    pub error: Rgb,
    /// Radio de las esquinas en puntos.
    pub corner_radius: u8,
    /// Tamaño de letra base en puntos.
    pub font_size: f32,
    /// Separación entre widgets `(x, y)` en puntos.
    pub item_spacing: [f32; 2],
    /// Relleno interior de botones `(x, y)` en puntos.
    pub button_padding: [f32; 2],
    /// Alto mínimo de widgets interactivos en puntos.
    pub interact_height: f32,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            window_bg: [29, 29, 29],
            panel_bg: [48, 48, 48],
            header_bg: [61, 61, 61],
            popup_bg: [24, 24, 24],
            viewport_bg: [57, 57, 57],
            widget_bg: [84, 84, 84],
            widget_hover: [101, 101, 101],
            border: [36, 36, 36],
            text: [230, 230, 230],
            text_weak: [160, 160, 160],
            accent: [71, 114, 179],
            warning: [230, 160, 50],
            error: [220, 70, 70],
            corner_radius: 4,
            font_size: 13.0,
            item_spacing: [6.0, 4.0],
            button_padding: [6.0, 2.0],
            interact_height: 20.0,
        }
    }
}

impl Theme {
    /// Parsea un tema desde texto RON.
    ///
    /// # Errors
    /// [`ThemeError::Parse`] si el texto no es un tema válido.
    pub fn from_ron_str(text: &str) -> Result<Self, ThemeError> {
        Ok(ron::from_str(text)?)
    }

    /// Lee un tema desde `path`.
    ///
    /// # Errors
    /// [`ThemeError::Io`] si no se puede leer y [`ThemeError::Parse`] si no es válido.
    pub fn from_file(path: &Path) -> Result<Self, ThemeError> {
        Self::from_ron_str(&std::fs::read_to_string(path)?)
    }

    /// Lee un tema desde `path`; si falla, avisa en el log y devuelve el tema por defecto.
    #[must_use]
    pub fn load_or_default(path: &Path) -> Self {
        match Self::from_file(path) {
            Ok(theme) => {
                tracing::info!(path = %path.display(), "tema del editor cargado");
                theme
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "usando el tema por defecto");
                Self::default()
            }
        }
    }

    /// Serializa el tema a RON legible.
    ///
    /// # Errors
    /// Solo si `ron` falla al serializar (no debería con este tipo).
    pub fn to_ron_string(&self) -> Result<String, ron::Error> {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
    }

    /// Color de fondo del viewport en lineal `[r, g, b]` (`0..=1`), listo para `wgpu::Color`.
    #[must_use]
    pub fn viewport_bg_linear(&self) -> [f32; 3] {
        self.viewport_bg.map(srgb_to_linear)
    }

    /// Aplica el tema al contexto de egui (fuerza el modo oscuro).
    pub fn apply(&self, ctx: &egui::Context) {
        ctx.set_theme(egui::Theme::Dark);
        let visuals = self.visuals();
        let spacing = self;
        ctx.style_mut_of(egui::Theme::Dark, |style| {
            style.visuals = visuals;
            style.spacing.item_spacing = spacing.item_spacing.into();
            style.spacing.button_padding = spacing.button_padding.into();
            style.spacing.interact_size.y = spacing.interact_height;
            let size = spacing.font_size;
            let sizes = [
                (TextStyle::Small, size - 3.0),
                (TextStyle::Body, size),
                (TextStyle::Button, size),
                (TextStyle::Monospace, size - 1.0),
                (TextStyle::Heading, size + 5.0),
            ];
            for (text_style, px) in sizes {
                let family = if text_style == TextStyle::Monospace {
                    egui::FontFamily::Monospace
                } else {
                    egui::FontFamily::Proportional
                };
                style
                    .text_styles
                    .insert(text_style, FontId::new(px.max(6.0), family));
            }
        });
    }

    /// `egui::Visuals` equivalentes al tema.
    #[must_use]
    pub fn visuals(&self) -> egui::Visuals {
        let c = |rgb: Rgb| Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
        let radius = CornerRadius::same(self.corner_radius);
        let border = Stroke::new(1.0, c(self.border));
        let text = c(self.text);
        let accent = c(self.accent);

        let mut v = egui::Visuals::dark();
        v.override_text_color = None;
        v.weak_text_color = Some(c(self.text_weak));
        v.hyperlink_color = accent;
        v.faint_bg_color = c(self.header_bg);
        v.extreme_bg_color = c(self.window_bg);
        v.warn_fg_color = c(self.warning);
        v.error_fg_color = c(self.error);
        v.panel_fill = c(self.panel_bg);
        v.window_fill = c(self.popup_bg);
        v.window_stroke = border;
        v.window_corner_radius = radius;
        v.menu_corner_radius = radius;
        v.selection.bg_fill = accent;
        v.selection.stroke = Stroke::new(1.0, text);

        let w = &mut v.widgets;
        w.noninteractive.bg_fill = c(self.panel_bg);
        w.noninteractive.weak_bg_fill = c(self.panel_bg);
        w.noninteractive.bg_stroke = border;
        w.noninteractive.fg_stroke = Stroke::new(1.0, c(self.text_weak));
        w.noninteractive.corner_radius = radius;

        w.inactive.bg_fill = c(self.widget_bg);
        w.inactive.weak_bg_fill = c(self.widget_bg);
        w.inactive.bg_stroke = border;
        w.inactive.fg_stroke = Stroke::new(1.0, text);
        w.inactive.corner_radius = radius;

        w.hovered.bg_fill = c(self.widget_hover);
        w.hovered.weak_bg_fill = c(self.widget_hover);
        w.hovered.bg_stroke = Stroke::new(1.0, c(self.widget_hover));
        w.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        w.hovered.corner_radius = radius;
        w.hovered.expansion = 0.0;

        w.active.bg_fill = accent;
        w.active.weak_bg_fill = accent;
        w.active.bg_stroke = Stroke::new(1.0, accent);
        w.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        w.active.corner_radius = radius;
        w.active.expansion = 0.0;

        w.open.bg_fill = c(self.header_bg);
        w.open.weak_bg_fill = c(self.header_bg);
        w.open.bg_stroke = border;
        w.open.fg_stroke = Stroke::new(1.0, text);
        w.open.corner_radius = radius;
        v
    }
}

/// sRGB 8 bits a lineal `0..=1`.
#[must_use]
pub fn srgb_to_linear(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_roundtrips_through_ron() {
        let theme = Theme::default();
        let text = theme.to_ron_string().expect("serializa");
        let back = Theme::from_ron_str(&text).expect("parsea");
        assert_eq!(theme, back);
    }

    #[test]
    fn missing_fields_take_defaults() {
        let theme = Theme::from_ron_str("(accent: (255, 0, 0))").expect("parsea parcial");
        assert_eq!(theme.accent, [255, 0, 0]);
        assert_eq!(theme.panel_bg, Theme::default().panel_bg);
    }

    #[test]
    fn invalid_text_is_an_error() {
        assert!(Theme::from_ron_str("(accent: \"azul\")").is_err());
        assert!(Theme::from_ron_str("(no_such_field: 1)").is_err());
    }

    #[test]
    fn missing_file_falls_back_to_default() {
        let theme = Theme::load_or_default(Path::new("does/not/exist/theme.ron"));
        assert_eq!(theme, Theme::default());
    }

    #[test]
    fn shipped_theme_file_is_valid() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/editor/theme.ron");
        Theme::from_file(&path).expect("assets/editor/theme.ron válido");
    }

    #[test]
    fn apply_sets_blender_like_colors() {
        let ctx = egui::Context::default();
        let theme = Theme::default();
        theme.apply(&ctx);
        let style = ctx.style_of(egui::Theme::Dark);
        assert_eq!(style.visuals.panel_fill, Color32::from_rgb(48, 48, 48));
        assert_eq!(
            style.visuals.selection.bg_fill,
            Color32::from_rgb(71, 114, 179)
        );
    }

    #[test]
    fn srgb_to_linear_endpoints() {
        assert!(srgb_to_linear(0).abs() < 1e-6);
        assert!((srgb_to_linear(255) - 1.0).abs() < 1e-6);
    }
}
