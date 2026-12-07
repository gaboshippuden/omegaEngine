//! `Reflect` para tipos de otros crates: vectores de `glam` y `omega_core::coords::WorldPos`.
//!
//! Se exponen como [`Struct`] con sus campos públicos (`x`, `y`, `z`, `w`...), para que el
//! inspector, la serialización y el undo los traten igual que un struct derivado.

use std::any::Any;

use omega_core::coords::WorldPos;
use omega_core::math::{I64Vec3, IVec3, Quat, Vec2, Vec3, Vec4};

use crate::{
    FieldInfo, FieldMeta, Reflect, ReflectError, ReflectMut, ReflectRef, Struct, StructInfo,
    TypeInfo, TypeKind, Typed,
};

macro_rules! external_struct {
    ($t:ty, $name:literal, $short:literal, [$($index:literal => $field:ident : $fty:literal),* $(,)?]) => {
        impl Typed for $t {
            fn static_info() -> &'static TypeInfo {
                static FIELDS: &[FieldInfo] = &[$(FieldInfo {
                    name: stringify!($field),
                    type_name: $fty,
                    meta: FieldMeta::DEFAULT,
                }),*];
                static INFO: TypeInfo = TypeInfo {
                    type_name: $name,
                    short_name: $short,
                    kind: TypeKind::Struct(StructInfo { fields: FIELDS }),
                };
                &INFO
            }
        }

        impl Reflect for $t {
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
                Box::new(*self)
            }
            fn apply(&mut self, value: &dyn Reflect) -> Result<(), ReflectError> {
                crate::apply_struct(self, value)
            }
        }

        impl Struct for $t {
            fn field_count(&self) -> usize {
                <Self as Typed>::static_info().fields().len()
            }
            fn field_at(&self, index: usize) -> Option<&dyn Reflect> {
                match index {
                    $($index => Some(self.$field.as_reflect()),)*
                    _ => None,
                }
            }
            fn field_at_mut(&mut self, index: usize) -> Option<&mut dyn Reflect> {
                match index {
                    $($index => Some(self.$field.as_reflect_mut()),)*
                    _ => None,
                }
            }
        }
    };
}

external_struct!(Vec2, "glam::Vec2", "Vec2", [0 => x: "f32", 1 => y: "f32"]);
external_struct!(Vec3, "glam::Vec3", "Vec3", [0 => x: "f32", 1 => y: "f32", 2 => z: "f32"]);
external_struct!(
    Vec4,
    "glam::Vec4",
    "Vec4",
    [0 => x: "f32", 1 => y: "f32", 2 => z: "f32", 3 => w: "f32"]
);
external_struct!(
    Quat,
    "glam::Quat",
    "Quat",
    [0 => x: "f32", 1 => y: "f32", 2 => z: "f32", 3 => w: "f32"]
);
external_struct!(IVec3, "glam::IVec3", "IVec3", [0 => x: "i32", 1 => y: "i32", 2 => z: "i32"]);
external_struct!(
    I64Vec3,
    "glam::I64Vec3",
    "I64Vec3",
    [0 => x: "i64", 1 => y: "i64", 2 => z: "i64"]
);
external_struct!(
    WorldPos,
    "omega_core::coords::WorldPos",
    "WorldPos",
    [0 => sector: "I64Vec3", 1 => local: "Vec3"]
);

#[cfg(test)]
mod tests {
    use omega_core::coords::WorldPos;
    use omega_core::math::{I64Vec3, Quat, Vec3, Vec4};

    use crate::{Reflect, ReflectError, Typed};

    #[test]
    fn vec3_fields_and_apply() {
        let mut v = Vec3::new(1.0, 2.0, 3.0);
        let info = Vec3::static_info();
        assert_eq!(info.type_name, "glam::Vec3");
        assert_eq!(info.short_name, "Vec3");
        let names: Vec<_> = info.fields().iter().map(|f| f.name).collect();
        assert_eq!(names, ["x", "y", "z"]);

        let r: &mut dyn Reflect = &mut v;
        assert_eq!(
            r.field("y").and_then(|f| f.downcast_ref::<f32>()),
            Some(&2.0)
        );
        if let Some(z) = r.field_mut("z").and_then(|f| f.downcast_mut::<f32>()) {
            *z = 9.0;
        }
        assert_eq!(v, Vec3::new(1.0, 2.0, 9.0));

        let snapshot = Vec3::splat(5.0).clone_value();
        assert_eq!(v.apply(snapshot.as_ref()), Ok(()));
        assert_eq!(v, Vec3::splat(5.0));
        assert!(matches!(
            v.apply(&Vec4::ZERO),
            Err(ReflectError::TypeMismatch { .. })
        ));
    }

    #[test]
    fn quat_has_xyzw() {
        let q = Quat::from_xyzw(0.0, 0.0, 0.0, 1.0);
        let r: &dyn Reflect = &q;
        assert_eq!(
            r.field("w").and_then(|f| f.downcast_ref::<f32>()),
            Some(&1.0)
        );
        assert_eq!(Quat::static_info().fields().len(), 4);
    }

    #[test]
    fn world_pos_nested_apply() {
        let mut p = WorldPos::default();
        let src = WorldPos::new(I64Vec3::new(1, -2, 3), Vec3::new(4.0, 5.0, 6.0));
        assert_eq!(p.apply(&src), Ok(()));
        assert_eq!(p, src);
        let r: &dyn Reflect = &p;
        let sector = r.field("sector");
        assert_eq!(
            sector
                .and_then(|s| s.field("y"))
                .and_then(|y| y.downcast_ref::<i64>()),
            Some(&-2)
        );
        assert_eq!(
            WorldPos::static_info().type_name,
            "omega_core::coords::WorldPos"
        );
    }
}
