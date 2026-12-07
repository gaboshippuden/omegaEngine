//! Editor del grafo de densidad (workspace `WorldGen`) sobre [`crate::node_editor`].
//!
//! Edita el [`DensityGraph`] de [`WorldGenState`] y llama a [`WorldGenState::touch`] tras cada
//! cambio. Todas las entradas obligatorias de [`NodeOp`] son `NodeId`, así que el grafo se
//! mantiene siempre conectado: al crear un nodo, desconectar una entrada obligatoria o borrar
//! un nodo del que depende otro, se inserta un `Constant(0)` en su lugar.
//!
//! Las posiciones de los nodos viven en el estado del widget (no en el grafo); se inicializan
//! desde `Node::editor_pos` y se escriben ahí al guardar.

use std::path::{Path, PathBuf};

use egui::{Color32, Ui};
use omega_core::math::DVec3;
use omega_procgen::graph::{
    Axis, FractalKind, Node, NodeId, NodeOp, NodeTypeInfo, ParamInfo, ParamKind, node_type,
    node_types,
};
use omega_procgen::noise::NoiseKind;
use omega_procgen::{DensityGraph, GraphError};

use crate::node_editor::{self, InputSocket, NodeEditorState, NodeGraphView, OutputSocket};
use crate::worldgen::WorldGenState;

/// Grafo usado sin proyecto abierto (relativo al directorio de trabajo).
pub const DEFAULT_GRAPH_PATH: &str = "assets/worldgen/default.ron";

/// Único tipo de socket del grafo de densidad (escalar `f64`).
const SCALAR: node_editor::SocketType = 0;

const FRACTALS: [FractalKind; 3] = [FractalKind::Fbm, FractalKind::Ridged, FractalKind::Billow];
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

/// Ancho del panel de parámetros.
const PARAMS_W: f32 = 240.0;

/// Clave del preview: `(revision, generación, nodo, punto)`.
type PreviewKey = (u64, u64, NodeId, [u64; 3]);

/// Caché del último preview calculado (evita recompilar en cada frame de hover).
#[derive(Debug, Clone, Default)]
pub struct PreviewCache {
    entry: Option<(PreviewKey, String)>,
}

/// Estado de UI del editor de `WorldGen`.
pub struct WorldGenEditor {
    pub view: NodeEditorState<NodeId>,
    /// Punto donde se evalúa el preview en hover (m).
    pub probe: [f64; 3],
    /// Último mensaje (guardado, recarga o errores de E/S).
    pub message: Option<String>,
    /// Archivo del grafo para Guardar/Recargar (el del proyecto abierto).
    pub graph_path: PathBuf,
    /// Sube con cada edición local (la `revision` no sube si el grafo no compila).
    generation: u64,
    preview: PreviewCache,
}

impl Default for WorldGenEditor {
    fn default() -> Self {
        Self {
            view: NodeEditorState::default(),
            probe: [0.0, 0.0, 0.0],
            message: None,
            graph_path: PathBuf::from(DEFAULT_GRAPH_PATH),
            generation: 0,
            preview: PreviewCache::default(),
        }
    }
}

/// Adaptador [`NodeGraphView`] sobre el estado compartido.
pub struct DensityGraphView<'a> {
    pub state: &'a mut WorldGenState,
    pub probe: DVec3,
    preview: &'a mut PreviewCache,
    generation: u64,
    /// Algo cambió el grafo (ya se llamó a `touch`).
    pub changed: bool,
}

impl<'a> DensityGraphView<'a> {
    /// Vista sin caché de preview propia (tests y usos puntuales).
    pub fn new(state: &'a mut WorldGenState, preview: &'a mut PreviewCache) -> Self {
        Self {
            state,
            probe: DVec3::ZERO,
            preview,
            generation: 0,
            changed: false,
        }
    }

    fn commit(&mut self) {
        self.state.touch();
        self.changed = true;
        self.generation += 1;
    }

    fn node(&self, id: NodeId) -> Option<&Node> {
        self.state.graph().nodes.iter().find(|n| n.id == id)
    }

    fn exists(&self, id: NodeId) -> bool {
        self.node(id).is_some()
    }

