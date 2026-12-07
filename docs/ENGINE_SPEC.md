# Instrucciones para Claude Code: motor procedural en Rust (desde cero)

Especificación de trabajo para Claude Code. Diciembre 2026.

## 1. Visión

Un motor procedural propio y **genérico** en Rust para mundos procedurales enormes, inspirado en la arquitectura de No Man's Sky. Se usará en varios proyectos; el primero es un juego de supervivencia de zombies, que sirve de proyecto de referencia para validar el motor:

- **Mundo determinista:** todo sale de una semilla `u64`. El mismo seed produce el mismo mundo en cualquier máquina.
- **Semilla + deltas:** nunca se guarda el mundo generado, solo lo que el jugador cambia.
- **Streaming continuo:** generar, mallar, poblar y simular alrededor del jugador sin pantallas de carga.
- **Terreno volumétrico** (campos de densidad) con cuevas, overhangs y excavación.
- **Multitudes masivas:** cientos de agentes activos con simulación por niveles de detalle; miles en estado abstracto (primer uso: hordas de zombies).
- **Editor integrado** con interfaz estilo Blender: workspaces en tabs, áreas divisibles y editores intercambiables.
- **Editor de proyectos tipo Unity/Godot:** el usuario crea sus juegos como proyectos independientes con todas las herramientas del editor (escenas, prefabs, assets, mundos, lógica en Rust con recarga en caliente, play-in-editor, exportar). Ver ADR 0008.

### 1.1 Alcance: motor genérico (decisión del 2026-12-07)

- El motor **no** es un motor de zombies. Los crates del motor (`core` … `editor`) no contienen lógica, nombres ni contenido específicos de un juego.
- Lo específico de un juego (zombies, hordas como concepto de juego, loot, inventario, combate concretos) vive en el **proyecto** de ese juego, fuera del repositorio del motor, escrito por el usuario con las herramientas del editor (§7.12, §7.13; ADR 0008).
- Cuando la spec habla de zombies/hordas en un sistema del motor (IA, render, guardado, editor), se implementa la **capacidad genérica** (agentes, multitudes, LOD de simulación, grupos abstractos) y el juego la especializa.
- Los hitos M9–M11 se validan con el juego de referencia (el primer proyecto del usuario), pero el código del motor resultante debe servir a cualquier proyecto.

## 2. Qué significa "desde cero"

- **No** se usa ningún engine ni framework de juegos de terceros: nada de Bevy, Fyrox, macroquad, ggez ni similares. ECS, scheduler, renderer, mundo, física, IA, animación, guardado y editor son código propio.
- **Sí** se permiten bibliotecas de bajo nivel que no imponen arquitectura (lista en la sección 4). Reescribir drivers gráficos, ventanas o parsers de imágenes no aporta nada al juego.
- Cualquier dependencia nueva fuera de la lista requiere aprobación explícita (ver reglas).

## 3. Reglas de trabajo para Claude Code

1. **Lee antes de tocar.** Al iniciar una tarea, lee este archivo, `docs/adr/` y el código del crate afectado.
2. **Una tarea a la vez**, tomada del hito activo (sección 10). No avances de hito sin que se cumplan sus criterios de aceptación.
3. **Planifica primero** cualquier cambio de más de ~200 líneas o que toque más de un crate: escribe el plan, espera confirmación y luego implementa.
4. **Cierra cada tarea así:** `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, y ejecutar el binario del editor para comprobar que arranca. Si algo falla, arréglalo antes de reportar.
5. **Dependencias:** no añadas crates fuera de la lista aprobada. Si crees que hace falta uno, propónlo con motivo, alternativa propia y coste estimado, y espera respuesta. Registra cada dependencia en `docs/DEPENDENCIES.md`.
6. **Determinismo es sagrado:** nada de `rand::thread_rng`, `HashMap` con estado aleatorio, tiempo real ni orden de hilos dentro de la generación. Los tests de hash dorado (sección 9) nunca se actualizan sin decir por qué.
7. **`unsafe`** solo en módulos marcados (`ecs::storage`, `render::gpu`, FFI) y con un comentario `// SAFETY:` que explique la invariante.
8. **Sin `panic!` / `unwrap()` en caminos de runtime.** Usa `Result` con errores tipados (`thiserror`). `expect` solo en inicialización con mensaje claro.
9. **Decisiones de arquitectura** se documentan como ADR corto en `docs/adr/NNNN-titulo.md` (contexto, decisión, alternativas, consecuencias).
10. **Pregunta cuando haya ambigüedad de diseño de juego**; decide tú en detalles técnicos menores y dilo en el resumen.
11. **Commits pequeños** con mensajes tipo Conventional Commits (`feat(terrain): ...`, `fix(editor): ...`).
12. **Rendimiento medible:** toda función de sistema caliente lleva zona de profiling. No optimices sin medir; no hagas regresiones sin decirlo.

