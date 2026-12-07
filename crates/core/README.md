# omega_core

Tipos base, ids, matemáticas extra, coordenadas, errores, logging y profiling.
No depende de ningún otro crate del workspace.

**API pública (M0):**
- `log::init()`: inicializa `tracing-subscriber` (filtro por `RUST_LOG`).
- `profiling::{set_enabled, new_frame}` y las macros `profile_scope!` / `profile_function!` (puffin).
- `task::block_on(fut)`: ejecutor mínimo para inicialización async (p. ej. wgpu).
- `CoreError`.
- Re-exporta `glam` como `omega_core::math`.
