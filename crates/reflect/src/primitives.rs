//! `Reflect` para primitivos y `String`.

use std::any::Any;

use crate::{
    PrimitiveKind, PrimitiveMut, PrimitiveRef, Reflect, ReflectError, ReflectMut, ReflectRef,
    TypeInfo, TypeKind, Typed,
};

macro_rules! primitive {
    ($t:ty, $kind:ident, $name:literal, |$s:ident| $clone:expr) => {
        impl Typed for $t {
            fn static_info() -> &'static TypeInfo {
                static INFO: TypeInfo = TypeInfo {
                    type_name: $name,
                    short_name: $name,
                    kind: TypeKind::Primitive(PrimitiveKind::$kind),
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
                ReflectRef::Primitive(PrimitiveRef::$kind(self))
            }
            fn reflect_mut(&mut self) -> ReflectMut<'_> {
                ReflectMut::Primitive(PrimitiveMut::$kind(self))
            }
            fn clone_value(&self) -> Box<dyn Reflect> {
                let $s = self;
                Box::new($clone)
            }
            fn apply(&mut self, value: &dyn Reflect) -> Result<(), ReflectError> {
                let Some(v) = value.as_any().downcast_ref::<Self>() else {
                    return Err(ReflectError::TypeMismatch {
                        expected: $name,
                        found: value.type_info().type_name,
                    });
                };
                let $s = v;
                *self = $clone;
                Ok(())
            }
        }
    };
}

primitive!(bool, Bool, "bool", |s| *s);
primitive!(i32, I32, "i32", |s| *s);
primitive!(i64, I64, "i64", |s| *s);
primitive!(u32, U32, "u32", |s| *s);
primitive!(u64, U64, "u64", |s| *s);
primitive!(usize, Usize, "usize", |s| *s);
primitive!(f32, F32, "f32", |s| *s);
primitive!(f64, F64, "f64", |s| *s);
primitive!(String, String, "String", |s| s.clone());

#[cfg(test)]
mod tests {
    use crate::{PrimitiveMut, Reflect, ReflectError, ReflectMut};

    #[test]
    fn apply_and_clone_roundtrip() {
        let mut a = 1.5_f32;
        let b: Box<dyn Reflect> = 4.0_f32.clone_value();
        assert!(a.apply(b.as_ref()).is_ok());
        assert!((a - 4.0).abs() < f32::EPSILON);
    }

    #[test]
    fn apply_mismatch_errors() {
        let mut a = 1_i32;
        let err = a.apply(&2.0_f64);
        assert_eq!(
            err,
            Err(ReflectError::TypeMismatch {
                expected: "i32",
                found: "f64"
            })
        );
    }

    #[test]
    fn reflect_mut_edits_in_place() {
        let mut s = String::from("a");
        if let ReflectMut::Primitive(PrimitiveMut::String(v)) = s.reflect_mut() {
            v.push('b');
        }
        assert_eq!(s, "ab");
        let r: &dyn Reflect = &s;
        assert_eq!(r.downcast_ref::<String>().map(String::as_str), Some("ab"));
    }
}
