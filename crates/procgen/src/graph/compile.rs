//! Compilación del grafo a una lista plana de instrucciones y evaluación en CPU.
//!
//! - Solo se emiten los nodos alcanzables desde la salida (y el nodo de profundidad).
//! - Cada instrucción escribe en su propio registro, en orden topológico. Los registros son
//!   *carriles*: en [`DensityField::sample_chunk`] se evalúa una columna entera (35 muestras
//!   en `y`) por instrucción, y una muestra suelta es el caso de un carril. Ambos caminos
//!   ejecutan exactamente las mismas operaciones por muestra, así que dan los mismos bits.
//! - **Invariancia en Y:** las instrucciones que no dependen de `y` (alturas 2D, warps 2D) se
//!   calculan una vez por columna y se replican.
//! - **Rangos estáticos y guardas:** cada nodo tiene un intervalo de valores garantizado (los
//!   ruidos están acotados). En `Min(a, b)`/`Max(a, b)`, si el subárbol de un operando solo lo
//!   usa ese nodo, sus instrucciones llevan una *guarda*: se saltan en los carriles donde el
//!   otro operando ya decide el resultado (p. ej. cuevas en el aire). Como `min(a, b) == a`
//!   cuando `a <= min(b)`, el valor es el mismo que evaluando todo.
//! - **`Coarse`:** su entrada se compila como subprograma aparte que se evalúa en las
//!   esquinas de una rejilla del mundo; en `sample_chunk` las esquinas se cachean por chunk.

use omega_core::math::DVec3;
use omega_core::profile_scope;
use omega_core::voxel::{
    ChunkKey, ChunkSamples, DensityField, SAMPLES_PER_AXIS, VoxelSample, sample_offset,
};

use super::{Axis, Coords, DensityGraph, FractalKind, GraphError, NodeId, NodeOp};
use crate::biome::{BiomeSampler, Climate};
use crate::noise::{FractalParams, NoiseKind, NoiseSource, billow, fbm, ridged};
use crate::rng::derive_seed;

type Reg = u16;

/// Carriles por columna en `sample_chunk`.
const LANES: usize = SAMPLES_PER_AXIS;

#[derive(Debug, Clone, Copy)]
enum Coord {
    Pos(usize),
    Reg(Reg),
}

#[derive(Debug, Clone, Copy)]
struct Guarded {
    guard: u16,
    eager: Reg,
}

#[derive(Debug, Clone)]
enum Op {
    Const(f64),
    Pos(usize),
    Noise {
        src: NoiseSource,
        freq: f64,
        c: [Coord; 3],
    },
    Fractal {
        kind: FractalKind,
        params: FractalParams,
        src: NoiseSource,
        freq: f64,
        c: [Coord; 3],
    },
    Warp {
        axis: usize,
        params: FractalParams,
        src: NoiseSource,
        freq: f64,
        amp: f64,
        c: [Coord; 3],
    },
    YGrad(Reg),
    Add(Reg, Reg),
    Sub(Reg, Reg),
    Mul(Reg, Reg),
    Min(Reg, Reg, Option<Guarded>),
    Max(Reg, Reg, Option<Guarded>),
    Abs(Reg),
    Neg(Reg),
    Affine(Reg, f64, f64),
    Clamp(Reg, f64, f64),
    Lerp(Reg, Reg, Reg),
    Curve(Reg, Box<[(f64, f64)]>),
    Coarse {
        sub: Box<Program>,
        cell: f64,
        is3d: bool,
        /// Índice de caché en `sample_chunk` (solo en el programa principal).
        slot: usize,
    },
}

/// Condición de salto: `reg <= threshold` (`le`) o `reg >= threshold`.
#[derive(Debug, Clone, Copy)]
struct Guard {
    reg: Reg,
    le: bool,
    threshold: f64,
}

#[derive(Debug, Clone)]
struct Instr {
    op: Op,
    /// Depende (transitivamente) de la `y` de la muestra.
    ydep: bool,
    /// Guardas que permiten saltarla, ordenadas por registro (las exteriores primero).
    guards: Box<[u16]>,
}

/// Lista plana de instrucciones con sus guardas.
#[derive(Debug, Clone)]
struct Program {
    instrs: Vec<Instr>,
    guards: Vec<Guard>,
    /// Registro de cada raíz pedida al compilar (la primera es la salida).
    roots: Vec<Reg>,
}

/// Posiciones de los carriles.
struct Lanes<'a> {
    x: &'a [f64],
    y: &'a [f64],
    z: &'a [f64],
}

impl Lanes<'_> {
    #[inline]
    fn pos(&self, axis: usize, lane: usize) -> f64 {
        let s = match axis {
            0 => self.x,
            1 => self.y,
            _ => self.z,
        };
        s.get(lane).copied().unwrap_or(0.0)
    }
}

/// Caché de esquinas de un nodo `Coarse` para un chunk.
#[derive(Debug)]
struct CornerCache {
    lo: [i64; 3],
    dims: [usize; 3],
    vals: Vec<f64>,
    have: Vec<bool>,
}

impl CornerCache {
    fn index(&self, c: [i64; 3]) -> Option<usize> {
        let mut idx = 0_usize;
        for axis in (0..3).rev() {
            let off = usize::try_from(c[axis] - self.lo[axis]).ok()?;
            if off >= self.dims[axis] {
                return None;
            }
            idx = idx * self.dims[axis] + off;
        }
        Some(idx)
    }
}

