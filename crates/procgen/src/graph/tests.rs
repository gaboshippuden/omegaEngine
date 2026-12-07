use std::collections::BTreeMap;
use std::time::Instant;

use omega_core::math::{DVec3, I64Vec3};
use omega_core::voxel::{
    ChunkKey, ChunkSamples, DensityField, SAMPLES_PER_AXIS, VoxelSample, sample_offset,
};

use super::*;
use crate::noise::{FractalParams, NoiseSource, billow, fbm, ridged};
use crate::rng::{SplitMix64, derive_seed};

fn default_graph() -> DensityGraph {
    DensityGraph::default_graph().unwrap_or_else(|e| panic!("default.ron inválido: {e}"))
}

fn compiled(seed: u64) -> CompiledGraph {
    default_graph()
        .compile(seed)
        .unwrap_or_else(|e| panic!("no compila: {e}"))
}

/// Intérprete de referencia: recursivo, sin guardas ni caché por columna.
#[allow(clippy::too_many_lines, clippy::cast_precision_loss)]
fn reference(graph: &DensityGraph, seed: u64, id: NodeId, p: [f64; 3]) -> f64 {
    let node = graph
        .nodes
        .iter()
        .find(|n| n.id == id)
        .unwrap_or_else(|| panic!("nodo {id}"));
    let ev = |i: NodeId| reference(graph, seed, i, p);
    let coords = |c: &Coords| {
        [
            c.x.map_or(p[0], ev),
            c.y.map_or(p[1], ev),
            c.z.map_or(p[2], ev),
        ]
    };
    let nseed = |s: u32| derive_seed(seed, "procgen.noise", &[i64::from(s)]);
    match &node.op {
        NodeOp::Constant(v) => *v,
        NodeOp::PosX => p[0],
        NodeOp::PosY => p[1],
        NodeOp::PosZ => p[2],
        NodeOp::Noise {
            noise,
            seed: s,
            frequency: f,
            coords: c,
        } => {
            let v = coords(c);
            NoiseSource::new(*noise, nseed(*s)).sample(v[0] * f, v[1] * f, v[2] * f)
        }
        NodeOp::Fractal {
            fractal,
            noise,
            seed: s,
            frequency: f,
            octaves,
            lacunarity,
            gain,
            coords: c,
        } => {
            let v = coords(c);
            let src = NoiseSource::new(*noise, nseed(*s));
            let params = FractalParams {
                octaves: *octaves,
                lacunarity: *lacunarity,
                gain: *gain,
            };
            let g = |a, b, c| src.sample(a, b, c);
            match fractal {
                FractalKind::Fbm => fbm(params, v[0] * f, v[1] * f, v[2] * f, g),
                FractalKind::Ridged => ridged(params, v[0] * f, v[1] * f, v[2] * f, g),
                FractalKind::Billow => billow(params, v[0] * f, v[1] * f, v[2] * f, g),
            }
        }
        NodeOp::Warp {
            axis,
            noise,
            seed: s,
            frequency: f,
            amplitude,
            octaves,
            coords: c,
        } => {
            let v = coords(c);
            let ax = axis.index();
            let ws = derive_seed(
                seed,
                "procgen.warp",
                &[i64::from(*s), i64::try_from(ax).unwrap_or(0)],
            );
            let src = NoiseSource::new(*noise, ws);
            let params = FractalParams {
                octaves: *octaves,
                ..FractalParams::default()
            };
            v[ax]
                + amplitude
                    * fbm(params, v[0] * f, v[1] * f, v[2] * f, |a, b, c| {
                        src.sample(a, b, c)
                    })
        }
        NodeOp::YGradient { height } => ev(*height) - p[1],
        NodeOp::Add(a, b) => ev(*a) + ev(*b),
        NodeOp::Sub(a, b) => ev(*a) - ev(*b),
        NodeOp::Mul(a, b) => ev(*a) * ev(*b),
        NodeOp::Min(a, b) => ev(*a).min(ev(*b)),
        NodeOp::Max(a, b) => ev(*a).max(ev(*b)),
        NodeOp::Abs(a) => ev(*a).abs(),
        NodeOp::Neg(a) => -ev(*a),
        NodeOp::Affine {
            input,
            scale,
            offset,
        } => ev(*input) * scale + offset,
        NodeOp::Clamp { input, min, max } => ev(*input).clamp(*min, *max),
        NodeOp::Lerp { a, b, t } => {
            let (a, b) = (ev(*a), ev(*b));
            a + (b - a) * ev(*t)
        }
        NodeOp::Coarse { input, cell } => {
            let is3d = super::compile::depends_on_y(graph, *input);
            super::compile::coarse_interp(*cell, is3d, p, &mut |c: [i64; 3]| {
                let f = |i: i64| i as f64 * cell;
                let q = [f(c[0]), if is3d { f(c[1]) } else { p[1] }, f(c[2])];
                reference(graph, seed, *input, q)
            })
        }
        NodeOp::Curve { input, points } => {
            let x = ev(*input);
            let first = points[0];
            let last = points[points.len() - 1];
            if x <= first.0 {
                first.1
            } else if x >= last.0 {
                last.1
            } else {
                let i = points.iter().position(|q| x <= q.0).unwrap_or(1);
                let (x0, y0) = points[i - 1];
                let (x1, y1) = points[i];
                y0 + (y1 - y0) * ((x - x0) / (x1 - x0))
            }
        }
    }
}

