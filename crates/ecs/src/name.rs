//! Componente genérico `Name`.

use std::any::Any;
use std::fmt;

use omega_reflect::{
    FieldInfo, FieldMeta, Reflect, ReflectError, ReflectMut, ReflectRef, Struct, StructInfo,
    TypeInfo, TypeKind, Typed, apply_struct,
};

/// Nombre legible de una entidad (outliner, depuración).
///
/// Es una tupla para que sea cómodo de construir, pero por reflexión se expone como
/// `Struct` con un único campo llamado **`value`** (`String`), porque la reflexión solo
/// admite campos con nombre. `type_name` = `"omega_ecs::Name"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name(pub String);

impl Name {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for Name {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for Name {
    fn from(value: String) -> Self {
        Self(value)
    }
}

static NAME_FIELDS: [FieldInfo; 1] = [FieldInfo {
    name: "value",
    type_name: "String",
    meta: FieldMeta::DEFAULT,
}];

static NAME_INFO: TypeInfo = TypeInfo {
    type_name: "omega_ecs::Name",
    short_name: "Name",
    kind: TypeKind::Struct(StructInfo {
        fields: &NAME_FIELDS,
    }),
};

impl Typed for Name {
    fn static_info() -> &'static TypeInfo {
        &NAME_INFO
    }
}

impl Reflect for Name {
    fn type_info(&self) -> &'static TypeInfo {
        &NAME_INFO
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

impl Struct for Name {
    fn field_count(&self) -> usize {
        1
    }
    fn field_at(&self, index: usize) -> Option<&dyn Reflect> {
        (index == 0).then_some(&self.0 as &dyn Reflect)
    }
    fn field_at_mut(&mut self, index: usize) -> Option<&mut dyn Reflect> {
        (index == 0).then_some(&mut self.0 as &mut dyn Reflect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_reflects_as_struct_with_value_field() {
        let mut name = Name::new("a");
        let r: &mut dyn Reflect = &mut name;
        assert_eq!(r.type_info().type_name, "omega_ecs::Name");
        assert_eq!(r.type_info().fields().len(), 1);
        if let Some(field) = r.field_mut("value")
            && let Some(s) = field.downcast_mut::<String>()
        {
            s.push('b');
        }
        assert_eq!(name.as_str(), "ab");
        let copy = name.clone_value();
        let mut other = Name::default();
        assert!(other.apply(copy.as_ref()).is_ok());
        assert_eq!(other, Name::new("ab"));
        assert!(other.apply(&5_i32).is_err());
    }
}
