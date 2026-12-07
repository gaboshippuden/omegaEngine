//! `World`: entidades, componentes, recursos y puente con la reflexión.

use std::any::{Any, TypeId};
use std::collections::BTreeMap;

use omega_reflect::{Reflect, TypeInfo, TypeRegistry, Typed};

use crate::bundle::Bundle;
use crate::entity::{Entities, Entity, Location};
use crate::error::EcsError;
use crate::events::Events;
use crate::query::{Query, QueryData, QueryFilter};
use crate::storage::{ComponentInfo, EMPTY_ARCHETYPE, Shared, Storage};
use crate::{Component, Resource};

type GetFn = for<'a> fn(&'a World, Entity) -> Option<&'a dyn Reflect>;
type GetMutFn = for<'a> fn(&'a mut World, Entity) -> Option<&'a mut dyn Reflect>;
type InsertFn = fn(&mut World, Entity, Box<dyn Reflect>) -> Result<(), EcsError>;
type RemoveFn = fn(&mut World, Entity) -> Option<Box<dyn Reflect>>;

/// Funciones tipo-borradas de un componente reflejable (ver [`World::register_reflect`]).
#[derive(Clone, Copy)]
struct ReflectFns {
    type_id: TypeId,
    info: &'static TypeInfo,
    get: GetFn,
    get_mut: GetMutFn,
    insert: InsertFn,
    remove: RemoveFn,
}

fn reflect_get<T: Component + Reflect>(world: &World, entity: Entity) -> Option<&dyn Reflect> {
    world.get::<T>(entity).map(|c| c as &dyn Reflect)
}

fn reflect_get_mut<T: Component + Reflect>(
    world: &mut World,
    entity: Entity,
) -> Option<&mut dyn Reflect> {
    world.get_mut::<T>(entity).map(|c| c as &mut dyn Reflect)
}

fn reflect_insert<T: Component + Reflect + Typed>(
    world: &mut World,
    entity: Entity,
    value: Box<dyn Reflect>,
) -> Result<(), EcsError> {
    let found = value.type_info().type_name;
    let any: Box<dyn Any> = value;
    let typed = any.downcast::<T>().map_err(|_| EcsError::TypeMismatch {
        expected: T::static_info().type_name,
        found,
    })?;
    world.insert(entity, *typed)
}

fn reflect_remove<T: Component + Reflect>(
    world: &mut World,
    entity: Entity,
) -> Option<Box<dyn Reflect>> {
    world
        .remove::<T>(entity)
        .map(|c| Box::new(c) as Box<dyn Reflect>)
}

