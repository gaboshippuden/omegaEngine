# omegaEngine

Motor procedural de zombies en Rust, desde cero. La especificación completa y vinculante está en
[docs/ENGINE_SPEC.md](docs/ENGINE_SPEC.md): **léela entera al empezar cada sesión**.

## Estado

- **Hito activo: M0 — Bootstrap** (ver sección 10 de la spec).

## Recordatorios clave (resumen; la spec manda)

- Sin engines de terceros. Solo las dependencias de la sección 4; cualquier otra se propone y se espera OK. Registrar en `docs/DEPENDENCIES.md`.
- Planificar y esperar confirmación antes de cambios de más de ~200 líneas o que toquen más de un crate.
- Cerrar cada tarea con: `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, y arrancar el editor (`cargo run -p editor`).
- Determinismo sagrado en la generación (sin RNG global, sin HashMap con estado aleatorio, sin tiempo real).
- `unsafe` solo en `ecs::storage`, `render::gpu` y FFI, con `// SAFETY:`.
- Sin `unwrap()`/`panic!` en runtime; errores con `thiserror`.
- ADRs en `docs/adr/NNNN-titulo.md`. Commits Conventional Commits.
