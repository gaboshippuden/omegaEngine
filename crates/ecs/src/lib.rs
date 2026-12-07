//! ECS por arquetipos: entidades con generación, queries, recursos, eventos y Commands.
//!
//! # Piezas
//!
//! - [`Entity`]: índice + generación; el asignador reutiliza índices con generación nueva.
//! - [`World`]: entidades, componentes y recursos. Los componentes se guardan por
//!   **arquetipos** (un arquetipo por conjunto de tipos, una columna tipo-borrada por tipo,
//!   módulo `storage`, el único con `unsafe`).
//! - [`Query`]: queries tipadas (`&T`, `&mut T`, [`Entity`], `Option<&T>`, tuplas) con filtros
//!   [`With`] / [`Without`]. El alias (`(&mut T, &T)`) devuelve [`EcsError::AliasedAccess`].
//! - [`Events`]: eventos con doble buffer, guardados como recurso.
//! - [`Commands`]: cambios estructurales diferidos.
//! - [`Name`]: componente genérico de nombre, reflejable.
//! - [`schedule`]: fases (`PreUpdate`, `Update`, `PostUpdate`, `Render`) y ejecución paralela
//!   de sistemas sin conflictos de acceso.
//! - Puente con `omega_reflect`: [`World::register_reflect`] y `reflect_*`.
//!
//! # Determinismo
//!
//! Nada de `HashMap`/`HashSet` con estado aleatorio: todo es `Vec` o `BTreeMap`. El orden de
//! iteración de queries es el de creación de arquetipos y luego el de fila; el de
//! [`World::entities`] es por índice. Los `Commands` de una fase se aplican en orden de
//! inserción de los sistemas.
//!
//! # Seguridad de memoria
//!
//! `unsafe` solo en `storage` (columnas tipo-borradas y préstamos dinámicos). El acceso
//! concurrente de los sistemas pasa por una vista compartida que solo existe mientras el
//! scheduler tiene `&mut World`, y cada columna/recurso lleva un indicador atómico
//! lectores/escritor; un conflicto es un error, no comportamiento indefinido.

mod access;
mod bundle;
mod commands;
mod entity;
mod error;
mod events;
mod name;
mod query;
pub mod schedule;
mod storage;
mod world;

pub use access::Access;
pub use bundle::Bundle;
pub use commands::Commands;
pub use entity::Entity;
pub use error::EcsError;
pub use events::{EventCursor, Events};
pub use name::Name;
pub use query::{OptionIter, Query, QueryData, QueryFilter, TupleIter, With, Without};
pub use schedule::{Phase, Schedule, SystemContext, system};
pub use storage::{
    ArchetypeView, BundleWriter, ColumnMut, ColumnRef, ComponentInfo, Mut, Ref, Res, ResMut,
};
pub use world::World;

/// Componente: cualquier tipo `'static + Send + Sync` (impl automático).
pub trait Component: 'static + Send + Sync {}
impl<T: 'static + Send + Sync> Component for T {}

/// Recurso global: cualquier tipo `'static + Send + Sync` (impl automático).
pub trait Resource: 'static + Send + Sync {}
impl<T: 'static + Send + Sync> Resource for T {}

#[cfg(test)]
mod tests;