## 4. Stack y dependencias aprobadas

| Área | Crate | Uso |
|---|---|---|
| Gráficos | `wgpu` | API gráfica (Vulkan/DX12/Metal) |
| Ventana e input | `winit` | Ventana, eventos, teclado, ratón |
| Gamepad | `gilrs` | Mandos |
| Matemáticas | `glam` | Vectores, matrices, quaterniones |
| Paralelismo | `rayon`, `crossbeam` | Pool de hilos y canales para el job system propio |
| UI del editor | `egui`, `egui-wgpu`, `egui-winit`, `egui_dock` | Interfaz inmediata y docking de paneles |
| Shaders | `naga` (vía wgpu) | WGSL; validación en build |
| Imágenes | `image` | Carga de texturas en el baker |
| Modelos | `gltf` | Importación de assets en el baker |
| Audio | `cpal` | Salida de audio; mezclador propio |
| Serialización | `serde`, `ron`, `bincode` | Configs y layouts (RON), saves y assets cocinados (bincode) |
| Compresión | `lz4_flex` | Deltas y assets cocinados |
| Hash | `xxhash-rust` | Hash estable para semillas y assets |
| Errores y logs | `thiserror`, `anyhow` (solo binarios), `tracing`, `tracing-subscriber` | Errores y logging |
| Profiling | `puffin` + `puffin_egui` | Profiler integrado en el editor |
| Diálogos | `rfd` | Abrir y guardar archivos en el editor |
| Tests | `proptest`, `criterion` | Tests de propiedades y benchmarks |

Todo lo demás es propio: ECS, scheduler, reflexión, ruido, mallado, física, pathfinding, animación, render graph, sistema de assets y editor. El ruido en particular **debe** ser propio para que una actualización de crate nunca cambie el mundo generado.

**Nota sobre la UI:** egui es una biblioteca de widgets, no un engine; es la excepción pragmática para no gastar meses en un toolkit de UI. Toda la lógica del editor (workspaces, áreas, undo, selección, gizmos, editor de nodos) es propia. Si más adelante se quiere UI 100 % propia, se encapsula detrás del crate `editor_ui`.

## 5. Estructura del repositorio

Workspace de Cargo:

```
/crates
  core/         tipos base, ids, math extra, coordenadas, errores, profiling
  ecs/          ECS por arquetipos, queries, recursos, eventos, commands
  jobs/         scheduler de sistemas y job system sobre rayon
  reflect/      reflexión propia + derive macro (reflect_derive/)
  platform/     ventana, input, tiempo, bucle principal
  render/       dispositivo wgpu, render graph, materiales, GPU culling, instancing
  assets/       handles, carga async, hot-reload, formato cocinado
  procgen/      ruido, grafos de densidad, biomas, RNG determinista
  terrain/      chunks, octree LOD, Transvoxel, ediciones
  world/        streaming, sectores, origen flotante, prioridades
  physics/      colisión, controlador de personaje, raycasts
  ai/           flow fields, director, LOD de simulación, multitudes/grupos abstractos
  anim/         esqueletos, blending, VAT
  audio/        mezclador, espacialización
  save/         semilla + deltas, versionado
  editor_ui/    capa sobre egui: tema, widgets, docking
  editor/       workspaces, áreas, herramientas, undo, PIE, proyectos, carga de la lógica del proyecto
/apps
  editor/       binario del editor (mínimo: arranca `omega_editor`)
  game/         runtime genérico: carga y ejecuta un proyecto exportado (sin editor)
/templates
  project/      plantilla de proyecto nuevo (incluye el crate `game/` y el grafo por defecto)
/tools
  asset_baker/  glTF/imagenes -> formato cocinado
  vat_baker/    animaciones -> texturas de vértices
  seed_probe/   CLI: genera y hashea regiones para tests
/assets         fuente (glTF, texturas, audio, configs RON)
/docs           spec, ADRs, dependencias
```