/// Estado por llamada a `sample_chunk`.
#[derive(Debug, Default)]
struct ChunkCtx {
    caches: Vec<Option<CornerCache>>,
}

/// Grafo compilado: evaluable desde varios hilos (`Send + Sync`), determinista.
#[derive(Debug, Clone)]
pub struct CompiledGraph {
    program: Program,
    /// `(slot, cell, is3d)` de cada `Coarse` del programa principal.
    coarse: Vec<(usize, f64, bool)>,
    depth: Option<Reg>,
    default_material: u8,
    biomes: Option<BiomeSampler>,
    seed: u64,
}

#[inline]
fn rd(src: &[f64], stride: usize, r: Reg, lane: usize) -> f64 {
    src.get(usize::from(r) * stride + lane)
        .copied()
        .unwrap_or(0.0)
}

fn curve(points: &[(f64, f64)], x: f64) -> f64 {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return 0.0;
    };
    if x <= first.0 {
        return first.1;
    }
    if x >= last.0 {
        return last.1;
    }
    for w in points.windows(2) {
        if let [(x0, y0), (x1, y1)] = *w
            && x <= x1
        {
            return y0 + (y1 - y0) * ((x - x0) / (x1 - x0));
        }
    }
    last.1
}

#[inline]
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Celda de rejilla de `v` con lado `cell`: índice y fracción.
#[inline]
fn grid(v: f64, cell: f64) -> (i64, f64) {
    let f = v / cell;
    let fl = f.floor();
    // Saturante y determinista; posiciones en metros, lejos de i64::MAX.
    #[allow(clippy::cast_possible_truncation)]
    let i = fl as i64;
    (i, f - fl)
}

/// Interpolación de un nodo `Coarse` en `p`: bilineal en `(x, z)` o trilineal. Con fracción
/// exactamente 0 en un eje no se consulta la esquina siguiente (muestras en la rejilla).
pub(crate) fn coarse_interp(
    cell: f64,
    is3d: bool,
    p: [f64; 3],
    corner: &mut impl FnMut([i64; 3]) -> f64,
) -> f64 {
    let (ix, tx) = grid(p[0], cell);
    let (iz, tz) = grid(p[2], cell);
    let (iy, ty) = if is3d { grid(p[1], cell) } else { (0, 0.0) };
    let mut along_x = |cy: i64, cz: i64| {
        let a = corner([ix, cy, cz]);
        if tx == 0.0 {
            a
        } else {
            lerp(a, corner([ix + 1, cy, cz]), tx)
        }
    };
    let mut plane = |cy: i64| {
        let a = along_x(cy, iz);
        if tz == 0.0 {
            a
        } else {
            lerp(a, along_x(cy, iz + 1), tz)
        }
    };
    let a = plane(iy);
    if ty == 0.0 {
        a
    } else {
        lerp(a, plane(iy + 1), ty)
    }
}

/// Posición del mundo de una esquina de rejilla (`y` libre en 2D).
#[inline]
fn corner_pos(c: [i64; 3], cell: f64, is3d: bool, y: f64) -> [f64; 3] {
    // Índices de rejilla de posiciones en metros: muy por debajo de 2^53, exactos en f64.
    #[allow(clippy::cast_precision_loss)]
    let f = |i: i64| i as f64 * cell;
    [f(c[0]), if is3d { f(c[1]) } else { y }, f(c[2])]
}

impl Program {
    /// Evalúa una muestra suelta (un carril, sin caché) y devuelve el valor de la raíz 0.
    fn eval_point(&self, p: [f64; 3]) -> f64 {
        with_regs(self.instrs.len(), |regs| {
            self.run_single(p, regs);
            self.roots.first().map_or(0.0, |&r| rd(regs, 1, r, 0))
        })
    }

    fn run_single(&self, p: [f64; 3], regs: &mut [f64]) {
        let lanes = Lanes {
            x: &p[0..1],
            y: &p[1..2],
            z: &p[2..3],
        };
        self.run(&lanes, 1, regs, false, None);
    }

    #[inline]
    fn guard_holds(&self, g: u16, src: &[f64], stride: usize, lane: usize) -> bool {
        self.guards.get(usize::from(g)).is_some_and(|g| {
            let v = rd(src, stride, g.reg, lane);
            if g.le {
                v <= g.threshold
            } else {
                v >= g.threshold
            }
        })
    }

    /// Ejecuta el programa sobre `stride` carriles. `column`: modo columna (lo invariante en
    /// Y se calcula en el carril 0, sin guardas, y se replica).
    fn run(
        &self,
        lanes: &Lanes,
        stride: usize,
        regs: &mut [f64],
        column: bool,
        mut ctx: Option<&mut ChunkCtx>,
    ) {
        let mut active = [true; LANES];
        for (i, ins) in self.instrs.iter().enumerate() {
            let (src, rest) = regs.split_at_mut((i * stride).min(regs.len()));
            let Some(out) = rest.get_mut(..stride) else {
                return;
            };
            if column && !ins.ydep {
                let Some(first) = out.get_mut(..1) else {
                    continue;
                };
                self.eval_block(
                    &ins.op,
                    lanes,
                    src,
                    stride,
                    first,
                    &[true],
                    ctx.as_deref_mut(),
                );
                let v = first.first().copied().unwrap_or(0.0);
                out.fill(v);
                continue;
            }
            let n = stride.min(LANES);
            let mut any = false;
            for (lane, a) in active.iter_mut().enumerate().take(n) {
                *a = !ins
                    .guards
                    .iter()
                    .any(|g| self.guard_holds(*g, src, stride, lane));
                any |= *a;
            }
            if any {
                self.eval_block(
                    &ins.op,
                    lanes,
                    src,
                    stride,
                    out,
                    active.get(..n).unwrap_or(&[]),
                    ctx.as_deref_mut(),
                );
            }
        }
    }

