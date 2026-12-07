# Contrato M3 — Terreno (fase 1)

Acuerdo entre los tres agentes de la fase 1. Vinculante: `crates/core/src/voxel.rs`
(`DensityField`, `VoxelSample`, `ChunkKey`, `ChunkSamples`, `TransitionFaces`, `TerrainMesh`,
constantes). Las APIs de aquí son el **mínimo** (se puede añadir, no renombrar sin avisar).
Motor genérico (ADR 0005): nada específico de un juego.

## Reglas comunes

- **Determinismo (spec §3.6):** misma semilla + misma posición = mismo bit en Linux y Windows.
  - En generación y mallado solo: `+ - * /`, `floor`/`ceil`/`round`/`trunc`, `abs`,
    `min`/`max` y `sqrt` (IEEE exactas).
  - **Prohibido** `mul_add` (FMA depende de la CPU) y `sin`, `cos`, `tan`, `exp`, `ln`, `powf`,
    `atan2`... de `std` (dependen de la libm). Si hace falta una curva, polinomios propios.
  - Sin `HashMap` con `RandomState`, sin RNG global, sin tiempo, sin depender del orden de
    hilos. `BTreeMap`/`Vec`.
- Sin `unwrap()`/`expect()`/`panic!` en runtime; errores con `thiserror`.
- Zonas de profiling (`omega_core::profile_scope!`) en funciones calientes.
- clippy pedantic (`-D warnings` en CI).
- Nadie edita el `Cargo.toml` raíz (ya declara `omega_procgen`, `omega_terrain`,
  `xxhash-rust` con feature `xxh3`). Cada agente añade deps solo al `Cargo.toml` de sus crates.

## Propiedad de archivos

| Agente | Toca | Notas |
|---|---|---|
| A | `crates/procgen/**`, `tools/seed_probe/**`, `.github/workflows/ci.yml` (solo añadir el paso de hash dorado si hace falta) | |
| B | `crates/terrain/**` | |
| C | `crates/world/**` (salvo `transform.rs` y su export), `crates/render/**` (archivos nuevos + exports en `lib.rs`), `docs/adr/0007-*.md` | No tocar `gpu.rs`/`target.rs` salvo añadidos compatibles |

La integración en el editor (`crates/editor`, `apps/*`) es del coordinador.

## A — `omega_procgen`

- `rng`: `SplitMix64` (`new(seed)`, `next_u64`, `next_f64` en `[0,1)`, `range_i64`...).
  `derive_seed(seed: u64, purpose: &str, coords: &[i64]) -> u64` con `xxh3` (estable).
- `noise` (todo `f64`, propio, sin trig):
  - `OpenSimplex2` 2D/3D y `Perlin` 3D con tabla de permutación derivada de la semilla.
  - `Worley` 3D (F1, F2, F2-F1).
  - `fbm`, `ridged`, `billow` sobre cualquier ruido (octavas, lacunaridad, ganancia).
  - Domain warping 3D.
  - Tests de propiedades a mano (bucles con `SplitMix64`): rango acotado, continuidad
    (diferencia pequeña para desplazamientos pequeños), determinismo, semillas distintas
    dan campos distintos.
- `graph`: grafo de densidad serializable en RON (`serde`), evaluado en CPU.
  - `DensityGraph { nodes: Vec<Node>, output: NodeId }` (o equivalente) con nodos: constantes,
    posición (x/y/z), ruido (tipo + parámetros + semilla relativa), fbm/ridged, warp,
    operaciones (`add`, `sub`, `mul`, `min`, `max`, `clamp`, `lerp`, `abs`, `neg`),
    curva por puntos (lineal a trozos), y un nodo de "altura de terreno" típico
    (`y_gradient`: `altura(x,z) - y`).
  - Validación (ciclos, ids inexistentes, tipos) con `GraphError`.
  - `CompiledGraph` que implementa `omega_core::voxel::DensityField` (densidad + material).
    Debe ser rápido: compilar a una lista plana de instrucciones; `sample_chunk` puede
    evaluar por lotes.
  - Metadatos para el futuro editor de nodos: por tipo de nodo, nombre, entradas/salidas con
    nombre y parámetros (vía `omega_reflect` si encaja, o una descripción propia). El
    editor de nodos lo hace el coordinador en la fase 2.
  - Un grafo por defecto con terreno interesante (llanuras + montañas con ridged +
    warping + cuevas simples) en `assets/worldgen/default.ron` y cargable desde código.
- `biome`: clima por posición (temperatura, humedad a partir de ruido de baja frecuencia +
  altitud) y selección de bioma con transiciones suaves (pesos). Bioma -> material.
- `seed_probe` (CLI): genera regiones fijas (lista fija de `(seed, ChunkKey)`) con el grafo por
  defecto, hashea las muestras (`xxh3` de los bits f32) e imprime/compara contra
  `tools/seed_probe/golden.ron`. Test de integración (`cargo test`) que compara con el dorado
  para que el CI lo ejecute en Linux y Windows. Si cambia un hash, el test falla con un
  mensaje que pide justificar la actualización.
- Benchmark `#[ignore]`: muestrear un chunk 32³ (35³ muestras) con el grafo por defecto.
  Objetivo spec: generar + mallar < 2 ms en un hilo (release).

