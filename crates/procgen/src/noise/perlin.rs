//! Perlin 3D mejorado (Perlin 2002) propio, en `f64`: curva de suavizado quíntica y los 12
//! gradientes de arista del cubo. Permutación derivada de la semilla.

use super::perm::PermTable;

/// Escala empírica para acercar el máximo a 1 (la salida se recorta a `[-1, 1]`).
const SCALE: f64 = 1.0;

/// Ruido Perlin 3D.
#[derive(Debug, Clone)]
pub struct Perlin {
    perm: PermTable,
}

#[inline]
fn fade(t: f64) -> f64 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Producto escalar con uno de los 12 gradientes de arista (índice `h % 16`, Perlin 2002).
#[inline]
fn grad(h: usize, x: f64, y: f64, z: f64) -> f64 {
    match h & 15 {
        0 | 12 => x + y,
        1 | 14 => -x + y,
        2 => x - y,
        3 => -x - y,
        4 => x + z,
        5 => -x + z,
        6 => x - z,
        7 => -x - z,
        8 => y + z,
        9 | 13 => -y + z,
        10 => y - z,
        _ => -y - z,
    }
}

impl Perlin {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self {
            perm: PermTable::new(seed, 16),
        }
    }

    /// Ruido 3D en `[-1, 1]`.
    #[must_use]
    pub fn noise3(&self, x: f64, y: f64, z: f64) -> f64 {
        let fx = x.floor();
        let fy = y.floor();
        let fz = z.floor();
        // Saturante y determinista; las coordenadas de ruido están lejos de i64::MAX.
        #[allow(clippy::cast_possible_truncation)]
        let (i, j, k) = (fx as i64, fy as i64, fz as i64);
        let (x, y, z) = (x - fx, y - fy, z - fz);
        let (u, v, w) = (fade(x), fade(y), fade(z));
        let g = |di: i64, dj: i64, dk: i64| {
            let h = self.perm.raw(self.perm.hash3(i + di, j + dj, k + dk));
            // di/dj/dk son 0 o 1: exactos en f64.
            #[allow(clippy::cast_precision_loss)]
            let r = grad(h, x - di as f64, y - dj as f64, z - dk as f64);
            r
        };
        let x00 = lerp(g(0, 0, 0), g(1, 0, 0), u);
        let x10 = lerp(g(0, 1, 0), g(1, 1, 0), u);
        let x01 = lerp(g(0, 0, 1), g(1, 0, 1), u);
        let x11 = lerp(g(0, 1, 1), g(1, 1, 1), u);
        let n = lerp(lerp(x00, x10, v), lerp(x01, x11, v), w);
        (n * SCALE).clamp(-1.0, 1.0)
    }
}