    /// ¿`from` depende (directa o indirectamente) de `target`?
    fn depends_on(&self, from: NodeId, target: NodeId) -> bool {
        let g = self.state.graph();
        let mut stack = vec![from];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(n) = stack.pop() {
            if n == target {
                return true;
            }
            if !seen.insert(n) {
                continue;
            }
            if let Some(node) = g.nodes.iter().find(|x| x.id == n) {
                stack.extend(node.op.input_ids());
            }
        }
        false
    }

    /// Añade un nodo de tipo `type_name` con valores por defecto. Devuelve su id.
    pub fn add_node(&mut self, type_name: &str) -> Option<NodeId> {
        let info = node_type(type_name)?;
        let graph = self.state.graph_mut();
        let op = new_op(info, &mut |g: &mut DensityGraph| add_constant(g), graph)?;
        let id = next_id(graph)?;
        graph.nodes.push(Node::new(id, op));
        self.commit();
        Some(id)
    }

    /// Hace de `id` la salida del grafo.
    pub fn set_output(&mut self, id: NodeId) -> bool {
        if !self.exists(id) || self.state.graph().output == id {
            return false;
        }
        self.state.graph_mut().output = id;
        self.commit();
        true
    }

    /// Valor del subgrafo de `id` en `probe` (o el error de compilación).
    fn preview_text(&self, id: NodeId) -> String {
        let mut g = self.state.graph().clone();
        g.output = id;
        match g.compile(self.state.seed()) {
            Ok(c) => {
                let p = self.probe;
                format!(
                    "valor en ({:.1}, {:.1}, {:.1}): {:.4}",
                    p.x,
                    p.y,
                    p.z,
                    c.density(p)
                )
            }
            Err(e) => format!("sin preview: {e}"),
        }
    }
}

fn next_id(g: &DensityGraph) -> Option<NodeId> {
    g.nodes
        .iter()
        .map(|n| n.id)
        .max()
        .map_or(Some(0), |m| m.checked_add(1))
}

fn add_constant(g: &mut DensityGraph) -> Option<NodeId> {
    let id = next_id(g)?;
    g.nodes.push(Node::new(id, NodeOp::Constant(0.0)));
    Some(id)
}

fn def_f64(info: &NodeTypeInfo, name: &str) -> f64 {
    info.params
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| match p.kind {
            ParamKind::F64 { default, .. } => Some(default),
            _ => None,
        })
        .unwrap_or(0.0)
}

fn def_u32(info: &NodeTypeInfo, name: &str) -> u32 {
    info.params
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| match p.kind {
            ParamKind::U32 { default, .. } => Some(default),
            _ => None,
        })
        .unwrap_or(0)
}

fn def_enum(info: &NodeTypeInfo, name: &str) -> &'static str {
    info.params
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| match p.kind {
            ParamKind::Enum { default, .. } => Some(default),
            _ => None,
        })
        .unwrap_or("")
}

fn by_name<T: Copy + std::fmt::Debug>(all: &[T], name: &str) -> Option<T> {
    all.iter().copied().find(|v| format!("{v:?}") == name)
}