    /// Evalúa una instrucción en los carriles activos. `src` son los registros anteriores
    /// (todas las entradas tienen registro menor).
    #[allow(clippy::too_many_lines)] // un brazo por operación
    #[allow(clippy::too_many_arguments)]
    fn eval_block(
        &self,
        op: &Op,
        lanes: &Lanes,
        src: &[f64],
        stride: usize,
        out: &mut [f64],
        active: &[bool],
        ctx: Option<&mut ChunkCtx>,
    ) {
        let r = |reg: Reg, lane: usize| rd(src, stride, reg, lane);
        let coord = |c: Coord, lane: usize| match c {
            Coord::Pos(a) => lanes.pos(a, lane),
            Coord::Reg(reg) => r(reg, lane),
        };
        macro_rules! each {
            (|$l:ident| $e:expr) => {
                for ($l, (o, a)) in out.iter_mut().zip(active).enumerate() {
                    if *a {
                        *o = $e;
                    }
                }
            };
        }
        match op {
            Op::Const(v) => each!(|_l| *v),
            Op::Pos(a) => each!(|l| lanes.pos(*a, l)),
            Op::Noise { src: n, freq, c } => each!(|l| n.sample(
                coord(c[0], l) * freq,
                coord(c[1], l) * freq,
                coord(c[2], l) * freq,
            )),
            Op::Fractal {
                kind,
                params,
                src: n,
                freq,
                c,
            } => each!(|l| {
                let (x, y, z) = (
                    coord(c[0], l) * freq,
                    coord(c[1], l) * freq,
                    coord(c[2], l) * freq,
                );
                let f = |a, b, c| n.sample(a, b, c);
                match kind {
                    FractalKind::Fbm => fbm(*params, x, y, z, f),
                    FractalKind::Ridged => ridged(*params, x, y, z, f),
                    FractalKind::Billow => billow(*params, x, y, z, f),
                }
            }),
            Op::Warp {
                axis,
                params,
                src: n,
                freq,
                amp,
                c,
            } => each!(|l| {
                let v = [coord(c[0], l), coord(c[1], l), coord(c[2], l)];
                let w = fbm(*params, v[0] * freq, v[1] * freq, v[2] * freq, |a, b, c| {
                    n.sample(a, b, c)
                });
                v.get(*axis).copied().unwrap_or(0.0) + amp * w
            }),
            Op::YGrad(h) => each!(|l| r(*h, l) - lanes.pos(1, l)),
            Op::Add(a, b) => each!(|l| r(*a, l) + r(*b, l)),
            Op::Sub(a, b) => each!(|l| r(*a, l) - r(*b, l)),
            Op::Mul(a, b) => each!(|l| r(*a, l) * r(*b, l)),
            Op::Min(a, b, g) => each!(|l| match g {
                Some(g) if self.guard_holds(g.guard, src, stride, l) => r(g.eager, l),
                _ => r(*a, l).min(r(*b, l)),
            }),
            Op::Max(a, b, g) => each!(|l| match g {
                Some(g) if self.guard_holds(g.guard, src, stride, l) => r(g.eager, l),
                _ => r(*a, l).max(r(*b, l)),
            }),
            Op::Abs(a) => each!(|l| r(*a, l).abs()),
            Op::Neg(a) => each!(|l| -r(*a, l)),
            Op::Affine(a, s, o) => each!(|l| r(*a, l) * s + o),
            Op::Clamp(a, lo, hi) => each!(|l| r(*a, l).clamp(*lo, *hi)),
            Op::Lerp(a, b, t) => each!(|l| lerp(r(*a, l), r(*b, l), r(*t, l))),
            Op::Curve(a, pts) => each!(|l| curve(pts, r(*a, l))),
            Op::Coarse {
                sub,
                cell,
                is3d,
                slot,
            } => {
                let mut cache = ctx
                    .and_then(|c| c.caches.get_mut(*slot))
                    .and_then(Option::as_mut);
                each!(|l| {
                    let p = [lanes.pos(0, l), lanes.pos(1, l), lanes.pos(2, l)];
                    let mut corner = |c: [i64; 3]| {
                        let eval = || sub.eval_point(corner_pos(c, *cell, *is3d, p[1]));
                        match cache.as_deref_mut() {
                            Some(cc) => match cc.index(c) {
                                Some(i) => {
                                    if cc.have.get(i).copied().unwrap_or(false) {
                                        cc.vals.get(i).copied().unwrap_or(0.0)
                                    } else {
                                        let v = eval();
                                        if let (Some(h), Some(s)) =
                                            (cc.have.get_mut(i), cc.vals.get_mut(i))
                                        {
                                            *h = true;
                                            *s = v;
                                        }
                                        v
                                    }
                                }
                                None => eval(),
                            },
                            None => eval(),
                        }
                    };
                    coarse_interp(*cell, *is3d, p, &mut corner)
                });
            }
        }
    }
}

