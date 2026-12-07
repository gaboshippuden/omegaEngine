//! Metadatos de los tipos de nodo para el futuro editor de nodos (fase 2): nombre, categoría,
//! entradas/salidas con nombre y parámetros editables. Descripción propia y estática
//! (`omega_reflect` solo cubre structs y los nodos son variantes de un enum).

/// Puerto de entrada o salida.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortInfo {
    pub name: &'static str,
    /// `true` si puede quedar sin conectar (las coordenadas usan la posición de la muestra).
    pub optional: bool,
    pub tooltip: &'static str,
}

/// Tipo de un parámetro editable.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamKind {
    F64 {
        default: f64,
        /// Rango sugerido para la UI (la validación es la de `DensityGraph::validate`).
        min: f64,
        max: f64,
    },
    U32 {
        default: u32,
        min: u32,
        max: u32,
    },
    /// Una opción de una lista cerrada (nombres iguales que en RON).
    Enum {
        options: &'static [&'static str],
        default: &'static str,
    },
    /// Lista de puntos `(x, y)` (curvas).
    Points,
}

/// Parámetro editable de un nodo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParamInfo {
    pub name: &'static str,
    pub kind: ParamKind,
    pub tooltip: &'static str,
}

/// Descripción de un tipo de nodo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeTypeInfo {
    /// Igual que `NodeOp::type_name` y que la variante en RON.
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub inputs: &'static [PortInfo],
    pub outputs: &'static [PortInfo],
    pub params: &'static [ParamInfo],
}

const fn port(name: &'static str, tooltip: &'static str) -> PortInfo {
    PortInfo {
        name,
        optional: false,
        tooltip,
    }
}

const fn opt(name: &'static str, tooltip: &'static str) -> PortInfo {
    PortInfo {
        name,
        optional: true,
        tooltip,
    }
}

const fn f64p(
    name: &'static str,
    default: f64,
    min: f64,
    max: f64,
    tooltip: &'static str,
) -> ParamInfo {
    ParamInfo {
        name,
        kind: ParamKind::F64 { default, min, max },
        tooltip,
    }
}

const OUT: &[PortInfo] = &[port("value", "Valor escalar")];
const COORDS: &[PortInfo] = &[
    opt("x", "Coordenada X (por defecto, la de la muestra)"),
    opt(
        "y",
        "Coordenada Y (por defecto, la de la muestra; ignorada en 2D)",
    ),
    opt("z", "Coordenada Z (por defecto, la de la muestra)"),
];
const AB: &[PortInfo] = &[port("a", "Primer operando"), port("b", "Segundo operando")];
const INPUT: &[PortInfo] = &[port("input", "Entrada")];

const NOISE_KINDS: &[&str] = &[
    "OpenSimplex2D",
    "OpenSimplex3D",
    "Perlin3D",
    "WorleyF1",
    "WorleyF2",
    "WorleyF2F1",
];

const P_NOISE: ParamInfo = ParamInfo {
    name: "noise",
    kind: ParamKind::Enum {
        options: NOISE_KINDS,
        default: "OpenSimplex3D",
    },
    tooltip: "Ruido base",
};
const P_SEED: ParamInfo = ParamInfo {
    name: "seed",
    kind: ParamKind::U32 {
        default: 0,
        min: 0,
        max: u32::MAX,
    },
    tooltip: "Semilla relativa (se combina con la del mundo)",
};
const P_FREQ: ParamInfo = f64p("frequency", 0.01, 0.0001, 1.0, "Ciclos por metro");
const P_OCTAVES: ParamInfo = ParamInfo {
    name: "octaves",
    kind: ParamKind::U32 {
        default: 4,
        min: 1,
        max: crate::noise::MAX_OCTAVES,
    },
    tooltip: "Número de octavas",
};

const fn simple(
    name: &'static str,
    category: &'static str,
    description: &'static str,
    inputs: &'static [PortInfo],
) -> NodeTypeInfo {
    NodeTypeInfo {
        name,
        category,
        description,
        inputs,
        outputs: OUT,
        params: &[],
    }
}

