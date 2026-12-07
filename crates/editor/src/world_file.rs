//! Puente entre [`WorldGenState`] y los saves `.oef` (omegaEngine file) (`omega_world::save`).

use omega_procgen::DensityGraph;
use omega_terrain::EditLog;
use omega_world::save::WorldSave;

use crate::worldgen::WorldGenState;

/// Captura el mundo actual (semilla, grafo y ediciones) para guardarlo.
///
/// # Errors
/// Si el grafo no se puede serializar.
pub fn to_save(state: &WorldGenState) -> Result<WorldSave, String> {
    Ok(WorldSave {
        seed: state.seed(),
        graph_ron: state.graph().to_ron().map_err(|e| e.to_string())?,
        edits: state.edits().edits().to_vec(),
        engine_version: env!("CARGO_PKG_VERSION").to_owned(),
    })
}

/// Sustituye el mundo actual por el de `save`. Si el grafo guardado no es válido no cambia
/// nada.
///
/// # Errors
/// Si el grafo del save no carga.
pub fn apply_save(state: &mut WorldGenState, save: WorldSave) -> Result<(), String> {
    let graph = DensityGraph::from_ron(&save.graph_ron).map_err(|e| e.to_string())?;
    state.load_world(graph, save.seed, EditLog::from_edits(save.edits));
    Ok(())
}

/// Mundo nuevo: grafo por defecto, semilla por defecto y sin ediciones.
///
/// # Errors
/// Si el grafo por defecto no carga.
pub fn new_world(state: &mut WorldGenState) -> Result<(), String> {
    let graph = DensityGraph::default_graph().map_err(|e| e.to_string())?;
    state.load_world(graph, crate::worldgen::DEFAULT_SEED, EditLog::new());
    Ok(())
}
