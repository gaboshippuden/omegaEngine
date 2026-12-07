//! Worley (ruido celular) 3D propio: un punto característico por celda unidad, distancia
//! euclídea, `F1` (más cercano), `F2` (segundo) y `F2 - F1`.

use crate::rng::{hash_to_unit, hash3, mix64};

/// Cota superior de `F1`/`F2`/`F2 - F1` (el punto de la celda propia está a < sqrt(3) y el de
/// una vecina de cara a < sqrt(6) ~ 2.45).
pub const WORLEY_MAX: f64 = 2.5;

/// Distancias a los dos puntos característicos más cercanos.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorleyDistances {
    pub f1: f64,
    pub f2: f64,
}

/// Ruido Worley 3D.
#[derive(Debug, Clone, Copy)]
pub struct Worley {
    seed: u64,
}

impl Worley {
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self { seed }
    }

    /// Punto característico de la celda `(i, j, k)` en coordenadas locales `[0, 1)³`.
    #[inline]
    #[allow(clippy::trivially_copy_pass_by_ref)]
    fn feature(&self, i: i64, j: i64, k: i64) -> [f64; 3] {
        let h = hash3(self.seed, i, j, k);
        let h2 = mix64(h);
        let h3 = mix64(h2);
        [hash_to_unit(h), hash_to_unit(h2), hash_to_unit(h3)]
    }

    /// `F1` y `F2` en `p` (busca en las 27 celdas vecinas).
    #[must_use]
    pub fn distances(&self, x: f64, y: f64, z: f64) -> WorleyDistances {
        let fx = x.floor();
        let fy = y.floor();
        let fz = z.floor();
        // Saturante y determinista; las coordenadas de ruido están lejos de i64::MAX.
        #[allow(clippy::cast_possible_truncation)]
        let (ci, cj, ck) = (fx as i64, fy as i64, fz as i64);
        let (lx, ly, lz) = (x - fx, y - fy, z - fz);
        let mut d1 = f64::INFINITY;
        let mut d2 = f64::INFINITY;
        for dk in -1..=1_i64 {
            for dj in -1..=1_i64 {
                for di in -1..=1_i64 {
                    let f = self.feature(ci + di, cj + dj, ck + dk);
                    // di/dj/dk en -1..=1: exactos en f64.
                    #[allow(clippy::cast_precision_loss)]
                    let (ox, oy, oz) = (
                        di as f64 + f[0] - lx,
                        dj as f64 + f[1] - ly,
                        dk as f64 + f[2] - lz,
                    );
                    let d = ox * ox + oy * oy + oz * oz;
                    if d < d1 {
                        d2 = d1;
                        d1 = d;
                    } else if d < d2 {
                        d2 = d;
                    }
                }
            }
        }
        WorleyDistances {
            f1: d1.sqrt().min(WORLEY_MAX),
            f2: d2.sqrt().min(WORLEY_MAX),
        }
    }
}
