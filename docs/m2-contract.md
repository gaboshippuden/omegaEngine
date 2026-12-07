# Contrato M2 — Núcleo

Acuerdo compartido entre los tres agentes de M2. Lo ya escrito en código (`omega_reflect`) es
vinculante; lo descrito aquí como API es el **mínimo** que cada crate debe exponer (se puede
añadir, no quitar ni renombrar sin avisar). El motor es genérico (ADR 0005): nada de nombres
ni lógica de un juego concreto.

## Propiedad de archivos

| Agente | Rama | Toca | No toca |
|---|---|---|---|
| A | `m2/ecs` | `crates/ecs/**` | resto |
| B | `m2/reflect` | `crates/reflect/**` (salvo traits del contrato), `crates/core/src/coords.rs` + export en `core/src/lib.rs` | resto |
| C | `m2/jobs-editor` | `crates/jobs/**`, `crates/editor/src/undo.rs`, `crates/editor/src/inspector.rs` (+ `mod` en `editor/src/lib.rs`) | resto |

`Cargo.toml` raíz ya declara todas las dependencias M2 (`syn`, `quote`, `proc-macro2`, `rayon`,
`crossbeam`) y los crates internos. Nadie edita el `Cargo.toml` raíz. La integración en
`apps/editor`, el shell y el `docs/` es del coordinador tras el merge.

Cambios al contrato de `omega_reflect` (traits en `lib.rs`, `info.rs`, `registry.rs`,
`error.rs`): solo B, y solo añadiendo (métodos con implementación por defecto, variantes nuevas
al final). Avisar en el informe final.

## omega_reflect (B)

Ya existen: `Reflect`, `Typed` (`static_info()`), `Struct`, `ReflectRef/Mut`,
`PrimitiveRef/Mut`, `TypeInfo`, `FieldInfo`, `FieldMeta`, `RangeMeta`, `TypeRegistry`,
`TypeRegistration`, `apply_struct`, impls para primitivos y `String`.

B añade:

- `#[derive(Reflect)]` en `omega_reflect_derive`, re-exportado como `omega_reflect::Reflect`
  (mismo nombre que el trait, como `serde`). Solo structs con campos con nombre (y unit
  structs); otros casos -> error de compilación claro (`syn::Error`).
  - Genera `Typed`, `Reflect`, `Struct`. `clone_value` usa `Clone` (requisito del tipo).
    `apply` usa `apply_struct`.
  - `type_name` = `concat!(module_path!(), "::", "Nombre")`; `short_name` = `"Nombre"`.
  - Atributos de campo: `#[reflect(range = 0.0..1.0)]`, `step = 0.1`, `tooltip = "..."`,
    `read_only`, `hidden`, `skip` (no se expone; `apply` no lo toca).
  - Rutas generadas con `::omega_reflect::...`. Para usarlo dentro del propio crate:
    `extern crate self as omega_reflect;` en `lib.rs`.
  - Tests: compila con rangos, ida y vuelta `clone_value`/`apply`, `field("x")`, metadatos.
- `Reflect` para glam: `Vec2`, `Vec3`, `Vec4`, `Quat`, `IVec3`, `I64Vec3` como `Struct` con
  campos `x,y,z,w` (los que tengan). `type_name` = `"glam::Vec3"`, etc.
- `omega_core::coords`: `WorldPos { sector: I64Vec3, local: Vec3 }`, `SECTOR_SIZE: f32 = 1024.0`,
  normalización (`local` siempre en `[0, SECTOR_SIZE)`), conversión a/desde f64, resta entre
  posiciones (`delta` en f64 y en f32 relativo), `FloatingOrigin { sector }` con
  `to_render(&WorldPos) -> Vec3` y `rebase` al cambiar de sector. `omega_core` no depende de
  nadie: el `impl Reflect for WorldPos` va en `omega_reflect`.
  - Tests de propiedades a mano (sin proptest): normalización idempotente, ida y vuelta f64,
    precisión a 10^7 m del origen.

## omega_ecs (A)

API mínima:

```rust
pub struct Entity { /* index: u32, generation: u32 */ }   // Copy, Eq, Ord, Hash, Debug
impl Entity { pub fn index(self) -> u32; pub fn generation(self) -> u32;
              pub fn to_bits(self) -> u64; pub fn from_bits(u64) -> Self; }

pub trait Component: 'static + Send + Sync {}            // blanket impl para todo T así
pub trait Bundle;                                        // tuplas de componentes (hasta 8+)

pub struct World;
impl World {
    pub fn new() -> Self;
    pub fn spawn(&mut self, bundle: impl Bundle) -> Entity;
    pub fn spawn_empty(&mut self) -> Entity;
    pub fn despawn(&mut self, e: Entity) -> bool;
    pub fn is_alive(&self, e: Entity) -> bool;
    pub fn insert<T: Component>(&mut self, e: Entity, c: T) -> Result<(), EcsError>;
    pub fn remove<T: Component>(&mut self, e: Entity) -> Option<T>;
    pub fn get<T: Component>(&self, e: Entity) -> Option<&T>;
    pub fn get_mut<T: Component>(&mut self, e: Entity) -> Option<&mut T>;
    pub fn entities(&self) -> impl Iterator<Item = Entity>;   // orden determinista
    pub fn entity_count(&self) -> usize;
    pub fn query<Q: QueryData>(&mut self) -> QueryIter<..>;   // (&A, &mut B, Entity, Option<&C>)
    // filtros With<T> / Without<T> (forma libre: query_filtered o tipo Query<Q, F>)
    pub fn insert_resource<R: 'static + Send + Sync>(&mut self, r: R);
    pub fn resource<R>(&self) -> Option<&R>;
    pub fn resource_mut<R>(&mut self) -> Option<&mut R>;
    pub fn remove_resource<R>(&mut self) -> Option<R>;
}
```

- Almacenamiento por arquetipos: columnas tipo-borradas. `unsafe` **solo** en
  `omega_ecs::storage` con `#![allow(unsafe_code)]` local y `// SAFETY:` en cada bloque.
  Probar con Miri si está disponible (opcional; no bloquea).
- Eventos: `Events<T>` doble buffer (`send`, `iter`/`drain`, `update` por frame), guardado como
  recurso.
- `Commands`: buffer diferido (`spawn`, `despawn`, `insert`, `remove`), `apply(&mut World)`.
- Componente genérico `Name(pub String)` con `Reflect` (impl manual, no el derive: es de B).
- Determinismo: nada de `HashMap` con `RandomState`. `BTreeMap` o hash propio (FxHash-like
  escrito a mano, con semilla fija) si hace falta rendimiento.
- **Scheduler** en `omega_ecs::schedule`: fases `PreUpdate`, `Update`, `PostUpdate`, `Render`
  (en ese orden). Cada sistema declara accesos (lectura/escritura por componente y recurso).
  Dentro de una fase, los sistemas sin conflicto se ejecutan en paralelo (`std::thread::scope`
  vale; `rayon` también está disponible); orden de inserción como desempate determinista.
  Los `Commands` se aplican al final de cada fase. API libre, pero que admita algo como
  `schedule.add_system(Phase::Update, sistema)` y `schedule.run(&mut world)`.
- **Puente con reflexión:**

```rust
impl World {
    pub fn register_reflect<T: Component + Reflect + Typed + Default>(&mut self);
    pub fn type_registry(&self) -> &TypeRegistry;
    /// Componentes reflejables de la entidad, ordenados por type_name.
    pub fn reflect_components(&self, e: Entity) -> Vec<&'static TypeInfo>;
    pub fn reflect_component(&self, e: Entity, type_name: &str) -> Option<&dyn Reflect>;
    pub fn reflect_component_mut(&mut self, e: Entity, type_name: &str) -> Option<&mut dyn Reflect>;
    /// Inserta un componente desde un valor reflejado (undo de "quitar componente").
    pub fn insert_reflect(&mut self, e: Entity, value: Box<dyn Reflect>) -> Result<(), EcsError>;
    /// Quita y devuelve el componente como valor reflejado.
    pub fn remove_reflect(&mut self, e: Entity, type_name: &str) -> Option<Box<dyn Reflect>>;
}
```

  `register_reflect` guarda funciones tipo-borradas (get/get_mut/insert/remove) por
  `type_name`. Tests: registrar un componente de prueba con `Reflect` manual, editarlo vía
  `reflect_component_mut` + `apply`, quitar y reinsertar.
- Errores con `thiserror` (`EcsError::NoSuchEntity`, `TypeMismatch`, `NotRegistered`...).

## omega_jobs (C)

