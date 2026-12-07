//! Grafo de densidad serializable en RON y evaluado en CPU.
//!
//! - [`DensityGraph`]: nodos con id estable + nodo de salida + reglas de material. Es el formato
//!   de los archivos `assets/worldgen/*.ron` y lo que editará el editor de nodos.
//! - [`DensityGraph::validate`]: ids duplicados o inexistentes, ciclos y parámetros
//!   ([`GraphError`]). Todos los puertos son escalares `f64`, así que no hay más tipos que
//!   comprobar.
//! - [`CompiledGraph`]: lista plana de instrucciones que implementa
//!   [`omega_core::voxel::DensityField`].
//! - [`node_types`]: metadatos por tipo de nodo para el editor de nodos.
//!
//! Convención: densidad `> 0` = sólido. Las posiciones son metros absolutos.

mod compile;
mod meta;

pub use compile::CompiledGraph;
pub use meta::{NodeTypeInfo, ParamInfo, ParamKind, PortInfo, node_type, node_types};

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::biome::BiomeSet;
use crate::noise::{MAX_OCTAVES, NoiseKind};

/// Identificador estable de un nodo dentro de su grafo.
pub type NodeId = u32;

/// Máximo de nodos de un grafo (los registros se indexan con `u16`).
pub const MAX_NODES: usize = 4096;

/// Grafo por defecto incluido en el binario (`assets/worldgen/default.ron`).
pub const DEFAULT_GRAPH_RON: &str = include_str!("../../../../assets/worldgen/default.ron");

/// Errores de carga, validación y compilación de grafos.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum GraphError {
    #[error("el grafo no tiene nodos")]
    Empty,
    #[error("demasiados nodos ({0}, máximo {MAX_NODES})")]
    TooManyNodes(usize),
    #[error("id de nodo duplicado: {0}")]
    DuplicateId(NodeId),
    #[error("el nodo {node} referencia en `{input}` al nodo inexistente {missing}")]
    MissingNode {
        node: NodeId,
        input: &'static str,
        missing: NodeId,
    },
    #[error("la salida referencia al nodo inexistente {0}")]
    MissingOutput(NodeId),
    #[error("el nodo de profundidad de materiales ({0}) no existe")]
    MissingDepth(NodeId),
    #[error("ciclo en el grafo que pasa por el nodo {0}")]
    Cycle(NodeId),
    #[error("parámetro inválido en el nodo {node} (`{param}`): {reason}")]
    InvalidParam {
        node: NodeId,
        param: &'static str,
        reason: String,
    },
    #[error("biomas inválidos: {0}")]
    InvalidBiomes(String),
    #[error("RON inválido: {0}")]
    Parse(String),
    #[error("no se pudo serializar el grafo: {0}")]
    Serialize(String),
    #[error("no se pudo leer `{path}`: {reason}")]
    Io { path: String, reason: String },
}

/// Eje de coordenadas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }
}

/// Tipo de fractal de un nodo [`NodeOp::Fractal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum FractalKind {
    /// Suma de octavas normalizada (rango del ruido base).
    Fbm,
    /// Crestas afiladas, `[0, 1]`.
    Ridged,
    /// Formas redondeadas, `[-1, 1]`.
    Billow,
}

/// Coordenadas de entrada de un nodo de ruido. `None` = posición de la muestra.
/// Conectar aquí nodos [`NodeOp::Warp`] hace domain warping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Coords {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z: Option<NodeId>,
}

