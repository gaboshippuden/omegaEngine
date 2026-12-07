//! Geometría de claves del octree: qué chunks de un mapa se solapan con uno dado.
//!
//! Dos chunks alineados al octree se solapan si y solo si uno contiene al otro (es su
//! ancestro o descendiente), así que basta con mirar la cadena de padres y los rangos de
//! descendientes en cada LOD inferior.

use std::collections::BTreeMap;

use omega_core::math::I64Vec3;
use omega_core::voxel::{ChunkKey, MAX_LOD};

/// `true` si `outer` contiene (o es igual a) `inner`.
#[must_use]
pub fn contains(outer: ChunkKey, inner: ChunkKey) -> bool {
    if outer.lod < inner.lod {
        return false;
    }
    let d = u32::from(outer.lod - inner.lod);
    // `>>` aritmético = división entera hacia -inf por 2^d (como `div_euclid`).
    let shifted = I64Vec3::new(
        inner.coord.x.checked_shr(d).unwrap_or(0),
        inner.coord.y.checked_shr(d).unwrap_or(0),
        inner.coord.z.checked_shr(d).unwrap_or(0),
    );
    shifted == outer.coord
}

/// `true` si los volúmenes de `a` y `b` se solapan.
#[must_use]
pub fn overlaps(a: ChunkKey, b: ChunkKey) -> bool {
    contains(a, b) || contains(b, a)
}

/// Rellena `out` con las claves de `map` que se solapan con `key` (incluida ella misma si
/// está), en orden determinista: la propia, ancestros de menor a mayor LOD y descendientes de
/// mayor a menor LOD (cada LOD en orden de `ChunkKey`).
pub fn overlapping<V>(map: &BTreeMap<ChunkKey, V>, key: ChunkKey, out: &mut Vec<ChunkKey>) {
    out.clear();
    if map.is_empty() {
        return;
    }
    if map.contains_key(&key) {
        out.push(key);
    }
    let mut ancestor = key;
    while ancestor.lod < MAX_LOD {
        ancestor = ancestor.parent();
        if map.contains_key(&ancestor) {
            out.push(ancestor);
        }
    }
    for lod in (0..key.lod).rev() {
        let d = u32::from(key.lod - lod);
        let Some(side) = 1_i64.checked_shl(d) else {
            continue;
        };
        let (Some(lo_x), Some(lo_y), Some(lo_z)) = (
            key.coord.x.checked_mul(side),
            key.coord.y.checked_mul(side),
            key.coord.z.checked_mul(side),
        ) else {
            continue;
        };
        let hi_x = lo_x.saturating_add(side - 1);
        let hi_y = lo_y.saturating_add(side - 1);
        let hi_z = lo_z.saturating_add(side - 1);
        let start = ChunkKey::new(lod, I64Vec3::new(lo_x, i64::MIN, i64::MIN));
        let end = ChunkKey::new(lod, I64Vec3::new(hi_x, i64::MAX, i64::MAX));
        out.extend(
            map.range(start..=end).map(|(k, _)| *k).filter(|k| {
                (lo_y..=hi_y).contains(&k.coord.y) && (lo_z..=hi_z).contains(&k.coord.z)
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(lod: u8, x: i64, y: i64, z: i64) -> ChunkKey {
        ChunkKey::new(lod, I64Vec3::new(x, y, z))
    }

    #[test]
    fn contains_follows_parent_chain() {
        let leaf = key(0, -3, 5, 0);
        assert!(contains(leaf, leaf));
        assert!(contains(leaf.parent(), leaf));
        assert!(contains(leaf.parent().parent(), leaf));
        assert!(!contains(leaf, leaf.parent()));
        assert!(!contains(key(1, 0, 2, 0), leaf));
        assert!(overlaps(leaf, leaf.parent()));
        assert!(!overlaps(leaf, key(0, -2, 5, 0)));
    }

    #[test]
    fn overlapping_finds_ancestors_and_descendants_only() {
        let mut map = BTreeMap::new();
        let parent = key(2, -1, 0, 0);
        map.insert(parent, 0_u8);
        map.insert(key(3, -1, 0, 0), 0_u8);
        // Descendientes de `parent` (LOD 2, x -1 -> LOD 0, x -4..=-1).
        map.insert(key(0, -4, 0, 0), 0_u8);
        map.insert(key(0, -1, 3, 3), 0_u8);
        map.insert(key(1, -2, 1, 0), 0_u8);
        // Fuera.
        map.insert(key(0, 0, 0, 0), 0_u8);
        map.insert(key(0, -4, 4, 0), 0_u8);
        map.insert(key(2, 0, 0, 0), 0_u8);

        let mut out = Vec::new();
        overlapping(&map, parent, &mut out);
        assert_eq!(
            out,
            vec![
                parent,
                key(3, -1, 0, 0),
                key(1, -2, 1, 0),
                key(0, -4, 0, 0),
                key(0, -1, 3, 3),
            ]
        );
        for k in &out {
            assert!(overlaps(*k, parent));
        }
        for k in map.keys().filter(|k| !out.contains(k)) {
            assert!(!overlaps(*k, parent), "{k:?}");
        }
    }
}