/// Operación por defecto de un tipo; `feed` crea los nodos que alimentan las entradas
/// obligatorias.
fn new_op(
    info: &NodeTypeInfo,
    feed: &mut dyn FnMut(&mut DensityGraph) -> Option<NodeId>,
    g: &mut DensityGraph,
) -> Option<NodeOp> {
    let noise =
        by_name(&NoiseKind::ALL, def_enum(info, "noise")).unwrap_or(NoiseKind::OpenSimplex3D);
    let seed = def_u32(info, "seed");
    let frequency = def_f64(info, "frequency");
    let octaves = def_u32(info, "octaves");
    let op = match info.name {
        "Constant" => NodeOp::Constant(def_f64(info, "value")),
        "PosX" => NodeOp::PosX,
        "PosY" => NodeOp::PosY,
        "PosZ" => NodeOp::PosZ,
        "Noise" => NodeOp::Noise {
            noise,
            seed,
            frequency,
            coords: omega_procgen::graph::Coords::default(),
        },
        "Fractal" => NodeOp::Fractal {
            fractal: by_name(&FRACTALS, def_enum(info, "fractal")).unwrap_or(FractalKind::Fbm),
            noise,
            seed,
            frequency,
            octaves,
            lacunarity: def_f64(info, "lacunarity"),
            gain: def_f64(info, "gain"),
            coords: omega_procgen::graph::Coords::default(),
        },
        "Warp" => NodeOp::Warp {
            axis: by_name(&AXES, def_enum(info, "axis")).unwrap_or(Axis::X),
            noise,
            seed,
            frequency,
            amplitude: def_f64(info, "amplitude"),
            octaves,
            coords: omega_procgen::graph::Coords::default(),
        },
        "YGradient" => NodeOp::YGradient { height: feed(g)? },
        "Add" => NodeOp::Add(feed(g)?, feed(g)?),
        "Sub" => NodeOp::Sub(feed(g)?, feed(g)?),
        "Mul" => NodeOp::Mul(feed(g)?, feed(g)?),
        "Min" => NodeOp::Min(feed(g)?, feed(g)?),
        "Max" => NodeOp::Max(feed(g)?, feed(g)?),
        "Abs" => NodeOp::Abs(feed(g)?),
        "Neg" => NodeOp::Neg(feed(g)?),
        "Affine" => NodeOp::Affine {
            input: feed(g)?,
            scale: def_f64(info, "scale"),
            offset: def_f64(info, "offset"),
        },
        "Clamp" => NodeOp::Clamp {
            input: feed(g)?,
            min: def_f64(info, "min"),
            max: def_f64(info, "max"),
        },
        "Lerp" => NodeOp::Lerp {
            a: feed(g)?,
            b: feed(g)?,
            t: feed(g)?,
        },
        "Curve" => NodeOp::Curve {
            input: feed(g)?,
            points: vec![(0.0, 0.0), (1.0, 1.0)],
        },
        "Coarse" => NodeOp::Coarse {
            input: feed(g)?,
            cell: def_f64(info, "cell"),
        },
        _ => return None,
    };
    Some(op)
}

/// Referencia mutable a la entrada `idx` de `op` (orden de [`NodeOp::inputs`]).
enum InputSlot<'a> {
    Required(&'a mut NodeId),
    Optional(&'a mut Option<NodeId>),
}

fn input_slot(op: &mut NodeOp, idx: usize) -> Option<InputSlot<'_>> {
    use InputSlot::{Optional, Required};
    let slot = match op {
        NodeOp::Noise { coords: c, .. }
        | NodeOp::Fractal { coords: c, .. }
        | NodeOp::Warp { coords: c, .. } => match idx {
            0 => Optional(&mut c.x),
            1 => Optional(&mut c.y),
            2 => Optional(&mut c.z),
            _ => return None,
        },
        NodeOp::YGradient { height: i }
        | NodeOp::Abs(i)
        | NodeOp::Neg(i)
        | NodeOp::Affine { input: i, .. }
        | NodeOp::Clamp { input: i, .. }
        | NodeOp::Curve { input: i, .. }
        | NodeOp::Coarse { input: i, .. }
            if idx == 0 =>
        {
            Required(i)
        }
        NodeOp::Add(a, b)
        | NodeOp::Sub(a, b)
        | NodeOp::Mul(a, b)
        | NodeOp::Min(a, b)
        | NodeOp::Max(a, b) => match idx {
            0 => Required(a),
            1 => Required(b),
            _ => return None,
        },
        NodeOp::Lerp { a, b, t } => match idx {
            0 => Required(a),
            1 => Required(b),
            2 => Required(t),
            _ => return None,
        },
        _ => return None,
    };
    Some(slot)
}