Regla de dependencias entre crates: `core` no depende de nada; `editor` puede depender de todo; el crate `game/` de un proyecto depende de los crates del motor pero **nunca** de `editor`. El runtime (`apps/game`) compila sin el editor.

## 6. Convenciones de código

- Rust estable, edición 2024. `#![deny(clippy::all)]` en cada crate; `clippy::pedantic` como warning.
- Nombres en inglés en código; comentarios de diseño pueden ir en español.
- Datos orientados a cache: structs pequeños, arrays planos, nada de `Box<dyn Trait>` en caminos calientes.
- Cada crate tiene `README.md` corto con su responsabilidad y su API pública.
- Tests unitarios junto al código; tests de integración en `tests/`; benchmarks en `benches/`.

## 7. Sistemas del motor

### 7.1 Coordenadas y escala

- Posición de mundo: `WorldPos { sector: IVec3 (i64), local: Vec3 (f32) }`. Sector de 1024 m.
- **Origen flotante:** el render y la física trabajan en f32 relativo al sector de la cámara; al cruzar sector se re-basa todo.
- Unidad: 1.0 = 1 metro.

### 7.2 ECS y scheduler

- ECS por arquetipos (columnas por tipo de componente), entidades con generación, queries tipadas, recursos globales, eventos y `Commands` diferidos.
- Scheduler que agrupa sistemas por fases (`PreUpdate`, `Update`, `PostUpdate`, `Render`) y ejecuta en paralelo los que no tengan conflictos de acceso.
- Job system separado para trabajo largo (generación, mallado) con prioridad y **cancelación** (un chunk que ya no hace falta se descarta).

### 7.3 Reflexión

- `#[derive(Reflect)]` propio que expone campos, tipos, rangos y metadatos (`#[reflect(range = 0.0..1.0)]`).
- Lo usan el panel de Propiedades, la serialización de escenas y el undo. Sin reflexión el editor no escala.

### 7.4 Generación procedural

- RNG: `SplitMix64` / `xxhash` de `(seed, sector, chunk, propósito)`. Cada sistema deriva su propio sub-seed; nunca se comparte un RNG secuencial entre sistemas.
- Ruido propio: OpenSimplex2/Perlin, fBm, ridged, Worley, **domain warping**.
- **Grafo de densidad:** nodos (ruido, operaciones, curvas, máscaras de bioma) serializados en RON, editables en el editor de nodos y evaluados en CPU (y más adelante en compute shader con el mismo resultado).
- Biomas por clima (temperatura, humedad, altitud) con transiciones suaves.

### 7.5 Terreno

- Chunks de 32³ voxels con densidad f32 (o i8 cuantizada) y material u8.
- LOD con octree centrado en el jugador; cada nivel dobla el tamaño del voxel.
- Mallado con **Transvoxel** (implementación propia, siguiendo el paper de Eric Lengyel) para cerrar costuras entre LODs.
- Texturizado triplanar por material.
- Ediciones del jugador como operaciones SDF (esfera, caja, suavizado) guardadas como deltas por chunk.

### 7.6 Streaming del mundo

- Pipeline por chunk: `Density -> Mesh -> Collision -> Population -> Active`, cada etapa un job.
- Prioridad por distancia y por dirección de la cámara; presupuesto de jobs y memoria por frame.
- Descarga con histéresis para evitar parpadeo al moverse en el borde.

### 7.7 Render

- Render graph propio sobre wgpu (pases declarados, recursos transitorios).
- Deferred o forward+ (decidir en ADR tras el prototipo), sombras en cascada, cielo y atmósfera, niebla volumétrica simple.
- GPU culling por instancia para hordas y vegetación; indirect draw.
- Shaders WGSL con hot-reload en el editor.

### 7.8 Física

- Propia y limitada: controlador de personaje con cápsula contra la malla de terreno, raycasts, colisión zombi–zombi por grid espacial (separación, no rigidbody).
- Nada de simulación de rigidbodies generales en la primera versión.

### 7.9 IA y multitudes (primer uso: hordas)

- **LOD de simulación** en 3 niveles:
  - **Cerca (< 60 m):** agente completo, percepción (vista y oído), máquina de estados, animación esquelética.
  - **Medio (60–250 m):** agente simplificado a 10 Hz, flow field, animación VAT instanciada.
  - **Lejos:** sin entidades. Mapa de densidad de población por sector y hordas como objetos abstractos que se mueven por el mapa y se materializan al acercarse.