fn test_keys() -> Vec<ChunkKey> {
    vec![
        ChunkKey::new(0, I64Vec3::new(0, 0, 0)),
        ChunkKey::new(0, I64Vec3::new(-3, -1, 7)),
        ChunkKey::new(0, I64Vec3::new(5, -3, -2)),
        ChunkKey::new(0, I64Vec3::new(1, 20, 1)),
        ChunkKey::new(2, I64Vec3::new(-1, 0, 2)),
        ChunkKey::new(4, I64Vec3::new(3, 0, -4)),
    ]
}

#[test]
fn default_graph_loads_and_compiles() {
    let g = default_graph();
    let c = compiled(1);
    assert!(c.instruction_count() <= g.nodes.len());
    assert!(c.biomes().is_some());
}

#[test]
fn caves_example_compiles_with_guards() {
    // Las cuevas (Min/Max con rama decidida) son lo que activa las guardas.
    let g = DensityGraph::from_ron(include_str!("../../../../assets/worldgen/with_caves.ron"))
        .unwrap_or_else(|e| panic!("{e}"));
    let c = g.compile(1).unwrap_or_else(|e| panic!("{e}"));
    assert!(c.guard_count() >= 2, "guardas: {}", c.guard_count());
}

#[test]
fn ron_roundtrip() {
    let g = default_graph();
    let text = g.to_ron().unwrap_or_else(|e| panic!("{e}"));
    let back = DensityGraph::from_ron(&text).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(g, back);
}

#[test]
fn load_from_file() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/worldgen/default.ron");
    let g = DensityGraph::load(&path).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(g, default_graph());
    assert!(matches!(
        DensityGraph::load(std::path::Path::new("no/existe.ron")),
        Err(GraphError::Io { .. })
    ));
}

#[test]
fn compiled_matches_reference_interpreter() {
    let g = default_graph();
    let c = compiled(99);
    let mut r = SplitMix64::new(11);
    for i in 0..3_000 {
        let p = [
            r.range_f64(-3000.0, 3000.0),
            r.range_f64(-200.0, 320.0),
            r.range_f64(-3000.0, 3000.0),
        ];
        let want = reference(&g, 99, g.output, p);
        let got = c.density(DVec3::new(p[0], p[1], p[2]));
        assert_eq!(
            want.to_bits(),
            got.to_bits(),
            "muestra {i} en {p:?}: {want} vs {got}"
        );
    }
}

