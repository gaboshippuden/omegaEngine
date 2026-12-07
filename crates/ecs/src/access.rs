//! Conjuntos de acceso (lectura/escritura por componente y recurso).

use std::any::TypeId;
use std::collections::BTreeMap;

use crate::error::EcsError;

/// Accesos de una query o un sistema. Determinista (`BTreeMap`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Access {
    reads: BTreeMap<TypeId, &'static str>,
    writes: BTreeMap<TypeId, &'static str>,
    resource_reads: BTreeMap<TypeId, &'static str>,
    resource_writes: BTreeMap<TypeId, &'static str>,
}

fn key<T: 'static>() -> (TypeId, &'static str) {
    (TypeId::of::<T>(), std::any::type_name::<T>())
}

impl Access {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Declara lectura del componente `T` (no-op si ya se escribe).
    pub fn read<T: 'static>(&mut self) -> &mut Self {
        let (id, name) = key::<T>();
        if !self.writes.contains_key(&id) {
            self.reads.insert(id, name);
        }
        self
    }

    /// Declara escritura del componente `T` (incluye la lectura).
    pub fn write<T: 'static>(&mut self) -> &mut Self {
        let (id, name) = key::<T>();
        self.reads.remove(&id);
        self.writes.insert(id, name);
        self
    }

    /// Declara lectura del recurso `R` (no-op si ya se escribe).
    pub fn read_resource<R: 'static>(&mut self) -> &mut Self {
        let (id, name) = key::<R>();
        if !self.resource_writes.contains_key(&id) {
            self.resource_reads.insert(id, name);
        }
        self
    }

    /// Declara escritura del recurso `R` (incluye la lectura).
    pub fn write_resource<R: 'static>(&mut self) -> &mut Self {
        let (id, name) = key::<R>();
        self.resource_reads.remove(&id);
        self.resource_writes.insert(id, name);
        self
    }

    /// Añade una lectura para una query; error si la misma query ya escribe `T`.
    ///
    /// # Errors
    /// [`EcsError::AliasedAccess`].
    pub fn add_query_read<T: 'static>(&mut self) -> Result<(), EcsError> {
        let (id, name) = key::<T>();
        if self.writes.contains_key(&id) {
            return Err(EcsError::AliasedAccess(name));
        }
        self.reads.insert(id, name);
        Ok(())
    }

    /// Añade una escritura para una query; error si la misma query ya lee o escribe `T`.
    ///
    /// # Errors
    /// [`EcsError::AliasedAccess`].
    pub fn add_query_write<T: 'static>(&mut self) -> Result<(), EcsError> {
        let (id, name) = key::<T>();
        if self.writes.contains_key(&id) || self.reads.contains_key(&id) {
            return Err(EcsError::AliasedAccess(name));
        }
        self.writes.insert(id, name);
        Ok(())
    }

    /// `true` si no se pueden ejecutar a la vez (algún escritor choca con otro acceso).
    #[must_use]
    pub fn conflicts_with(&self, other: &Self) -> bool {
        fn clash(
            writes: &BTreeMap<TypeId, &'static str>,
            other_reads: &BTreeMap<TypeId, &'static str>,
            other_writes: &BTreeMap<TypeId, &'static str>,
        ) -> bool {
            writes
                .keys()
                .any(|k| other_reads.contains_key(k) || other_writes.contains_key(k))
        }
        clash(&self.writes, &other.reads, &other.writes)
            || clash(&other.writes, &self.reads, &self.writes)
            || clash(
                &self.resource_writes,
                &other.resource_reads,
                &other.resource_writes,
            )
            || clash(
                &other.resource_writes,
                &self.resource_reads,
                &self.resource_writes,
            )
    }

    /// Comprueba que `needed` está cubierto por `self` (escribir cubre leer). Devuelve el
    /// nombre del primer tipo no cubierto.
    ///
    /// # Errors
    /// Nombre del tipo cuyo acceso falta.
    pub fn covers(&self, needed: &Self) -> Result<(), &'static str> {
        for (id, name) in &needed.reads {
            if !self.reads.contains_key(id) && !self.writes.contains_key(id) {
                return Err(name);
            }
        }
        for (id, name) in &needed.writes {
            if !self.writes.contains_key(id) {
                return Err(name);
            }
        }
        for (id, name) in &needed.resource_reads {
            if !self.resource_reads.contains_key(id) && !self.resource_writes.contains_key(id) {
                return Err(name);
            }
        }
        for (id, name) in &needed.resource_writes {
            if !self.resource_writes.contains_key(id) {
                return Err(name);
            }
        }
        Ok(())
    }

    /// `true` si lee o escribe el componente `T`.
    #[must_use]
    pub fn reads_component<T: 'static>(&self) -> bool {
        let id = TypeId::of::<T>();
        self.reads.contains_key(&id) || self.writes.contains_key(&id)
    }

    /// `true` si escribe el componente `T`.
    #[must_use]
    pub fn writes_component<T: 'static>(&self) -> bool {
        self.writes.contains_key(&TypeId::of::<T>())
    }

    /// `true` si lee o escribe el recurso `R`.
    #[must_use]
    pub fn reads_resource<R: 'static>(&self) -> bool {
        let id = TypeId::of::<R>();
        self.resource_reads.contains_key(&id) || self.resource_writes.contains_key(&id)
    }

    /// `true` si escribe el recurso `R`.
    #[must_use]
    pub fn writes_resource<R: 'static>(&self) -> bool {
        self.resource_writes.contains_key(&TypeId::of::<R>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_aliasing_detected() {
        let mut a = Access::new();
        assert!(a.add_query_read::<u32>().is_ok());
        assert!(a.add_query_read::<u32>().is_ok());
        assert_eq!(
            a.add_query_write::<u32>(),
            Err(EcsError::AliasedAccess("u32"))
        );
        let mut b = Access::new();
        assert!(b.add_query_write::<u32>().is_ok());
        assert!(b.add_query_write::<u32>().is_err());
        assert!(b.add_query_read::<u32>().is_err());
    }

    #[test]
    fn conflicts() {
        let mut r = Access::new();
        r.read::<u32>();
        let mut r2 = Access::new();
        r2.read::<u32>().write::<f32>();
        let mut w = Access::new();
        w.write::<u32>();
        assert!(!r.conflicts_with(&r2));
        assert!(r.conflicts_with(&w));
        assert!(w.conflicts_with(&r));
        let mut res_r = Access::new();
        res_r.read_resource::<u8>();
        let mut res_w = Access::new();
        res_w.write_resource::<u8>();
        assert!(!res_r.conflicts_with(&res_r.clone()));
        assert!(res_r.conflicts_with(&res_w));
        assert!(!res_w.conflicts_with(&w), "recurso y componente no chocan");
    }

    #[test]
    fn covers_write_implies_read() {
        let mut declared = Access::new();
        declared.write::<u32>().read_resource::<u8>();
        let mut need = Access::new();
        need.read::<u32>().read_resource::<u8>();
        assert_eq!(declared.covers(&need), Ok(()));
        need.write_resource::<u8>();
        assert_eq!(declared.covers(&need), Err("u8"));
    }
}
