//! Inspector genérico: dibuja y edita cualquier valor [`Reflect`] con egui.
//!
//! - Primitivos: `DragValue` (respeta `range`/`step`), `Slider` si es float con rango cerrado,
//!   `Checkbox` para `bool` y `TextEdit` para `String`.
//! - Structs: rejilla etiqueta/valor; structs anidados en `CollapsingHeader`. Los tipos glam
//!   (`type_name` con prefijo `glam::` y campos numéricos, p. ej. `glam::Vec3`) van en una
//!   sola fila de `DragValue` x/y/z/w.
//! - [`FieldMeta`]: `read_only` deshabilita, `hidden` no se dibuja, `tooltip` va en
//!   `on_hover_text`.
//!
//! # Undo
//! [`InspectResponse`] marca el principio y el fin de una edición para empujar un único
//! comando por gesto. Patrón recomendado para el llamador:
//!
//! 1. Antes de `inspect`, clonar el valor (`frame_before = value.clone_value()`).
//! 2. Si `edit_started`, guardar `pending_before = frame_before`.
//! 3. Si `edit_finished`, empujar un comando con `pending_before` (o `frame_before` si no
//!    había) y `value.clone_value()` como `after`.
//!
//! Arrastres y edición con teclado: `edit_started` al empezar (arrastre o foco),
//! `changed` en cada frame con cambios, `edit_finished` al soltar o perder el foco (solo si
//! hubo cambios). Widgets discretos (checkbox, o un cambio sin gesto en curso):
//! `changed`, `edit_started` y `edit_finished` en el mismo frame.

use std::hash::{DefaultHasher, Hash, Hasher};

use egui::emath::Numeric;
use omega_reflect::{
    FieldInfo, FieldMeta, PrimitiveMut, Reflect, ReflectMut, Struct, TypeInfo, TypeKind,
};

/// Resultado de [`inspect`] para un frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InspectResponse {
    /// El valor cambió en este frame.
    pub changed: bool,
    /// Empezó un gesto de edición (arrastre, foco en texto o cambio discreto).
    pub edit_started: bool,
    /// Terminó un gesto de edición que cambió el valor.
    pub edit_finished: bool,
}

impl InspectResponse {
    fn union(&mut self, other: Self) {
        self.changed |= other.changed;
        self.edit_started |= other.edit_started;
        self.edit_finished |= other.edit_finished;
    }
}

/// Dibuja `value` como editor de propiedades. `id_salt` distingue varios inspectores en la
/// misma `Ui` (p. ej. el `type_name` del componente).
pub fn inspect(ui: &mut egui::Ui, id_salt: impl Hash, value: &mut dyn Reflect) -> InspectResponse {
    let mut hasher = DefaultHasher::new();
    id_salt.hash(&mut hasher);
    let salt = hasher.finish();
    ui.push_id(salt, |ui| {
        let mut out = InspectResponse::default();
        draw_value(ui, value, FieldMeta::DEFAULT, &mut out);
        out
    })
    .inner
}

/// Campos que el inspector dibuja (los no `hidden`), con su índice.
pub fn visible_fields(info: &TypeInfo) -> impl Iterator<Item = (usize, &'static FieldInfo)> {
    info.fields()
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.meta.hidden)
}

/// `true` si el tipo se dibuja como fila de componentes (vectores glam y similares).
#[must_use]
pub fn is_vector_like(info: &TypeInfo) -> bool {
    info.type_name.starts_with("glam::")
        && !info.fields().is_empty()
        && info.fields().iter().all(|f| is_numeric_name(f.type_name))
}

fn is_numeric_name(type_name: &str) -> bool {
    matches!(
        type_name,
        "f32" | "f64" | "i32" | "i64" | "u32" | "u64" | "usize"
    )
}

fn draw_value(
    ui: &mut egui::Ui,
    value: &mut dyn Reflect,
    meta: FieldMeta,
    out: &mut InspectResponse,
) {
    let info = value.type_info();
    match value.reflect_mut() {
        ReflectMut::Primitive(p) => out.union(primitive(ui, p, meta)),
        ReflectMut::Struct(s) if is_vector_like(info) => vector_row(ui, s, meta, out),
        ReflectMut::Struct(s) => struct_grid(ui, s, out),
    }
}

fn struct_grid(ui: &mut egui::Ui, s: &mut dyn Struct, out: &mut InspectResponse) {
    let info = s.type_info();
    egui::Grid::new(info.type_name)
        .num_columns(2)
        .striped(true)
        .show(ui, |ui| {
            for (index, field) in visible_fields(info) {
                let Some(child) = s.field_at_mut(index) else {
                    continue;
                };
                let label = ui.label(field.name);
                if let Some(tip) = field.meta.tooltip {
                    label.on_hover_text(tip);
                }
                ui.push_id(index, |ui| {
                    ui.add_enabled_ui(!field.meta.read_only, |ui| {
                        field_value(ui, child, field.meta, out);
                    });
                });
                ui.end_row();
            }
        });
}

