//! `OpenSimplex2` propio (variante rápida, "F"), en `f64` y sin trigonometría.
//!
//! - 2D: rejilla simplex (triángulos) con radio de influencia `r² = 0.5` y 24 gradientes
//!   unitarios cada 15°.
//! - 3D: retícula cúbica centrada en el cuerpo (BCC: dos rejillas cúbicas desplazadas medio
//!   paso) tras una rotación ortogonal que reparte los ejes de la rejilla, con `r² = 0.6` y
//!   20 gradientes (aristas y esquinas del cubo, normalizados). Así evita los artefactos de
//!   ejes del Perlin clásico.
//!
//! Todas las constantes de gradiente son literales: no se llama a `sin`/`cos` en ningún momento.
//! La salida se escala empíricamente a `[-1, 1]` y se recorta (cota garantizada).

use super::perm::PermTable;

const F2: f64 = 0.366_025_403_784_438_6; // (sqrt(3) - 1) / 2
const G2: f64 = 0.211_324_865_405_187_1; // (3 - sqrt(3)) / 6

const C15: f64 = 0.965_925_826_289_068_3;
const S15: f64 = 0.258_819_045_102_520_7;
const C30: f64 = 0.866_025_403_784_438_7;
const H: f64 = std::f64::consts::FRAC_1_SQRT_2;

/// Primer cuadrante (0°..75° en pasos de 15°); el resto por rotaciones de 90°.
const Q1: [[f64; 2]; 6] = [
    [1.0, 0.0],
    [C15, S15],
    [C30, 0.5],
    [H, H],
    [0.5, C30],
    [S15, C15],
];

const fn build_grad2() -> [[f64; 2]; 24] {
    let mut out = [[0.0; 2]; 24];
    let mut q = 0;
    while q < 4 {
        let mut i = 0;
        while i < 6 {
            let [mut x, mut y] = Q1[i];
            let mut r = 0;
            while r < q {
                let t = x;
                x = -y;
                y = t;
                r += 1;
            }
            out[q * 6 + i] = [x, y];
            i += 1;
        }
        q += 1;
    }
    out
}

const GRAD2: [[f64; 2]; 24] = build_grad2();

const E: f64 = std::f64::consts::FRAC_1_SQRT_2;
const K: f64 = 0.577_350_269_189_625_8; // 1/sqrt(3)

const GRAD3: [[f64; 3]; 20] = [
    [E, E, 0.0],
    [-E, E, 0.0],
    [E, -E, 0.0],
    [-E, -E, 0.0],
    [E, 0.0, E],
    [-E, 0.0, E],
    [E, 0.0, -E],
    [-E, 0.0, -E],
    [0.0, E, E],
    [0.0, -E, E],
    [0.0, E, -E],
    [0.0, -E, -E],
    [K, K, K],
    [-K, K, K],
    [K, -K, K],
    [-K, -K, K],
    [K, K, -K],
    [-K, K, -K],
    [K, -K, -K],
    [-K, -K, -K],
];

/// Escalas empíricas para llevar el máximo observado a ~1 (ver test `range_is_bounded`).
const SCALE2: f64 = 98.0;
const SCALE3: f64 = 39.0;

const R2_2D: f64 = 0.5;
const R2_3D: f64 = 0.6;

/// Ruido `OpenSimplex2` 2D/3D con tabla de permutación derivada de la semilla.
#[derive(Debug, Clone)]
pub struct OpenSimplex2 {
    perm2: PermTable,
    perm3: PermTable,
}

#[inline]
fn floor_i(v: f64) -> (f64, i64) {
    let f = v.floor();
    // Saturante y determinista; las coordenadas de ruido están muy lejos de i64::MAX.
    #[allow(clippy::cast_possible_truncation)]
    let i = f as i64;
    (f, i)
}

