//! Scheduler por fases con ejecución paralela de sistemas sin conflictos.
//!
//! # Diseño
//!
//! - Fases fijas, en orden: [`Phase::PreUpdate`], [`Phase::Update`], [`Phase::PostUpdate`],
//!   [`Phase::Render`].
//! - Cada sistema declara sus accesos ([`Access`]: lectura/escritura por componente y por
//!   recurso). Dentro de una fase los sistemas se agrupan en **lotes** recorriéndolos en orden
//!   de inserción: un sistema entra en el lote actual si no choca con ninguno de sus miembros;
//!   si choca, el lote se cierra y empieza otro. Así los lotes son tramos contiguos, el orden
//!   relativo de dos sistemas en conflicto siempre es el de inserción y el resultado no depende
//!   del orden de los hilos (determinista).
//! - Los sistemas de un lote se ejecutan en paralelo con `rayon::scope`. Reciben un
//!   [`SystemContext`], no el `World`: el contexto solo da acceso mediante préstamos dinámicos
//!   (ver `storage`) y comprueba que cada acceso estaba declarado
//!   ([`EcsError::UndeclaredAccess`]). Si un sistema mintiera en su declaración, el préstamo
//!   dinámico devolvería [`EcsError::BorrowConflict`] en lugar de producir comportamiento
//!   indefinido. No hay `unsafe` aquí.
//! - Cambios estructurales (crear/destruir entidades, añadir/quitar componentes) van a los
//!   [`Commands`] del sistema; se aplican al final de cada fase en orden de inserción.
//! - Los sistemas exclusivos ([`Schedule::add_exclusive_system`]) reciben `&mut World` y forman
//!   siempre un lote propio (barrera).
//! - Un error de un sistema no detiene el frame: se registra y [`Schedule::run`] devuelve el
//!   primero.

use std::ops::Range;

use crate::access::Access;
use crate::commands::Commands;
use crate::entity::{Entities, Entity};
use crate::error::EcsError;
use crate::query::{Query, QueryData, QueryFilter};
use crate::storage::{Mut, Ref, Res, ResMut, Shared};
use crate::world::World;
use crate::{Component, Resource};

/// Fases del frame, en orden de ejecución.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Phase {
    PreUpdate,
    Update,
    PostUpdate,
    Render,
}

impl Phase {
    /// Todas las fases en orden.
    pub const ALL: [Phase; 4] = [
        Phase::PreUpdate,
        Phase::Update,
        Phase::PostUpdate,
        Phase::Render,
    ];

    const fn index(self) -> usize {
        match self {
            Phase::PreUpdate => 0,
            Phase::Update => 1,
            Phase::PostUpdate => 2,
            Phase::Render => 3,
        }
    }
}

/// Acceso al mundo que recibe un sistema paralelo.
pub struct SystemContext<'w> {
    name: &'w str,
    access: &'w Access,
    shared: Shared<'w>,
    entities: &'w Entities,
    commands: &'w mut Commands,
}

impl<'w> SystemContext<'w> {
    fn check(&self, needed: &Access) -> Result<(), EcsError> {
        self.access
            .covers(needed)
            .map_err(|type_name| EcsError::UndeclaredAccess {
                system: self.name.to_owned(),
                type_name,
            })
    }

    /// Nombre del sistema.
    #[must_use]
    pub fn name(&self) -> &str {
        self.name
    }