#[test]
fn sample_chunk_matches_per_sample() {
    let c = compiled(7);
    for key in test_keys() {
        let mut batch = ChunkSamples::new();
        c.sample_chunk(key, &mut batch);
        let step = key.voxel_size();
        let origin = key.origin_f64();
        for z in 0..SAMPLES_PER_AXIS {
            for y in 0..SAMPLES_PER_AXIS {
                for x in 0..SAMPLES_PER_AXIS {
                    let p = origin + sample_offset(x, y, z) * step;
                    let a = c.sample(p);
                    let b = batch.get(x, y, z);
                    assert_eq!(
                        (a.density.to_bits(), a.material),
                        (b.density.to_bits(), b.material),
                        "{key:?} ({x},{y},{z})"
                    );
                }
            }
        }
    }
}

#[test]
fn terrain_is_sane() {
    let c = compiled(3);
    let deep = c.sample(DVec3::new(10.0, -400.0, 10.0));
    assert!(deep.density > 0.0);
    assert_eq!(deep.material, 1, "roca en profundidad");
    let sky = c.sample(DVec3::new(10.0, 900.0, 10.0));
    assert!(sky.density < 0.0);
    assert_eq!(sky.material, 0);
    // Cada columna cruza la superficie una vez cerca de la altura de las llanuras/montañas.
    let mut r = SplitMix64::new(5);
    let mut surface_materials = BTreeMap::new();
    for _ in 0..300 {
        let (x, z) = (r.range_f64(-5e3, 5e3), r.range_f64(-5e3, 5e3));
        let mut y = 400.0;
        while c.sample(DVec3::new(x, y, z)).density < 0.0 {
            y -= 1.0;
            assert!(y > -50.0, "sin suelo en ({x}, {z})");
        }
        let s = c.sample(DVec3::new(x, y, z));
        *surface_materials.entry(s.material).or_insert(0) += 1;
    }
    // Varias superficies distintas (biomas) y no solo roca.
    assert!(surface_materials.len() >= 3, "{surface_materials:?}");
}

#[test]
fn solid_underground_and_mountains() {
    // El grafo por defecto no tiene cuevas: bajo la llanura todo es sólido.
    let c = compiled(3);
    let mut r = SplitMix64::new(9);
    let mut underground_air = 0;
    let mut max_h: f64 = f64::NEG_INFINITY;
    for _ in 0..20_000 {
        let p = DVec3::new(
            r.range_f64(-4e3, 4e3),
            r.range_f64(-120.0, -20.0),
            r.range_f64(-4e3, 4e3),
        );
        if c.density(p) < 0.0 {
            underground_air += 1;
        }
    }
    for i in 0..400 {
        for j in 0..400 {
            let (x, z) = (f64::from(i) * 25.0 - 5e3, f64::from(j) * 25.0 - 5e3);
            // La densidad en y = 0 es aprox. la altura.
            let h = c.density(DVec3::new(x, 0.0, z));
            max_h = max_h.max(h);
        }
    }
    assert_eq!(underground_air, 0, "aire bajo tierra sin cuevas");
    assert!(max_h > 120.0, "montaña más alta {max_h}");
}

#[test]
fn deterministic_and_seed_dependent() {
    let a = compiled(42);
    let b = compiled(42);
    let other = compiled(43);
    let key = ChunkKey::new(0, I64Vec3::new(2, 0, -1));
    let (mut sa, mut sb, mut so) = (
        ChunkSamples::new(),
        ChunkSamples::new(),
        ChunkSamples::new(),
    );
    a.sample_chunk(key, &mut sa);
    b.sample_chunk(key, &mut sb);
    other.sample_chunk(key, &mut so);
    assert_eq!(sa, sb);
    assert_ne!(sa, so);
}

fn node(id: NodeId, op: NodeOp) -> Node {
    Node::new(id, op)
}

fn graph(nodes: Vec<Node>, output: NodeId) -> DensityGraph {
    DensityGraph {
        nodes,
        output,
        material: MaterialRules::default(),
    }
}