impl Coords {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

const fn default_lacunarity() -> f64 {
    2.0
}
const fn default_gain() -> f64 {
    0.5
}
const fn default_octaves() -> u32 {
    4
}

/// Operación de un nodo. Todas las entradas y salidas son escalares `f64`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum NodeOp {
    /// Valor fijo.
    Constant(f64),
    /// Coordenada X de la muestra (m).
    PosX,
    /// Coordenada Y de la muestra (m, vertical).
    PosY,
    /// Coordenada Z de la muestra (m).
    PosZ,
    /// Ruido base en `coords * frequency`.
    Noise {
        noise: NoiseKind,
        /// Semilla relativa (se combina con la del mundo).
        seed: u32,
        frequency: f64,
        #[serde(default, skip_serializing_if = "Coords::is_default")]
        coords: Coords,
    },
    /// Ruido fractal (fBm / ridged / billow).
    Fractal {
        fractal: FractalKind,
        noise: NoiseKind,
        seed: u32,
        frequency: f64,
        #[serde(default = "default_octaves")]
        octaves: u32,
        #[serde(default = "default_lacunarity")]
        lacunarity: f64,
        #[serde(default = "default_gain")]
        gain: f64,
        #[serde(default, skip_serializing_if = "Coords::is_default")]
        coords: Coords,
    },
    /// Domain warping de un eje: `coord[axis] + amplitude * fbm(coords * frequency)`.
    /// Tres nodos (X, Y, Z) con la misma semilla dan un warp 3D con canales independientes.
    Warp {
        axis: Axis,
        noise: NoiseKind,
        seed: u32,
        frequency: f64,
        amplitude: f64,
        #[serde(default = "default_octaves")]
        octaves: u32,
        #[serde(default, skip_serializing_if = "Coords::is_default")]
        coords: Coords,
    },
    /// Altura de terreno típica: `height - y` (sólido bajo la altura).
    YGradient {
        height: NodeId,
    },
    Add(NodeId, NodeId),
    Sub(NodeId, NodeId),
    Mul(NodeId, NodeId),
    Min(NodeId, NodeId),
    Max(NodeId, NodeId),
    Abs(NodeId),
    Neg(NodeId),
    /// `input * scale + offset` (dos operaciones separadas, sin FMA).
    Affine {
        input: NodeId,
        scale: f64,
        offset: f64,
    },
    Clamp {
        input: NodeId,
        min: f64,
        max: f64,
    },
    /// `a + (b - a) * t`.
    Lerp {
        a: NodeId,
        b: NodeId,
        t: NodeId,
    },
    /// Curva lineal a trozos por puntos `(x, y)` con `x` estrictamente creciente; fuera del
    /// rango se extiende el primer/último valor.
    Curve {
        input: NodeId,
        points: Vec<(f64, f64)>,
    },
    /// Evalúa `input` en una rejilla del mundo de `cell` metros e interpola (trilineal, o
    /// bilineal en `(x, z)` si `input` no depende de `y`). Abarata subgrafos caros y suaves
    /// (cuevas, alturas): en un chunk de LOD 0 con `cell = 4` hay ~64 veces menos
    /// evaluaciones. Si una muestra cae justo en la rejilla (LOD gruesos) no se interpola.
    Coarse {
        input: NodeId,
        cell: f64,
    },
}

