//! Queries tipadas: `&T`, `&mut T`, `Entity`, `Option<&T>`, `Option<&mut T>` y tuplas, con
//! filtros [`With`] / [`Without`].
//!
//! Una [`Query`] toma préstamos dinámicos de las columnas de los arquetipos que encajan al
//! crearse y los suelta al destruirse. El acceso con alias dentro de la misma query
//! (`(&mut T, &T)`, `(&mut T, &mut T)`) se rechaza con [`EcsError::AliasedAccess`] antes de
//! tocar ninguna columna.
//!
//! Orden de iteración determinista: arquetipos por orden de creación y, dentro de cada uno,
//! por fila.

use std::any::TypeId;
use std::marker::PhantomData;

use crate::Component;
use crate::access::Access;
use crate::entity::{Entities, Entity};
use crate::error::EcsError;
use crate::storage::{ArchetypeView, ColumnMut, ColumnRef, Shared};

/// Lo que una query devuelve por entidad.
pub trait QueryData {
    /// Préstamos tomados en un arquetipo.
    type State<'w>;
    /// Elemento devuelto por entidad.
    type Item<'a>;
    /// Iterador sobre las filas de un arquetipo.
    type Iter<'a>: Iterator<Item = Self::Item<'a>>;

    /// Registra los accesos; error si hay alias dentro de la query.
    ///
    /// # Errors
    /// [`EcsError::AliasedAccess`].
    fn add_access(access: &mut Access) -> Result<(), EcsError>;

    /// `true` si un arquetipo con estos tipos (ordenados) encaja.
    fn matches(types: &[TypeId]) -> bool;

    /// Toma los préstamos de un arquetipo que encaja.
    ///
    /// # Errors
    /// [`EcsError::BorrowConflict`] si alguna columna ya está prestada de forma incompatible.
    fn fetch(archetype: ArchetypeView<'_>) -> Result<Self::State<'_>, EcsError>;

    /// Iterador sobre todas las filas.
    fn iter<'a, 'w: 'a>(state: &'a mut Self::State<'w>) -> Self::Iter<'a>;

    /// Elemento de una fila concreta.
    fn get<'a, 'w: 'a>(state: &'a mut Self::State<'w>, row: usize) -> Option<Self::Item<'a>>;
}

/// Filtro de arquetipos sin acceso a datos.
pub trait QueryFilter {
    /// `true` si un arquetipo con estos tipos (ordenados) pasa el filtro.
    fn matches(types: &[TypeId]) -> bool;
}

fn has<T: 'static>(types: &[TypeId]) -> bool {
    types.binary_search(&TypeId::of::<T>()).is_ok()
}

/// Filtro: el arquetipo tiene `T`.
pub struct With<T>(PhantomData<fn() -> T>);

/// Filtro: el arquetipo no tiene `T`.
pub struct Without<T>(PhantomData<fn() -> T>);

impl<T: Component> QueryFilter for With<T> {
    fn matches(types: &[TypeId]) -> bool {
        has::<T>(types)
    }
}

impl<T: Component> QueryFilter for Without<T> {
    fn matches(types: &[TypeId]) -> bool {
        !has::<T>(types)
    }
}

macro_rules! impl_filter_tuple {
    ($($name:ident),*) => {
        impl<$($name: QueryFilter),*> QueryFilter for ($($name,)*) {
            fn matches(_types: &[TypeId]) -> bool {
                true $(&& $name::matches(_types))*
            }
        }
    };
}

impl_filter_tuple!();
impl_filter_tuple!(A);
impl_filter_tuple!(A, B);
impl_filter_tuple!(A, B, C);
impl_filter_tuple!(A, B, C, D);
impl_filter_tuple!(A, B, C, D, E);
impl_filter_tuple!(A, B, C, D, E, F);

// --- &T ---

impl<T: Component> QueryData for &T {
    type State<'w> = ColumnRef<'w, T>;
    type Item<'a> = &'a T;
    type Iter<'a> = std::slice::Iter<'a, T>;

    fn add_access(access: &mut Access) -> Result<(), EcsError> {
        access.add_query_read::<T>()
    }

    fn matches(types: &[TypeId]) -> bool {
        has::<T>(types)
    }

    fn fetch(archetype: ArchetypeView<'_>) -> Result<Self::State<'_>, EcsError> {
        archetype.borrow::<T>()
    }

    fn iter<'a, 'w: 'a>(state: &'a mut Self::State<'w>) -> Self::Iter<'a> {
        state.iter()
    }

    fn get<'a, 'w: 'a>(state: &'a mut Self::State<'w>, row: usize) -> Option<Self::Item<'a>> {
        state.get(row)
    }
}

// --- &mut T ---

impl<T: Component> QueryData for &mut T {
    type State<'w> = ColumnMut<'w, T>;
    type Item<'a> = &'a mut T;
    type Iter<'a> = std::slice::IterMut<'a, T>;

