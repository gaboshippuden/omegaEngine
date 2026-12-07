//! Reflexión propia (campos, tipos, rangos, metadatos) para editor, serialización y undo.
//!
//! Contrato M2 (ver `docs/m2-contract.md`). Piezas:
//! - [`Reflect`]: acceso dinámico a un valor (tipo, campos, clonado, `apply`).
//! - [`Typed`]: `TypeInfo` estático sin instancia (lo usa el registro).
//! - [`Struct`]: structs con campos con nombre (lo genera `#[derive(Reflect)]`).
//! - [`TypeInfo`]/[`FieldInfo`]/[`FieldMeta`]: metadatos estáticos (rangos, tooltip, etc.).
//! - [`TypeRegistry`]: registro determinista (`BTreeMap`) por nombre de tipo.
//!
//! Los tipos que derivan `Reflect` deben implementar `Clone` (`clone_value` lo usa).
//!
//! También hay impls para `glam` (`Vec2`, `Vec3`, `Vec4`, `Quat`, `IVec3`, `I64Vec3`) y para
//! `omega_core::coords::WorldPos`, todos como [`Struct`].

// Permite usar `#[derive(Reflect)]` (que emite rutas `::omega_reflect::...`) dentro del crate.
extern crate self as omega_reflect;

mod error;
mod external;
mod info;
mod primitives;
mod registry;

use std::any::Any;

pub use error::ReflectError;
pub use info::{FieldInfo, FieldMeta, PrimitiveKind, RangeMeta, StructInfo, TypeInfo, TypeKind};
pub use registry::{TypeRegistration, TypeRegistry};

/// `#[derive(Reflect)]`: genera [`Typed`], [`Reflect`] y [`Struct`] (ver `omega_reflect_derive`).
pub use omega_reflect_derive::Reflect;

/// `TypeInfo` estático de un tipo, sin necesitar una instancia.
pub trait Typed {
    fn static_info() -> &'static TypeInfo;
}

/// Acceso dinámico a un valor.
pub trait Reflect: Any + Send + Sync {
    /// Metadatos estáticos del tipo concreto.
    fn type_info(&self) -> &'static TypeInfo;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn as_reflect(&self) -> &dyn Reflect;
    fn as_reflect_mut(&mut self) -> &mut dyn Reflect;
    /// Vista por tipo de forma (struct o primitivo).
    fn reflect_ref(&self) -> ReflectRef<'_>;
    fn reflect_mut(&mut self) -> ReflectMut<'_>;
    /// Copia profunda; base del undo (instantánea antes/después).
    fn clone_value(&self) -> Box<dyn Reflect>;
    /// Copia `value` sobre `self`. Mismo tipo o error; en structs, campo a campo
    /// (los campos `#[reflect(skip)]` no se tocan).
    ///
    /// # Errors
    /// [`ReflectError::TypeMismatch`] si `value` no es del mismo tipo.
    fn apply(&mut self, value: &dyn Reflect) -> Result<(), ReflectError>;
}

/// Struct con campos con nombre, en el orden de declaración.
pub trait Struct: Reflect {
    fn field_count(&self) -> usize;
    fn field_at(&self, index: usize) -> Option<&dyn Reflect>;
    fn field_at_mut(&mut self, index: usize) -> Option<&mut dyn Reflect>;
}

/// Vista inmutable según la forma del valor.
pub enum ReflectRef<'a> {
    Struct(&'a dyn Struct),
    Primitive(PrimitiveRef<'a>),
}

/// Vista mutable según la forma del valor.
pub enum ReflectMut<'a> {
    Struct(&'a mut dyn Struct),
    Primitive(PrimitiveMut<'a>),
}

/// Primitivos soportados (los que el inspector sabe editar directamente).
#[derive(Debug)]
pub enum PrimitiveRef<'a> {
    Bool(&'a bool),
    I32(&'a i32),
    I64(&'a i64),
    U32(&'a u32),
    U64(&'a u64),
    Usize(&'a usize),
    F32(&'a f32),
    F64(&'a f64),
    String(&'a String),
}

#[derive(Debug)]
pub enum PrimitiveMut<'a> {
    Bool(&'a mut bool),
    I32(&'a mut i32),
    I64(&'a mut i64),
    U32(&'a mut u32),
    U64(&'a mut u64),
    Usize(&'a mut usize),
    F32(&'a mut f32),
    F64(&'a mut f64),
    String(&'a mut String),
}

impl dyn Reflect {
    #[must_use]
    pub fn is<T: Reflect>(&self) -> bool {
        self.as_any().is::<T>()
    }

    #[must_use]
    pub fn downcast_ref<T: Reflect>(&self) -> Option<&T> {
        self.as_any().downcast_ref::<T>()
    }

    pub fn downcast_mut<T: Reflect>(&mut self) -> Option<&mut T> {
        self.as_any_mut().downcast_mut::<T>()
    }

    /// Campo de un struct por nombre (`None` si no es struct o no existe).
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&dyn Reflect> {
        let index = self.type_info().field_index(name)?;
        match self.reflect_ref() {
            ReflectRef::Struct(s) => s.field_at(index),
            ReflectRef::Primitive(_) => None,
        }
    }

    pub fn field_mut(&mut self, name: &str) -> Option<&mut dyn Reflect> {
        let index = self.type_info().field_index(name)?;
        match self.reflect_mut() {
            ReflectMut::Struct(s) => s.field_at_mut(index),
            ReflectMut::Primitive(_) => None,
        }
    }
}

/// Implementación estándar de [`Reflect::apply`] para structs (la usa el derive).
///
/// # Errors
/// [`ReflectError::TypeMismatch`] si los tipos difieren.
pub fn apply_struct(target: &mut dyn Struct, value: &dyn Reflect) -> Result<(), ReflectError> {
    let expected = target.type_info();
    let found = value.type_info();
    if expected.type_name != found.type_name {
        return Err(ReflectError::TypeMismatch {
            expected: expected.type_name,
            found: found.type_name,
        });
    }
    let ReflectRef::Struct(src) = value.reflect_ref() else {
        return Err(ReflectError::TypeMismatch {
            expected: expected.type_name,
            found: found.type_name,
        });
    };
    for i in 0..target.field_count() {
        if let (Some(dst), Some(s)) = (target.field_at_mut(i), src.field_at(i)) {
            dst.apply(s)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{Reflect, Struct, Typed};

    /// El derive funciona dentro del propio crate gracias a `extern crate self`.
    #[derive(Reflect, Clone, Default)]
    struct Local {
        #[reflect(step = 2)]
        n: u32,
    }

    #[test]
    fn derive_inside_crate() {
        let info = Local::static_info();
        assert_eq!(info.type_name, "omega_reflect::tests::Local");
        assert_eq!(info.fields()[0].meta.step, Some(2.0));
        assert_eq!(Local { n: 3 }.field_count(), 1);
    }
}