#[test]
fn validation_errors() {
    assert_eq!(graph(vec![], 0).validate(), Err(GraphError::Empty));
    assert_eq!(
        graph(vec![node(1, NodeOp::PosY), node(1, NodeOp::PosX)], 1).validate(),
        Err(GraphError::DuplicateId(1))
    );
    assert_eq!(
        graph(vec![node(1, NodeOp::Abs(5))], 1).validate(),
        Err(GraphError::MissingNode {
            node: 1,
            input: "input",
            missing: 5
        })
    );
    assert_eq!(
        graph(vec![node(1, NodeOp::PosY)], 2).validate(),
        Err(GraphError::MissingOutput(2))
    );
    assert_eq!(
        graph(
            vec![
                node(1, NodeOp::Add(2, 3)),
                node(2, NodeOp::Abs(1)),
                node(3, NodeOp::PosY)
            ],
            1
        )
        .validate(),
        Err(GraphError::Cycle(1))
    );
    assert_eq!(
        graph(vec![node(1, NodeOp::Neg(1))], 1).validate(),
        Err(GraphError::Cycle(1))
    );
    let bad = [
        NodeOp::Constant(f64::NAN),
        NodeOp::Noise {
            noise: crate::noise::NoiseKind::OpenSimplex3D,
            seed: 0,
            frequency: 0.0,
            coords: Coords::default(),
        },
        NodeOp::Fractal {
            fractal: FractalKind::Fbm,
            noise: crate::noise::NoiseKind::OpenSimplex3D,
            seed: 0,
            frequency: 0.1,
            octaves: 0,
            lacunarity: 2.0,
            gain: 0.5,
            coords: Coords::default(),
        },
        NodeOp::Noise {
            noise: crate::noise::NoiseKind::OpenSimplex2D,
            seed: 0,
            frequency: 0.1,
            coords: Coords {
                y: Some(2),
                ..Coords::default()
            },
        },
        NodeOp::Clamp {
            input: 2,
            min: 1.0,
            max: 0.0,
        },
        NodeOp::Curve {
            input: 2,
            points: vec![],
        },
        NodeOp::Curve {
            input: 2,
            points: vec![(1.0, 0.0), (1.0, 2.0)],
        },
    ];
    for op in bad {
        let g = graph(vec![node(1, op.clone()), node(2, NodeOp::PosY)], 1);
        assert!(
            matches!(g.validate(), Err(GraphError::InvalidParam { node: 1, .. })),
            "{op:?} debería ser inválido"
        );
    }
    assert!(matches!(
        DensityGraph::from_ron("(nodes: [], output: 0"),
        Err(GraphError::Parse(_))
    ));
    let mut g = graph(vec![node(1, NodeOp::PosY)], 1);
    g.material.depth = Some(9);
    assert_eq!(g.validate(), Err(GraphError::MissingDepth(9)));
}

#[test]
fn small_graph_semantics() {
    // Plano a y = 10 con curva y lerp: comprueba operaciones sueltas.
    let g = graph(
        vec![
            node(1, NodeOp::Constant(10.0)),
            node(2, NodeOp::YGradient { height: 1 }),
            node(
                3,
                NodeOp::Curve {
                    input: 2,
                    points: vec![(-1.0, -2.0), (1.0, 2.0)],
                },
            ),
            node(4, NodeOp::Constant(0.25)),
            node(5, NodeOp::Lerp { a: 2, b: 3, t: 4 }),
            node(
                6,
                NodeOp::Clamp {
                    input: 5,
                    min: -5.0,
                    max: 5.0,
                },
            ),
        ],
        6,
    );
    let c = g.compile(0).unwrap_or_else(|e| panic!("{e}"));
    let d = |y: f64| c.density(DVec3::new(0.0, y, 0.0));
    assert!((d(10.0)).abs() < 1e-12);
    // y = 9.5: grad = 0.5, curva = 1.0, lerp = 0.5 + 0.5 * 0.25 = 0.625
    assert!((d(9.5) - 0.625).abs() < 1e-12);
    assert!((d(-100.0) - 5.0).abs() < 1e-12);
    assert_eq!(
        c.sample(DVec3::new(0.0, 0.0, 0.0)),
        VoxelSample {
            density: 5.0,
            material: 1
        }
    );
}

