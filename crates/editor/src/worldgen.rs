//! Estado compartido del generador de mundo en el editor (contrato M3 fase 2).
//!
//! Lo leen el viewport (terreno con streaming), el editor de nodos (`WorldGen`), el Mapa 2D y
//! el navegador de semillas. Quien cambie el grafo o la semilla llama a [`WorldGenState::touch`]
//! (o usa los setters): `revision` sube y los consumidores regeneran lo que dependa de él.
//!
//! Las ediciones de terreno (M4) van aparte: cambian `edit_generation` y dejan cajas
//! "sucias" ([`WorldGenState::take_dirty`]) para que el viewport remalle solo esa zona.

use std::sync::Arc;

use omega_core::math::DVec3;
use omega_core::voxel::DensityField;
use omega_procgen::{CompiledGraph, DensityGraph, GraphError};
use omega_terrain::{EditLog, TerrainEdit, edit_sample};

/// Semilla inicial del editor.
pub const DEFAULT_SEED: u64 = 1234;

/// Grafo de densidad + semilla activos y su versión compilada.
pub struct WorldGenState {
    graph: DensityGraph,
    seed: u64,
    revision: u64,
    compiled: Option<Arc<CompiledGraph>>,
    error: Option<String>,
    edits: Arc<EditLog>,
    edit_generation: u64,
    dirty: Vec<(DVec3, DVec3)>,
}

impl WorldGenState {
    /// Grafo por defecto (`assets/worldgen/default.ron`) con [`DEFAULT_SEED`].
    ///
    /// # Errors
    /// Si el grafo por defecto no carga.
    pub fn new() -> Result<Self, GraphError> {
        let mut s = Self {
            graph: DensityGraph::default_graph()?,
            seed: DEFAULT_SEED,
            revision: 0,
            compiled: None,
            error: None,
            edits: Arc::new(EditLog::new()),
            edit_generation: 0,
            dirty: Vec::new(),
        };
        s.recompile();
        Ok(s)
    }

    #[must_use]
    pub fn graph(&self) -> &DensityGraph {
        &self.graph
    }

    /// Acceso mutable al grafo. Tras editarlo, llamar a [`WorldGenState::touch`].
    pub fn graph_mut(&mut self) -> &mut DensityGraph {
        &mut self.graph
    }

    pub fn set_graph(&mut self, graph: DensityGraph) {
        self.graph = graph;
        self.touch();
    }

    #[must_use]
    pub fn seed(&self) -> u64 {
        self.seed
    }

    pub fn set_seed(&mut self, seed: u64) {
        if seed != self.seed {
            self.seed = seed;
            self.touch();
        }
    }

    /// Sube cada vez que cambia el grafo o la semilla.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Último grafo compilado válido (se conserva el anterior si el nuevo no compila).
    #[must_use]
    pub fn compiled(&self) -> Option<&Arc<CompiledGraph>> {
        self.compiled.as_ref()
    }

    /// Error de la última compilación, si falló.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Ediciones de terreno activas.
    #[must_use]
    pub fn edits(&self) -> &Arc<EditLog> {
        &self.edits
    }

    /// Sube con cada cambio de las ediciones.
    #[must_use]
    pub fn edit_generation(&self) -> u64 {
        self.edit_generation
    }

    /// Añade ediciones al final (las no finitas se descartan).
    pub fn push_edits(&mut self, edits: &[TerrainEdit]) {
        if edits.is_empty() {
            return;
        }
        let log = Arc::make_mut(&mut self.edits);
        for e in edits {
            if log.push(*e) {
                self.dirty.push(e.bounds());
            }
        }
        self.edit_generation += 1;
    }

    /// Deja solo las primeras `len` ediciones (deshacer).
    pub fn truncate_edits(&mut self, len: usize) {
        if len >= self.edits.len() {
            return;
        }
        for e in &self.edits.edits()[len..] {
            self.dirty.push(e.bounds());
        }
        Arc::make_mut(&mut self.edits).truncate(len);
        self.edit_generation += 1;
    }

    /// Cajas (m) cambiadas por ediciones desde la última llamada.
    pub fn take_dirty(&mut self) -> Vec<(DVec3, DVec3)> {
        std::mem::take(&mut self.dirty)
    }

