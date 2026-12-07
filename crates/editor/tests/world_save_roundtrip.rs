//! Aceptación de M4 sin ventana: excavar, guardar, "cerrar" (estado nuevo), cargar y obtener
//! exactamente las mismas muestras del terreno editado.

use omega_core::math::{DVec3, I64Vec3};
use omega_core::voxel::{ChunkKey, ChunkSamples, DensityField};
use omega_editor::world_file::{apply_save, to_save};
use omega_editor::worldgen::WorldGenState;
use omega_terrain::{BrushShape, EditOp, TerrainEdit, apply_edits};
use omega_world::save::{decode, encode};

fn samples(state: &WorldGenState, key: ChunkKey) -> ChunkSamples {
    let field = state
        .compiled()
        .unwrap_or_else(|| panic!("grafo compilado"));
    let mut s = ChunkSamples::new();
    field.sample_chunk(key, &mut s);
    apply_edits(key, &mut s, &state.edits().affecting(key));
    s
}

#[test]
fn dig_save_reload_same_terrain() {
    let mut state = WorldGenState::new().unwrap_or_else(|e| panic!("{e}"));
    state.set_seed(987_654_321);
    let ground = state
        .density_at(DVec3::new(10.0, 0.0, 10.0))
        .unwrap_or_else(|| panic!("densidad"));
    let center = [10.0, ground, 10.0]; // ~ en la superficie (densidad ≈ metros bajo ella)
    state.push_edits(&[
        TerrainEdit {
            op: EditOp::Dig,
            shape: BrushShape::Sphere,
            center,
            radius: 5.0,
            strength: 1.0,
        },
        TerrainEdit {
            op: EditOp::Add { material: 5 },
            shape: BrushShape::Box,
            center: [20.0, ground + 4.0, 10.0],
            radius: 2.0,
            strength: 1.0,
        },
    ]);
    let keys: Vec<ChunkKey> = [(0, 0), (0, -1), (1, 0), (1, -1)]
        .iter()
        .flat_map(|&(lod, y)| {
            let c = (ground / (32.0 * f64::from(1_u32 << lod))).floor();
            #[allow(clippy::cast_possible_truncation)]
            let cy = c as i64 + y;
            [ChunkKey::new(lod, I64Vec3::new(0, cy, 0))]
        })
        .collect();
    let before: Vec<ChunkSamples> = keys.iter().map(|k| samples(&state, *k)).collect();

    let bytes = encode(&to_save(&state).unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{e}"));
    drop(state); // "cerrar el editor"

    let mut reopened = WorldGenState::new().unwrap_or_else(|e| panic!("{e}"));
    apply_save(
        &mut reopened,
        decode(&bytes).unwrap_or_else(|e| panic!("{e}")),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(reopened.seed(), 987_654_321);
    assert_eq!(reopened.edits().len(), 2);
    for (k, b) in keys.iter().zip(&before) {
        assert_eq!(&samples(&reopened, *k), b, "muestras distintas en {k:?}");
    }
    // El agujero está de verdad: aire en el centro de la excavación.
    let hole = reopened
        .density_at(DVec3::from_array(center) - DVec3::Y)
        .unwrap_or(1.0);
    assert!(hole < 0.0, "densidad en el agujero {hole}");
}
