# Dependencias

Registro obligatorio (spec §3.5). Solo crates de la lista aprobada (spec §4); cualquier otro se
propone con motivo, alternativa propia y coste, y espera aprobación.

`Cargo.toml` raíz solo declara en `[workspace.dependencies]` lo que ya se usa (cargo avisa de
dependencias sin usar); al empezar a usar una de la tabla "Previstas" se mueve a "En uso".

## En uso

| Crate | Versión | Usado en | Para qué |
|---|---|---|---|
| `wgpu` | 30 | `omega_render` | API gráfica. Fijada a 30 (no 31) porque `egui-wgpu` 0.38 requiere `wgpu ^30`. |
| `winit` | 0.30.13 | `omega_platform` | Ventana, eventos, teclado. 0.31 está en beta y `egui-winit` 0.38 requiere `^0.30.13`. |
| `glam` | 0.34 | `omega_core` (re-export `math`) | Vectores, matrices, quaterniones. |
| `thiserror` | 2 | librerías | Errores tipados. |
| `anyhow` | 1 | `apps/*` (solo binarios) | Errores en `main`. |
| `tracing` | 0.1 | todo el motor | Logging estructurado. |
| `tracing-subscriber` | 0.3 (feature `env-filter`) | `omega_core::log` | Salida de logs y filtro por `RUST_LOG`. |
| `puffin` | 0.20 | `omega_core::profiling` | Zonas de profiling. |
| `egui` | 0.38 (feature `default_fonts`) | `omega_editor_ui`, `omega_editor` | Widgets inmediatos del editor. Sin `default_fonts` no hay texto. |
| `egui-wgpu` | 0.38 | `omega_editor_ui`, `omega_editor::viewport` | Pintar egui con wgpu; texturas nativas para viewports. |
| `egui-winit` | 0.38 | `omega_editor_ui` | Eventos de ventana para egui. |
| `serde` | 1 (feature `derive`) | `omega_editor`, `omega_editor_ui` | Serialización de layout y tema. |
| `ron` | 0.12 | `omega_editor::layout`, `omega_editor_ui::theme` | `editor_layout.ron`, `assets/editor/theme.ron`. |
| `rayon` | 1.12 | `omega_jobs` | Pool de hilos del job system. |
| `syn` | 2 (feature `full`) | `omega_reflect_derive` | Parseo del `#[derive(Reflect)]`. Fuera de la lista §4: aprobado por el usuario el 2026-12-07. |
| `quote` | 1 | `omega_reflect_derive` | Generación de código del derive. Aprobado 2026-12-07. |
| `proc-macro2` | 1 | `omega_reflect_derive` | Tokens del derive. Aprobado 2026-12-07. |
| `bincode` | =2.0.1 (sin features por defecto; `serde`, `std`) | `omega_world::save` | Cuerpo de los saves `.oef` (omegaEngine file). Fijada a 2.0.1: la 3.0.0 está sin revisar. |
| `lz4_flex` | 0.14 | `omega_world::save` | Compresión de saves (tamaño antepuesto, comprobado antes de descomprimir). |
| `rfd` | 0.18 | `apps/editor` | Diálogos Abrir/Guardar mundo. |

## Previstas (aprobadas, aún sin usar)

| Crate | Versión prevista | Hito | Notas |
|---|---|---|---|
| `egui_dock` | 0.23 | — | No usado: las áreas estilo Blender son propias (ADR 0003). Se mantiene aprobado por si un editor necesita pestañas internas. |
| `puffin_egui` | — | M1 | **Conflicto:** la última (0.30) requiere egui 0.33, incompatible con egui 0.38. Opciones a decidir en M1: esperar versión nueva, panel de profiler propio leyendo `puffin` directamente, o fijar otra versión. |
| `crossbeam` | 0.8 | — | Aprobado; no hizo falta en el job system de M2 (`Mutex<BinaryHeap>` + rayon). |
| `xxhash-rust` | 0.8 | M3 | Hash estable para semillas. |
| `gilrs` | 0.11 | M5 | Gamepad. |
| `image`, `gltf` | 0.25 / 1.4 | M6 | Bakers. |
| `cpal` | 0.18 | M8 | Audio. |
| `proptest`, `criterion` | 1.12 / 0.8 | M3 | Tests de propiedades y benchmarks. |

## Rechazadas / sustituidas por código propio

| Crate | Motivo |
|---|---|
| `pollster` | No aprobado. Sustituido por `omega_core::task::block_on` (~20 líneas, sin `unsafe`). |
