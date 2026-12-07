//! `Commands`: cambios estructurales diferidos.
//!
//! Los sistemas paralelos no pueden crear/destruir entidades ni cambiar arquetipos mientras
//! hay préstamos activos; lo encolan aquí y el scheduler lo aplica al final de la fase, en el
//! orden de inserción de los sistemas (determinista).

use crate::bundle::Bundle;
use crate::entity::Entity;
use crate::error::EcsError;
use crate::world::World;
use crate::{Component, Resource};

type CommandFn = Box<dyn FnOnce(&mut World) -> Result<(), EcsError> + Send>;

/// Cola de operaciones diferidas sobre un [`World`].
#[derive(Default)]
pub struct Commands {
    queue: Vec<CommandFn>,
}

impl std::fmt::Debug for Commands {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Commands")
            .field("len", &self.queue.len())
            .finish()
    }
}

impl Commands {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Encola una operación arbitraria.
    pub fn add(
        &mut self,
        command: impl FnOnce(&mut World) -> Result<(), EcsError> + Send + 'static,
    ) {
        self.queue.push(Box::new(command));
    }

    /// Encola `World::spawn`.
    pub fn spawn<B: Bundle>(&mut self, bundle: B) {
        self.add(move |world| {
            world.spawn(bundle);
            Ok(())
        });
    }

    /// Encola `World::spawn` y luego `then` con la entidad creada.
    pub fn spawn_then<B: Bundle>(
        &mut self,
        bundle: B,
        then: impl FnOnce(&mut World, Entity) + Send + 'static,
    ) {
        self.add(move |world| {
            let entity = world.spawn(bundle);
            then(world, entity);
            Ok(())
        });
    }

    /// Encola `World::despawn` (error al aplicar si la entidad no vive).
    pub fn despawn(&mut self, entity: Entity) {
        self.add(move |world| {
            if world.despawn(entity) {
                Ok(())
            } else {
                Err(EcsError::NoSuchEntity(entity))
            }
        });
    }

    /// Encola `World::insert`.
    pub fn insert<T: Component>(&mut self, entity: Entity, component: T) {
        self.add(move |world| world.insert(entity, component));
    }

    /// Encola `World::remove` (error al aplicar solo si la entidad no vive).
    pub fn remove<T: Component>(&mut self, entity: Entity) {
        self.add(move |world| {
            if !world.is_alive(entity) {
                return Err(EcsError::NoSuchEntity(entity));
            }
            world.remove::<T>(entity);
            Ok(())
        });
    }

    /// Encola `World::insert_resource`.
    pub fn insert_resource<R: Resource>(&mut self, resource: R) {
        self.add(move |world| {
            world.insert_resource(resource);
            Ok(())
        });
    }

    /// Encola `World::remove_resource`.
    pub fn remove_resource<R: Resource>(&mut self) {
        self.add(|world| {
            world.remove_resource::<R>();
            Ok(())
        });
    }

    /// Encola `World::send_event`.
    pub fn send_event<T: Resource>(&mut self, event: T) {
        self.add(move |world| {
            world.send_event(event);
            Ok(())
        });
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.queue.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Aplica todo en orden y vacía la cola. Un fallo no detiene el resto.
    ///
    /// # Errors
    /// El primer error encontrado (los demás se registran con `tracing`).
    pub fn apply(&mut self, world: &mut World) -> Result<(), EcsError> {
        let mut first = None;
        for command in self.queue.drain(..) {
            if let Err(err) = command(world) {
                tracing::warn!(%err, "comando diferido fallido");
                first.get_or_insert(err);
            }
        }
        first.map_or(Ok(()), Err)
    }
}