/// Contenedor de entidades, componentes (por arquetipos) y recursos.
pub struct World {
    entities: Entities,
    storage: Storage,
    /// Arquetipo de cada tipo de bundle (`None`: la tupla repite tipos).
    bundle_archetypes: BTreeMap<TypeId, Option<usize>>,
    registry: TypeRegistry,
    reflect: BTreeMap<&'static str, ReflectFns>,
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for World {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("World")
            .field("entities", &self.entities.len())
            .field("storage", &self.storage)
            .field("reflect", &self.reflect.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl World {
    #[must_use]
    pub fn new() -> Self {
        Self {
            entities: Entities::default(),
            storage: Storage::new(),
            bundle_archetypes: BTreeMap::new(),
            registry: TypeRegistry::new(),
            reflect: BTreeMap::new(),
        }
    }

    // --- entidades ---

    fn bundle_archetype<B: Bundle>(&mut self) -> Option<usize> {
        if let Some(&cached) = self.bundle_archetypes.get(&TypeId::of::<B>()) {
            return cached;
        }
        let mut infos = Vec::new();
        B::component_infos(&mut infos);
        for info in &infos {
            self.storage.register(*info);
        }
        let mut types: Vec<TypeId> = infos.iter().map(ComponentInfo::type_id).collect();
        types.sort_unstable();
        let archetype = if types.windows(2).any(|w| w[0] == w[1]) {
            None
        } else {
            self.storage.archetype_for(&types)
        };
        self.bundle_archetypes.insert(TypeId::of::<B>(), archetype);
        archetype
    }

    fn place_empty(&mut self, entity: Entity) {
        if let Some(row) = self.storage.push_entity(EMPTY_ARCHETYPE, entity, |_| {}) {
            self.entities.set_location(
                entity,
                Location {
                    archetype: EMPTY_ARCHETYPE,
                    row,
                },
            );
        }
    }

    /// Crea una entidad con los componentes del bundle (una tupla).
    pub fn spawn<B: Bundle>(&mut self, bundle: B) -> Entity {
        let entity = self.entities.alloc();
        let Some(archetype) = self.bundle_archetype::<B>() else {
            // Tupla con tipos repetidos: inserción uno a uno (gana el último).
            self.place_empty(entity);
            if let Err(err) = bundle.insert_each(self, entity) {
                tracing::error!(%err, "fallo al insertar un bundle con tipos repetidos");
            }
            return entity;
        };
        if let Some(row) = self
            .storage
            .push_entity(archetype, entity, |w| bundle.write(w))
        {
            self.entities
                .set_location(entity, Location { archetype, row });
        } else {
            tracing::error!(
                bundle = std::any::type_name::<B>(),
                "bundle inconsistente; la entidad queda sin componentes"
            );
            self.place_empty(entity);
        }
        entity
    }

    /// Crea una entidad sin componentes.
    pub fn spawn_empty(&mut self) -> Entity {
        let entity = self.entities.alloc();
        self.place_empty(entity);
        entity
    }

    /// Destruye la entidad y sus componentes. `false` si no estaba viva.
    pub fn despawn(&mut self, entity: Entity) -> bool {
        let Some(location) = self.entities.free(entity) else {
            return false;
        };
        if let Some(moved) = self.storage.remove_row(location.archetype, location.row)
            && let Some(swapped) = moved.swapped
        {
            self.entities.set_location(swapped, location);
        }
        true
    }

    #[must_use]
    pub fn is_alive(&self, entity: Entity) -> bool {
        self.entities.contains(entity)
    }

    /// Entidades vivas en orden de índice (determinista).
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.entities.iter()
    }

    #[must_use]
    pub fn entity_count(&self) -> usize {
        self.entities.len()
    }

    // --- componentes ---

    /// Añade (o reemplaza) el componente `T` de la entidad.
    ///
    /// # Errors
    /// [`EcsError::NoSuchEntity`] si la entidad no está viva.
    pub fn insert<T: Component>(&mut self, entity: Entity, component: T) -> Result<(), EcsError> {
        let location = self
            .entities
            .location(entity)
            .ok_or(EcsError::NoSuchEntity(entity))?;
        if let Some(slot) = self
            .storage
            .archetype_mut(location.archetype)
            .and_then(|a| a.get_mut::<T>(location.row))
        {
            *slot = component;
            return Ok(());
        }
        self.storage.register(ComponentInfo::of::<T>());
        let type_id = TypeId::of::<T>();
        let target = self
            .storage
            .archetype_with(location.archetype, type_id)
            .ok_or(EcsError::Storage("no se pudo crear el arquetipo destino"))?;
        let moved = self
            .storage
            .move_row(location.archetype, location.row, target, None)
            .ok_or(EcsError::Storage("fila fuera de rango al mover"))?;
        let pushed = self
            .storage
            .archetype_mut(target)
            .and_then(|a| a.column_mut(type_id))
            .is_some_and(|column| column.push(component).is_ok());
        self.entities.set_location(
            entity,
            Location {
                archetype: target,
                row: moved.new_row,
            },
        );
        if let Some(swapped) = moved.swapped {
            self.entities.set_location(swapped, location);
        }
        if pushed {
            Ok(())
        } else {
            Err(EcsError::Storage("columna destino inexistente"))
        }
    }

    /// Quita y devuelve el componente `T` (si la entidad vive y lo tiene).
    pub fn remove<T: Component>(&mut self, entity: Entity) -> Option<T> {
        let location = self.entities.location(entity)?;
        let type_id = TypeId::of::<T>();
        if !self.storage.archetype(location.archetype)?.has(type_id) {
            return None;
        }
        let target = self
            .storage
            .archetype_without(location.archetype, type_id)?;
        let value = self
            .storage
            .archetype_mut(location.archetype)?
            .column_mut(type_id)?
            .swap_remove_take::<T>(location.row)?;
        if let Some(moved) =
            self.storage
                .move_row(location.archetype, location.row, target, Some(type_id))
        {
            self.entities.set_location(
                entity,
                Location {
                    archetype: target,
                    row: moved.new_row,
                },
            );
            if let Some(swapped) = moved.swapped {
                self.entities.set_location(swapped, location);
            }
        }
        Some(value)
    }

    #[must_use]
    pub fn get<T: Component>(&self, entity: Entity) -> Option<&T> {
        let location = self.entities.location(entity)?;
        self.storage
            .archetype(location.archetype)?
            .get::<T>(location.row)
    }

    pub fn get_mut<T: Component>(&mut self, entity: Entity) -> Option<&mut T> {
        let location = self.entities.location(entity)?;
        self.storage
            .archetype_mut(location.archetype)?
            .get_mut::<T>(location.row)
    }

    /// `true` si la entidad vive y tiene `T`.
    #[must_use]
    pub fn has<T: Component>(&self, entity: Entity) -> bool {
        self.entities
            .location(entity)
            .and_then(|l| self.storage.archetype(l.archetype))
            .is_some_and(|a| a.has(TypeId::of::<T>()))
    }

    // --- queries ---

    /// Query tipada sobre todo el mundo.
    ///
    /// # Errors
    /// [`EcsError::AliasedAccess`] si `Q` pide acceso con alias (p. ej. `(&mut T, &T)`).
    pub fn query<Q: QueryData>(&mut self) -> Result<Query<'_, Q>, EcsError> {
        self.query_filtered::<Q, ()>()
    }

    /// Query con filtro (`With<T>`, `Without<T>` o tuplas de ellos).
    ///
    /// # Errors
    /// [`EcsError::AliasedAccess`] si `Q` pide acceso con alias.
    pub fn query_filtered<Q: QueryData, F: QueryFilter>(
        &mut self,
    ) -> Result<Query<'_, Q, F>, EcsError> {
        let (shared, entities) = self.split_shared();
        Query::new(shared, entities)
    }

