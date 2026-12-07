# omega_ecs

ECS por arquetipos: entidades con generación, queries, recursos, eventos y Commands, más el
scheduler por fases y el puente con `omega_reflect`.

## API pública

- `Entity` (índice + generación; `index`, `generation`, `to_bits`, `from_bits`).
- `Component` / `Resource`: impl automático para todo `'static + Send + Sync`.
- `Bundle`: tuplas de `()` a 12 componentes (un componente solo: `(c,)`).
- `World`:
  - `new`, `spawn`, `spawn_empty`, `despawn`, `is_alive`, `entities` (orden por índice),
    `entity_count`.
  - `insert`, `remove`, `get`, `get_mut`, `has`.
  - `query::<Q>()` y `query_filtered::<Q, F>()` -> `Result<Query, EcsError>`
    (`Q`: `&T`, `&mut T`, `Entity`, `Option<&T>`, `Option<&mut T>`, tuplas de hasta 8;
    `F`: `With<T>`, `Without<T>`, tuplas). Alias (`(&mut T, &T)`) ->
    `EcsError::AliasedAccess`.
  - `insert_resource`, `resource`, `resource_mut`, `remove_resource`, `contains_resource`.
  - `add_events`, `send_event`, `update_events`.
  - Reflexión: `register_reflect`, `type_registry`, `reflect_components`,
    `reflect_component(_mut)`, `insert_reflect`, `remove_reflect`.
- `Query`: `iter`, `get(entity)`, `for_each`, `len`.
- `Events<T>` (doble buffer: `send`, `update`, `iter`, `drain`, `read(&mut EventCursor)`).
- `Commands` (`spawn`, `spawn_then`, `despawn`, `insert`, `remove`, `insert_resource`,
  `remove_resource`, `send_event`, `add`, `apply`).
- `Name(pub String)`: reflejado como `Struct` `omega_ecs::Name` con un campo `value`.
- `schedule`: `Phase` (`PreUpdate`, `Update`, `PostUpdate`, `Render`), `Schedule`
  (`add_system`, `add_exclusive_system`, `run`, `run_phase`, `batches`, `set_parallel`),
  `system(name, closure).reads::<T>().writes::<T>().reads_resource::<R>()...`,
  `SystemContext` (`query`, `get`, `get_mut`, `resource`, `resource_mut`, `commands`).
- `EcsError` (`thiserror`).

## Diseño

- Columnas tipo-borradas por arquetipo en `storage`, el único módulo con `unsafe`.
- El acceso paralelo pasa por una vista `Shared` que solo se crea desde `&mut World`, con un
  indicador atómico lectores/escritor por columna y recurso: un conflicto es un error, nunca
  comportamiento indefinido.
- Determinismo: sin `HashMap` aleatorio; lotes del scheduler por orden de inserción; `Commands`
  aplicados al final de cada fase en orden de sistema.