    fn add_access(access: &mut Access) -> Result<(), EcsError> {
        access.add_query_write::<T>()
    }

    fn matches(types: &[TypeId]) -> bool {
        has::<T>(types)
    }

    fn fetch(archetype: ArchetypeView<'_>) -> Result<Self::State<'_>, EcsError> {
        archetype.borrow_mut::<T>()
    }

    fn iter<'a, 'w: 'a>(state: &'a mut Self::State<'w>) -> Self::Iter<'a> {
        state.iter_mut()
    }

    fn get<'a, 'w: 'a>(state: &'a mut Self::State<'w>, row: usize) -> Option<Self::Item<'a>> {
        state.get_mut(row)
    }
}

// --- Entity ---

impl QueryData for Entity {
    type State<'w> = &'w [Entity];
    type Item<'a> = Entity;
    type Iter<'a> = std::iter::Copied<std::slice::Iter<'a, Entity>>;

    fn add_access(_access: &mut Access) -> Result<(), EcsError> {
        Ok(())
    }

    fn matches(_types: &[TypeId]) -> bool {
        true
    }

    fn fetch(archetype: ArchetypeView<'_>) -> Result<Self::State<'_>, EcsError> {
        Ok(archetype.entities())
    }

    fn iter<'a, 'w: 'a>(state: &'a mut Self::State<'w>) -> Self::Iter<'a> {
        state.iter().copied()
    }

    fn get<'a, 'w: 'a>(state: &'a mut Self::State<'w>, row: usize) -> Option<Self::Item<'a>> {
        state.get(row).copied()
    }
}

// --- Option<&T> / Option<&mut T> ---

/// Iterador de `Option<_>`: los valores de la columna, o `None` por cada fila si el arquetipo
/// no tiene el componente.
pub enum OptionIter<I> {
    Present(I),
    Absent(usize),
}

impl<I: Iterator> Iterator for OptionIter<I> {
    type Item = Option<I::Item>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Present(iter) => iter.next().map(Some),
            Self::Absent(0) => None,
            Self::Absent(remaining) => {
                *remaining -= 1;
                Some(None)
            }
        }
    }
}

impl<T: Component> QueryData for Option<&T> {
    type State<'w> = (Option<ColumnRef<'w, T>>, usize);
    type Item<'a> = Option<&'a T>;
    type Iter<'a> = OptionIter<std::slice::Iter<'a, T>>;

    fn add_access(access: &mut Access) -> Result<(), EcsError> {
        access.add_query_read::<T>()
    }

    fn matches(_types: &[TypeId]) -> bool {
        true
    }

    fn fetch(archetype: ArchetypeView<'_>) -> Result<Self::State<'_>, EcsError> {
        let column = if archetype.has::<T>() {
            Some(archetype.borrow::<T>()?)
        } else {
            None
        };
        Ok((column, archetype.len()))
    }

    fn iter<'a, 'w: 'a>(state: &'a mut Self::State<'w>) -> Self::Iter<'a> {
        match &state.0 {
            Some(column) => OptionIter::Present(column.iter()),
            None => OptionIter::Absent(state.1),
        }
    }

    fn get<'a, 'w: 'a>(state: &'a mut Self::State<'w>, row: usize) -> Option<Self::Item<'a>> {
        match &state.0 {
            Some(column) => column.get(row).map(Some),
            None => (row < state.1).then_some(None),
        }
    }
}

impl<T: Component> QueryData for Option<&mut T> {
    type State<'w> = (Option<ColumnMut<'w, T>>, usize);
    type Item<'a> = Option<&'a mut T>;
    type Iter<'a> = OptionIter<std::slice::IterMut<'a, T>>;

    fn add_access(access: &mut Access) -> Result<(), EcsError> {
        access.add_query_write::<T>()
    }

    fn matches(_types: &[TypeId]) -> bool {
        true
    }

