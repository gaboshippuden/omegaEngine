//! Ruido propio en `f64`, sin trigonometría ni funciones de la libm (determinismo, spec §3.6).
//!
//! - [`OpenSimplex2`] 2D/3D y [`Perlin`] 3D con tabla de permutación derivada de la semilla.
//! - [`Worley`] 3D (`F1`, `F2`, `F2 - F1`).
//! - Fractales [`fbm`], [`ridged`] y [`billow`] sobre cualquier ruido.
//! - Domain warping 3D: [`domain_warp`].
//!
//! [`NoiseKind`] + [`NoiseSource`] unifican los tipos para el grafo de densidad.

mod perlin;
mod perm;
mod simplex;
mod worley;

pub use perlin::Perlin;
pub use simplex::OpenSimplex2;
pub use worley::{WORLEY_MAX, Worley, WorleyDistances};

use serde::{Deserialize, Serialize};

/// Tipo de ruido base.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum NoiseKind {
    /// `OpenSimplex2` 2D evaluado en el plano `(x, z)` (ignora `y`). Rango `[-1, 1]`.
    OpenSimplex2D,
    /// `OpenSimplex2` 3D. Rango `[-1, 1]`.
    OpenSimplex3D,
    /// Perlin mejorado 3D. Rango `[-1, 1]`.
    Perlin3D,
    /// Worley 3D, distancia al punto más cercano. Rango `[0, WORLEY_MAX]`.
    WorleyF1,
    /// Worley 3D, distancia al segundo punto. Rango `[0, WORLEY_MAX]`.
    WorleyF2,
    /// Worley 3D, `F2 - F1` (bordes de celda). Rango `[0, WORLEY_MAX]`.
    WorleyF2F1,
}

impl NoiseKind {
    /// Todos los tipos, en orden estable (para la UI del editor de nodos).
    pub const ALL: [Self; 6] = [
        Self::OpenSimplex2D,
        Self::OpenSimplex3D,
        Self::Perlin3D,
        Self::WorleyF1,
        Self::WorleyF2,
        Self::WorleyF2F1,
    ];

    /// `true` si el ruido solo depende de `(x, z)`.
    #[must_use]
    pub const fn is_2d(self) -> bool {
        matches!(self, Self::OpenSimplex2D)
    }

    /// Rango garantizado de la salida.
    #[must_use]
    pub const fn range(self) -> (f64, f64) {
        match self {
            Self::OpenSimplex2D | Self::OpenSimplex3D | Self::Perlin3D => (-1.0, 1.0),
            Self::WorleyF1 | Self::WorleyF2 | Self::WorleyF2F1 => (0.0, WORLEY_MAX),
        }
    }

    /// Nombre estable (igual que en RON).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::OpenSimplex2D => "OpenSimplex2D",
            Self::OpenSimplex3D => "OpenSimplex3D",
            Self::Perlin3D => "Perlin3D",
            Self::WorleyF1 => "WorleyF1",
            Self::WorleyF2 => "WorleyF2",
            Self::WorleyF2F1 => "WorleyF2F1",
        }
    }
}

/// Instancia de un ruido base ya sembrado.
#[derive(Debug, Clone)]
pub enum NoiseSource {
    Simplex2(OpenSimplex2),
    Simplex3(OpenSimplex2),
    Perlin(Perlin),
    Worley(Worley, WorleyMode),
}

/// Qué distancia devuelve un [`NoiseSource::Worley`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorleyMode {
    F1,
    F2,
    F2MinusF1,
}

impl NoiseSource {
    /// Crea el ruido `kind` con `seed`.
    #[must_use]
    pub fn new(kind: NoiseKind, seed: u64) -> Self {
        match kind {
            NoiseKind::OpenSimplex2D => Self::Simplex2(OpenSimplex2::new(seed)),
            NoiseKind::OpenSimplex3D => Self::Simplex3(OpenSimplex2::new(seed)),
            NoiseKind::Perlin3D => Self::Perlin(Perlin::new(seed)),
            NoiseKind::WorleyF1 => Self::Worley(Worley::new(seed), WorleyMode::F1),
            NoiseKind::WorleyF2 => Self::Worley(Worley::new(seed), WorleyMode::F2),
            NoiseKind::WorleyF2F1 => Self::Worley(Worley::new(seed), WorleyMode::F2MinusF1),
        }
    }