fn with_regs<T>(n: usize, f: impl FnOnce(&mut [f64]) -> T) -> T {
    const STACK: usize = 256;
    if n <= STACK {
        let mut buf = [0.0_f64; STACK];
        f(buf.get_mut(..n).unwrap_or_default())
    } else {
        let mut buf = vec![0.0_f64; n];
        f(&mut buf)
    }
}

// ---------------------------------------------------------------------------------------
// Análisis estático
// ---------------------------------------------------------------------------------------

type Range = (f64, f64);
const FULL: Range = (f64::NEG_INFINITY, f64::INFINITY);

fn sane(r: Range) -> Range {
    if r.0.is_nan() || r.1.is_nan() {
        FULL
    } else {
        r
    }
}

fn r_add(a: Range, b: Range) -> Range {
    sane((a.0 + b.0, a.1 + b.1))
}
fn r_sub(a: Range, b: Range) -> Range {
    sane((a.0 - b.1, a.1 - b.0))
}
fn r_mul(a: Range, b: Range) -> Range {
    let p = [a.0 * b.0, a.0 * b.1, a.1 * b.0, a.1 * b.1];
    if p.iter().any(|v| v.is_nan()) {
        return FULL;
    }
    (
        p.iter().copied().fold(f64::INFINITY, f64::min),
        p.iter().copied().fold(f64::NEG_INFINITY, f64::max),
    )
}
fn r_abs(a: Range) -> Range {
    if a.0 >= 0.0 {
        a
    } else if a.1 <= 0.0 {
        (-a.1, -a.0)
    } else {
        (0.0, (-a.0).max(a.1))
    }
}
/// Ensancha un poco el rango: la interpolación puede salirse un ulp de sus extremos.
fn r_widen(a: Range) -> Range {
    let m = (a.1 - a.0).abs() * 1e-9 + a.0.abs().max(a.1.abs()) * 1e-12 + 1e-12;
    sane((a.0 - m, a.1 + m))
}

fn noise_range(kind: NoiseKind, fractal: Option<FractalKind>) -> Range {
    match fractal {
        None | Some(FractalKind::Fbm) => kind.range(),
        Some(FractalKind::Ridged) => (0.0, 1.0),
        Some(FractalKind::Billow) => (-1.0, 1.0),
    }
}

fn node_range(op: &NodeOp, input: impl Fn(NodeId) -> Range) -> Range {
    match op {
        NodeOp::Constant(v) => (*v, *v),
        NodeOp::PosX
        | NodeOp::PosY
        | NodeOp::PosZ
        | NodeOp::Warp { .. }
        | NodeOp::YGradient { .. } => FULL,
        NodeOp::Noise { noise, .. } => noise_range(*noise, None),
        NodeOp::Fractal { fractal, noise, .. } => noise_range(*noise, Some(*fractal)),
        NodeOp::Add(a, b) => r_add(input(*a), input(*b)),
        NodeOp::Sub(a, b) => r_sub(input(*a), input(*b)),
        NodeOp::Mul(a, b) => r_mul(input(*a), input(*b)),
        NodeOp::Min(a, b) => {
            let (a, b) = (input(*a), input(*b));
            (a.0.min(b.0), a.1.min(b.1))
        }
        NodeOp::Max(a, b) => {
            let (a, b) = (input(*a), input(*b));
            (a.0.max(b.0), a.1.max(b.1))
        }
        NodeOp::Abs(a) => r_abs(input(*a)),
        NodeOp::Neg(a) => {
            let a = input(*a);
            (-a.1, -a.0)
        }
        NodeOp::Affine {
            input: i,
            scale,
            offset,
        } => r_add(r_mul(input(*i), (*scale, *scale)), (*offset, *offset)),
        NodeOp::Clamp { input: i, min, max } => {
            let a = input(*i);
            (a.0.clamp(*min, *max), a.1.clamp(*min, *max))
        }
        NodeOp::Lerp { a, b, t } => {
            let (a, b, t) = (input(*a), input(*b), input(*t));
            r_add(a, r_mul(r_sub(b, a), t))
        }
        NodeOp::Curve { points, .. } => (
            points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min),
            points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max),
        ),
        NodeOp::Coarse { input: i, .. } => r_widen(input(*i)),
    }
}

fn coords_ydep(noise: NoiseKind, c: &Coords, input: impl Fn(NodeId) -> bool) -> bool {
    let reg = |o: Option<NodeId>| o.is_some_and(&input);
    reg(c.x) || reg(c.z) || (!noise.is_2d() && c.y.is_none_or(&input))
}

fn node_ydep(op: &NodeOp, input: impl Fn(NodeId) -> bool + Copy) -> bool {
    match op {
        NodeOp::PosY | NodeOp::YGradient { .. } => true,
        NodeOp::Constant(_) | NodeOp::PosX | NodeOp::PosZ => false,
        NodeOp::Noise { noise, coords, .. } | NodeOp::Fractal { noise, coords, .. } => {
            coords_ydep(*noise, coords, input)
        }
        NodeOp::Warp {
            noise,
            coords,
            axis,
            ..
        } => {
            let own = match axis {
                Axis::X => coords.x.is_some_and(input),
                Axis::Y => coords.y.is_none_or(input),
                Axis::Z => coords.z.is_some_and(input),
            };
            own || coords_ydep(*noise, coords, input)
        }
        _ => op.input_ids().into_iter().any(input),
    }
}

