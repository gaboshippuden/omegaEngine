//! Tabla de permutación derivada de la semilla, compartida por los ruidos de gradiente.

use crate::rng::SplitMix64;

/// Tamaño de la tabla (potencia de 2). Periodo de los ruidos: `PERM_SIZE` celdas por eje.
pub const PERM_SIZE: usize = 1024;
const MASK: usize = PERM_SIZE - 1;

/// Permutación de `0..PERM_SIZE` barajada con `SplitMix64` (Fisher-Yates) e índices de
/// gradiente por entrada.
#[derive(Debug, Clone)]
pub struct PermTable {
    perm: Box<[u16; PERM_SIZE]>,
    grad: Box<[u8; PERM_SIZE]>,
}

/// Índice en la tabla: los bits bajos de `v` (también con `v` negativo, complemento a 2).
/// El enmascarado garantiza `< PERM_SIZE`, así que el compilador elimina la comprobación de
/// límites al indexar.
#[inline]
fn wrap(v: i64) -> usize {
    // Solo interesan los bits bajos: el truncado/signo no importa tras la máscara.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let i = v as usize;
    i & MASK
}

impl PermTable {
    /// Construye la tabla para `seed`; `grad_count` es el número de gradientes del ruido.
    #[must_use]
    pub fn new(seed: u64, grad_count: usize) -> Self {
        let mut rng = SplitMix64::new(seed);
        let mut perm = Box::new([0_u16; PERM_SIZE]);
        for (i, p) in perm.iter_mut().enumerate() {
            // PERM_SIZE <= u16::MAX + 1: los índices caben en u16.
            #[allow(clippy::cast_possible_truncation)]
            let v = i as u16;
            *p = v;
        }
        for i in (1..PERM_SIZE).rev() {
            let j = rng.range_usize(i + 1);
            perm.swap(i, j);
        }
        let count = grad_count.clamp(1, 256);
        let mut grad = Box::new([0_u8; PERM_SIZE]);
        for g in &mut grad {
            // count <= 256: el índice cabe en u8.
            #[allow(clippy::cast_possible_truncation)]
            let v = rng.range_usize(count) as u8;
            *g = v;
        }
        Self { perm, grad }
    }

    #[inline]
    fn p(&self, i: i64) -> i64 {
        i64::from(self.perm[wrap(i)])
    }

    /// Entrada hasheada de la celda 2D `(i, j)` (en `0..PERM_SIZE`).
    #[inline]
    #[must_use]
    pub fn hash2(&self, i: i64, j: i64) -> usize {
        wrap(self.p(self.p(i).wrapping_add(j)))
    }

    /// Entrada hasheada de la celda 3D `(i, j, k)` (en `0..PERM_SIZE`).
    #[inline]
    #[must_use]
    pub fn hash3(&self, i: i64, j: i64, k: i64) -> usize {
        wrap(self.p(self.p(self.p(i).wrapping_add(j)).wrapping_add(k)))
    }

    /// Índice de gradiente de una entrada hasheada.
    #[inline]
    #[must_use]
    pub fn grad(&self, h: usize) -> usize {
        usize::from(self.grad[h & MASK])
    }

    /// Valor de permutación bruto (para Perlin clásico).
    #[inline]
    #[must_use]
    pub fn raw(&self, h: usize) -> usize {
        usize::from(self.perm[h & MASK])
    }
}
