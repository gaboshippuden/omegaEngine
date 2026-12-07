//! Estado compartido del generador de mundo en el editor (contrato M3 fase 2).
//!
//! Lo leen el viewport (terreno con streaming), el editor de nodos (`WorldGen`), el Mapa 2D y
//! el navegador de semillas. Quien cambie el grafo o la semilla llama a [`WorldGenState::touch`]
//! (o usa los setters): `revision` sube y los consumidores regeneran lo que dependa de él.

use std::sync::Arc;

use omega_procgen::{CompiledGraph, DensityGraph, GraphError};

/// Semilla inicial del editor.
pub const DEFAULT_SEED: u64 = 1234;

/// Grafo de densidad + semilla activos y su versión compilada.
pub struct WorldGenState {
    graph: DensityGraph,
    seed: u64,
    revision: u64,
    compiled: Option<Arc<CompiledGraph>>,
    error: Option<String>,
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