#[test]
fn metadata_covers_all_nodes() {
    let g = default_graph();
    let ops: Vec<NodeOp> = vec![
        NodeOp::Constant(0.0),
        NodeOp::PosX,
        NodeOp::PosY,
        NodeOp::PosZ,
        NodeOp::Add(0, 0),
        NodeOp::Sub(0, 0),
        NodeOp::Mul(0, 0),
        NodeOp::Min(0, 0),
        NodeOp::Max(0, 0),
        NodeOp::Abs(0),
        NodeOp::Neg(0),
        NodeOp::Affine {
            input: 0,
            scale: 1.0,
            offset: 0.0,
        },
        NodeOp::Clamp {
            input: 0,
            min: 0.0,
            max: 1.0,
        },
        NodeOp::Lerp { a: 0, b: 0, t: 0 },
        NodeOp::Curve {
            input: 0,
            points: vec![(0.0, 0.0)],
        },
        NodeOp::YGradient { height: 0 },
        NodeOp::Coarse {
            input: 0,
            cell: 4.0,
        },
    ];
    for op in g.nodes.iter().map(|n| &n.op).chain(&ops) {
        let info = node_type(op.type_name()).unwrap_or_else(|| panic!("sin metadatos: {op:?}"));
        let names: Vec<&str> = op.inputs().iter().map(|(n, _)| *n).collect();
        let meta: Vec<&str> = info.inputs.iter().map(|p| p.name).collect();
        assert_eq!(names, meta, "{}", info.name);
        assert_eq!(info.outputs.len(), 1);
    }
    assert_eq!(node_types().len(), 20);
    // Nombres únicos.
    for (i, a) in node_types().iter().enumerate() {
        assert!(node_types().iter().skip(i + 1).all(|b| b.name != a.name));
    }
}

/// Benchmark (release): `cargo test -p omega_procgen --release -- --ignored --nocapture bench`.
#[test]
#[ignore = "benchmark: ejecutar en release"]
fn bench_sample_chunk() {
    let c = compiled(1234);
    // Busca chunks con superficie (los representativos para el mallado).
    let mut keys = Vec::new();
    'outer: for cx in -4..4 {
        for cz in -4..4 {
            for cy in -2..10 {
                let key = ChunkKey::new(0, I64Vec3::new(cx, cy, cz));
                let mut s = ChunkSamples::new();
                c.sample_chunk(key, &mut s);
                if !s.is_uniform() {
                    keys.push(key);
                    if keys.len() >= 16 {
                        break 'outer;
                    }
                }
            }
        }
    }
    let mut s = ChunkSamples::new();
    let reps = 5;
    let t = Instant::now();
    for _ in 0..reps {
        for &k in &keys {
            c.sample_chunk(k, &mut s);
        }
    }
    let n = u32::try_from(keys.len() * reps).unwrap_or(1);
    let per = t.elapsed() / n;
    println!(
        "sample_chunk (superficie, 35³ muestras): {per:?} por chunk ({} chunks)",
        keys.len()
    );

    let deep = ChunkKey::new(0, I64Vec3::new(0, -3, 0));
    let air = ChunkKey::new(0, I64Vec3::new(0, 12, 0));
    for (name, k) in [("subsuelo", deep), ("aire", air)] {
        let t = Instant::now();
        for _ in 0..reps {
            c.sample_chunk(k, &mut s);
        }
        let per = t.elapsed() / u32::try_from(reps).unwrap_or(1);
        println!("sample_chunk ({name}): {per:?}");
    }
}
