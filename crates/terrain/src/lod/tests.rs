#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::many_single_char_names
)]

use std::collections::{BTreeMap, BTreeSet};

use omega_core::math::{DVec3, I64Vec3};
use omega_core::voxel::{ChunkKey, TransitionFaces};

use super::{LodParams, select_chunks};

fn params() -> LodParams {
    LodParams {
        max_lod: 4,
        lod0_radius_chunks: 1.5,
        y_min: -200.0,
        y_max: 300.0,
    }
}

/// Caja entera del chunk en unidades de chunk LOD0: `(lo, tamaño)`.
fn cube(k: ChunkKey) -> (I64Vec3, i64) {
    (k.coord * (1_i64 << k.lod), 1_i64 << k.lod)
}

/// `Some(eje, bit de cara de a)` si las cajas comparten un trozo de cara de área > 0.
fn face_contact(a: ChunkKey, b: ChunkKey) -> Option<usize> {
    let (la, sa) = cube(a);
    let (lb, sb) = cube(b);
    for axis in 0..3 {
        let touch_hi = la[axis] + sa == lb[axis];
        let touch_lo = lb[axis] + sb == la[axis];
        if !touch_hi && !touch_lo {
            continue;
        }
        let overlap = (0..3)
            .filter(|&o| o != axis)
            .all(|o| la[o].max(lb[o]) < (la[o] + sa).min(lb[o] + sb));
        if overlap {
            return Some(axis * 2 + usize::from(touch_hi));
        }
    }
    None
}

#[test]
fn no_overlaps() {
    let sel = select_chunks(DVec3::new(13.0, 40.0, -77.0), &params());
    let set: BTreeSet<_> = sel.iter().map(|(k, _)| *k).collect();
    assert_eq!(set.len(), sel.len(), "claves repetidas");
    for &k in &set {
        // Dos celdas alineadas del octree se solapan solo si una contiene a la otra.
        let mut a = k;
        while a.lod < 16 {
            a = a.parent();
            assert!(!set.contains(&a), "{k:?} solapa con su ancestro {a:?}");
        }
    }
}

#[test]
fn no_gaps_within_radius() {
    let p = params();
    let center = DVec3::new(-5.5, 20.0, 31.0);
    let sel = select_chunks(center, &p);
    let set: BTreeSet<_> = sel.iter().map(|(k, _)| *k).collect();
    let r = p.total_radius();
    let step = 23.0;
    let mut checked = 0;
    let n = (r / step) as i64;
    for iz in -n..=n {
        for iy in -n..=n {
            for ix in -n..=n {
                let q = center + DVec3::new(ix as f64, iy as f64, iz as f64) * step;
                if (q - center).length() > r || q.y < p.y_min || q.y >= p.y_max {
                    continue;
                }
                let owners = (0..=p.max_lod)
                    .filter(|&lod| {
                        let e = ChunkKey::new(lod, I64Vec3::ZERO).extent();
                        let c = (q / e).floor().as_i64vec3();
                        set.contains(&ChunkKey::new(lod, c))
                    })
                    .count();
                assert_eq!(owners, 1, "punto {q:?} cubierto {owners} veces");
                checked += 1;
            }
        }
    }
    assert!(checked > 1000);
}

#[test]
fn balanced_and_transitions_match_neighbors() {
    for center in [
        DVec3::new(0.0, 0.0, 0.0),
        DVec3::new(100.3, -50.0, 7.9),
        DVec3::new(-1000.0, 64.0, 512.0),
    ] {
        let sel = select_chunks(center, &params());
        let mut expected: BTreeMap<ChunkKey, u8> = BTreeMap::new();
        let keys: Vec<_> = sel.iter().map(|(k, _)| *k).collect();
        for (i, &a) in keys.iter().enumerate() {
            for &b in &keys[i + 1..] {
                if let Some(face_a) = face_contact(a, b) {
                    assert!(
                        a.lod.abs_diff(b.lod) <= 1,
                        "vecinos {a:?} y {b:?} difieren en más de un LOD"
                    );
                    if b.lod == a.lod + 1 {
                        *expected.entry(a).or_default() |= 1 << face_a;
                    }
                    if a.lod == b.lod + 1 {
                        let face_b = face_contact(b, a).unwrap_or(99);
                        *expected.entry(b).or_default() |= 1 << face_b;
                    }
                }
            }
        }
        for (k, t) in &sel {
            let e = expected.get(k).copied().unwrap_or(0);
            assert_eq!(*t, TransitionFaces(e), "caras de transición de {k:?}");
        }
        assert!(sel.iter().any(|(_, t)| t.0 != 0), "sin transiciones");
    }
}