- **Flow fields** por región hacia objetivos (jugador, ruido, base) en lugar de A* por agente.
- **Director de IA** que dosifica presión según el estado del jugador (salud, munición, tiempo sin combate).
- Objetivo: 500 zombies activos a 60 fps en hardware medio; 1.000 como meta de estiramiento.

### 7.10 Animación

- Esqueletal con blending para los agentes cercanos.
- VAT (texturas de animación de vértices) cocinadas por `vat_baker` para los agentes de nivel medio.

### 7.11 Guardado

- Save = semilla + versión del generador + deltas (terreno, entidades persistentes, inventario, bases, estado de hordas abstractas).
- Formato bincode + lz4 con versión y migraciones.
- Si cambia el generador, el save guarda la versión con la que se creó el mundo.

### 7.12 Proyectos y escenas

- Un **proyecto** es una carpeta independiente del repositorio del motor (estructura en ADR 0008): `project.oeproj` (RON), `editor_layout.ron`, `scenes/*.oescene`, `prefabs/*.oeprefab`, `worlds/*.oef`, `worldgen/*.ron`, `assets/` y el crate `game/`.
- El editor arranca en un **gestor de proyectos** (crear desde plantilla, abrir, recientes). Todas las rutas son relativas al proyecto; nada depende del directorio de trabajo.
- **Escenas** en RON generadas con la reflexión: entidades, componentes y referencias a mundos y assets. **Prefabs**: entidades reutilizables instanciables en escenas.
- Versión del formato en cada archivo y migraciones, igual que los saves.

### 7.13 Gameplay en Rust con recarga en caliente

- La lógica de cada juego vive en el crate `game/` del proyecto (cdylib generado desde la plantilla). Declara componentes (`#[derive(Component, Reflect)]`), recursos y sistemas, y los registra con una macro.
- El editor compila el crate con `cargo build` y lo carga con FFI propia (`LoadLibraryW` / `dlopen`); los errores de compilación se muestran en la Consola.
- **Recarga en caliente** al guardar: serializar con la reflexión los componentes de tipos del proyecto, quitar sus registros, descargar, cargar la nueva versión, registrar y deserializar. El motor nunca guarda punteros a código de una librería descargable.
- **Huella de ABI** (versión de rustc + versión del motor) exportada por la librería; el editor rechaza una que no coincida.
- El motor ofrece componentes y sistemas listos (jugador, cámara, física, agentes…) que el proyecto usa, configura o sustituye.

## 8. Editor estilo Blender

### 8.1 Layout general

- **Barra superior:** menú (Archivo, Editar, Ver, Mundo, Ayuda) y, a la derecha, **tabs de workspace** como en Blender.
- **Área central:** dividida en **áreas** rectangulares. Cada área tiene una cabecera con un **selector de tipo de editor** (igual que Blender), así que cualquier área puede convertirse en viewport, outliner, propiedades, etc.
- Las áreas se dividen y unen arrastrando las esquinas o desde el menú contextual de la cabecera; los bordes se redimensionan arrastrando.
- **Barra de estado inferior:** mensajes, atajos contextuales, seed actual, FPS, memoria, jobs en cola.
- Tema oscuro tipo Blender; tema configurable en RON.

### 8.2 Workspaces (tabs)

Cada workspace es un layout guardado de áreas pensado para un proceso. Se pueden crear, renombrar, duplicar y reordenar.

| Workspace | Para qué | Áreas por defecto |
|---|---|---|
| **Layout** | Escena general, colocar entidades | Viewport 3D, Outliner, Propiedades, Explorador de assets, Consola |
| **WorldGen** | Diseñar el generador de terreno y biomas | Editor de nodos de densidad, Viewport de previsualización, Navegador de semillas, Propiedades del nodo |
| **Terrain** | Editar terreno (deltas), ver LODs y chunks | Viewport con herramientas de esculpido, overlay de chunks/LOD, Propiedades del pincel |
| **Population** | Reglas de flora, ruinas, ciudades, loot | Editor de reglas, Mapa 2D de densidad, Viewport |
| **AI** | Agentes, multitudes, director | Viewport con overlays (flow fields, LOD de simulación, percepción), Gráfica del director, Lista de hordas |
| **Materials** | Materiales y shaders | Editor de nodos de material, Previsualización en esfera, Editor de código WGSL |
| **Animation** | Clips, blending, cocinado VAT | Viewport de personaje, Línea de tiempo, Lista de clips |
| **Play** | Probar el juego dentro del editor | Viewport de juego a pantalla grande, Consola, Profiler mini |
| **Profiler** | Rendimiento | Profiler (puffin), estadísticas de jobs, memoria, GPU timings |