    /// Query tipada.
    ///
    /// # Errors
    /// [`EcsError::UndeclaredAccess`], [`EcsError::AliasedAccess`] o
    /// [`EcsError::BorrowConflict`].
    pub fn query<Q: QueryData>(&self) -> Result<Query<'w, Q>, EcsError> {
        self.query_filtered::<Q, ()>()
    }

    /// Query con filtro.
    ///
    /// # Errors
    /// Ver [`SystemContext::query`].
    pub fn query_filtered<Q: QueryData, F: QueryFilter>(
        &self,
    ) -> Result<Query<'w, Q, F>, EcsError> {
        self.check(&Query::<Q, F>::access()?)?;
        Query::new(self.shared, self.entities)
    }

    fn location_view(
        &self,
        entity: Entity,
    ) -> Result<(crate::storage::ArchetypeView<'w>, usize), EcsError> {
        let location = self
            .entities
            .location(entity)
            .ok_or(EcsError::NoSuchEntity(entity))?;
        let view = self
            .shared
            .archetype(location.archetype)
            .ok_or(EcsError::NoSuchEntity(entity))?;
        Ok((view, location.row))
    }

    /// Lectura de un componente de una entidad.
    ///
    /// # Errors
    /// [`EcsError::UndeclaredAccess`], [`EcsError::NoSuchEntity`],
    /// [`EcsError::MissingComponent`] o [`EcsError::BorrowConflict`].
    pub fn get<T: Component>(&self, entity: Entity) -> Result<Ref<'w, T>, EcsError> {
        let mut needed = Access::new();
        needed.read::<T>();
        self.check(&needed)?;
        let missing = EcsError::MissingComponent {
            entity,
            type_name: std::any::type_name::<T>(),
        };
        let (view, row) = self.location_view(entity)?;
        if !view.has::<T>() {
            return Err(missing);
        }
        view.get::<T>(row)?.ok_or(missing)
    }

    /// Escritura de un componente de una entidad.
    ///
    /// # Errors
    /// Ver [`SystemContext::get`].
    pub fn get_mut<T: Component>(&self, entity: Entity) -> Result<Mut<'w, T>, EcsError> {
        let mut needed = Access::new();
        needed.write::<T>();
        self.check(&needed)?;
        let missing = EcsError::MissingComponent {
            entity,
            type_name: std::any::type_name::<T>(),
        };
        let (view, row) = self.location_view(entity)?;
        if !view.has::<T>() {
            return Err(missing);
        }
        view.get_mut::<T>(row)?.ok_or(missing)
    }

    /// Lectura de un recurso.
    ///
    /// # Errors
    /// [`EcsError::UndeclaredAccess`], [`EcsError::MissingResource`] o
    /// [`EcsError::BorrowConflict`].
    pub fn resource<R: Resource>(&self) -> Result<Res<'w, R>, EcsError> {
        let mut needed = Access::new();
        needed.read_resource::<R>();
        self.check(&needed)?;
        self.shared.resource::<R>()
    }

    /// Escritura de un recurso.
    ///
    /// # Errors
    /// Ver [`SystemContext::resource`].
    pub fn resource_mut<R: Resource>(&self) -> Result<ResMut<'w, R>, EcsError> {
        let mut needed = Access::new();
        needed.write_resource::<R>();
        self.check(&needed)?;
        self.shared.resource_mut::<R>()
    }

    #[must_use]
    pub fn is_alive(&self, entity: Entity) -> bool {
        self.entities.contains(entity)
    }

    #[must_use]
    pub fn entity_count(&self) -> usize {
        self.entities.len()
    }

    /// Cola de cambios estructurales (se aplica al final de la fase).
    pub fn commands(&mut self) -> &mut Commands {
        self.commands
    }
}

