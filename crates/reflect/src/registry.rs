use std::collections::BTreeMap;

use crate::{Reflect, ReflectError, TypeInfo, Typed};

/// Entrada del registro: metadatos y constructor por defecto.
#[derive(Debug, Clone, Copy)]
pub struct TypeRegistration {
    pub info: &'static TypeInfo,
    pub default_value: fn() -> Box<dyn Reflect>,
}

impl TypeRegistration {
    #[must_use]
    pub fn of<T: Reflect + Typed + Default>() -> Self {
        Self {
            info: T::static_info(),
            default_value: || Box::new(T::default()),
        }
    }
}

/// Registro de tipos por nombre. `BTreeMap` para iteración determinista.
#[derive(Debug, Default, Clone)]
pub struct TypeRegistry {
    by_name: BTreeMap<&'static str, TypeRegistration>,
}

impl TypeRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<T: Reflect + Typed + Default>(&mut self) {
        self.add(TypeRegistration::of::<T>());
    }

    pub fn add(&mut self, registration: TypeRegistration) {
        self.by_name
            .insert(registration.info.type_name, registration);
    }

    #[must_use]
    pub fn get(&self, type_name: &str) -> Option<&TypeRegistration> {
        self.by_name.get(type_name)
    }

    /// Valor por defecto de un tipo registrado.
    ///
    /// # Errors
    /// [`ReflectError::NotRegistered`] si no está registrado.
    pub fn default_value(&self, type_name: &str) -> Result<Box<dyn Reflect>, ReflectError> {
        self.get(type_name)
            .map(|r| (r.default_value)())
            .ok_or_else(|| ReflectError::NotRegistered(type_name.to_owned()))
    }

    /// Registros ordenados por nombre de tipo.
    pub fn iter(&self) -> impl Iterator<Item = &TypeRegistration> {
        self.by_name.values()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.by_name.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }
}