    /// Evalúa en `(x, y, z)` (el 2D usa `(x, z)`).
    #[must_use]
    #[inline]
    pub fn sample(&self, x: f64, y: f64, z: f64) -> f64 {
        match self {
            Self::Simplex2(n) => n.noise2(x, z),
            Self::Simplex3(n) => n.noise3(x, y, z),
            Self::Perlin(n) => n.noise3(x, y, z),
            Self::Worley(n, mode) => {
                let d = n.distances(x, y, z);
                match mode {
                    WorleyMode::F1 => d.f1,
                    WorleyMode::F2 => d.f2,
                    WorleyMode::F2MinusF1 => d.f2 - d.f1,
                }
            }
        }
    }
}

/// Parámetros fractales comunes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FractalParams {
    /// Número de octavas (`1..=MAX_OCTAVES`).
    pub octaves: u32,
    /// Multiplicador de frecuencia entre octavas (típico 2).
    pub lacunarity: f64,
    /// Multiplicador de amplitud entre octavas (típico 0.5).
    pub gain: f64,
}

impl Default for FractalParams {
    fn default() -> Self {
        Self {
            octaves: 4,
            lacunarity: 2.0,
            gain: 0.5,
        }
    }
}

/// Máximo de octavas aceptado.
pub const MAX_OCTAVES: u32 = 16;

/// Desplazamientos por octava para decorrelacionarlas (constantes arbitrarias fijas).
const OCTAVE_OFFSETS: [[f64; 3]; MAX_OCTAVES as usize] = [
    [0.0, 0.0, 0.0],
    [19.137, 47.411, 83.293],
    [-71.719, 13.857, -29.311],
    [53.003, -97.613, 41.779],
    [-11.519, 67.231, -88.447],
    [89.611, -35.083, 17.971],
    [-43.267, -79.453, 61.523],
    [31.849, 91.177, -57.389],
    [-97.021, 23.669, 7.457],
    [7.919, -61.787, -99.103],
    [73.381, 5.293, 37.661],
    [-59.743, 83.849, -13.927],
    [37.597, -17.369, 95.041],
    [-27.191, -41.023, -67.243],
    [61.307, 71.633, 27.181],
    [-83.857, -3.511, 53.819],
];

#[inline]
fn octave_point(o: usize, x: f64, y: f64, z: f64) -> (f64, f64, f64) {
    let off = OCTAVE_OFFSETS[o % OCTAVE_OFFSETS.len()];
    (x + off[0], y + off[1], z + off[2])
}

/// fBm: suma de octavas normalizada por la suma de amplitudes. Si `noise` está en `[a, b]`,
/// el resultado también.
#[inline]
pub fn fbm(
    params: FractalParams,
    x: f64,
    y: f64,
    z: f64,
    noise: impl Fn(f64, f64, f64) -> f64,
) -> f64 {
    let octaves = params.octaves.clamp(1, MAX_OCTAVES) as usize;
    let (mut fx, mut fy, mut fz) = (x, y, z);
    let mut amp = 1.0;
    let mut sum = 0.0;
    let mut norm = 0.0;
    for o in 0..octaves {
        let (px, py, pz) = octave_point(o, fx, fy, fz);
        sum += amp * noise(px, py, pz);
        norm += amp;
        amp *= params.gain;
        fx *= params.lacunarity;
        fy *= params.lacunarity;
        fz *= params.lacunarity;
    }
    if norm > 0.0 { sum / norm } else { 0.0 }
}