#[test]
fn deterministic_and_sorted() {
    let c = DVec3::new(321.25, -12.0, 99.5);
    let a = select_chunks(c, &params());
    let b = select_chunks(c, &params());
    assert_eq!(a, b);
    assert!(a.windows(2).all(|w| w[0].0 < w[1].0));
}

#[test]
fn levels_and_vertical_range() {
    let p = params();
    let center = DVec3::new(10.0, 10.0, 10.0);
    let sel = select_chunks(center, &p);
    // El chunk que contiene al centro es LOD 0.
    let home = ChunkKey::new(0, (center / 32.0).floor().as_i64vec3());
    assert!(sel.iter().any(|(k, _)| *k == home));
    for lod in 0..=p.max_lod {
        assert!(sel.iter().any(|(k, _)| k.lod == lod), "falta LOD {lod}");
    }
    for (k, _) in &sel {
        let y = k.origin_f64().y;
        assert!(
            y < p.y_max && y + k.extent() > p.y_min,
            "{k:?} fuera de la franja"
        );
    }
}

#[test]
fn small_move_changes_only_nearby_chunks() {
    let p = params();
    let c0 = DVec3::new(40.0, 10.0, 40.0);
    let c1 = c0 + DVec3::new(3.0, 0.0, -2.0);
    let a: BTreeSet<_> = select_chunks(c0, &p).into_iter().map(|(k, _)| k).collect();
    let b: BTreeSet<_> = select_chunks(c1, &p).into_iter().map(|(k, _)| k).collect();
    let changed: Vec<_> = a.symmetric_difference(&b).copied().collect();
    assert!(
        changed.len() * 5 < a.len(),
        "{} de {} cambian",
        changed.len(),
        a.len()
    );
    // Lo que cambia está cerca del centro en la escala de su propio nivel: a menos de dos
    // chunks de su nivel de la frontera de ese nivel.
    for k in &changed {
        let d = super::dist2(*k, c0).sqrt();
        let bound = p.radius(k.lod) + 2.0 * k.extent();
        assert!(d < bound, "{k:?} cambia a {d} m (límite {bound} m)");
    }
}

#[test]
fn mirror_symmetry() {
    // Centro en x = z = 0: la rejilla es simétrica (coord c <-> -1 - c) en x y en z.
    let p = params();
    let sel = select_chunks(DVec3::new(0.0, 10.0, 0.0), &p);
    let map: BTreeMap<ChunkKey, TransitionFaces> = sel.iter().copied().collect();
    let swap = |bits: u8, a: u8, b: u8| {
        let mut out = bits & !(a | b);
        if bits & a != 0 {
            out |= b;
        }
        if bits & b != 0 {
            out |= a;
        }
        out
    };
    for (k, t) in &sel {
        let mx = ChunkKey::new(k.lod, I64Vec3::new(-1 - k.coord.x, k.coord.y, k.coord.z));
        let mz = ChunkKey::new(k.lod, I64Vec3::new(k.coord.x, k.coord.y, -1 - k.coord.z));
        let tx = TransitionFaces(swap(t.0, TransitionFaces::NEG_X, TransitionFaces::POS_X));
        let tz = TransitionFaces(swap(t.0, TransitionFaces::NEG_Z, TransitionFaces::POS_Z));
        assert_eq!(map.get(&mx), Some(&tx), "espejo X de {k:?}");
        assert_eq!(map.get(&mz), Some(&tz), "espejo Z de {k:?}");
    }
}

#[test]
fn degenerate_inputs() {
    let mut p = params();
    assert_eq!(select_chunks(DVec3::new(f64::NAN, 0.0, 0.0), &p), []);
    p.y_min = 10.0;
    p.y_max = 10.0;
    assert_eq!(select_chunks(DVec3::ZERO, &p), []);
    let p0 = LodParams {
        max_lod: 0,
        lod0_radius_chunks: 1.0,
        y_min: -32.0,
        y_max: 32.0,
    };
    let sel = select_chunks(DVec3::ZERO, &p0);
    assert_ne!(sel.len(), 0);
    assert!(sel.iter().all(|(k, t)| k.lod == 0 && t.0 == 0));
}