impl NodeOp {
    /// Nombre estable del tipo de nodo (clave de [`node_type`]).
    #[must_use]
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::Constant(_) => "Constant",
            Self::PosX => "PosX",
            Self::PosY => "PosY",
            Self::PosZ => "PosZ",
            Self::Noise { .. } => "Noise",
            Self::Fractal { .. } => "Fractal",
            Self::Warp { .. } => "Warp",
            Self::YGradient { .. } => "YGradient",
            Self::Add(..) => "Add",
            Self::Sub(..) => "Sub",
            Self::Mul(..) => "Mul",
            Self::Min(..) => "Min",
            Self::Max(..) => "Max",
            Self::Abs(_) => "Abs",
            Self::Neg(_) => "Neg",
            Self::Affine { .. } => "Affine",
            Self::Clamp { .. } => "Clamp",
            Self::Lerp { .. } => "Lerp",
            Self::Curve { .. } => "Curve",
            Self::Coarse { .. } => "Coarse",
        }
    }

    /// Entradas con nombre (mismo orden que en [`NodeTypeInfo::inputs`]); `None` = puerto
    /// opcional sin conectar.
    #[must_use]
    pub fn inputs(&self) -> Vec<(&'static str, Option<NodeId>)> {
        let coords = |c: &Coords| vec![("x", c.x), ("y", c.y), ("z", c.z)];
        match self {
            Self::Constant(_) | Self::PosX | Self::PosY | Self::PosZ => Vec::new(),
            Self::Noise { coords: c, .. }
            | Self::Fractal { coords: c, .. }
            | Self::Warp { coords: c, .. } => coords(c),
            Self::YGradient { height } => vec![("height", Some(*height))],
            Self::Add(a, b)
            | Self::Sub(a, b)
            | Self::Mul(a, b)
            | Self::Min(a, b)
            | Self::Max(a, b) => {
                vec![("a", Some(*a)), ("b", Some(*b))]
            }
            Self::Abs(i)
            | Self::Neg(i)
            | Self::Affine { input: i, .. }
            | Self::Clamp { input: i, .. }
            | Self::Curve { input: i, .. }
            | Self::Coarse { input: i, .. } => vec![("input", Some(*i))],
            Self::Lerp { a, b, t } => vec![("a", Some(*a)), ("b", Some(*b)), ("t", Some(*t))],
        }
    }

    /// Ids conectados (sin los puertos vacíos).
    #[must_use]
    pub fn input_ids(&self) -> Vec<NodeId> {
        self.inputs().into_iter().filter_map(|(_, id)| id).collect()
    }
}

/// Un nodo del grafo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub op: NodeOp,
    /// Posición en el lienzo del editor de nodos (no afecta a la evaluación).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_pos: Option<(f32, f32)>,
}

impl Node {
    #[must_use]
    pub const fn new(id: NodeId, op: NodeOp) -> Self {
        Self {
            id,
            op,
            editor_pos: None,
        }
    }
}

/// Cómo se asigna material a las muestras sólidas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaterialRules {
    /// Material de lo sólido cuando no hay biomas.
    pub default: u8,
    /// Nodo que da la profundidad aproximada bajo la superficie en metros (típicamente el
    /// [`NodeOp::YGradient`] antes de las cuevas). Sin él se usa la densidad final.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<NodeId>,
    /// Biomas por clima; `None` = todo `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub biomes: Option<BiomeSet>,
}

impl Default for MaterialRules {
    fn default() -> Self {
        Self {
            default: 1,
            depth: None,
            biomes: None,
        }
    }
}

/// Grafo de densidad.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DensityGraph {
    pub nodes: Vec<Node>,
    /// Nodo cuyo valor es la densidad (`> 0` sólido).
    pub output: NodeId,
    #[serde(default)]
    pub material: MaterialRules,
}

fn invalid(node: NodeId, param: &'static str, reason: impl Into<String>) -> GraphError {
    GraphError::InvalidParam {
        node,
        param,
        reason: reason.into(),
    }
}

fn check_finite(node: NodeId, param: &'static str, v: f64) -> Result<(), GraphError> {
    if v.is_finite() {
        Ok(())
    } else {
        Err(invalid(node, param, format!("debe ser finito (es {v})")))
    }
}

fn check_positive(node: NodeId, param: &'static str, v: f64) -> Result<(), GraphError> {
    if v.is_finite() && v > 0.0 {
        Ok(())
    } else {
        Err(invalid(
            node,
            param,
            format!("debe ser finito y > 0 (es {v})"),
        ))
    }
}

fn check_octaves(node: NodeId, octaves: u32) -> Result<(), GraphError> {
    if (1..=MAX_OCTAVES).contains(&octaves) {
        Ok(())
    } else {
        Err(invalid(
            node,
            "octaves",
            format!("debe estar en 1..={MAX_OCTAVES} (es {octaves})"),
        ))
    }
}

fn check_coords(node: NodeId, noise: NoiseKind, coords: &Coords) -> Result<(), GraphError> {
    if noise.is_2d() && coords.y.is_some() {
        return Err(invalid(
            node,
            "y",
            "un ruido 2D ignora `y`: desconecta la entrada",
        ));
    }
    Ok(())
}

