# 0001 — Layout del workspace y nombres de paquetes

**Estado:** aceptado (M0, 2026-12-07)

## Contexto
La spec (§5) define carpetas `crates/core`, `crates/editor`, `crates/game`, `apps/editor`,
`apps/game`, etc. Dos problemas con usar el nombre de carpeta como nombre de paquete:
- `core` choca con el crate `core` de la biblioteca estándar.
- `editor` y `game` existirían a la vez como librería y como binario.

## Decisión
- Carpetas exactamente como en la spec.
- Librerías con prefijo `omega_` (`omega_core`, `omega_ecs`, …, `omega_editor`, `omega_game`);
  la proc-macro es `omega_reflect_derive` en `crates/reflect/reflect_derive`.
- Binarios `editor` y `game` (así `cargo run -p editor` funciona como pide M0); tools con su nombre.
- Lints en `[workspace.lints]`: `clippy::all = deny`, `clippy::pedantic = warn`,
  `unsafe_code = warn` (con `-D warnings` en CI equivale a deny; los módulos marcados usan
  `#[allow(unsafe_code)]` + `// SAFETY:`). Equivale al `#![deny(clippy::all)]` por crate de §6.
- Los crates vacíos no declaran dependencias internas hasta usarlas (cargo avisa de las no usadas).
  La regla de §5 se mantiene: `omega_core` no depende de nada interno; `omega_game` nunca depende
  de `omega_editor`.

## Alternativas
- Renombrar carpetas (`crates/omega_core`): rompe la estructura de la spec.
- `[lib] name = "core"` con paquete distinto: sigue chocando con `core` en los `use`.

## Consecuencias
Los `use` son `omega_core::…`. Si en el futuro `omega_platform` y `omega_render` crecen, la app
une ambos: la plataforma entrega un `Arc<Window>` y el render no depende de `omega_platform`.