impl NodeGraphView for DensityGraphView<'_> {
    type Key = NodeId;

    fn node_keys(&self) -> Vec<NodeId> {
        let mut ids: Vec<NodeId> = self.state.graph().nodes.iter().map(|n| n.id).collect();
        ids.sort_unstable();
        ids
    }

    fn title(&self, node: NodeId) -> String {
        let name = self.node(node).map_or("?", |n| n.op.type_name());
        let mut t = format!("{name} #{node}");
        if self.state.graph().output == node {
            t.push_str(" [salida]");
        }
        t
    }

    fn inputs(&self, node: NodeId) -> Vec<InputSocket<NodeId>> {
        let Some(n) = self.node(node) else {
            return Vec::new();
        };
        let info = node_type(n.op.type_name());
        n.op.inputs()
            .into_iter()
            .enumerate()
            .map(|(i, (name, src))| {
                let port = info.and_then(|t| t.inputs.get(i));
                InputSocket {
                    name: name.to_owned(),
                    ty: SCALAR,
                    optional: port.is_some_and(|p| p.optional),
                    tooltip: port.map_or_else(String::new, |p| p.tooltip.to_owned()),
                    source: src.filter(|&s| self.exists(s)).map(|s| (s, 0)),
                }
            })
            .collect()
    }

    fn outputs(&self, node: NodeId) -> Vec<OutputSocket> {
        vec![OutputSocket {
            name: "value".to_owned(),
            ty: SCALAR,
            tooltip: self
                .node(node)
                .and_then(|n| node_type(n.op.type_name()))
                .map_or_else(String::new, |t| t.description.to_owned()),
        }]
    }

    fn can_connect(&self, from: (NodeId, usize), to: (NodeId, usize)) -> bool {
        from.0 != to.0
            && from.1 == 0
            && self.exists(from.0)
            && to.1 < self.inputs(to.0).len()
            && !self.depends_on(from.0, to.0)
    }

    fn connect(&mut self, from: (NodeId, usize), to: (NodeId, usize)) -> bool {
        if !self.can_connect(from, to) {
            return false;
        }
        let graph = self.state.graph_mut();
        let Some(node) = graph.nodes.iter_mut().find(|n| n.id == to.0) else {
            return false;
        };
        let changed = match input_slot(&mut node.op, to.1) {
            Some(InputSlot::Required(r)) if *r != from.0 => {
                *r = from.0;
                true
            }
            Some(InputSlot::Optional(o)) if *o != Some(from.0) => {
                *o = Some(from.0);
                true
            }
            _ => false,
        };
        if changed {
            self.commit();
        }
        changed
    }

    fn disconnect(&mut self, to: (NodeId, usize)) -> bool {
        let graph = self.state.graph_mut();
        let required =
            graph.nodes.iter_mut().find(|n| n.id == to.0).and_then(|n| {
                match input_slot(&mut n.op, to.1) {
                    Some(InputSlot::Optional(o)) => {
                        let had = o.is_some();
                        *o = None;
                        Some((false, had))
                    }
                    Some(InputSlot::Required(_)) => Some((true, true)),
                    None => None,
                }
            });
        let changed = match required {
            Some((false, had)) => had,
            Some((true, _)) => {
                let Some(c) = add_constant(graph) else {
                    return false;
                };
                if let Some(n) = graph.nodes.iter_mut().find(|n| n.id == to.0)
                    && let Some(InputSlot::Required(r)) = input_slot(&mut n.op, to.1)
                {
                    *r = c;
                }
                true
            }
            None => false,
        };
        if changed {
            self.commit();
        }
        changed
    }

    fn remove_node(&mut self, node: NodeId) -> bool {
        let graph = self.state.graph_mut();
        if graph.output == node || !graph.nodes.iter().any(|n| n.id == node) {
            return false;
        }
        graph.nodes.retain(|n| n.id != node);
        if graph.material.depth == Some(node) {
            graph.material.depth = None;
        }
        // Reconecta a quien dependía del nodo borrado.
        let ids: Vec<NodeId> = graph.nodes.iter().map(|n| n.id).collect();
        for id in ids {
            let n_inputs = graph
                .nodes
                .iter()
                .find(|n| n.id == id)
                .map_or(0, |n| n.op.inputs().len());
            for i in 0..n_inputs {
                let Some(n) = graph.nodes.iter_mut().find(|n| n.id == id) else {
                    continue;
                };
                match input_slot(&mut n.op, i) {
                    Some(InputSlot::Optional(o)) if *o == Some(node) => *o = None,
                    Some(InputSlot::Required(r)) if *r == node => {
                        if let Some(c) = add_constant(graph)
                            && let Some(n) = graph.nodes.iter_mut().find(|n| n.id == id)
                            && let Some(InputSlot::Required(r)) = input_slot(&mut n.op, i)
                        {
                            *r = c;
                        }
                    }
                    _ => {}
                }
            }
        }
        self.commit();
        true
    }

    fn header_color(&self, node: NodeId) -> Option<Color32> {
        let g = self.state.graph();
        if g.output == node {
            Some(Color32::from_rgb(60, 120, 70))
        } else if g.material.depth == Some(node) {
            Some(Color32::from_rgb(110, 90, 50))
        } else {
            let cat = self
                .node(node)
                .and_then(|n| node_type(n.op.type_name()))
                .map_or("", |t| t.category);
            Some(match cat {
                "Entrada" => Color32::from_rgb(90, 70, 110),
                "Ruido" => Color32::from_rgb(60, 85, 120),
                "Terreno" => Color32::from_rgb(110, 75, 60),
                "Optimización" => Color32::from_rgb(70, 100, 100),
                _ => Color32::from_rgb(75, 75, 85),
            })
        }
    }

    fn hover_text(&mut self, node: NodeId) -> Option<String> {
        let p = self.probe;
        let key = (
            self.state.revision(),
            self.generation,
            node,
            [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()],
        );
        if let Some((k, text)) = self.preview.entry.as_ref()
            && *k == key
        {
            return Some(text.clone());
        }
        let text = self.preview_text(node);
        self.preview.entry = Some((key, text.clone()));
        Some(text)
    }

    fn node_menu(&mut self, ui: &mut Ui, node: NodeId) -> bool {
        let mut changed = false;
        if self.state.graph().output != node && ui.button("Usar como salida").clicked() {
            changed |= self.set_output(node);
        }
        let is_depth = self.state.graph().material.depth == Some(node);
        let label = if is_depth {
            "Quitar profundidad de materiales"
        } else {
            "Usar como profundidad de materiales"
        };
        if ui.button(label).clicked() {
            self.state.graph_mut().material.depth = if is_depth { None } else { Some(node) };
            self.commit();
            changed = true;
        }
        changed
    }

    fn background_menu(&mut self, ui: &mut Ui) -> Option<NodeId> {
        ui.label("Añadir nodo");
        ui.separator();
        let mut created = None;
        let mut category = "";
        for t in node_types() {
            if t.category != category {
                category = t.category;
                ui.label(egui::RichText::new(category).weak().small());
            }
            if ui.button(t.name).on_hover_text(t.description).clicked() {
                created = self.add_node(t.name);
            }
        }
        created
    }
}

