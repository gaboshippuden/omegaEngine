//! Tests de `#[derive(Reflect)]`.

use omega_core::math::Vec3;
use omega_reflect::{
    RangeMeta, Reflect, ReflectError, ReflectRef, Struct, TypeKind, TypeRegistry, Typed,
};

#[derive(Reflect, Clone, Debug, PartialEq, Default)]
struct Inner {
    a: i32,
    #[reflect(range = -10..10)]
    b: f64,
}

#[derive(Reflect, Clone, Debug, PartialEq, Default)]
struct Settings {
    #[reflect(range = 0.0..1.0, step = 0.1, tooltip = "Volumen general")]
    volume: f32,
    #[reflect(range = -5.5..=2)]
    #[reflect(read_only)]
    offset: f64,
    #[reflect(hidden, tooltip = "interno")]
    seed: u64,
    #[reflect(skip)]
    cache: Vec<u8>,
    name: String,
    inner: Inner,
    position: Vec3,
}

#[derive(Reflect, Clone, Debug, PartialEq, Default)]
struct Marker;

#[derive(Reflect, Clone, Debug, PartialEq, Default)]
struct Other {
    volume: f32,
}

fn sample() -> Settings {
    Settings {
        volume: 0.5,
        offset: -1.0,
        seed: 42,
        cache: vec![1, 2, 3],
        name: "a".into(),
        inner: Inner { a: 7, b: 2.5 },
        position: Vec3::new(1.0, 2.0, 3.0),
    }
}

#[test]
fn static_info_names_and_metadata() {
    let info = Settings::static_info();
    assert_eq!(info.type_name, "derive::Settings");
    assert_eq!(info.short_name, "Settings");
    assert!(matches!(info.kind, TypeKind::Struct(_)));

    let names: Vec<_> = info.fields().iter().map(|f| f.name).collect();
    assert_eq!(
        names,
        ["volume", "offset", "seed", "name", "inner", "position"]
    );

    let volume = &info.fields()[0].meta;
    assert_eq!(volume.range, Some(RangeMeta { min: 0.0, max: 1.0 }));
    assert_eq!(volume.step, Some(0.1));
    assert_eq!(volume.tooltip, Some("Volumen general"));
    assert!(!volume.read_only && !volume.hidden);

    let offset = &info.fields()[1].meta;
    assert_eq!(
        offset.range,
        Some(RangeMeta {
            min: -5.5,
            max: 2.0
        })
    );
    assert!(offset.read_only);
    assert!(!offset.hidden);

    let seed = &info.fields()[2].meta;
    assert!(seed.hidden);
    assert_eq!(seed.tooltip, Some("interno"));
    assert_eq!(seed.range, None);

    assert_eq!(info.fields()[0].type_name, "f32");
    assert_eq!(info.fields()[4].type_name, "Inner");

    let inner_b = &Inner::static_info().fields()[1].meta;
    assert_eq!(
        inner_b.range,
        Some(RangeMeta {
            min: -10.0,
            max: 10.0
        })
    );
}

#[test]
fn field_access_by_name() {
    let mut s = sample();
    assert_eq!(s.field_count(), 6);
    let r: &mut dyn Reflect = &mut s;
    assert_eq!(
        r.field("volume").and_then(|f| f.downcast_ref::<f32>()),
        Some(&0.5)
    );
    assert!(r.field("cache").is_none(), "skip no se expone");
    assert!(r.field("nope").is_none());

    if let Some(v) = r.field_mut("name").and_then(|f| f.downcast_mut::<String>()) {
        v.push('b');
    }
    if let Some(a) = r
        .field_mut("inner")
        .and_then(|f| f.field_mut("a"))
        .and_then(|f| f.downcast_mut::<i32>())
    {
        *a = 99;
    }
    assert_eq!(s.name, "ab");
    assert_eq!(s.inner.a, 99);
}

#[test]
fn clone_value_and_apply_roundtrip() {
    let original = sample();
    let snapshot = original.clone_value();
    assert_eq!(snapshot.downcast_ref::<Settings>(), Some(&original));

    let mut edited = Settings {
        cache: vec![9],
        ..Settings::default()
    };
    assert_eq!(edited.apply(snapshot.as_ref()), Ok(()));
    assert_eq!(edited.volume, original.volume);
    assert_eq!(edited.inner, original.inner);
    assert_eq!(edited.position, original.position);
    assert_eq!(edited.name, original.name);
    // `skip`: apply no lo toca.
    assert_eq!(edited.cache, vec![9]);
}

#[test]
fn apply_type_mismatch() {
    let mut s = sample();
    let err = s.apply(&Other { volume: 1.0 });
    assert_eq!(
        err,
        Err(ReflectError::TypeMismatch {
            expected: "derive::Settings",
            found: "derive::Other",
        })
    );
    assert!(matches!(
        s.apply(&1.0_f32),
        Err(ReflectError::TypeMismatch { .. })
    ));
}

#[test]
fn nested_struct_view() {
    let s = sample();
    let r: &dyn Reflect = &s;
    let Some(inner) = r.field("inner") else {
        panic!("falta inner");
    };
    assert!(matches!(inner.reflect_ref(), ReflectRef::Struct(_)));
    assert_eq!(
        inner.field("b").and_then(|f| f.downcast_ref::<f64>()),
        Some(&2.5)
    );
    assert_eq!(
        r.field("position")
            .and_then(|p| p.field("z"))
            .and_then(|z| z.downcast_ref::<f32>()),
        Some(&3.0)
    );
}

#[test]
fn unit_struct() {
    let m = Marker;
    let info = Marker::static_info();
    assert_eq!(info.type_name, "derive::Marker");
    assert!(info.fields().is_empty());
    assert_eq!(m.field_count(), 0);
    assert!(m.field_at(0).is_none());
    let mut n = Marker;
    assert_eq!(n.apply(m.clone_value().as_ref()), Ok(()));
}

#[test]
fn registry_roundtrip() {
    let mut registry = TypeRegistry::new();
    registry.register::<Settings>();
    registry.register::<Marker>();
    registry.register::<Vec3>();
    assert_eq!(registry.len(), 3);

    let names: Vec<_> = registry.iter().map(|r| r.info.type_name).collect();
    assert_eq!(names, ["derive::Marker", "derive::Settings", "glam::Vec3"]);

    let value = registry.default_value("derive::Settings");
    let Ok(value) = value else {
        panic!("Settings registrado");
    };
    assert_eq!(value.downcast_ref::<Settings>(), Some(&Settings::default()));
    assert!(matches!(
        registry.default_value("derive::Nope"),
        Err(ReflectError::NotRegistered(_))
    ));
}

mod nested_module {
    use omega_reflect::Reflect;

    #[derive(Reflect, Clone, Default)]
    pub struct Deep {
        pub x: i64,
    }
}

#[test]
fn type_name_includes_module_path() {
    assert_eq!(
        nested_module::Deep::static_info().type_name,
        "derive::nested_module::Deep"
    );
}