    /// Reemplaza todo el mundo (cargar un save o "Nuevo"): grafo, semilla y ediciones.
    /// Sube `revision` (los consumidores regeneran todo).
    pub fn load_world(&mut self, graph: DensityGraph, seed: u64, edits: EditLog) {
        self.graph = graph;
        self.seed = seed;
        self.edits = Arc::new(edits);
        self.edit_generation += 1;
        self.dirty.clear();
        self.recompile();
        // Aunque el grafo no compile, el estado cambió: forzar la regeneración.
        if self.error.is_some() {
            self.revision += 1;
        }
    }

    /// Densidad en `p` con las ediciones aplicadas (`None` sin grafo compilado).
    #[must_use]
    pub fn density_at(&self, p: DVec3) -> Option<f64> {
        self.density_before(p, self.edits.len())
    }

    /// Densidad en `p` aplicando solo las primeras `count` ediciones.
    #[must_use]
    pub fn density_before(&self, p: DVec3, count: usize) -> Option<f64> {
        let field = self.compiled.as_ref()?;
        let edits = self.edits.affecting_point_before(p, count);
        let sample = edit_sample(p, field.sample(p), &edits);
        Some(f64::from(sample.density))
    }

    /// Marca el grafo como cambiado: recompila y sube `revision` si compila.
    pub fn touch(&mut self) {
        self.recompile();
    }

    fn recompile(&mut self) {
        match self.graph.compile(self.seed) {
            Ok(c) => {
                self.compiled = Some(Arc::new(c));
                self.error = None;
                self.revision += 1;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }
}

/// Campo de texto para una semilla `u64` exacta (un `DragValue` pasa por `f64` y redondea
/// semillas grandes). Aplica al pulsar Intro o perder el foco; `true` si cambió.
pub fn seed_edit(ui: &mut egui::Ui, id_salt: &str, seed: &mut u64) -> bool {
    let id = ui.scope_id().with(("seed_edit", id_salt));
    // Texto en edición y semilla que mostraba al empezar (solo mientras tiene foco).
    let (mut text, original) = ui
        .data_mut(|d| d.get_temp::<(String, u64)>(id))
        .unwrap_or_else(|| (seed.to_string(), *seed));
    let response = ui.add(egui::TextEdit::singleline(&mut text).desired_width(175.0));
    let mut changed = false;
    if response.lost_focus() {
        // Solo si el usuario tecleó otra semilla: si la semilla cambió por otro lado
        // (p. ej. botón "Aleatoria") mientras tenía foco, no se pisa.
        if let Ok(value) = text.trim().parse::<u64>()
            && value != original
            && value != *seed
        {
            *seed = value;
            changed = true;
        }
        ui.data_mut(|d| d.remove::<(String, u64)>(id));
    } else if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, (text, original)));
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_mark_dirty_and_truncate() {
        use omega_terrain::{BrushShape, EditOp};
        let mut s = WorldGenState::new().unwrap_or_else(|e| panic!("{e}"));
        let rev = s.revision();
        let e = TerrainEdit {
            op: EditOp::Dig,
            shape: BrushShape::Sphere,
            center: [0.0, 0.0, 0.0],
            radius: 3.0,
            strength: 1.0,
        };
        s.push_edits(&[e, e]);
        assert_eq!(s.edits().len(), 2);
        assert_eq!(s.take_dirty().len(), 2);
        assert_eq!(s.revision(), rev, "editar no regenera todo");
        s.truncate_edits(1);
        assert_eq!(s.edits().len(), 1);
        assert_eq!(s.take_dirty().len(), 1);
        assert!(
            s.density_at(DVec3::ZERO).is_some_and(|d| d < 0.0),
            "centro excavado"
        );
    }

    #[test]
    fn seed_change_bumps_revision() {
        let mut s = WorldGenState::new().unwrap_or_else(|e| panic!("{e}"));
        let r = s.revision();
        s.set_seed(7);
        assert!(s.revision() > r);
        assert!(s.compiled().is_some());
        s.set_seed(7);
        assert_eq!(s.seed(), 7);
    }
}