impl WorldGenEditor {
    /// Dibuja la barra, el lienzo y el panel de parámetros. Devuelve `true` si cambió el grafo
    /// o la semilla.
    pub fn ui(&mut self, ui: &mut Ui, state: &mut WorldGenState) -> bool {
        let mut changed = false;
        changed |= self.toolbar(ui, state);
        if let Some(e) = state.error() {
            ui.colored_label(
                Color32::from_rgb(230, 90, 80),
                format!("El grafo no compila (se mantiene el anterior): {e}"),
            );
        }
        if let Some(m) = &self.message {
            ui.label(m);
        }
        // Posiciones guardadas en el grafo para nodos aún sin colocar.
        for n in &state.graph().nodes {
            if let Some((x, y)) = n.editor_pos {
                self.view.positions.entry(n.id).or_insert([x, y]);
            }
        }
        let avail = ui.available_size();
        let canvas_w = (avail.x - PARAMS_W - 8.0).max(120.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui(egui::vec2(canvas_w, avail.y), |ui| {
                let mut view = DensityGraphView {
                    probe: DVec3::from_array(self.probe),
                    preview: &mut self.preview,
                    generation: self.generation,
                    changed: false,
                    state: &mut *state,
                };
                let r = node_editor::show(ui, &mut self.view, &mut view);
                changed |= r.changed || view.changed;
                self.generation = view.generation;
            });
            ui.vertical(|ui| {
                ui.set_width(PARAMS_W);
                egui::ScrollArea::vertical()
                    .id_salt("worldgen_params")
                    .show(ui, |ui| {
                        if self.params_panel(ui, state) {
                            self.generation += 1;
                            changed = true;
                        }
                    });
            });
        });
        changed
    }

    fn toolbar(&mut self, ui: &mut Ui, state: &mut WorldGenState) -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label("Semilla");
            let mut seed = state.seed();
            if crate::worldgen::seed_edit(ui, "worldgen_ui", &mut seed) {
                state.set_seed(seed);
                changed = true;
            }
            ui.separator();
            ui.label("Sonda")
                .on_hover_text("Punto donde se evalúa el preview en hover (m)");
            for v in &mut self.probe {
                ui.add(egui::DragValue::new(v).speed(1.0));
            }
            ui.separator();
            let path = self.graph_path.clone();
            if ui
                .button("Guardar")
                .on_hover_text(path.display().to_string())
                .clicked()
            {
                self.message = Some(match self.save(state, &path) {
                    Ok(()) => format!("Guardado en {}", path.display()),
                    Err(e) => format!("Error al guardar: {e}"),
                });
            }
            if ui.button("Recargar").clicked() {
                match DensityGraph::load(&path) {
                    Ok(g) => {
                        state.set_graph(g);
                        self.view.positions.clear();
                        self.generation += 1;
                        changed = true;
                        self.message = Some(format!("Recargado {}", path.display()));
                    }
                    Err(e) => self.message = Some(format!("Error al recargar: {e}")),
                }
            }
            if ui
                .button("Ordenar")
                .on_hover_text("Recoloca todos los nodos por capas")
                .clicked()
            {
                self.view.positions.clear();
            }
        });
        changed
    }

    /// Escribe el grafo (con las posiciones del lienzo en `editor_pos`) como RON.
    ///
    /// # Errors
    /// Serialización o escritura.
    pub fn save(&self, state: &WorldGenState, path: &Path) -> Result<(), GraphError> {
        let mut g = state.graph().clone();
        for n in &mut g.nodes {
            if let Some(p) = self.view.positions.get(&n.id) {
                n.editor_pos = Some((p[0], p[1]));
            }
        }
        let text = g.to_ron()?;
        std::fs::write(path, text).map_err(|e| GraphError::Io {
            path: path.display().to_string(),
            reason: e.to_string(),
        })
    }

    /// Parámetros del nodo seleccionado. Devuelve `true` si cambió algo.
    fn params_panel(&mut self, ui: &mut Ui, state: &mut WorldGenState) -> bool {
        let Some(id) = self.view.selected else {
            ui.weak("Selecciona un nodo. Clic derecho en el fondo para añadir.");
            return false;
        };
        let Some(info) = state
            .graph()
            .nodes
            .iter()
            .find(|n| n.id == id)
            .and_then(|n| node_type(n.op.type_name()))
        else {
            return false;
        };
        ui.heading(format!("{} #{id}", info.name));
        ui.weak(info.description);
        ui.separator();
        let mut commit = false;
        let mut dirty = false;
        if let Some(node) = state.graph_mut().nodes.iter_mut().find(|n| n.id == id) {
            for p in info.params {
                let (c, d) = param_ui(ui, &mut node.op, p);
                commit |= c;
                dirty |= d;
            }
        }
        if info.params.is_empty() {
            ui.weak("Sin parámetros");
        }
        if commit {
            state.touch();
        }
        commit || dirty
    }
}

