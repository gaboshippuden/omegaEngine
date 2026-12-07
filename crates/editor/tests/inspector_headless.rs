//! El inspector se dibuja sin GPU con structs de prueba con `Reflect` manual.

use std::any::Any;

use omega_editor::inspector::{InspectResponse, inspect, is_vector_like, visible_fields};
use omega_reflect::{
    FieldInfo, FieldMeta, RangeMeta, Reflect, ReflectError, ReflectMut, ReflectRef, Struct,
    StructInfo, TypeInfo, TypeKind, Typed, apply_struct,
};

/// `Typed` + `Reflect` + `Struct` a mano para un struct con campos con nombre.
macro_rules! reflect_struct {
    ($ty:ident, $name:literal, [$($field:ident : $fty:ty => $meta:expr),* $(,)?]) => {
        impl Typed for $ty {
            fn static_info() -> &'static TypeInfo {
                static FIELDS: &[FieldInfo] = &[$(FieldInfo {
                    name: stringify!($field),
                    type_name: stringify!($fty),
                    meta: $meta,
                }),*];
                static INFO: TypeInfo = TypeInfo {
                    type_name: $name,
                    short_name: stringify!($ty),
                    kind: TypeKind::Struct(StructInfo { fields: FIELDS }),
                };
                &INFO
            }
        }

        impl Reflect for $ty {
            fn type_info(&self) -> &'static TypeInfo {
                <Self as Typed>::static_info()
            }
            fn as_any(&self) -> &dyn Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn Any {
                self
            }
            fn as_reflect(&self) -> &dyn Reflect {
                self
            }
            fn as_reflect_mut(&mut self) -> &mut dyn Reflect {
                self
            }
            fn reflect_ref(&self) -> ReflectRef<'_> {
                ReflectRef::Struct(self)
            }
            fn reflect_mut(&mut self) -> ReflectMut<'_> {
                ReflectMut::Struct(self)
            }
            fn clone_value(&self) -> Box<dyn Reflect> {
                Box::new(self.clone())
            }
            fn apply(&mut self, value: &dyn Reflect) -> Result<(), ReflectError> {
                apply_struct(self, value)
            }
        }

        impl Struct for $ty {
            fn field_count(&self) -> usize {
                [$(stringify!($field)),*].len()
            }
            fn field_at(&self, index: usize) -> Option<&dyn Reflect> {
                [$(&self.$field as &dyn Reflect),*].get(index).copied()
            }
            fn field_at_mut(&mut self, index: usize) -> Option<&mut dyn Reflect> {
                [$(&mut self.$field as &mut dyn Reflect),*].into_iter().nth(index)
            }
        }
    };
}

const fn meta() -> FieldMeta {
    FieldMeta::DEFAULT
}

#[derive(Clone, Default, Debug, PartialEq)]
struct FakeVec3 {
    x: f32,
    y: f32,
    z: f32,
}
reflect_struct!(FakeVec3, "glam::Vec3", [x: f32 => meta(), y: f32 => meta(), z: f32 => meta()]);

#[derive(Clone, Default, Debug, PartialEq)]
struct Inner {
    ratio: f64,
    on: bool,
}
reflect_struct!(Inner, "test::Inner", [
    ratio: f64 => FieldMeta { range: Some(RangeMeta { min: 0.0, max: 1.0 }), ..FieldMeta::DEFAULT },
    on: bool => meta(),
]);

#[derive(Clone, Default, Debug, PartialEq)]
struct Props {
    speed: f32,
    count: i32,
    big: u64,
    index: usize,
    locked: bool,
    label: String,
    secret: String,
    inner: Inner,
    pos: FakeVec3,
}
reflect_struct!(Props, "test::Props", [
    speed: f32 => FieldMeta {
        range: Some(RangeMeta { min: 0.0, max: 10.0 }),
        step: Some(0.5),
        tooltip: Some("Velocidad"),
        ..FieldMeta::DEFAULT
    },
    count: i32 => FieldMeta { range: Some(RangeMeta { min: -5.0, max: 5.0 }), ..FieldMeta::DEFAULT },
    big: u64 => meta(),
    index: usize => meta(),
    locked: bool => FieldMeta { read_only: true, ..FieldMeta::DEFAULT },
    label: String => meta(),
    secret: String => FieldMeta { hidden: true, ..FieldMeta::DEFAULT },
    inner: Inner => meta(),
    pos: FakeVec3 => meta(),
]);

#[derive(Clone, Default, Debug, PartialEq)]
struct OneBool {
    flag: bool,
}
reflect_struct!(OneBool, "test::OneBool", [flag: bool => meta()]);

#[derive(Clone, Default, Debug, PartialEq)]
struct LockedBool {
    flag: bool,
}
reflect_struct!(LockedBool, "test::LockedBool", [
    flag: bool => FieldMeta { read_only: true, ..FieldMeta::DEFAULT },
]);

fn input(events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
        )),
        events,
        ..Default::default()
    }
}

