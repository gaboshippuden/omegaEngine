# omega_terrain

Chunks de voxels, octree LOD, mallado Transvoxel y ediciones SDF.

## API pública

- `mesh::mesh_chunk(key, &ChunkSamples, TransitionFaces) -> TerrainMesh`: Transvoxel propio
  (celdas regulares + celdas de transición en las caras con vecino LOD + 1). Posiciones
  relativas al origen del chunk en metros, normales por gradiente central, material de la
  esquina sólida, triángulos CCW vistos desde el aire, vértices compartidos por arista.
- `mesh::TRANSITION_WIDTH`: ancho de las celdas de transición (0.5 voxel fino).
- `mesh::tables`: tablas de Lengyel (MIT, fuente citada en el módulo).
- `lod::LodParams { max_lod, lod0_radius_chunks, y_min, y_max }` y
  `lod::select_chunks(center, &params) -> Vec<(ChunkKey, TransitionFaces)>`: octree centrado,
  sin solapes ni huecos, 2:1, ordenado por `ChunkKey`.

## Diseño de las transiciones

Las celdas de transición viven en el chunk **fino** (contrato M3): su cara de media
resolución está en el borde del chunk y coincide arista a arista con las celdas regulares
del vecino grueso; su cara completa está a `TRANSITION_WIDTH` hacia dentro y comparte
vértices con la primera capa de celdas regulares, que se encoge (desplazamiento
`w·(1 - d)` proyectado al plano tangente, sección 4.4 de la tesis de Lengyel).

Limitación conocida: en juntas de aristas/esquinas entre 3+ chunks de LOD distintos
(p. ej. un chunk fino con transición en +X cuyo vecino del mismo LOD en +Y no la tiene)
pueden quedar grietas finas, porque el desplazamiento de un chunk no lo replica su vecino.

## Benchmark

`cargo test -p omega_terrain --release -- --ignored --nocapture`