fn field_value(
    ui: &mut egui::Ui,
    value: &mut dyn Reflect,
    meta: FieldMeta,
    out: &mut InspectResponse,
) {
    let info = value.type_info();
    let nested = matches!(info.kind, TypeKind::Struct(_)) && !is_vector_like(info);
    if nested {
        egui::CollapsingHeader::new(info.short_name)
            .id_salt("nested")
            .default_open(true)
            .show(ui, |ui| draw_value(ui, value, meta, out));
    } else {
        draw_value(ui, value, meta, out);
    }
}

fn vector_row(ui: &mut egui::Ui, s: &mut dyn Struct, meta: FieldMeta, out: &mut InspectResponse) {
    let info = s.type_info();
    ui.horizontal(|ui| {
        for (index, field) in info.fields().iter().enumerate() {
            let Some(child) = s.field_at_mut(index) else {
                continue;
            };
            ui.label(field.name);
            ui.push_id(index, |ui| {
                // Los componentes heredan rango/paso/tooltip del campo vector; sin slider.
                let component_meta = FieldMeta {
                    range: None,
                    ..meta
                };
                let mut sub = InspectResponse::default();
                if let ReflectMut::Primitive(p) = child.reflect_mut() {
                    sub = primitive(ui, p, component_meta);
                }
                out.union(sub);
            });
        }
    });
}

fn primitive(ui: &mut egui::Ui, value: PrimitiveMut<'_>, meta: FieldMeta) -> InspectResponse {
    let (response, discrete) = match value {
        PrimitiveMut::Bool(v) => (ui.checkbox(v, ""), true),
        PrimitiveMut::I32(v) => (drag(ui, v, meta), false),
        PrimitiveMut::I64(v) => (drag(ui, v, meta), false),
        PrimitiveMut::U32(v) => (drag(ui, v, meta), false),
        PrimitiveMut::U64(v) => (drag(ui, v, meta), false),
        PrimitiveMut::Usize(v) => (drag(ui, v, meta), false),
        PrimitiveMut::F32(v) => (float(ui, v, meta), false),
        PrimitiveMut::F64(v) => (float(ui, v, meta), false),
        PrimitiveMut::String(v) => (ui.text_edit_singleline(v), false),
    };
    let response = match meta.tooltip {
        Some(tip) => response.on_hover_text(tip),
        None => response,
    };
    track(ui, &response, discrete)
}

fn drag<N: Numeric>(ui: &mut egui::Ui, value: &mut N, meta: FieldMeta) -> egui::Response {
    let mut widget = egui::DragValue::new(value);
    if let Some(range) = meta.range {
        widget = widget.range(N::from_f64(range.min)..=N::from_f64(range.max));
    }
    if let Some(step) = meta.step {
        widget = widget.speed(step);
    }
    ui.add(widget)
}

fn float<N: Numeric>(ui: &mut egui::Ui, value: &mut N, meta: FieldMeta) -> egui::Response {
    match meta.range {
        Some(range) if range.min.is_finite() && range.max.is_finite() && range.min < range.max => {
            let mut slider =
                egui::Slider::new(value, N::from_f64(range.min)..=N::from_f64(range.max));
            if let Some(step) = meta.step {
                slider = slider.step_by(step);
            }
            ui.add(slider)
        }
        _ => drag(ui, value, meta),
    }
}

/// Traduce la respuesta del widget a principio/fin de edición. Guarda en la memoria temporal
/// de egui si el gesto en curso cambió algo, para no emitir `edit_finished` vacíos.
fn track(ui: &egui::Ui, response: &egui::Response, discrete: bool) -> InspectResponse {
    let mut out = InspectResponse {
        changed: response.changed(),
        ..InspectResponse::default()
    };
    if discrete {
        out.edit_started = out.changed;
        out.edit_finished = out.changed;
        return out;
    }
    let dirty_id = response.id.with("omega_inspect_dirty");
    let began = response.drag_started() || response.gained_focus();
    let ended = response.drag_stopped() || response.lost_focus();
    let active = response.dragged() || response.has_focus();
    if began {
        out.edit_started = true;
        ui.data_mut(|d| d.remove::<bool>(dirty_id));
    }
    if ended {
        let dirty = ui.data_mut(|d| d.get_temp::<bool>(dirty_id).unwrap_or(false));
        ui.data_mut(|d| d.remove::<bool>(dirty_id));
        if dirty || out.changed {
            out.edit_started |= !dirty && !began && out.changed;
            out.edit_finished = true;
        }
    } else if out.changed {
        if active {
            ui.data_mut(|d| d.insert_temp(dirty_id, true));
        } else {
            // Cambio sin gesto en curso (p. ej. confirmación con teclado): discreto.
            out.edit_started = true;
            out.edit_finished = true;
        }
    }
    out
}