### 8.3 Tipos de editor (los que puede tener un área)

- **Viewport 3D:** cámara orbit/fly, grid, gizmos de mover/rotar/escalar, selección por clic y caja, modos de vista (sólido, wireframe, normales, LOD, materiales), overlays por workspace.
- **Outliner:** árbol de entidades con búsqueda, visibilidad y bloqueo.
- **Propiedades:** inspector generado con reflexión; pestañas laterales (Entidad, Componentes, Mundo, Render) como en Blender.
- **Editor de nodos:** genérico, usado por WorldGen (densidad), Population (reglas) y Materials. Nodos con sockets tipados, preview de valor en hover, grupos y frames.
- **Explorador de assets:** miniaturas, filtros, arrastrar al viewport.
- **Mapa 2D:** vista cenital del mundo generado (altura, bioma, densidad de zombies) con zoom y saltos por coordenada.
- **Navegador de semillas:** probar semillas, guardar favoritas, comparar dos lado a lado.
- **Línea de tiempo:** clips de animación y eventos.
- **Consola/Log:** logs de `tracing` filtrables y comandos (`tp x y z`, `seed 1234`, `spawn <prefab> 200`).
- **Profiler:** puffin_egui integrado.
- **Editor de texto:** WGSL y RON con resaltado básico y recarga al guardar.

### 8.4 Comportamiento

- **Undo/redo** global por patrón comando, incluido el editor de nodos y las ediciones de terreno.
- **Atajos** configurables en RON con valores por defecto tipo Blender: `G/R/S` mover/rotar/escalar, `Tab` alternar modo, `N` panel lateral, `Ctrl+Espacio` maximizar área, `F3` búsqueda de comandos.
- **Búsqueda de comandos** (`F3`) para cualquier acción del editor.
- **Play-in-editor:** `Play` clona el mundo, corre el juego en el viewport y al parar vuelve al estado previo; `Shift+F1` despega el ratón.
- **Hot-reload** de shaders, configs RON, grafos de nodos y texturas sin reiniciar.
- **Persistencia del layout:** workspaces y áreas se guardan en `editor_layout.ron` por proyecto; botón para restaurar el layout por defecto.
- El editor y el juego comparten el mismo mundo y sistemas; el editor solo añade sistemas y UI encima.

## 9. Calidad, tests y rendimiento

- **Tests de hash dorado:** `seed_probe` genera regiones fijas para seeds fijas y compara hashes de densidad y mallas. Corren en CI en Linux y Windows.
- **Tests de propiedades** para ruido (rango, continuidad), Transvoxel (mallas cerradas, sin grietas entre LODs) y serialización (ida y vuelta).
- **Benchmarks** de generación de chunk, mallado y tick de horda.
- **Presupuestos iniciales** (hardware objetivo: GPU tipo RTX 3060 / RX 6600, CPU de 6 núcleos, 1080p):
  - 60 fps en juego con 500 zombies activos.
  - Generar + mallar un chunk 32³: < 2 ms en un hilo.
  - Frame del hilo principal: < 8 ms.
  - Memoria del mundo cargado: < 2 GB.
- **CI:** fmt, clippy con `-D warnings`, tests, build de ambos binarios.

## 10. Hitos

Cada hito tiene criterios de aceptación. Claude Code no empieza el siguiente hasta cumplirlos.

**M0 — Bootstrap**
- Workspace con todos los crates vacíos, CI, `tracing`, `puffin`.
- Ventana con wgpu que limpia la pantalla.
- Aceptación: `cargo run -p editor` abre una ventana; CI en verde.

**M1 — Cascarón del editor**
- egui sobre wgpu, tema oscuro, barra superior con tabs de workspace, áreas divisibles con selector de tipo de editor, barra de estado.
- Viewport 3D con grid y cámara orbit/fly; los demás editores como placeholders.
- Guardar y cargar el layout en RON.
- Aceptación: crear, dividir, unir y cambiar áreas; cerrar y reabrir conserva el layout.

