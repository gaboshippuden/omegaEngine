# omega_world

Streaming de chunks, sectores, origen flotante y prioridades.

**API pública:**
- `Transform`: componente de escena genérico (posición, rotación, escala) con `Reflect`.
- `streaming`:
  - `ChunkPipeline` (trait, `Send + Sync`): `build(key, transitions, &CancelToken) ->
    Result<Option<TerrainMesh>, PipelineError>` (`None` = chunk vacío).
  - `Streamer::new(Arc<JobSystem>, Arc<dyn ChunkPipeline>, StreamParams)`;
    `update(&wanted, camera, forward)` cada frame; `drain_events() -> Vec<StreamEvent>`
    (`Loaded(key, Arc<TerrainMesh>)` = upsert, `Unloaded(key)`); `stats()`, `is_idle()`,
    `loaded()`, `mesh(key)`, `stage(key)`, `clear()`, `set_pipeline()`.
  - Prioridad por distancia a la caja del chunk + dirección de cámara (`score`), mapeada a
    `omega_jobs::Priority` por bandas (`job_priority`); cancelación de lo no deseado;
    presupuestos de jobs en vuelo e integraciones por frame; histéresis de descarga por
    frames; cambios de LOD sin huecos ni solapes (los reemplazos se integran en grupo).
  - `Stage` (`Density -> Mesh -> Collision -> Population -> Active`), hoy `build` cubre
    `Density + Mesh`.
  - `contains` / `overlaps`: geometría de claves del octree.