```rust
pub enum Priority { Low, Normal, High, Critical }
pub struct JobSystem;          // pool propio sobre rayon::ThreadPool
impl JobSystem {
    pub fn new(threads: usize) -> Result<Self, JobError>;
    pub fn spawn<T: Send + 'static>(&self, priority: Priority,
        job: impl FnOnce(&CancelToken) -> T + Send + 'static) -> JobHandle<T>;
    pub fn queued(&self) -> usize;   // para la barra de estado
    pub fn running(&self) -> usize;
}
pub struct CancelToken;        // is_cancelled()
pub struct JobHandle<T>;       // cancel(), is_finished(), try_take() -> Option<Result<T, JobError>>
                               // drop de un handle sin tomar = cancelar
```

- Cola por prioridad (crossbeam o `Mutex<BinaryHeap>`); FIFO dentro de la misma prioridad.
- Cancelación cooperativa: un job cancelado antes de empezar no se ejecuta; en curso, consulta
  el token. Un panic dentro del job se captura (`catch_unwind`) y se devuelve como
  `JobError::Panicked`, nunca tumba el pool.
- Tests: orden por prioridad (con un pool de 1 hilo), cancelación antes de empezar,
  cancelación en curso, panic capturado, `queued/running`.

## omega_editor: undo e inspector (C)

`crates/editor/src/undo.rs`, genérico (no depende de `omega_ecs`; el coordinador escribe los
comandos concretos):

```rust
pub trait Command<Ctx>: Send {
    fn label(&self) -> &str;
    fn apply(&mut self, ctx: &mut Ctx) -> Result<(), UndoError>;
    fn revert(&mut self, ctx: &mut Ctx) -> Result<(), UndoError>;
    /// Fusiona ediciones continuas (arrastre de un slider). Por defecto no.
    fn merge(&mut self, _next: &dyn Command<Ctx>) -> bool { false }   // o Box<dyn Any>, a elegir
}
pub struct UndoStack<Ctx> { /* límite configurable, por defecto 256 */ }
impl<Ctx> UndoStack<Ctx> {
    pub fn push_and_apply(&mut self, cmd: Box<dyn Command<Ctx>>, ctx: &mut Ctx) -> Result<..>;
    pub fn push_applied(&mut self, cmd: Box<dyn Command<Ctx>>);   // ya aplicado (inspector)
    pub fn undo(&mut self, ctx: &mut Ctx) -> Result<bool, UndoError>;
    pub fn redo(&mut self, ctx: &mut Ctx) -> Result<bool, UndoError>;
    pub fn can_undo/can_redo(&self) -> bool;
    pub fn undo_label/redo_label(&self) -> Option<&str>;
    pub fn clear(&mut self);
}
```

Además un comando genérico de reflexión listo para usar:
`SetValue<Ctx> { label, before: Box<dyn Reflect>, after: Box<dyn Reflect>, target: fn/closure
que resuelve &mut dyn Reflect desde Ctx }` (forma libre; `apply` = `target.apply(after)`).

`crates/editor/src/inspector.rs`, solo depende de `omega_reflect` y `egui`:

```rust
pub struct InspectResponse { pub changed: bool, pub edit_started: bool, pub edit_finished: bool }
pub fn inspect(ui: &mut egui::Ui, id_salt: impl std::hash::Hash, value: &mut dyn Reflect) -> InspectResponse;
```

- Primitivos: `DragValue` (respetando `range`/`step`), `Checkbox`, `TextEdit`; `Slider` si hay
  `range` cerrado en float. `read_only` -> deshabilitado; `hidden` -> no se dibuja; `tooltip`
  -> `on_hover_text`.
- Structs: rejilla etiqueta/valor; structs anidados en `CollapsingHeader`. glam `Vec2/3/4`
  (detectados por `type_name` `glam::*`) en una fila de `DragValue` x/y/z/w.
- `edit_started`/`edit_finished` permiten al llamador tomar la instantánea `before` al empezar
  un arrastre y empujar un único comando al soltar.
- Tests headless con `egui::Context` (`ctx.run`) como en `tests/shell_headless.rs`: un struct de
  prueba con `Reflect` manual (sin el derive de B) se dibuja sin panic; respeta `hidden`.

## Cierre de cada agente

- `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`, todo en verde en su worktree.
- Commits pequeños Conventional Commits con
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Sin `unwrap()`/`panic!` fuera de tests. Docs con backticks (clippy `doc_markdown`).
- Informe final: qué hay, API real (si se desvió del contrato), pendientes.