/// Un frame; devuelve la respuesta del inspector y la esquina donde empezó a dibujar.
fn frame(
    ctx: &egui::Context,
    value: &mut dyn Reflect,
    events: Vec<egui::Event>,
) -> (InspectResponse, egui::Pos2) {
    let mut out = InspectResponse::default();
    let mut origin = egui::Pos2::ZERO;
    ctx.run_ui(input(events), |ui| {
        origin = ui.cursor().min;
        out = inspect(ui, "test", value);
    })
    .drop_without_applying_deltas();
    (out, origin)
}

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Clic completo en `pos` (dos frames); une las respuestas.
fn click(ctx: &egui::Context, value: &mut dyn Reflect, pos: egui::Pos2) -> InspectResponse {
    let (a, _) = frame(
        ctx,
        value,
        vec![egui::Event::PointerMoved(pos), button(pos, true)],
    );
    let (b, _) = frame(ctx, value, vec![button(pos, false)]);
    InspectResponse {
        changed: a.changed || b.changed,
        edit_started: a.edit_started || b.edit_started,
        edit_finished: a.edit_finished || b.edit_finished,
    }
}

#[test]
fn draws_full_struct_without_panic_and_without_changes() {
    let ctx = egui::Context::default();
    let mut props = Props {
        speed: 2.5,
        label: "hola".into(),
        secret: "oculto".into(),
        ..Props::default()
    };
    let original = props.clone();
    for _ in 0..3 {
        let (out, _) = frame(&ctx, &mut props, Vec::new());
        assert_eq!(out, InspectResponse::default());
    }
    assert_eq!(props, original);
}

#[test]
fn primitives_and_vectors_at_root() {
    let ctx = egui::Context::default();
    let mut v = FakeVec3 {
        x: 1.0,
        y: 2.0,
        z: 3.0,
    };
    let mut s = String::from("x");
    let mut n = 3_i64;
    for _ in 0..2 {
        frame(&ctx, &mut v, Vec::new());
        frame(&ctx, &mut s, Vec::new());
        frame(&ctx, &mut n, Vec::new());
    }
    assert!(is_vector_like(FakeVec3::static_info()));
    assert!(!is_vector_like(Props::static_info()));
    assert!(!is_vector_like(Inner::static_info()));
}

#[test]
fn hidden_fields_are_skipped() {
    let names: Vec<&str> = visible_fields(Props::static_info())
        .map(|(_, f)| f.name)
        .collect();
    assert!(!names.contains(&"secret"));
    assert_eq!(names.len(), Props::static_info().fields().len() - 1);
    // El índice conserva la posición real del campo (para `field_at_mut`).
    let (index, _) = visible_fields(Props::static_info())
        .find(|(_, f)| f.name == "inner")
        .expect("inner visible");
    assert_eq!(index, 7);
}

/// Recorre la primera fila con clics hasta que algo cambie.
fn scan_click_row(ctx: &egui::Context, value: &mut dyn Reflect) -> Option<InspectResponse> {
    let (_, origin) = frame(ctx, value, Vec::new());
    let y = origin.y + 9.0;
    (0..40_u8).find_map(|i| {
        let pos = egui::pos2(origin.x + 4.0 + 8.0 * f32::from(i), y);
        let out = click(ctx, value, pos);
        out.changed.then_some(out)
    })
}

#[test]
fn checkbox_click_is_one_discrete_edit() {
    let ctx = egui::Context::default();
    let mut value = OneBool::default();
    let out = scan_click_row(&ctx, &mut value).expect("el checkbox cambia con un clic");
    assert!(value.flag);
    assert!(out.edit_started && out.edit_finished);
}

#[test]
fn read_only_field_cannot_be_edited() {
    let ctx = egui::Context::default();
    let mut value = LockedBool::default();
    assert!(scan_click_row(&ctx, &mut value).is_none());
    assert!(!value.flag);
}

#[test]
fn drag_reports_start_changes_and_single_finish() {
    let ctx = egui::Context::default();
    let mut value = 1.0_f32;
    let (_, origin) = frame(&ctx, &mut value, Vec::new());
    let start = origin + egui::vec2(10.0, 9.0);
    let mut frames = Vec::new();
    frames.push(
        frame(
            &ctx,
            &mut value,
            vec![egui::Event::PointerMoved(start), button(start, true)],
        )
        .0,
    );
    for dx in [10.0, 20.0, 30.0, 40.0] {
        let p = start + egui::vec2(dx, 0.0);
        frames.push(frame(&ctx, &mut value, vec![egui::Event::PointerMoved(p)]).0);
    }
    let end = start + egui::vec2(40.0, 0.0);
    frames.push(frame(&ctx, &mut value, vec![button(end, false)]).0);
    frames.push(frame(&ctx, &mut value, Vec::new()).0);

    assert!(value > 1.0, "el arrastre debe aumentar el valor: {value}");
    assert_eq!(frames.iter().filter(|f| f.edit_started).count(), 1);
    assert_eq!(frames.iter().filter(|f| f.edit_finished).count(), 1);
    assert!(frames.iter().any(|f| f.changed));
    let started = frames.iter().position(|f| f.edit_started);
    let finished = frames.iter().position(|f| f.edit_finished);
    assert!(started < finished);
}