**M2 — Núcleo**
- ECS, scheduler, job system, reflexión con derive, coordenadas con origen flotante.
- Outliner y Propiedades conectados a entidades reales; undo/redo básico.
- Aceptación: crear entidades, editar componentes desde Propiedades, deshacer.

**M3 — Terreno**
- Ruido propio, grafo de densidad, chunks, Transvoxel, LOD octree, streaming con prioridades y cancelación.
- Workspace WorldGen con editor de nodos y preview; Mapa 2D; navegador de semillas.
- Aceptación: volar varios km sin cortes ni grietas; cambiar un nodo actualiza la preview; tests de hash dorado en verde.

**M4 — Ediciones y guardado**
- Herramientas de esculpido en el workspace Terrain; deltas; save/load.
- Aceptación: excavar, guardar, cerrar, recargar y ver el mismo cambio.

**M5 — Proyectos y escenas**
- Gestor de proyectos (crear desde plantilla, abrir, recientes); rutas relativas al proyecto; la lógica del editor sale de `apps/editor` a `omega_editor`.
- Escenas `.oescene` y prefabs `.oeprefab` (RON por reflexión); el mundo `.oef` como asset del proyecto.
- Mallas primitivas (cubo, esfera, cápsula, plano) con material simple; selección por clic y gizmos mover/rotar/escalar.
- Aceptación: crear un proyecto, colocar entidades, guardar, cerrar el editor, reabrir y encontrar proyecto y escena intactos.

**M6 — Gameplay en Rust con recarga en caliente**
- Plantilla del crate `game/`; compilación desde el editor con errores en la Consola; carga dinámica con FFI propia y huella de ABI.
- Protocolo de descarga/recarga que conserva el estado por reflexión; los componentes del proyecto aparecen en Propiedades.
- Aceptación: escribir un componente y un sistema en el proyecto, verlo en Propiedades, cambiar el código y que el editor lo recargue sin perder la escena.

**M7 — Jugador y play-in-editor**
- Física (colisión contra la malla LOD0, raycasts), controlador de personaje con cápsula, cámara en primera/tercera persona, input por acciones con gamepad, play-in-editor con instantánea y restauración.
- Todo expuesto como componentes del motor que el proyecto usa o sustituye.
- Aceptación: caminar y saltar sobre terreno generado y editado dentro del editor; un cambio en el código del proyecto (p. ej. la velocidad) se ve al pulsar Play.

**M8 — Assets**
- Importación de glTF, texturas y audio desde el Explorador de assets, con miniaturas; formato cocinado (`asset_baker`); materiales; arrastrar al viewport. Paleta de materiales del terreno definida por proyecto.
- Aceptación: importar un modelo, colocarlo en la escena, guardar y recargar.

**M9 — Agentes y multitudes (validado con zombies)**
- Flow fields, LOD de simulación, VAT e instancing, grupos abstractos y director, como capacidades genéricas expuestas al proyecto. Workspace AI con overlays.
- Aceptación: en su proyecto, el usuario monta zombies con estas piezas: 500 agentes activos a 60 fps en el hardware objetivo; los grupos lejanos persisten al guardar.

**M10 — Población y ciudades**
- Editor de reglas de flora y props, ruinas y ciudades por grafo de calles y plantillas modulares.

**M11 — Exportar y sistemas de juego**
- Audio, ciclo día/noche, UI de juego (HUD); Archivo > Exportar genera un ejecutable del proyecto con el runtime `apps/game`, sin editor.

## 11. Prompts de arranque para Claude Code

Para la primera sesión:

```
Lee CLAUDE.md completo. Estamos en el hito M0. Propón la estructura del workspace
y los Cargo.toml iniciales siguiendo las secciones 4 y 5, espera mi OK y luego
impleméntalo. Termina con fmt, clippy, tests y ejecutando el editor.
```

Para cada tarea siguiente:

```
Hito actual: M<n>. Siguiente tarea: <tarea>. Lee el código de los crates afectados,
propón un plan corto con archivos a tocar y riesgos, espera OK, implementa,
y reporta: qué cambió, cómo probarlo, qué queda pendiente.
```

Para revisar rendimiento:

```
Abre el workspace Profiler, ejecuta el escenario <x>, identifica las 3 zonas más
caras y propone optimizaciones con impacto estimado. No cambies código todavía.
```