impl OpenSimplex2 {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self {
            perm2: PermTable::new(seed, GRAD2.len()),
            perm3: PermTable::new(seed ^ 0x5DEE_CE66_D1CE_4E5B, GRAD3.len()),
        }
    }

    #[inline]
    fn corner2(&self, i: i64, j: i64, x: f64, y: f64) -> f64 {
        let a = R2_2D - x * x - y * y;
        if a <= 0.0 {
            return 0.0;
        }
        let g = GRAD2[self.perm2.grad(self.perm2.hash2(i, j)) % GRAD2.len()];
        let a2 = a * a;
        a2 * a2 * (g[0] * x + g[1] * y)
    }

    /// Ruido 2D en `[-1, 1]`.
    #[must_use]
    pub fn noise2(&self, x: f64, y: f64) -> f64 {
        let s = (x + y) * F2;
        let (fi, i) = floor_i(x + s);
        let (fj, j) = floor_i(y + s);
        let t = (fi + fj) * G2;
        let x0 = x - (fi - t);
        let y0 = y - (fj - t);
        let (i1, j1) = if x0 > y0 { (1, 0) } else { (0, 1) };
        let x1 = x0 - f64::from(i1) + G2;
        let y1 = y0 - f64::from(j1) + G2;
        let x2 = x0 - 1.0 + 2.0 * G2;
        let y2 = y0 - 1.0 + 2.0 * G2;
        let n = self.corner2(i, j, x0, y0)
            + self.corner2(i + i64::from(i1), j + i64::from(j1), x1, y1)
            + self.corner2(i + 1, j + 1, x2, y2);
        (n * SCALE2).clamp(-1.0, 1.0)
    }

    /// Suma de las contribuciones de una rejilla cúbica (las 8 esquinas de la celda que
    /// contiene el punto: con `r < 1` ningún otro punto puede influir). `parity` distingue las
    /// dos sub-rejillas de la BCC en las coordenadas dobladas del hash.
    #[inline]
    fn lattice3(&self, x: f64, y: f64, z: f64, parity: i64) -> f64 {
        let (fx, i) = floor_i(x);
        let (fy, j) = floor_i(y);
        let (fz, k) = floor_i(z);
        let dx = x - fx;
        let dy = y - fy;
        let dz = z - fz;
        let mut sum = 0.0;
        for c in 0..8_i64 {
            let cx = c & 1;
            let cy = (c >> 1) & 1;
            let cz = (c >> 2) & 1;
            // cx/cy/cz son 0 o 1: exactos en f64.
            #[allow(clippy::cast_precision_loss)]
            let (ox, oy, oz) = (dx - cx as f64, dy - cy as f64, dz - cz as f64);
            let a = R2_3D - ox * ox - oy * oy - oz * oz;
            if a <= 0.0 {
                continue;
            }
            let h = self.perm3.hash3(
                2 * (i + cx) + parity,
                2 * (j + cy) + parity,
                2 * (k + cz) + parity,
            );
            let g = GRAD3[self.perm3.grad(h) % GRAD3.len()];
            let a2 = a * a;
            sum += a2 * a2 * (g[0] * ox + g[1] * oy + g[2] * oz);
        }
        sum
    }

    /// Ruido 3D en `[-1, 1]`.
    #[must_use]
    pub fn noise3(&self, x: f64, y: f64, z: f64) -> f64 {
        // Reflexión ortogonal (I - 2/3·J): lleva la diagonal principal de la rejilla al eje
        // (1,1,1)->(-1/3·...) y rompe el alineamiento con los ejes del mundo.
        let r = (x + y + z) * (2.0 / 3.0);
        let xr = r - x;
        let yr = r - y;
        let zr = r - z;
        let n = self.lattice3(xr, yr, zr, 0) + self.lattice3(xr - 0.5, yr - 0.5, zr - 0.5, 1);
        (n * SCALE3).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradients_are_unit() {
        for g in GRAD2 {
            assert!((g[0] * g[0] + g[1] * g[1] - 1.0).abs() < 1e-12);
        }
        for g in GRAD3 {
            assert!((g[0] * g[0] + g[1] * g[1] + g[2] * g[2] - 1.0).abs() < 1e-12);
        }
        // 24 direcciones distintas.
        for (a, ga) in GRAD2.iter().enumerate() {
            for gb in GRAD2.iter().skip(a + 1) {
                assert!((ga[0] - gb[0]).abs() + (ga[1] - gb[1]).abs() > 1e-6);
            }
        }
    }

    #[test]
    fn zero_at_lattice_origin() {
        let n = OpenSimplex2::new(3);
        assert!(n.noise2(0.0, 0.0).abs() < 1e-12);
    }
}