fn validate_params(node: &Node) -> Result<(), GraphError> {
    let id = node.id;
    match &node.op {
        NodeOp::Constant(v) => check_finite(id, "value", *v),
        NodeOp::Noise {
            noise,
            frequency,
            coords,
            ..
        } => {
            check_positive(id, "frequency", *frequency)?;
            check_coords(id, *noise, coords)
        }
        NodeOp::Fractal {
            noise,
            frequency,
            octaves,
            lacunarity,
            gain,
            coords,
            ..
        } => {
            check_positive(id, "frequency", *frequency)?;
            check_octaves(id, *octaves)?;
            check_positive(id, "lacunarity", *lacunarity)?;
            if !(gain.is_finite() && *gain >= 0.0) {
                return Err(invalid(
                    id,
                    "gain",
                    format!("debe ser finito y >= 0 (es {gain})"),
                ));
            }
            check_coords(id, *noise, coords)
        }
        NodeOp::Warp {
            noise,
            frequency,
            amplitude,
            octaves,
            coords,
            ..
        } => {
            check_positive(id, "frequency", *frequency)?;
            check_finite(id, "amplitude", *amplitude)?;
            check_octaves(id, *octaves)?;
            check_coords(id, *noise, coords)
        }
        NodeOp::Affine { scale, offset, .. } => {
            check_finite(id, "scale", *scale)?;
            check_finite(id, "offset", *offset)
        }
        NodeOp::Clamp { min, max, .. } => {
            check_finite(id, "min", *min)?;
            check_finite(id, "max", *max)?;
            if min > max {
                return Err(invalid(id, "min", format!("min ({min}) > max ({max})")));
            }
            Ok(())
        }
        NodeOp::Coarse { cell, .. } => check_positive(id, "cell", *cell),
        NodeOp::Curve { points, .. } => {
            if points.is_empty() {
                return Err(invalid(id, "points", "la curva necesita al menos un punto"));
            }
            for (i, (x, y)) in points.iter().enumerate() {
                check_finite(id, "points", *x)?;
                check_finite(id, "points", *y)?;
                if i > 0 && points.get(i - 1).is_some_and(|p| p.0 >= *x) {
                    return Err(invalid(
                        id,
                        "points",
                        "las x deben ser estrictamente crecientes",
                    ));
                }
            }
            Ok(())
        }
        NodeOp::PosX
        | NodeOp::PosY
        | NodeOp::PosZ
        | NodeOp::YGradient { .. }
        | NodeOp::Add(..)
        | NodeOp::Sub(..)
        | NodeOp::Mul(..)
        | NodeOp::Min(..)
        | NodeOp::Max(..)
        | NodeOp::Abs(_)
        | NodeOp::Neg(_)
        | NodeOp::Lerp { .. } => Ok(()),
    }
}

impl DensityGraph {
    /// Grafo por defecto (`assets/worldgen/default.ron`, incluido en el binario).
    ///
    /// # Errors
    /// Solo si el archivo incluido es inválido (lo comprueban los tests).
    pub fn default_graph() -> Result<Self, GraphError> {
        Self::from_ron(DEFAULT_GRAPH_RON)
    }

    /// Lee un grafo desde texto RON y lo valida.
    ///
    /// # Errors
    /// [`GraphError::Parse`] si el RON no encaja, o el error de [`Self::validate`].
    pub fn from_ron(text: &str) -> Result<Self, GraphError> {
        let graph: Self = ron::from_str(text).map_err(|e| GraphError::Parse(e.to_string()))?;
        graph.validate()?;
        Ok(graph)
    }

    /// Carga y valida un grafo desde un archivo RON.
    ///
    /// # Errors
    /// [`GraphError::Io`] si no se puede leer, o los de [`Self::from_ron`].
    pub fn load(path: &Path) -> Result<Self, GraphError> {
        let text = std::fs::read_to_string(path).map_err(|e| GraphError::Io {
            path: path.display().to_string(),
            reason: e.to_string(),
        })?;
        Self::from_ron(&text)
    }