/// Sistema paralelo: declara accesos y se ejecuta con un [`SystemContext`].
pub trait System: Send {
    fn name(&self) -> &str;
    fn access(&self) -> &Access;
    /// Un frame del sistema.
    ///
    /// # Errors
    /// Cualquier [`EcsError`]; el scheduler lo registra y sigue.
    fn run(&mut self, ctx: &mut SystemContext<'_>) -> Result<(), EcsError>;
}

/// Sistema hecho con un closure. Ver [`system`].
pub struct FnSystem<F> {
    name: String,
    access: Access,
    func: F,
}

/// Crea un sistema a partir de un closure; los accesos se declaran con los métodos de
/// [`FnSystem`]:
///
/// ```
/// # use omega_ecs::schedule::{system, Phase, Schedule};
/// # struct Pos(f32); struct Vel(f32);
/// let mut schedule = Schedule::new();
/// schedule.add_system(
///     Phase::Update,
///     system("move", |ctx| {
///         for (p, v) in ctx.query::<(&mut Pos, &Vel)>()?.iter() {
///             p.0 += v.0;
///         }
///         Ok(())
///     })
///     .writes::<Pos>()
///     .reads::<Vel>(),
/// );
/// ```
pub fn system<F>(name: impl Into<String>, func: F) -> FnSystem<F>
where
    F: FnMut(&mut SystemContext<'_>) -> Result<(), EcsError> + Send + 'static,
{
    FnSystem {
        name: name.into(),
        access: Access::new(),
        func,
    }
}

impl<F> FnSystem<F> {
    /// Declara lectura del componente `T`.
    #[must_use]
    pub fn reads<T: Component>(mut self) -> Self {
        self.access.read::<T>();
        self
    }

    /// Declara escritura del componente `T`.
    #[must_use]
    pub fn writes<T: Component>(mut self) -> Self {
        self.access.write::<T>();
        self
    }

    /// Declara lectura del recurso `R`.
    #[must_use]
    pub fn reads_resource<R: Resource>(mut self) -> Self {
        self.access.read_resource::<R>();
        self
    }

    /// Declara escritura del recurso `R`.
    #[must_use]
    pub fn writes_resource<R: Resource>(mut self) -> Self {
        self.access.write_resource::<R>();
        self
    }

    /// Reemplaza los accesos declarados.
    #[must_use]
    pub fn with_access(mut self, access: Access) -> Self {
        self.access = access;
        self
    }
}

impl<F> System for FnSystem<F>
where
    F: FnMut(&mut SystemContext<'_>) -> Result<(), EcsError> + Send + 'static,
{
    fn name(&self) -> &str {
        &self.name
    }

    fn access(&self) -> &Access {
        &self.access
    }

    fn run(&mut self, ctx: &mut SystemContext<'_>) -> Result<(), EcsError> {
        (self.func)(ctx)
    }
}

type ExclusiveFn = Box<dyn FnMut(&mut World) -> Result<(), EcsError> + Send>;

enum Runner {
    Parallel(Box<dyn System>),
    Exclusive(ExclusiveFn),
}

struct Slot {
    name: String,
    access: Access,
    runner: Runner,
}

#[derive(Default)]
struct PhaseSystems {
    slots: Vec<Slot>,
    /// Lotes como tramos contiguos de `slots`.
    batches: Vec<Range<usize>>,
    /// Un buffer de `Commands` por sistema (se reutilizan entre frames).
    commands: Vec<Commands>,
}

impl PhaseSystems {
    fn rebuild_batches(&mut self) {
        self.batches.clear();
        let mut start = 0;
        for (i, slot) in self.slots.iter().enumerate() {
            let exclusive = matches!(slot.runner, Runner::Exclusive(_));
            let clashes = exclusive
                || self.slots.get(start..i).is_some_and(|batch| {
                    batch.iter().any(|other| {
                        matches!(other.runner, Runner::Exclusive(_))
                            || other.access.conflicts_with(&slot.access)
                    })
                });
            if clashes && start < i {
                self.batches.push(start..i);
                start = i;
            }
            if exclusive {
                self.batches.push(i..i + 1);
                start = i + 1;
            }
        }
        if start < self.slots.len() {
            self.batches.push(start..self.slots.len());
        }
        self.commands.resize_with(self.slots.len(), Commands::new);
    }
}

/// Lista de sistemas por fase. Ver la documentación del módulo.
pub struct Schedule {
    phases: [PhaseSystems; 4],
    parallel: bool,
}

impl Default for Schedule {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for Schedule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("Schedule");
        for phase in Phase::ALL {
            s.field(&format!("{phase:?}"), &self.batches(phase));
        }
        s.field("parallel", &self.parallel).finish_non_exhaustive()
    }
}

fn run_system(
    slot: &mut Slot,
    commands: &mut Commands,
    shared: Shared<'_>,
    entities: &Entities,
) -> Result<(), EcsError> {
    let Slot {
        name,
        access,
        runner,
    } = slot;
    let Runner::Parallel(system) = runner else {
        return Ok(());
    };
    let mut ctx = SystemContext {
        name,
        access,
        shared,
        entities,
        commands,
    };
    system.run(&mut ctx).map_err(|err| EcsError::System {
        system: name.clone(),
        source: Box::new(err),
    })
}

impl Schedule {
    #[must_use]
    pub fn new() -> Self {
        Self {
            phases: Default::default(),
            parallel: true,
        }
    }

    fn phase_mut(&mut self, phase: Phase) -> &mut PhaseSystems {
        let [a, b, c, d] = &mut self.phases;
        match phase.index() {
            0 => a,
            1 => b,
            2 => c,
            _ => d,
        }
    }

    fn phase(&self, phase: Phase) -> &PhaseSystems {
        let [a, b, c, d] = &self.phases;
        match phase.index() {
            0 => a,
            1 => b,
            2 => c,
            _ => d,
        }
    }

    /// Añade un sistema paralelo al final de la fase.
    pub fn add_system(&mut self, phase: Phase, system: impl System + 'static) -> &mut Self {
        let slot = Slot {
            name: system.name().to_owned(),
            access: system.access().clone(),
            runner: Runner::Parallel(Box::new(system)),
        };
        let phase = self.phase_mut(phase);
        phase.slots.push(slot);
        phase.rebuild_batches();
        self
    }

    /// Añade un sistema exclusivo (`&mut World`); se ejecuta solo, como barrera.
    pub fn add_exclusive_system(
        &mut self,
        phase: Phase,
        name: impl Into<String>,
        func: impl FnMut(&mut World) -> Result<(), EcsError> + Send + 'static,
    ) -> &mut Self {
        let slot = Slot {
            name: name.into(),
            access: Access::new(),
            runner: Runner::Exclusive(Box::new(func)),
        };
        let phase = self.phase_mut(phase);
        phase.slots.push(slot);
        phase.rebuild_batches();
        self
    }

    /// Activa o desactiva la ejecución en paralelo (por defecto activa). En secuencial los
    /// lotes se ejecutan igual pero sistema a sistema, en orden de inserción.
    pub fn set_parallel(&mut self, parallel: bool) -> &mut Self {
        self.parallel = parallel;
        self
    }

    /// Lotes de la fase (nombres de sistema), en orden de ejecución.
    #[must_use]
    pub fn batches(&self, phase: Phase) -> Vec<Vec<String>> {
        let systems = self.phase(phase);
        systems
            .batches
            .iter()
            .filter_map(|range| systems.slots.get(range.clone()))
            .map(|batch| batch.iter().map(|s| s.name.clone()).collect())
            .collect()
    }

    /// Número total de sistemas.
    #[must_use]
    pub fn system_count(&self) -> usize {
        self.phases.iter().map(|p| p.slots.len()).sum()
    }

    /// Ejecuta un frame: todas las fases en orden.
    ///
    /// # Errors
    /// El primer error de un sistema o de un comando diferido; el resto del frame se
    /// ejecuta igualmente.
    pub fn run(&mut self, world: &mut World) -> Result<(), EcsError> {
        omega_core::profile_scope!("ecs::Schedule::run");
        let mut first = None;
        for phase in Phase::ALL {
            if let Err(err) = self.run_phase(phase, world) {
                first.get_or_insert(err);
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// Ejecuta solo una fase (y aplica sus `Commands`).
    ///
    /// # Errors
    /// Ver [`Schedule::run`].
    pub fn run_phase(&mut self, phase: Phase, world: &mut World) -> Result<(), EcsError> {
        omega_core::profile_scope!("ecs::Schedule::run_phase");
        let parallel = self.parallel;
        let systems = self.phase_mut(phase);
        let mut first: Option<EcsError> = None;
        let mut record = |result: Result<(), EcsError>| {
            if let Err(err) = result {
                tracing::warn!(%err, "sistema fallido");
                first.get_or_insert(err);
            }
        };

        let PhaseSystems {
            slots,
            batches,
            commands,
        } = systems;
        for range in batches.iter() {
            let (Some(batch), Some(batch_commands)) = (
                slots.get_mut(range.clone()),
                commands.get_mut(range.clone()),
            ) else {
                continue;
            };
            match batch {
                [] => {}
                [slot] if matches!(slot.runner, Runner::Exclusive(_)) => {
                    if let Runner::Exclusive(func) = &mut slot.runner {
                        record(func(world).map_err(|err| EcsError::System {
                            system: slot.name.clone(),
                            source: Box::new(err),
                        }));
                    }
                }
                [slot] => {
                    let (shared, entities) = world.split_shared();
                    if let Some(cmds) = batch_commands.first_mut() {
                        record(run_system(slot, cmds, shared, entities));
                    }
                }
                _ if !parallel => {
                    let (shared, entities) = world.split_shared();
                    for (slot, cmds) in batch.iter_mut().zip(batch_commands.iter_mut()) {
                        record(run_system(slot, cmds, shared, entities));
                    }
                }
                _ => {
                    let (shared, entities) = world.split_shared();
                    let mut results: Vec<Result<(), EcsError>> = vec![Ok(()); batch.len()];
                    rayon::scope(|scope| {
                        for ((slot, cmds), result) in batch
                            .iter_mut()
                            .zip(batch_commands.iter_mut())
                            .zip(results.iter_mut())
                        {
                            scope.spawn(move |_| {
                                *result = run_system(slot, cmds, shared, entities);
                            });
                        }
                    });
                    // Errores en orden de inserción, no de finalización.
                    for result in results {
                        record(result);
                    }
                }
            }
        }

        for cmds in commands.iter_mut() {
            record(cmds.apply(world));
        }
        first.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests;
