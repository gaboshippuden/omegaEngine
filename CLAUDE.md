# omegaEngine

Motor procedural **genérico** en Rust, desde cero, con editor de proyectos tipo Unity/Godot: el usuario construye sus juegos como proyectos independientes, con la lógica en Rust y recarga en caliente (ADR 0008). El juego de zombies es solo el primer proyecto del usuario (spec §1.1). La especificación completa y vinculante está en
[docs/ENGINE_SPEC.md](docs/ENGINE_SPEC.md): **léela entera al empezar cada sesión**.

## Estado

- M0 — Bootstrap: **cerrado** (2026-12-07, CI en verde).
- M1 — Cascarón del editor: **cerrado** (2026-12-07, CI en verde).
- M2 — Núcleo: **cerrado** (2026-12-07, CI en verde).
- M3 — Terreno: **cerrado** (2026-12-07, CI en verde).
- M4 — Ediciones y guardado: **cerrado** (2026-12-07, CI en verde).
- Hoja de ruta reordenada el 2026-12-07 (ADR 0008).
- **Hito activo: M5 — Proyectos y escenas** (ver sección 10 de la spec).

## Recordatorios clave (resumen; la spec manda)

- Sin engines de terceros. Solo las dependencias de la sección 4; cualquier otra se propone y se espera OK. Registrar en `docs/DEPENDENCIES.md`.
- Planificar y esperar confirmación antes de cambios de más de ~200 líneas o que toquen más de un crate.
- Cerrar cada tarea con: `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, y arrancar el editor (`cargo run -p editor`).
- Determinismo sagrado en la generación (sin RNG global, sin HashMap con estado aleatorio, sin tiempo real).
- `unsafe` solo en `ecs::storage`, `render::gpu` y FFI, con `// SAFETY:`.
- Sin `unwrap()`/`panic!` en runtime; errores con `thiserror`.
- ADRs en `docs/adr/NNNN-titulo.md`. Commits Conventional Commits.