/// `true` si el nodo `id` depende de la `y` de la muestra (recursivo; para tests y
/// herramientas, la compilación usa la versión iterativa).
#[cfg(test)]
pub(crate) fn depends_on_y(graph: &DensityGraph, id: NodeId) -> bool {
    graph
        .nodes
        .iter()
        .find(|n| n.id == id)
        .is_some_and(|n| node_ydep(&n.op, |i| depends_on_y(graph, i)))
}

fn node_cost(op: &NodeOp) -> u32 {
    match op {
        NodeOp::Noise { .. } | NodeOp::Coarse { .. } => 10,
        NodeOp::Fractal { octaves, .. } | NodeOp::Warp { octaves, .. } => 10 * octaves,
        _ => 1,
    }
}

/// Postorden iterativo desde `roots`; `order(u)` da el orden de visita de las entradas.
fn postorder(n: usize, roots: &[usize], order: impl Fn(usize) -> Vec<usize>) -> Vec<usize> {
    let mut visited = vec![false; n];
    let mut out = Vec::with_capacity(n);
    for &root in roots {
        if visited.get(root).copied().unwrap_or(true) {
            continue;
        }
        if let Some(v) = visited.get_mut(root) {
            *v = true;
        }
        let mut stack = vec![(root, order(root), 0_usize)];
        while let Some(top) = stack.last_mut() {
            let next = top.2;
            top.2 += 1;
            if let Some(&child) = top.1.get(next) {
                if !visited.get(child).copied().unwrap_or(true) {
                    if let Some(v) = visited.get_mut(child) {
                        *v = true;
                    }
                    let kids = order(child);
                    stack.push((child, kids, 0));
                }
            } else {
                out.push(top.0);
                stack.pop();
            }
        }
    }
    out
}

struct GuardPlan {
    op: usize,
    eager: usize,
    le: bool,
    threshold: f64,
    set: Vec<usize>,
}

/// Datos de compilación compartidos por el programa principal y los subprogramas.
struct Builder<'a> {
    ops: Vec<&'a NodeOp>,
    /// Entradas evaluadas en el mismo programa (la de `Coarse` va en un subprograma).
    inputs: Vec<Vec<usize>>,
    pos: std::collections::BTreeMap<NodeId, usize>,
    range: Vec<Range>,
    ydep: Vec<bool>,
    cost: Vec<u32>,
    seed: u64,
}