    fn fetch(archetype: ArchetypeView<'_>) -> Result<Self::State<'_>, EcsError> {
        let column = if archetype.has::<T>() {
            Some(archetype.borrow_mut::<T>()?)
        } else {
            None
        };
        Ok((column, archetype.len()))
    }

    fn iter<'a, 'w: 'a>(state: &'a mut Self::State<'w>) -> Self::Iter<'a> {
        match &mut state.0 {
            Some(column) => OptionIter::Present(column.iter_mut()),
            None => OptionIter::Absent(state.1),
        }
    }

    fn get<'a, 'w: 'a>(state: &'a mut Self::State<'w>, row: usize) -> Option<Self::Item<'a>> {
        match &mut state.0 {
            Some(column) => column.get_mut(row).map(Some),
            None => (row < state.1).then_some(None),
        }
    }
}

// --- tuplas ---

/// Iterador de tuplas: avanza todos los iteradores a la vez.
pub struct TupleIter<T>(T);

macro_rules! impl_query_tuple {
    ($($name:ident),+) => {
        impl<$($name: Iterator),+> Iterator for TupleIter<($($name,)+)> {
            type Item = ($($name::Item,)+);

            #[allow(non_snake_case)]
            fn next(&mut self) -> Option<Self::Item> {
                let ($($name,)+) = &mut self.0;
                Some(($($name.next()?,)+))
            }
        }

        impl<$($name: QueryData),+> QueryData for ($($name,)+) {
            type State<'w> = ($($name::State<'w>,)+);
            type Item<'a> = ($($name::Item<'a>,)+);
            type Iter<'a> = TupleIter<($($name::Iter<'a>,)+)>;

            fn add_access(access: &mut Access) -> Result<(), EcsError> {
                $($name::add_access(access)?;)+
                Ok(())
            }

            fn matches(types: &[TypeId]) -> bool {
                $($name::matches(types))&&+
            }

            fn fetch(archetype: ArchetypeView<'_>) -> Result<Self::State<'_>, EcsError> {
                Ok(($($name::fetch(archetype)?,)+))
            }

            #[allow(non_snake_case)]
            fn iter<'a, 'w: 'a>(state: &'a mut Self::State<'w>) -> Self::Iter<'a> {
                let ($($name,)+) = state;
                TupleIter(($($name::iter($name),)+))
            }

            #[allow(non_snake_case)]
            fn get<'a, 'w: 'a>(
                state: &'a mut Self::State<'w>,
                row: usize,
            ) -> Option<Self::Item<'a>> {
                let ($($name,)+) = state;
                Some(($($name::get($name, row)?,)+))
            }
        }
    };
}

impl_query_tuple!(A);
impl_query_tuple!(A, B);
impl_query_tuple!(A, B, C);
impl_query_tuple!(A, B, C, D);
impl_query_tuple!(A, B, C, D, E);
impl_query_tuple!(A, B, C, D, E, F);
impl_query_tuple!(A, B, C, D, E, F, G);
impl_query_tuple!(A, B, C, D, E, F, G, H);

// --- Query ---

/// Query viva: préstamos tomados sobre los arquetipos que encajan con `Q` y `F`.
pub struct Query<'w, Q: QueryData, F: QueryFilter = ()> {
    entities: &'w Entities,
    /// `(id de arquetipo, préstamos)`, por id ascendente.
    archetypes: Vec<(usize, Q::State<'w>)>,
    len: usize,
    _filter: PhantomData<fn() -> F>,
}

impl<'w, Q: QueryData, F: QueryFilter> Query<'w, Q, F> {
    /// Accesos que necesita `Q` (error si hay alias).
    ///
    /// # Errors
    /// [`EcsError::AliasedAccess`].
    pub fn access() -> Result<Access, EcsError> {
        let mut access = Access::new();
        Q::add_access(&mut access)?;
        Ok(access)
    }

    pub(crate) fn new(shared: Shared<'w>, entities: &'w Entities) -> Result<Self, EcsError> {
        Self::access()?;
        let mut archetypes = Vec::new();
        let mut len = 0;
        for id in 0..shared.archetype_count() {
            let Some(view) = shared.archetype(id) else {
                continue;
            };
            if view.is_empty() || !Q::matches(view.types()) || !F::matches(view.types()) {
                continue;
            }
            len += view.len();
            archetypes.push((id, Q::fetch(view)?));
        }
        Ok(Self {
            entities,
            archetypes,
            len,
            _filter: PhantomData,
        })
    }

    /// Número de entidades que encajan.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Itera en orden determinista (arquetipo por orden de creación, luego fila).
    pub fn iter(&mut self) -> impl Iterator<Item = Q::Item<'_>> {
        self.archetypes
            .iter_mut()
            .flat_map(|(_, state)| Q::iter(state))
    }

    /// Elemento de una entidad concreta, si encaja con la query.
    pub fn get(&mut self, entity: Entity) -> Option<Q::Item<'_>> {
        let location = self.entities.location(entity)?;
        let index = self
            .archetypes
            .binary_search_by_key(&location.archetype, |(id, _)| *id)
            .ok()?;
        let (_, state) = self.archetypes.get_mut(index)?;
        Q::get(state, location.row)
    }

    /// Aplica `f` a cada elemento.
    pub fn for_each(&mut self, mut f: impl FnMut(Q::Item<'_>)) {
        for item in self.iter() {
            f(item);
        }
    }
}
