//! Selección de chunks por octree de LOD centrado en un punto.
//!
//! - Raíces: chunks de LOD `max_lod` a menos de [`LodParams::total_radius`] del centro y que
//!   se solapan con la franja vertical `[y_min, y_max)`.
//! - Un chunk de LOD `l > 0` se divide en sus 8 hijos si su distancia (caja) al centro es
//!   menor que [`LodParams::radius`]`(l - 1)`; así el LOD `l` llega hasta
//!   `lod0_radius_chunks` chunks de su nivel. Los hijos fuera de la franja vertical se
//!   descartan (los mundos de terreno son planos: no se piden chunks de aire inútiles).
//! - Restricción 2:1: mientras una hoja tenga un vecino de cara más de un nivel más grueso,
//!   ese vecino se divide. Es lo que exige Transvoxel.
//! - [`TransitionFaces`] marca las caras cuyo vecino es exactamente LOD + 1.
//!
//! Determinista: `BTreeSet`, aritmética `f64` sin FMA, salida ordenada por [`ChunkKey`].

use std::cmp::Ordering;
use std::collections::BTreeSet;

use omega_core::math::{DVec3, I64Vec3};
use omega_core::voxel::{ChunkKey, MAX_LOD, TransitionFaces};

/// Parámetros del octree de LOD.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LodParams {
    /// LOD más grueso (raíces). Se limita a [`MAX_LOD`].
    pub max_lod: u8,
    /// Radio de cada nivel, en chunks de ese nivel: el LOD `l` cubre hasta
    /// `lod0_radius_chunks * extent(l)` metros del centro.
    pub lod0_radius_chunks: f64,
    /// Franja vertical (metros, absoluta): solo chunks que se solapan con `[y_min, y_max)`.
    pub y_min: f64,
    pub y_max: f64,
}

impl Default for LodParams {
    fn default() -> Self {
        Self {
            max_lod: 4,
            lod0_radius_chunks: 2.0,
            y_min: -256.0,
            y_max: 256.0,
        }
    }
}

impl LodParams {
    fn max(&self) -> u8 {
        self.max_lod.min(MAX_LOD)
    }

    /// Radio (metros) hasta el que se quiere LOD `lod` o más fino.
    #[must_use]
    pub fn radius(&self, lod: u8) -> f64 {
        self.lod0_radius_chunks.max(0.0) * ChunkKey::new(lod, I64Vec3::ZERO).extent()
    }

    /// Radio total cubierto (el de las raíces).
    #[must_use]
    pub fn total_radius(&self) -> f64 {
        self.radius(self.max())
    }

    fn overlaps_y(&self, key: ChunkKey) -> bool {
        let lo = key.origin_f64().y;
        lo < self.y_max && lo + key.extent() > self.y_min
    }
}

/// Distancia al cuadrado de `p` a la caja del chunk.
fn dist2(key: ChunkKey, p: DVec3) -> f64 {
    let lo = key.origin_f64();
    let e = key.extent();
    let mut acc = 0.0;
    for a in 0..3 {
        let d = (lo[a] - p[a]).max(p[a] - (lo[a] + e)).max(0.0);
        acc += d * d;
    }
    acc
}

const DIRS: [I64Vec3; 6] = [
    I64Vec3::new(-1, 0, 0),
    I64Vec3::new(1, 0, 0),
    I64Vec3::new(0, -1, 0),
    I64Vec3::new(0, 1, 0),
    I64Vec3::new(0, 0, -1),
    I64Vec3::new(0, 0, 1),
];

/// Hoja que contiene la región de `key` (ella misma o un ancestro), si existe.
fn owner(leaves: &BTreeSet<ChunkKey>, key: ChunkKey, max: u8) -> Option<ChunkKey> {
    let mut k = key;
    loop {
        if leaves.contains(&k) {
            return Some(k);
        }
        if k.lod >= max {
            return None;
        }
        k = k.parent();
    }
}

/// Chunks a cargar alrededor de `center` con sus caras de transición, ordenados por
/// [`ChunkKey`]. Sin solapes, sin huecos dentro del radio total (y de la franja vertical) y
/// con vecinos de cara que difieren como mucho en un LOD.
#[must_use]
#[allow(clippy::cast_possible_truncation)] // floor() de coordenadas razonables -> i64
pub fn select_chunks(center: DVec3, params: &LodParams) -> Vec<(ChunkKey, TransitionFaces)> {
    omega_core::profile_scope!("terrain::select_chunks");
    if !center.is_finite() || params.y_min.partial_cmp(&params.y_max) != Some(Ordering::Less) {
        return Vec::new();
    }
    let max = params.max();
    let r = params.total_radius();
    let e = ChunkKey::new(max, I64Vec3::ZERO).extent();
    let lo = ((center - DVec3::splat(r)) / e).floor();
    let hi = ((center + DVec3::splat(r)) / e).floor();
    let y_lo = lo.y.max((params.y_min / e).floor());
    let y_hi = hi.y.min((params.y_max / e).ceil() - 1.0);

    let mut leaves = BTreeSet::new();
    let mut stack = Vec::new();
    for z in lo.z as i64..=hi.z as i64 {
        for y in y_lo as i64..=y_hi as i64 {
            for x in lo.x as i64..=hi.x as i64 {
                let k = ChunkKey::new(max, I64Vec3::new(x, y, z));
                if dist2(k, center) <= r * r && params.overlaps_y(k) {
                    stack.push(k);
                }
            }
        }
    }
    while let Some(k) = stack.pop() {
        let split = k.lod > 0 && {
            let rs = params.radius(k.lod - 1);
            dist2(k, center) < rs * rs
        };
        match k.children().filter(|_| split) {
            Some(kids) => stack.extend(kids.into_iter().filter(|c| params.overlaps_y(*c))),
            None => {
                leaves.insert(k);
            }
        }
    }

    balance(&mut leaves, params, max);

    leaves
        .iter()
        .map(|&k| {
            let mut faces = 0_u8;
            for (bit, dir) in DIRS.iter().enumerate() {
                let n = ChunkKey::new(k.lod, k.coord + *dir);
                if owner(&leaves, n, max).is_some_and(|o| o.lod == k.lod + 1) {
                    faces |= 1 << bit;
                }
            }
            (k, TransitionFaces(faces))
        })
        .collect()
}

/// Divide hojas hasta que ningún par de vecinos de cara difiera en más de un LOD.
fn balance(leaves: &mut BTreeSet<ChunkKey>, params: &LodParams, max: u8) {
    loop {
        let mut to_split = BTreeSet::new();
        for &k in leaves.iter() {
            for dir in DIRS {
                let n = ChunkKey::new(k.lod, k.coord + dir);
                if let Some(o) = owner(leaves, n, max)
                    && o.lod > k.lod + 1
                {
                    to_split.insert(o);
                }
            }
        }
        if to_split.is_empty() {
            return;
        }
        for k in to_split {
            if let Some(kids) = k.children() {
                leaves.remove(&k);
                leaves.extend(kids.into_iter().filter(|c| params.overlaps_y(*c)));
            }
        }
    }
}

#[cfg(test)]
mod tests;