impl Builder<'_> {
    fn pos_of(&self, id: NodeId) -> usize {
        self.pos.get(&id).copied().unwrap_or(0)
    }

    fn input_list(&self, u: usize) -> Vec<usize> {
        self.inputs.get(u).cloned().unwrap_or_default()
    }

    /// Planes de guarda de un programa con orden topológico `topo`.
    fn plan_guards(&self, topo: &[usize], roots: &[usize]) -> Vec<GuardPlan> {
        let n = self.ops.len();
        let mut topo_pos = vec![usize::MAX; n];
        for (i, &u) in topo.iter().enumerate() {
            if let Some(t) = topo_pos.get_mut(u) {
                *t = i;
            }
        }
        let mut consumers: Vec<Vec<usize>> = vec![Vec::new(); n];
        for &u in topo {
            for &v in self.inputs.get(u).map_or(&[][..], Vec::as_slice) {
                if let Some(c) = consumers.get_mut(v) {
                    c.push(u);
                }
            }
        }
        let mut pinned = vec![false; n];
        for &r in roots {
            if let Some(p) = pinned.get_mut(r) {
                *p = true;
            }
        }
        // Conjunto exclusivo de `lazy` respecto a su único consumidor `op`.
        let exclusive = |lazy: usize, op: usize| -> Vec<usize> {
            let mut sub = postorder(n, &[lazy], |u| self.input_list(u));
            sub.sort_by_key(|u| std::cmp::Reverse(topo_pos.get(*u).copied().unwrap_or(0)));
            let mut in_set = vec![false; n];
            let mut set = Vec::new();
            for u in sub {
                if pinned.get(u).copied().unwrap_or(true) {
                    continue;
                }
                let cons = consumers.get(u).map_or(&[][..], Vec::as_slice);
                let ok = if u == lazy {
                    cons.iter().all(|&c| c == op)
                } else {
                    cons.iter()
                        .all(|&c| in_set.get(c).copied().unwrap_or(false))
                };
                if ok {
                    if let Some(s) = in_set.get_mut(u) {
                        *s = true;
                    }
                    set.push(u);
                }
            }
            if in_set.get(lazy).copied().unwrap_or(false) {
                set
            } else {
                Vec::new()
            }
        };
        let mut plans = Vec::new();
        for &u in topo {
            let (a, b, is_min) = match self.ops.get(u) {
                Some(NodeOp::Min(a, b)) => (self.pos_of(*a), self.pos_of(*b), true),
                Some(NodeOp::Max(a, b)) => (self.pos_of(*a), self.pos_of(*b), false),
                _ => continue,
            };
            if a == b {
                continue;
            }
            let mut best: Option<(u32, GuardPlan)> = None;
            for (eager, lazy) in [(a, b), (b, a)] {
                let lr = self.range.get(lazy).copied().unwrap_or(FULL);
                let threshold = if is_min { lr.0 } else { lr.1 };
                if !threshold.is_finite() {
                    continue;
                }
                let set = exclusive(lazy, u);
                let c: u32 = set
                    .iter()
                    .map(|&s| self.cost.get(s).copied().unwrap_or(0))
                    .sum();
                if c >= 10 && best.as_ref().is_none_or(|(bc, _)| c > *bc) {
                    best = Some((
                        c,
                        GuardPlan {
                            op: u,
                            eager,
                            le: is_min,
                            threshold,
                            set,
                        },
                    ));
                }
            }
            if let Some((_, plan)) = best {
                plans.push(plan);
            }
        }
        plans
    }

    /// Compila el programa que calcula `roots`. `slots` numera los `Coarse` (solo el
    /// programa principal cachea; los subprogramas reciben `None`).
    #[allow(clippy::too_many_lines)] // un `match` por tipo de nodo
    fn program(&self, roots: &[usize], mut slots: Option<&mut Vec<(usize, f64, bool)>>) -> Program {
        let n = self.ops.len();
        let topo = postorder(n, roots, |u| self.input_list(u));
        let plans = self.plan_guards(&topo, roots);

        // Orden de emisión: en los nodos guardados se visita antes el operando que decide.
        let eager_of = |u: usize| plans.iter().find(|p| p.op == u).map(|p| p.eager);
        let emit = postorder(n, roots, |u| {
            let mut ins = self.input_list(u);
            if let Some(e) = eager_of(u)
                && let Some(i) = ins.iter().position(|&x| x == e)
            {
                ins.swap(0, i);
            }
            ins
        });
        let mut reg_of = vec![0_u16; n];
        for (i, &u) in emit.iter().enumerate() {
            // `validate` limita a MAX_NODES (4096) nodos: cabe en u16.
            #[allow(clippy::cast_possible_truncation)]
            let r = i as Reg;
            if let Some(slot) = reg_of.get_mut(u) {
                *slot = r;
            }
        }
        let reg = |u: usize| reg_of.get(u).copied().unwrap_or(0);
        let reg_id = |id: NodeId| reg(self.pos_of(id));

        let mut guards = Vec::with_capacity(plans.len());
        let mut node_guards: Vec<Vec<u16>> = vec![Vec::new(); n];
        let mut op_guard: Vec<Option<Guarded>> = vec![None; n];
        for (gi, plan) in plans.iter().enumerate() {
            // Como mucho un plan por nodo: cabe en u16.
            #[allow(clippy::cast_possible_truncation)]
            let g = gi as u16;
            guards.push(Guard {
                reg: reg(plan.eager),
                le: plan.le,
                threshold: plan.threshold,
            });
            if let Some(slot) = op_guard.get_mut(plan.op) {
                *slot = Some(Guarded {
                    guard: g,
                    eager: reg(plan.eager),
                });
            }
            for &s in &plan.set {
                if let Some(list) = node_guards.get_mut(s) {
                    list.push(g);
                }
            }
        }
        for list in &mut node_guards {
            list.sort_by_key(|g| guards.get(usize::from(*g)).map_or(0, |x: &Guard| x.reg));
        }

        let coords = |c: &Coords| -> [Coord; 3] {
            let one = |o: Option<NodeId>, axis: usize| {
                o.map_or(Coord::Pos(axis), |id| Coord::Reg(reg_id(id)))
            };
            [one(c.x, 0), one(c.y, 1), one(c.z, 2)]
        };
        let noise_seed = |rel: u32| derive_seed(self.seed, "procgen.noise", &[i64::from(rel)]);

        let mut instrs = Vec::with_capacity(emit.len());
        for &u in &emit {
            let Some(op) = self.ops.get(u) else { continue };
            let guard_here = op_guard.get(u).copied().flatten();
            let op = match op {
                NodeOp::Constant(v) => Op::Const(*v),
                NodeOp::PosX => Op::Pos(0),
                NodeOp::PosY => Op::Pos(1),
                NodeOp::PosZ => Op::Pos(2),
                NodeOp::Noise {
                    noise,
                    seed: s,
                    frequency,
                    coords: c,
                } => Op::Noise {
                    src: NoiseSource::new(*noise, noise_seed(*s)),
                    freq: *frequency,
                    c: coords(c),
                },
                NodeOp::Fractal {
                    fractal,
                    noise,
                    seed: s,
                    frequency,
                    octaves,
                    lacunarity,
                    gain,
                    coords: c,
                } => Op::Fractal {
                    kind: *fractal,
                    params: FractalParams {
                        octaves: *octaves,
                        lacunarity: *lacunarity,
                        gain: *gain,
                    },
                    src: NoiseSource::new(*noise, noise_seed(*s)),
                    freq: *frequency,
                    c: coords(c),
                },
                NodeOp::Warp {
                    axis,
                    noise,
                    seed: s,
                    frequency,
                    amplitude,
                    octaves,
                    coords: c,
                } => {
                    // Un canal distinto por eje con la misma semilla relativa.
                    let ax = axis.index();
                    #[allow(clippy::cast_possible_wrap)] // 0..3
                    let ws = derive_seed(self.seed, "procgen.warp", &[i64::from(*s), ax as i64]);
                    Op::Warp {
                        axis: ax,
                        params: FractalParams {
                            octaves: *octaves,
                            ..FractalParams::default()
                        },
                        src: NoiseSource::new(*noise, ws),
                        freq: *frequency,
                        amp: *amplitude,
                        c: coords(c),
                    }
                }
                NodeOp::YGradient { height } => Op::YGrad(reg_id(*height)),
                NodeOp::Add(a, b) => Op::Add(reg_id(*a), reg_id(*b)),
                NodeOp::Sub(a, b) => Op::Sub(reg_id(*a), reg_id(*b)),
                NodeOp::Mul(a, b) => Op::Mul(reg_id(*a), reg_id(*b)),
                NodeOp::Min(a, b) => Op::Min(reg_id(*a), reg_id(*b), guard_here),
                NodeOp::Max(a, b) => Op::Max(reg_id(*a), reg_id(*b), guard_here),
                NodeOp::Abs(a) => Op::Abs(reg_id(*a)),
                NodeOp::Neg(a) => Op::Neg(reg_id(*a)),
                NodeOp::Affine {
                    input,
                    scale,
                    offset,
                } => Op::Affine(reg_id(*input), *scale, *offset),
                NodeOp::Clamp { input, min, max } => Op::Clamp(reg_id(*input), *min, *max),
                NodeOp::Lerp { a, b, t } => Op::Lerp(reg_id(*a), reg_id(*b), reg_id(*t)),
                NodeOp::Curve { input, points } => {
                    Op::Curve(reg_id(*input), points.clone().into_boxed_slice())
                }
                NodeOp::Coarse { input, cell } => {
                    let root = self.pos_of(*input);
                    let is3d = self.ydep.get(root).copied().unwrap_or(true);
                    let slot = match slots.as_deref_mut() {
                        Some(list) => {
                            let s = list.len();
                            list.push((s, *cell, is3d));
                            s
                        }
                        None => usize::MAX,
                    };
                    Op::Coarse {
                        sub: Box::new(self.program(&[root], None)),
                        cell: *cell,
                        is3d,
                        slot,
                    }
                }
            };
            instrs.push(Instr {
                op,
                ydep: self.ydep.get(u).copied().unwrap_or(true),
                guards: node_guards
                    .get(u)
                    .cloned()
                    .unwrap_or_default()
                    .into_boxed_slice(),
            });
        }
        Program {
            instrs,
            guards,
            roots: roots.iter().map(|&r| reg(r)).collect(),
        }
    }
}