/// Ridged multifractal (Musgrave, con peso por octava): crestas afiladas. La entrada se
/// recorta a `[-1, 1]`; salida en `[0, 1]`.
#[inline]
pub fn ridged(
    params: FractalParams,
    x: f64,
    y: f64,
    z: f64,
    noise: impl Fn(f64, f64, f64) -> f64,
) -> f64 {
    let octaves = params.octaves.clamp(1, MAX_OCTAVES) as usize;
    let (mut fx, mut fy, mut fz) = (x, y, z);
    let mut amp = 1.0;
    let mut sum = 0.0;
    let mut norm = 0.0;
    let mut weight = 1.0;
    for o in 0..octaves {
        let (px, py, pz) = octave_point(o, fx, fy, fz);
        let mut s = 1.0 - noise(px, py, pz).clamp(-1.0, 1.0).abs();
        s *= s;
        s *= weight;
        weight = (s * 2.0).clamp(0.0, 1.0);
        sum += amp * s;
        norm += amp;
        amp *= params.gain;
        fx *= params.lacunarity;
        fy *= params.lacunarity;
        fz *= params.lacunarity;
    }
    if norm > 0.0 {
        (sum / norm).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Billow: `2|n| - 1` por octava (formas redondeadas). Entrada recortada a `[-1, 1]`; salida
/// en `[-1, 1]`.
#[inline]
pub fn billow(
    params: FractalParams,
    x: f64,
    y: f64,
    z: f64,
    noise: impl Fn(f64, f64, f64) -> f64,
) -> f64 {
    fbm(params, x, y, z, |a, b, c| {
        2.0 * noise(a, b, c).clamp(-1.0, 1.0).abs() - 1.0
    })
}

/// Domain warping 3D: desplaza `p` con tres canales de fBm (uno por eje, ruidos distintos).
///
/// `p' = p + amplitude * (fbm_x(p·f), fbm_y(p·f), fbm_z(p·f))`.
#[must_use]
pub fn domain_warp(
    p: [f64; 3],
    amplitude: f64,
    frequency: f64,
    params: FractalParams,
    channels: &[NoiseSource; 3],
) -> [f64; 3] {
    let (x, y, z) = (p[0] * frequency, p[1] * frequency, p[2] * frequency);
    let mut out = p;
    for (o, ch) in out.iter_mut().zip(channels) {
        *o += amplitude * fbm(params, x, y, z, |a, b, c| ch.sample(a, b, c));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::SplitMix64;

    fn sources(seed: u64) -> Vec<(NoiseKind, NoiseSource)> {
        NoiseKind::ALL
            .iter()
            .map(|k| (*k, NoiseSource::new(*k, seed)))
            .collect()
    }

    fn rand_point(r: &mut SplitMix64, extent: f64) -> (f64, f64, f64) {
        (
            r.range_f64(-extent, extent),
            r.range_f64(-extent, extent),
            r.range_f64(-extent, extent),
        )
    }

    #[test]
    fn range_is_bounded() {
        let mut r = SplitMix64::new(1);
        for (kind, src) in sources(9) {
            let (lo, hi) = kind.range();
            let mut seen_lo = f64::INFINITY;
            let mut seen_hi = f64::NEG_INFINITY;
            for _ in 0..20_000 {
                let (x, y, z) = rand_point(&mut r, 1000.0);
                let v = src.sample(x, y, z);
                assert!(v.is_finite());
                assert!(v >= lo && v <= hi, "{kind:?} fuera de rango: {v}");
                seen_lo = seen_lo.min(v);
                seen_hi = seen_hi.max(v);
            }
            // El rango se aprovecha (escala razonable, sin recortes masivos).
            if lo < 0.0 {
                assert!(
                    seen_hi > 0.5 && seen_lo < -0.5,
                    "{kind:?}: {seen_lo}..{seen_hi}"
                );
            } else {
                assert!(seen_hi > 0.5, "{kind:?}: {seen_lo}..{seen_hi}");
            }
        }
    }

    #[test]
    fn simplex_scale_not_clipping() {
        // Las escalas empíricas no deben recortar más que de forma excepcional.
        let s = OpenSimplex2::new(5);
        let p = Perlin::new(5);
        let mut r = SplitMix64::new(2);
        let (mut c2, mut c3, mut cp) = (0, 0, 0);
        let n = 50_000;
        for _ in 0..n {
            let (x, y, z) = rand_point(&mut r, 500.0);
            if s.noise2(x, z).abs() >= 1.0 {
                c2 += 1;
            }
            if s.noise3(x, y, z).abs() >= 1.0 {
                c3 += 1;
            }
            if p.noise3(x, y, z).abs() >= 1.0 {
                cp += 1;
            }
        }
        assert!(
            c2 < n / 1000 && c3 < n / 1000 && cp < n / 1000,
            "{c2} {c3} {cp}"
        );
    }

    #[test]
    fn continuity() {
        let mut r = SplitMix64::new(3);
        let eps = 1e-4;
        for (kind, src) in sources(4) {
            for _ in 0..5_000 {
                let (x, y, z) = rand_point(&mut r, 300.0);
                let a = src.sample(x, y, z);
                let b = src.sample(x + eps, y - eps, z + eps);
                // Gradiente acotado: cambio pequeño para desplazamiento pequeño.
                assert!(
                    (a - b).abs() < 0.01,
                    "{kind:?} salto {a} -> {b} en ({x},{y},{z})"
                );
            }
        }
    }

    #[test]
    fn deterministic() {
        let a = sources(77);
        let b = sources(77);
        let mut r = SplitMix64::new(4);
        for _ in 0..2_000 {
            let (x, y, z) = rand_point(&mut r, 1e5);
            for ((_, sa), (_, sb)) in a.iter().zip(&b) {
                assert_eq!(sa.sample(x, y, z).to_bits(), sb.sample(x, y, z).to_bits());
            }
        }
    }

    #[test]
    fn different_seeds_differ() {
        let a = sources(1);
        let b = sources(2);
        let mut r = SplitMix64::new(5);
        for ((kind, sa), (_, sb)) in a.iter().zip(&b) {
            let mut diff = 0;
            for _ in 0..1_000 {
                let (x, y, z) = rand_point(&mut r, 100.0);
                if (sa.sample(x, y, z) - sb.sample(x, y, z)).abs() > 1e-3 {
                    diff += 1;
                }
            }
            assert!(diff > 900, "{kind:?}: solo {diff} distintos");
        }
    }

    #[test]
    fn negative_and_far_coordinates() {
        let s = NoiseSource::new(NoiseKind::OpenSimplex3D, 1);
        for v in [-1e6, -12_345.678, 1e6, 3.5e7] {
            assert!(s.sample(v, -v, v * 0.5).is_finite());
        }
    }

    #[test]
    fn fractals_bounded() {
        let src = NoiseSource::new(NoiseKind::OpenSimplex3D, 8);
        let params = FractalParams {
            octaves: 6,
            lacunarity: 2.1,
            gain: 0.55,
        };
        let mut r = SplitMix64::new(6);
        for _ in 0..5_000 {
            let (x, y, z) = rand_point(&mut r, 200.0);
            let f = |a, b, c| src.sample(a, b, c);
            let v = fbm(params, x, y, z, f);
            assert!((-1.0..=1.0).contains(&v));
            let v = ridged(params, x, y, z, f);
            assert!((0.0..=1.0).contains(&v));
            let v = billow(params, x, y, z, f);
            assert!((-1.0..=1.0).contains(&v));
        }
    }

    #[test]
    fn fractal_octaves_add_detail() {
        // Más octavas = más variación a escala fina.
        let src = NoiseSource::new(NoiseKind::OpenSimplex2D, 3);
        let f = |a, b, c| src.sample(a, b, c);
        let one = FractalParams {
            octaves: 1,
            ..FractalParams::default()
        };
        let six = FractalParams {
            octaves: 6,
            ..FractalParams::default()
        };
        let (mut d1, mut d6) = (0.0, 0.0);
        for i in 0..2_000 {
            let x = f64::from(i) * 0.01;
            let step = 0.01;
            d1 += (fbm(one, x + step, 0.0, 0.0, f) - fbm(one, x, 0.0, 0.0, f)).abs();
            d6 += (fbm(six, x + step, 0.0, 0.0, f) - fbm(six, x, 0.0, 0.0, f)).abs();
        }
        assert!(d6 > d1);
    }

    #[test]
    fn warp_displaces_continuously() {
        let ch = [
            NoiseSource::new(NoiseKind::OpenSimplex3D, 1),
            NoiseSource::new(NoiseKind::OpenSimplex3D, 2),
            NoiseSource::new(NoiseKind::OpenSimplex3D, 3),
        ];
        let params = FractalParams::default();
        let mut r = SplitMix64::new(7);
        let mut moved = 0;
        for _ in 0..1_000 {
            let (x, y, z) = rand_point(&mut r, 500.0);
            let a = domain_warp([x, y, z], 10.0, 0.01, params, &ch);
            let b = domain_warp([x + 1e-4, y, z], 10.0, 0.01, params, &ch);
            for i in 0..3 {
                assert!((a[i] - [x, y, z][i]).abs() <= 10.0 + 1e-9);
                assert!((a[i] - b[i]).abs() < 1e-2);
            }
            if (a[0] - x).abs() > 0.5 {
                moved += 1;
            }
        }
        assert!(moved > 300);
    }
}
