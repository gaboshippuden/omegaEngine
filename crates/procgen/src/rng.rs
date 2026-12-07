//! RNG determinista: `SplitMix64` y derivación de sub-semillas con `xxh3`.
//!
//! Regla (spec §7.4): cada sistema deriva su propia semilla con [`derive_seed`]; nunca se
//! comparte un RNG secuencial entre sistemas.

use xxhash_rust::xxh3::xxh3_64_with_seed;

/// Generador `SplitMix64` (Steele, Lea y Flood 2014). Rápido, 64 bits de estado,
/// salida idéntica en cualquier plataforma.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitMix64 {
    state: u64,
}

const GOLDEN_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

/// Paso de mezcla final de `SplitMix64` (biyectivo).
#[must_use]
#[inline]
pub const fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl SplitMix64 {
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Siguiente valor de 64 bits.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(GOLDEN_GAMMA);
        mix64(self.state)
    }

    /// Siguiente valor de 32 bits (los altos de `next_u64`).
    pub fn next_u32(&mut self) -> u32 {
        // Los 32 bits altos caben exactamente en u32.
        #[allow(clippy::cast_possible_truncation)]
        let v = (self.next_u64() >> 32) as u32;
        v
    }

    /// Flotante uniforme en `[0, 1)` con 53 bits de precisión.
    pub fn next_f64(&mut self) -> f64 {
        hash_to_unit(self.next_u64())
    }

    /// Flotante uniforme en `[lo, hi)`.
    pub fn range_f64(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next_f64()
    }

    /// Entero uniforme en `[lo, hi)`. Devuelve `lo` si el rango está vacío.
    pub fn range_i64(&mut self, lo: i64, hi: i64) -> i64 {
        if hi <= lo {
            return lo;
        }
        let span = hi.wrapping_sub(lo).cast_unsigned();
        // Multiplicación 64x64 -> 128 (Lemire, sin rechazo; sesgo despreciable).
        // El desplazamiento de 64 deja un valor < span, que cabe en u64.
        #[allow(clippy::cast_possible_truncation)]
        let off = ((u128::from(self.next_u64()) * u128::from(span)) >> 64) as u64;
        lo.wrapping_add(off.cast_signed())
    }

    /// Índice uniforme en `[0, n)`; `0` si `n == 0`.
    pub fn range_usize(&mut self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        let n64 = n as u64;
        // El resultado es < n, cabe en usize.
        #[allow(clippy::cast_possible_truncation)]
        let v = ((u128::from(self.next_u64()) * u128::from(n64)) >> 64) as usize;
        v
    }

    /// `true` con probabilidad `p`.
    pub fn chance(&mut self, p: f64) -> bool {
        self.next_f64() < p
    }
}

/// Deriva una sub-semilla estable de `(seed, propósito, coordenadas)` con `xxh3`.
///
/// Los bytes hasheados son el propósito en UTF-8, un separador `0xFF` (no aparece en UTF-8)
/// y cada coordenada en little-endian, así que el resultado es idéntico en cualquier máquina.
#[must_use]
pub fn derive_seed(seed: u64, purpose: &str, coords: &[i64]) -> u64 {
    let mut bytes = Vec::with_capacity(purpose.len() + 1 + coords.len() * 8);
    bytes.extend_from_slice(purpose.as_bytes());
    bytes.push(0xFF);
    for c in coords {
        bytes.extend_from_slice(&c.to_le_bytes());
    }
    xxh3_64_with_seed(&bytes, seed)
}

/// Hash entero rápido de una celda 3D (para caminos calientes: puntos de Worley, tramado).
/// No sustituye a [`derive_seed`] para semillas de sistemas.
#[must_use]
#[inline]
pub const fn hash3(seed: u64, x: i64, y: i64, z: i64) -> u64 {
    let mut h = seed ^ 0x2545_F491_4F6C_DD1D;
    h = mix64(h ^ x.cast_unsigned().wrapping_mul(0x9E37_79B9_7F4A_7C15));
    h = mix64(h ^ y.cast_unsigned().wrapping_mul(0xC2B2_AE3D_27D4_EB4F));
    mix64(h ^ z.cast_unsigned().wrapping_mul(0x1656_67B1_9E37_79F9))
}

/// Convierte un hash en flotante uniforme en `[0, 1)` (53 bits altos).
#[must_use]
#[inline]
pub fn hash_to_unit(h: u64) -> f64 {
    // 53 bits caben exactos en la mantisa de f64.
    #[allow(clippy::cast_precision_loss)]
    let v = (h >> 11) as f64;
    v * (1.0 / 9_007_199_254_740_992.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitmix_reference_values() {
        // Valores de referencia de SplitMix64 con semilla 0 (implementación de Vigna).
        let mut r = SplitMix64::new(0);
        assert_eq!(r.next_u64(), 0xE220_A839_7B1D_CDAF);
        assert_eq!(r.next_u64(), 0x6E78_9E6A_A1B9_65F4);
        assert_eq!(r.next_u64(), 0x06C4_5D18_8009_454F);
    }

    #[test]
    fn f64_in_unit_range() {
        let mut r = SplitMix64::new(42);
        for _ in 0..10_000 {
            let v = r.next_f64();
            assert!((0.0..1.0).contains(&v));
        }
    }

    #[test]
    fn range_i64_bounds() {
        let mut r = SplitMix64::new(7);
        let mut seen = [false; 7];
        for _ in 0..10_000 {
            let v = r.range_i64(-3, 4);
            assert!((-3..4).contains(&v));
            seen[usize::try_from(v + 3).unwrap_or(0)] = true;
        }
        assert!(seen.iter().all(|s| *s));
        assert_eq!(r.range_i64(5, 5), 5);
        assert!(r.range_i64(i64::MIN, i64::MAX) < i64::MAX);
        assert!(r.range_usize(10) < 10);
        assert_eq!(r.range_usize(0), 0);
    }

    #[test]
    fn derive_seed_stable_and_distinct() {
        let a = derive_seed(1, "terrain", &[0, 0, 0]);
        assert_eq!(a, derive_seed(1, "terrain", &[0, 0, 0]));
        assert_ne!(a, derive_seed(2, "terrain", &[0, 0, 0]));
        assert_ne!(a, derive_seed(1, "caves", &[0, 0, 0]));
        assert_ne!(a, derive_seed(1, "terrain", &[0, 0, 1]));
        assert_eq!(derive_seed(0, "", &[]), xxh3_64_with_seed(&[0xFF], 0));
    }

    #[test]
    fn hash3_distinct() {
        assert_ne!(hash3(0, 0, 0, 0), hash3(0, 1, 0, 0));
        assert_ne!(hash3(0, 0, 1, 0), hash3(0, 1, 0, 0));
        assert_ne!(hash3(0, 0, 0, 0), hash3(1, 0, 0, 0));
    }
}