// ---------------------------------------------------------------------------------------
// API
// ---------------------------------------------------------------------------------------

impl CompiledGraph {
    /// Valida y compila `graph` con la semilla del mundo `seed`.
    ///
    /// # Errors
    /// Los de [`DensityGraph::validate`].
    pub fn new(graph: &DensityGraph, seed: u64) -> Result<Self, GraphError> {
        profile_scope!("procgen::compile");
        let pos = graph.validate()?;
        let n = graph.nodes.len();
        let ops: Vec<&NodeOp> = graph.nodes.iter().map(|x| &x.op).collect();
        let pos_of = |id: NodeId| pos.get(&id).copied().unwrap_or(0);
        let full_inputs: Vec<Vec<usize>> = ops
            .iter()
            .map(|op| op.input_ids().into_iter().map(pos_of).collect())
            .collect();
        let inputs: Vec<Vec<usize>> = ops
            .iter()
            .zip(&full_inputs)
            .map(|(op, ins)| {
                if matches!(op, NodeOp::Coarse { .. }) {
                    Vec::new()
                } else {
                    ins.clone()
                }
            })
            .collect();

        // Rangos, dependencia de Y y coste sobre todo el grafo (orden topológico global).
        let all: Vec<usize> = (0..n).collect();
        let topo = postorder(n, &all, |u| full_inputs.get(u).cloned().unwrap_or_default());
        let mut range = vec![FULL; n];
        let mut ydep = vec![false; n];
        let mut cost = vec![0_u32; n];
        for &u in &topo {
            let Some(op) = ops.get(u) else { continue };
            let r = node_range(op, |id| range.get(pos_of(id)).copied().unwrap_or(FULL));
            let y = node_ydep(op, |id| ydep.get(pos_of(id)).copied().unwrap_or(true));
            if let Some(slot) = range.get_mut(u) {
                *slot = r;
            }
            if let Some(slot) = ydep.get_mut(u) {
                *slot = y;
            }
            if let Some(slot) = cost.get_mut(u) {
                *slot = node_cost(op);
            }
        }

        let builder = Builder {
            ops,
            inputs,
            pos,
            range,
            ydep,
            cost,
            seed,
        };
        let mut roots = vec![builder.pos_of(graph.output)];
        if let Some(d) = graph.material.depth {
            roots.push(builder.pos_of(d));
        }
        let mut coarse = Vec::new();
        let program = builder.program(&roots, Some(&mut coarse));
        let depth = graph.material.depth.and(program.roots.get(1).copied());
        Ok(Self {
            program,
            coarse,
            depth,
            default_material: graph.material.default,
            biomes: graph
                .material
                .biomes
                .as_ref()
                .map(|b| BiomeSampler::new(b, seed)),
            seed,
        })
    }