/// Referencia a un parámetro de un nodo.
enum ParamRef<'a> {
    F64(&'a mut f64),
    U32(&'a mut u32),
    Noise(&'a mut NoiseKind),
    Fractal(&'a mut FractalKind),
    Axis(&'a mut Axis),
    Points(&'a mut Vec<(f64, f64)>),
}

fn param_mut<'a>(op: &'a mut NodeOp, name: &str) -> Option<ParamRef<'a>> {
    use ParamRef as P;
    Some(match (op, name) {
        (NodeOp::Constant(v), "value") => P::F64(v),
        (
            NodeOp::Noise { noise, .. }
            | NodeOp::Fractal { noise, .. }
            | NodeOp::Warp { noise, .. },
            "noise",
        ) => P::Noise(noise),
        (
            NodeOp::Noise { seed, .. } | NodeOp::Fractal { seed, .. } | NodeOp::Warp { seed, .. },
            "seed",
        ) => P::U32(seed),
        (
            NodeOp::Noise { frequency, .. }
            | NodeOp::Fractal { frequency, .. }
            | NodeOp::Warp { frequency, .. },
            "frequency",
        ) => P::F64(frequency),
        (NodeOp::Fractal { octaves, .. } | NodeOp::Warp { octaves, .. }, "octaves") => {
            P::U32(octaves)
        }
        (NodeOp::Fractal { fractal, .. }, "fractal") => P::Fractal(fractal),
        (NodeOp::Fractal { lacunarity, .. }, "lacunarity") => P::F64(lacunarity),
        (NodeOp::Fractal { gain, .. }, "gain") => P::F64(gain),
        (NodeOp::Warp { axis, .. }, "axis") => P::Axis(axis),
        (NodeOp::Warp { amplitude, .. }, "amplitude") => P::F64(amplitude),
        (NodeOp::Affine { scale, .. }, "scale") => P::F64(scale),
        (NodeOp::Affine { offset, .. }, "offset") => P::F64(offset),
        (NodeOp::Clamp { min, .. }, "min") => P::F64(min),
        (NodeOp::Clamp { max, .. }, "max") => P::F64(max),
        (NodeOp::Curve { points, .. }, "points") => P::Points(points),
        (NodeOp::Coarse { cell, .. }, "cell") => P::F64(cell),
        _ => return None,
    })
}

fn enum_combo<T: Copy + PartialEq + std::fmt::Debug>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    all: &[T],
) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .selected_text(format!("{value:?}"))
        .show_ui(ui, |ui| {
            for &v in all {
                if ui.selectable_label(*value == v, format!("{v:?}")).clicked() && *value != v {
                    *value = v;
                    changed = true;
                }
            }
        });
    changed
}

/// Cuándo recompilar tras un `DragValue`: al soltar o al teclear, no en cada frame de arrastre.
fn drag_commit(r: &egui::Response) -> (bool, bool) {
    let commit = r.drag_stopped() || (r.changed() && !r.dragged());
    (commit, r.changed())
}

/// Widget de un parámetro. Devuelve `(recompilar, editado)`.
fn param_ui(ui: &mut Ui, op: &mut NodeOp, p: &ParamInfo) -> (bool, bool) {
    let Some(r) = param_mut(op, p.name) else {
        return (false, false);
    };
    let mut out = (false, false);
    ui.horizontal(|ui| {
        ui.label(p.name).on_hover_text(p.tooltip);
        match (r, p.kind) {
            (ParamRef::F64(v), ParamKind::F64 { min, max, .. }) => {
                let speed = ((max - min) / 1000.0).max(1e-4);
                let resp = ui.add(egui::DragValue::new(v).speed(speed).max_decimals(5));
                out = drag_commit(&resp);
            }
            (ParamRef::F64(v), _) => out = drag_commit(&ui.add(egui::DragValue::new(v))),
            (ParamRef::U32(v), ParamKind::U32 { min, max, .. }) => {
                let resp = ui.add(egui::DragValue::new(v).range(min..=max));
                out = drag_commit(&resp);
            }
            (ParamRef::U32(v), _) => out = drag_commit(&ui.add(egui::DragValue::new(v))),
            (ParamRef::Noise(v), _) => {
                let c = enum_combo(ui, p.name, v, &NoiseKind::ALL);
                out = (c, c);
            }
            (ParamRef::Fractal(v), _) => {
                let c = enum_combo(ui, p.name, v, &FRACTALS);
                out = (c, c);
            }
            (ParamRef::Axis(v), _) => {
                let c = enum_combo(ui, p.name, v, &AXES);
                out = (c, c);
            }
            (ParamRef::Points(points), _) => {
                out = points_ui(ui, points);
            }
        }
    });
    out
}

fn points_ui(ui: &mut Ui, points: &mut Vec<(f64, f64)>) -> (bool, bool) {
    let mut out = (false, false);
    ui.vertical(|ui| {
        let mut remove = None;
        for (i, (x, y)) in points.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let a = drag_commit(&ui.add(egui::DragValue::new(x).speed(0.01).prefix("x ")));
                let b = drag_commit(&ui.add(egui::DragValue::new(y).speed(0.01).prefix("y ")));
                out.0 |= a.0 || b.0;
                out.1 |= a.1 || b.1;
                if ui.small_button("-").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove
            && points.len() > 1
        {
            points.remove(i);
            out = (true, true);
        }
        if ui.small_button("+ punto").clicked() {
            let next = points.last().map_or((0.0, 0.0), |&(x, y)| (x + 1.0, y));
            points.push(next);
            out = (true, true);
        }
    });
    out
}