    /// Serializa a RON legible.
    ///
    /// # Errors
    /// [`GraphError::Serialize`] si `ron` falla (no debería con valores finitos).
    pub fn to_ron(&self) -> Result<String, GraphError> {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|e| GraphError::Serialize(e.to_string()))
    }

    /// Valida el grafo: no vacío, ids únicos, referencias existentes, sin ciclos y
    /// parámetros correctos. Devuelve el índice `id -> posición en nodes`.
    ///
    /// # Errors
    /// El primer [`GraphError`] encontrado (orden determinista).
    pub fn validate(&self) -> Result<BTreeMap<NodeId, usize>, GraphError> {
        if self.nodes.is_empty() {
            return Err(GraphError::Empty);
        }
        if self.nodes.len() > MAX_NODES {
            return Err(GraphError::TooManyNodes(self.nodes.len()));
        }
        let mut index = BTreeMap::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if index.insert(n.id, i).is_some() {
                return Err(GraphError::DuplicateId(n.id));
            }
        }
        for n in &self.nodes {
            for (input, id) in n.op.inputs() {
                if let Some(missing) = id
                    && !index.contains_key(&missing)
                {
                    return Err(GraphError::MissingNode {
                        node: n.id,
                        input,
                        missing,
                    });
                }
            }
            validate_params(n)?;
        }
        if !index.contains_key(&self.output) {
            return Err(GraphError::MissingOutput(self.output));
        }
        if let Some(d) = self.material.depth
            && !index.contains_key(&d)
        {
            return Err(GraphError::MissingDepth(d));
        }
        if let Some(b) = &self.material.biomes {
            b.validate()?;
        }
        self.check_cycles(&index)?;
        Ok(index)
    }

    /// DFS iterativo con colores (blanco/gris/negro) sobre todos los nodos.
    fn check_cycles(&self, index: &BTreeMap<NodeId, usize>) -> Result<(), GraphError> {
        #[derive(Clone, Copy, PartialEq)]
        enum Mark {
            White,
            Grey,
            Black,
        }
        let mut mark = vec![Mark::White; self.nodes.len()];
        let inputs: Vec<Vec<usize>> = self
            .nodes
            .iter()
            .map(|n| {
                n.op.input_ids()
                    .iter()
                    .filter_map(|id| index.get(id).copied())
                    .collect()
            })
            .collect();
        for start in 0..self.nodes.len() {
            if mark.get(start) != Some(&Mark::White) {
                continue;
            }
            // Pila de (nodo, siguiente entrada a visitar).
            let mut stack = vec![(start, 0_usize)];
            if let Some(m) = mark.get_mut(start) {
                *m = Mark::Grey;
            }
            while let Some(&mut (node, ref mut next)) = stack.last_mut() {
                let ins = inputs.get(node).map_or(&[][..], Vec::as_slice);
                if let Some(&child) = ins.get(*next) {
                    *next += 1;
                    match mark.get(child).copied() {
                        Some(Mark::White) => {
                            if let Some(m) = mark.get_mut(child) {
                                *m = Mark::Grey;
                            }
                            stack.push((child, 0));
                        }
                        Some(Mark::Grey) => {
                            let id = self.nodes.get(child).map_or(0, |n| n.id);
                            return Err(GraphError::Cycle(id));
                        }
                        _ => {}
                    }
                } else {
                    if let Some(m) = mark.get_mut(node) {
                        *m = Mark::Black;
                    }
                    stack.pop();
                }
            }
        }
        Ok(())
    }

    /// Valida y compila con la semilla del mundo.
    ///
    /// # Errors
    /// Los de [`Self::validate`].
    pub fn compile(&self, seed: u64) -> Result<CompiledGraph, GraphError> {
        CompiledGraph::new(self, seed)
    }
}

#[cfg(test)]
mod tests;