    /// Vista compartida para el scheduler (préstamos dinámicos) más las entidades.
    pub(crate) fn split_shared(&mut self) -> (Shared<'_>, &Entities) {
        (self.storage.shared(), &self.entities)
    }

    // --- recursos ---

    /// Inserta (o reemplaza) el recurso `R`.
    pub fn insert_resource<R: Resource>(&mut self, resource: R) {
        self.storage.insert_resource(resource);
    }

    #[must_use]
    pub fn resource<R: Resource>(&self) -> Option<&R> {
        self.storage.resource::<R>()
    }

    pub fn resource_mut<R: Resource>(&mut self) -> Option<&mut R> {
        self.storage.resource_mut::<R>()
    }

    pub fn remove_resource<R: Resource>(&mut self) -> Option<R> {
        self.storage.remove_resource::<R>()
    }

    #[must_use]
    pub fn contains_resource<R: Resource>(&self) -> bool {
        self.storage.has_resource::<R>()
    }

    // --- eventos ---

    /// Crea el recurso `Events<T>` si falta.
    pub fn add_events<T: Resource>(&mut self) {
        if !self.contains_resource::<Events<T>>() {
            self.insert_resource(Events::<T>::new());
        }
    }

    /// Envía un evento (crea el recurso `Events<T>` si falta).
    pub fn send_event<T: Resource>(&mut self, event: T) {
        if let Some(events) = self.resource_mut::<Events<T>>() {
            events.send(event);
        } else {
            let mut events = Events::new();
            events.send(event);
            self.insert_resource(events);
        }
    }

    /// Avanza el doble buffer de `Events<T>` (llamar una vez por frame).
    pub fn update_events<T: Resource>(&mut self) {
        if let Some(events) = self.resource_mut::<Events<T>>() {
            events.update();
        }
    }

    // --- reflexión ---

    /// Registra `T` para acceso por reflexión (inspector, undo, serialización).
    pub fn register_reflect<T: Component + Reflect + Typed + Default>(&mut self) {
        self.registry.register::<T>();
        self.storage.register(ComponentInfo::of::<T>());
        let info = T::static_info();
        self.reflect.insert(
            info.type_name,
            ReflectFns {
                type_id: TypeId::of::<T>(),
                info,
                get: reflect_get::<T>,
                get_mut: reflect_get_mut::<T>,
                insert: reflect_insert::<T>,
                remove: reflect_remove::<T>,
            },
        );
    }

    #[must_use]
    pub fn type_registry(&self) -> &TypeRegistry {
        &self.registry
    }

    /// Componentes reflejables de la entidad, ordenados por `type_name`.
    #[must_use]
    pub fn reflect_components(&self, entity: Entity) -> Vec<&'static TypeInfo> {
        let Some(archetype) = self
            .entities
            .location(entity)
            .and_then(|l| self.storage.archetype(l.archetype))
        else {
            return Vec::new();
        };
        self.reflect
            .values()
            .filter(|fns| archetype.has(fns.type_id))
            .map(|fns| fns.info)
            .collect()
    }

    #[must_use]
    pub fn reflect_component(&self, entity: Entity, type_name: &str) -> Option<&dyn Reflect> {
        let fns = self.reflect.get(type_name)?;
        (fns.get)(self, entity)
    }

    pub fn reflect_component_mut(
        &mut self,
        entity: Entity,
        type_name: &str,
    ) -> Option<&mut dyn Reflect> {
        let fns = *self.reflect.get(type_name)?;
        (fns.get_mut)(self, entity)
    }

    /// Inserta un componente desde un valor reflejado (undo de "quitar componente").
    ///
    /// # Errors
    /// [`EcsError::NotRegistered`] si el tipo no se registró; [`EcsError::NoSuchEntity`] si
    /// la entidad no vive; [`EcsError::TypeMismatch`] si el valor no es del tipo registrado.
    pub fn insert_reflect(
        &mut self,
        entity: Entity,
        value: Box<dyn Reflect>,
    ) -> Result<(), EcsError> {
        let type_name = value.type_info().type_name;
        let fns = *self
            .reflect
            .get(type_name)
            .ok_or_else(|| EcsError::NotRegistered(type_name.to_owned()))?;
        (fns.insert)(self, entity, value)
    }

    /// Quita y devuelve el componente como valor reflejado.
    pub fn remove_reflect(&mut self, entity: Entity, type_name: &str) -> Option<Box<dyn Reflect>> {
        let fns = *self.reflect.get(type_name)?;
        (fns.remove)(self, entity)
    }
}