static NODE_TYPES: &[NodeTypeInfo] = &[
    NodeTypeInfo {
        name: "Constant",
        category: "Entrada",
        description: "Valor fijo",
        inputs: &[],
        outputs: OUT,
        params: &[f64p("value", 0.0, -1000.0, 1000.0, "Valor")],
    },
    simple("PosX", "Entrada", "Coordenada X de la muestra (m)", &[]),
    simple(
        "PosY",
        "Entrada",
        "Coordenada Y (vertical) de la muestra (m)",
        &[],
    ),
    simple("PosZ", "Entrada", "Coordenada Z de la muestra (m)", &[]),
    NodeTypeInfo {
        name: "Noise",
        category: "Ruido",
        description: "Ruido base evaluado en coords * frequency",
        inputs: COORDS,
        outputs: OUT,
        params: &[P_NOISE, P_SEED, P_FREQ],
    },
    NodeTypeInfo {
        name: "Fractal",
        category: "Ruido",
        description: "Ruido fractal: fBm, ridged o billow",
        inputs: COORDS,
        outputs: OUT,
        params: &[
            ParamInfo {
                name: "fractal",
                kind: ParamKind::Enum {
                    options: &["Fbm", "Ridged", "Billow"],
                    default: "Fbm",
                },
                tooltip: "Tipo de fractal",
            },
            P_NOISE,
            P_SEED,
            P_FREQ,
            P_OCTAVES,
            f64p(
                "lacunarity",
                2.0,
                1.0,
                4.0,
                "Multiplicador de frecuencia por octava",
            ),
            f64p(
                "gain",
                0.5,
                0.0,
                1.0,
                "Multiplicador de amplitud por octava",
            ),
        ],
    },
    NodeTypeInfo {
        name: "Warp",
        category: "Ruido",
        description: "Domain warping de un eje: coord + amplitude * fbm(coords * frequency)",
        inputs: COORDS,
        outputs: OUT,
        params: &[
            ParamInfo {
                name: "axis",
                kind: ParamKind::Enum {
                    options: &["X", "Y", "Z"],
                    default: "X",
                },
                tooltip: "Eje que se desplaza",
            },
            P_NOISE,
            P_SEED,
            P_FREQ,
            f64p("amplitude", 20.0, 0.0, 500.0, "Desplazamiento máximo (m)"),
            P_OCTAVES,
        ],
    },
    simple(
        "YGradient",
        "Terreno",
        "Altura de terreno: height - y (sólido bajo la altura)",
        &[port("height", "Altura del terreno en esta columna (m)")],
    ),
    simple("Add", "Matemáticas", "a + b", AB),
    simple("Sub", "Matemáticas", "a - b", AB),
    simple("Mul", "Matemáticas", "a * b", AB),
    simple(
        "Min",
        "Matemáticas",
        "min(a, b) (unión de aire / intersección de sólido)",
        AB,
    ),
    simple("Max", "Matemáticas", "max(a, b) (unión de sólido)", AB),
    simple("Abs", "Matemáticas", "|input|", INPUT),
    simple("Neg", "Matemáticas", "-input", INPUT),
    NodeTypeInfo {
        name: "Affine",
        category: "Matemáticas",
        description: "input * scale + offset",
        inputs: INPUT,
        outputs: OUT,
        params: &[
            f64p("scale", 1.0, -1000.0, 1000.0, "Factor"),
            f64p("offset", 0.0, -1000.0, 1000.0, "Desplazamiento"),
        ],
    },
    NodeTypeInfo {
        name: "Clamp",
        category: "Matemáticas",
        description: "Recorta input a [min, max]",
        inputs: INPUT,
        outputs: OUT,
        params: &[
            f64p("min", -1.0, -1000.0, 1000.0, "Mínimo"),
            f64p("max", 1.0, -1000.0, 1000.0, "Máximo"),
        ],
    },
    simple(
        "Lerp",
        "Matemáticas",
        "a + (b - a) * t",
        &[
            port("a", "Valor con t = 0"),
            port("b", "Valor con t = 1"),
            port("t", "Mezcla"),
        ],
    ),
    NodeTypeInfo {
        name: "Curve",
        category: "Matemáticas",
        description: "Curva lineal a trozos por puntos (x, y)",
        inputs: INPUT,
        outputs: OUT,
        params: &[ParamInfo {
            name: "points",
            kind: ParamKind::Points,
            tooltip: "Puntos con x estrictamente creciente",
        }],
    },
    NodeTypeInfo {
        name: "Coarse",
        category: "Optimización",
        description: "Evalúa input en una rejilla de cell metros e interpola (más barato)",
        inputs: INPUT,
        outputs: OUT,
        params: &[f64p("cell", 4.0, 0.5, 64.0, "Lado de la rejilla (m)")],
    },
];

/// Todos los tipos de nodo, en orden estable.
#[must_use]
pub fn node_types() -> &'static [NodeTypeInfo] {
    NODE_TYPES
}

/// Metadatos de un tipo por nombre (`NodeOp::type_name`).
#[must_use]
pub fn node_type(name: &str) -> Option<&'static NodeTypeInfo> {
    NODE_TYPES.iter().find(|t| t.name == name)
}