## B — `omega_terrain`

- `mesh`: Transvoxel propio (paper de Eric Lengyel): celdas regulares (Marching Cubes con
  las tablas de Transvoxel, sin ambigüedades) y **celdas de transición** en las caras marcadas
  en `TransitionFaces` (la cara donde el vecino es LOD+1). Las celdas de transición van en
  el chunk fino; usan sus propias muestras de cara a resolución completa, y las celdas
  regulares de esa cara se encogen (offset de la cara, como en el paper).
  - `pub fn mesh_chunk(key: ChunkKey, samples: &ChunkSamples, transitions: TransitionFaces) -> TerrainMesh`.
  - Normales por gradiente central de las muestras (por eso el borde extra).
  - Material por vértice: el del voxel sólido de la arista.
  - Reutilización de vértices dentro del chunk (sin duplicados por arista).
  - Las tablas se escriben como datos propios en Rust (transcritas del paper/código de
    referencia de Lengyel, que es de dominio público/MIT; citar en el doc del módulo).
  - Tests: plano y esfera analíticos -> malla cerrada dentro del chunk (cada arista
    interior compartida por 2 triángulos), normales apuntando al aire, sin triángulos
    degenerados; chunk uniforme -> malla vacía; **sin grietas**: dos chunks vecinos LOD0/LOD1
    con transición -> los vértices de la cara compartida coinciden (tolerancia 1e-4).
- `lod`: octree de LOD centrado en un punto.
  - `LodParams { max_lod, lod0_radius_chunks /* o distancia por nivel */, ... }`.
  - `pub fn select_chunks(center: DVec3, params: &LodParams) -> Vec<(ChunkKey, TransitionFaces)>`
    ordenado deterministamente. Cobertura sin solapes ni huecos dentro del radio total;
    restricción 2:1 (vecinos difieren como mucho 1 LOD) para que Transvoxel funcione;
    `TransitionFaces` marca las caras con vecino más grueso.
  - Tests: sin solapes, sin huecos en una región, 2:1, simetría, determinismo.
- Benchmark `#[ignore]`: mallar un chunk con superficie densa.

## C — `omega_world` (streaming) + `omega_render` (terreno)

- `omega_world::streaming`:
  - `trait ChunkPipeline: Send + Sync { fn build(&self, key, transitions, cancel: &CancelToken) -> Result<Option<TerrainMesh>, PipelineError>; }`
    (`None` = chunk vacío). El coordinador lo implementa con procgen + terrain; C prueba con
    uno falso.
  - `Streamer::new(Arc<JobSystem>, Arc<dyn ChunkPipeline>, StreamParams)`;
    `update(&mut self, wanted: &[(ChunkKey, TransitionFaces)], camera: DVec3, forward: DVec3)`:
    lanza jobs para lo que falta con prioridad por distancia y dirección de cámara,
    cancela jobs de chunks que ya no se quieren, presupuesto de jobs en vuelo y de resultados
    integrados por frame, **histéresis** (no descargar hasta que un chunk lleve N frames o una
    distancia extra fuera del conjunto deseado) y no quitar un chunk grueso hasta que sus
    hijos estén listos (sin huecos durante la transición).
  - `drain_events(&mut self) -> Vec<StreamEvent>` con `Loaded(ChunkKey, Arc<TerrainMesh>)` y
    `Unloaded(ChunkKey)`; estadísticas (`loaded`, `in_flight`, `queued`).
  - Tests con pipeline falso: prioridad, cancelación, presupuesto, histéresis, sin huecos al
    refinar, determinismo del conjunto final.
  - Pipeline por etapas de la spec (`Density -> Mesh -> Collision -> Population -> Active`):
    de momento Density+Mesh dentro de `build`; dejar el enum de etapas preparado.
- `omega_render`:
  - Render graph mínimo propio: pases declarados con nombre, recursos de entrada/salida,
    orden topológico, ejecución sobre un `wgpu::CommandEncoder`. Sin sobre-ingeniería.
  - `TerrainRenderer::new(&Gpu, color_format, depth_format)`; `upsert(key, &TerrainMesh)`,
    `remove(key)`, `render(&mut encoder, color_view, depth_view, view_proj: Mat4,
    camera_sector_origin: DVec3 /* origen flotante en metros */)`. Cada chunk se dibuja con
    un offset = `key.origin_f64() - camera_origin` convertido a f32 (origen flotante).
  - Shader WGSL: iluminación direccional simple + ambiente, **triplanar** por material
    (colores por material de una paleta en un uniform/storage buffer; texturas reales
    después), niebla por distancia. Formatos: los de `omega_render::target`
    (`Rgba8Unorm`, `Depth32Float`).
  - `docs/adr/0007-forward-render.md`: forward ahora (motivos), deferred/forward+ revisable.
  - Tests sin GPU donde se pueda (orden del graph, cálculo de offsets); el shader se valida
    con `naga` vía `wgpu::ShaderModule` en un test que cree un device si hay adaptador
    (si no hay, el test se salta, no falla).

## Cierre de cada agente

- `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace` en verde en su worktree.
- Commits pequeños Conventional Commits con
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Sin push ni merge.
- Informe final: API real (desvíos del contrato), tests, rendimiento medido, pendientes.
