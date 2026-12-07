//! Regiones fijas para los tests de hash dorado (spec §9).
//!
//! Cada región = `(semilla, ChunkKey)`; se muestrea con el grafo por defecto
//! (`assets/worldgen/default.ron`) y se hashea con `xxh3` sobre los bits de cada muestra.
//! Un cambio de hash significa que el mundo generado cambió: solo se actualiza el dorado
//! justificándolo en el commit.

use omega_core::math::I64Vec3;
use omega_core::voxel::{ChunkKey, ChunkSamples, DensityField};
use omega_procgen::{DensityGraph, GraphError};
use xxhash_rust::xxh3::Xxh3;

/// Regiones fijas: no cambiar sin regenerar el dorado.
pub const REGIONS: &[(u64, i8, [i64; 3])] = &[
    (1, 0, [0, 0, 0]),
    (1, 0, [-1, -1, 2]),
    (1234, 0, [5, 0, -3]),
    (1234, 2, [-1, 0, 2]),
    (987_654_321, 1, [100, -1, 40]),
    (987_654_321, 4, [3, 0, -4]),
    (42, 0, [31_250, 0, -31_250]), // ~1000 km del origen
];

/// Hash de cada región, en el orden de [`REGIONS`].
///
/// # Errors
/// Si el grafo por defecto no carga o no compila.
pub fn probe() -> Result<Vec<(String, u64)>, GraphError> {
    let graph = DensityGraph::default_graph()?;
    let mut out = Vec::with_capacity(REGIONS.len());
    let mut samples = ChunkSamples::new();
    for &(seed, lod, c) in REGIONS {
        let field = graph.compile(seed)?;
        #[allow(clippy::cast_sign_loss)] // LODs fijos y positivos
        let key = ChunkKey::new(lod as u8, I64Vec3::from_array(c));
        field.sample_chunk(key, &mut samples);
        let mut h = Xxh3::new();
        for s in samples.as_slice() {
            h.update(&s.density.to_bits().to_le_bytes());
            h.update(&[s.material]);
        }
        out.push((format!("seed={seed} lod={lod} coord={c:?}"), h.digest()));
    }
    Ok(out)
}
