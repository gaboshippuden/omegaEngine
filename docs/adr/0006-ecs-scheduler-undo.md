# ADR 0006 — ECS, scheduler y undo del editor (M2)

- Estado: aceptado
- Fecha: 2026-12-07

## Contexto

M2 necesita un ECS propio con paralelismo seguro, reflexión para el inspector y un undo que
sobreviva a borrar y recrear entidades.

## Decisión

- **Almacenamiento:** arquetipos con columnas tipo-borradas (`omega_ecs::storage`, único
  módulo con `unsafe`). Cada columna y recurso tiene un flag atómico de préstamo
  (varios lectores o un escritor). Las guardas con flag solo se obtienen desde una vista
  `Shared` creada a partir de `&mut Storage`, así que los accesos sin comprobar de `&self`
  nunca conviven con guardas.
- **Determinismo:** solo `Vec` y `BTreeMap`; queries en orden de creación de arquetipo y
  fila; `free list` LIFO.
- **Scheduler:** fases `PreUpdate → Update → PostUpdate → Render`. Los sistemas declaran
  accesos; dentro de una fase se agrupan en lotes contiguos sin conflicto, en orden de
  inserción (resultado determinista), y cada lote corre bajo `rayon::scope`. Los sistemas
  reciben un `SystemContext` que comprueba los accesos declarados (`UndeclaredAccess`);
  los flags atómicos son la segunda red (`BorrowConflict`, nunca UB). `Commands` por sistema,
  aplicados al final de la fase en orden de inserción.
- **Puente con reflexión:** `World::register_reflect::<T>()` guarda funciones tipo-borradas
  por `type_name` (`BTreeMap`); Propiedades y undo trabajan con `&mut dyn Reflect`.
- **Undo:** `UndoStack<Ctx>` genérico con comandos (`apply`/`revert`/`merge`) y `seal()`.
  Los comandos del editor no guardan `Entity` sino un `EditorId` estable que se resuelve al
  ejecutar, porque rehacer un borrado crea una entidad con otra generación. Las ediciones
  del inspector guardan instantáneas completas del componente (antes/después) por gesto.
- **Componentes genéricos de escena:** `omega_ecs::Name` y `omega_world::Transform`
  (compartidos por editor y juego; el juego no depende del editor).

## Consecuencias

- Añadir un componente editable = derivar `Reflect` + `Clone` + `Default` y registrarlo.
- Pendiente: entidades reservadas en `Commands::spawn`, filtro `Or`, detección de cambios,
  `Events::update` automático, usar el `JobSystem` propio para el scheduler en vez del pool
  global de rayon, Miri en CI.