    /// Semilla del mundo con la que se compiló.
    #[must_use]
    pub const fn seed(&self) -> u64 {
        self.seed
    }

    /// Número de instrucciones del programa principal (sin subprogramas `Coarse`).
    #[must_use]
    pub fn instruction_count(&self) -> usize {
        self.program.instrs.len()
    }

    /// Número de guardas de evaluación perezosa del programa principal.
    #[must_use]
    pub fn guard_count(&self) -> usize {
        self.program.guards.len()
    }

    /// Biomas compilados, si el grafo los define.
    #[must_use]
    pub const fn biomes(&self) -> Option<&BiomeSampler> {
        self.biomes.as_ref()
    }

    /// Densidad (sin material) en `p`, en `f64`.
    #[must_use]
    pub fn density(&self, p: DVec3) -> f64 {
        self.program.eval_point([p.x, p.y, p.z])
    }

    fn output(&self) -> Reg {
        self.program.roots.first().copied().unwrap_or(0)
    }

    #[inline]
    fn material(
        &self,
        p: [f64; 3],
        density: f64,
        depth: Option<f64>,
        base: impl FnOnce(&BiomeSampler) -> Climate,
    ) -> u8 {
        if density <= 0.0 || density.is_nan() {
            return 0;
        }
        match &self.biomes {
            None => self.default_material,
            Some(b) => b.material(p, base(b), depth.unwrap_or(density)),
        }
    }

    /// Cachés de esquinas para el chunk (solo si la rejilla es más gruesa que las muestras).
    fn chunk_ctx(&self, origin: DVec3, step: f64) -> ChunkCtx {
        let first = origin + sample_offset(0, 0, 0) * step;
        let last_i = SAMPLES_PER_AXIS - 1;
        let last = origin + sample_offset(last_i, last_i, last_i) * step;
        let caches = self
            .coarse
            .iter()
            .map(|&(_, cell, is3d)| {
                if step >= cell {
                    return None;
                }
                let lo = [
                    grid(first.x, cell).0,
                    grid(first.y, cell).0,
                    grid(first.z, cell).0,
                ];
                let hi = [
                    grid(last.x, cell).0,
                    grid(last.y, cell).0,
                    grid(last.z, cell).0,
                ];
                let mut dims = [1_usize; 3];
                for axis in 0..3 {
                    if axis == 1 && !is3d {
                        continue;
                    }
                    dims[axis] = usize::try_from(hi[axis] - lo[axis] + 2).ok()?;
                }
                let len = dims[0].checked_mul(dims[1])?.checked_mul(dims[2])?;
                if len > 1 << 20 {
                    return None;
                }
                let lo = [lo[0], if is3d { lo[1] } else { 0 }, lo[2]];
                Some(CornerCache {
                    lo,
                    dims,
                    vals: vec![0.0; len],
                    have: vec![false; len],
                })
            })
            .collect();
        ChunkCtx { caches }
    }
}

impl DensityField for CompiledGraph {
    #[allow(clippy::cast_possible_truncation)] // densidad f64 -> f32 del contrato
    fn sample(&self, p: DVec3) -> VoxelSample {
        let p = [p.x, p.y, p.z];
        with_regs(self.program.instrs.len(), |regs| {
            self.program.run_single(p, regs);
            let d = rd(regs, 1, self.output(), 0);
            let depth = self.depth.map(|r| rd(regs, 1, r, 0));
            VoxelSample {
                density: d as f32,
                material: self.material(p, d, depth, |b| b.base_climate(p[0], p[2])),
            }
        })
    }

    #[allow(clippy::cast_possible_truncation)] // densidad f64 -> f32 del contrato
    fn sample_chunk(&self, key: ChunkKey, out: &mut ChunkSamples) {
        profile_scope!("procgen::sample_chunk");
        let step = key.voxel_size();
        let origin = key.origin_f64();
        let mut ctx = self.chunk_ctx(origin, step);
        let mut regs = vec![0.0_f64; self.program.instrs.len() * LANES];
        let (mut xs, mut ys, mut zs) = ([0.0; LANES], [0.0; LANES], [0.0; LANES]);
        let out_reg = self.output();
        for z in 0..SAMPLES_PER_AXIS {
            for x in 0..SAMPLES_PER_AXIS {
                for y in 0..LANES {
                    let v = origin + sample_offset(x, y, z) * step;
                    xs[y] = v.x;
                    ys[y] = v.y;
                    zs[y] = v.z;
                }
                let lanes = Lanes {
                    x: &xs,
                    y: &ys,
                    z: &zs,
                };
                self.program
                    .run(&lanes, LANES, &mut regs, true, Some(&mut ctx));
                let mut climate: Option<Climate> = None;
                for y in 0..LANES {
                    let p = [xs[y], ys[y], zs[y]];
                    let d = rd(&regs, LANES, out_reg, y);
                    let depth = self.depth.map(|r| rd(&regs, LANES, r, y));
                    let material = self.material(p, d, depth, |b| {
                        *climate.get_or_insert_with(|| b.base_climate(p[0], p[2]))
                    });
                    out.set(
                        x,
                        y,
                        z,
                        VoxelSample {
                            density: d as f32,
                            material,
                        },
                    );
                }
            }
        }
    }
}
