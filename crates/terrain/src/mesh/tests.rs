#![allow(
    clippy::needless_range_loop,
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]

use std::collections::{BTreeMap, BTreeSet};

use omega_core::math::{DVec3, I64Vec3};
use omega_core::voxel::{
    CHUNK_SIZE, ChunkKey, ChunkSamples, DensityField, TerrainMesh, TransitionFaces, VoxelSample,
};

use super::mesh_chunk;
use super::tables::{
    REGULAR_CELL_CLASS, REGULAR_CELL_DATA, REGULAR_VERTEX_DATA, TRANSITION_CELL_CLASS,
    TRANSITION_CELL_DATA, TRANSITION_VERTEX_DATA,
};

struct Field<F: Fn(DVec3) -> f64 + Send + Sync>(F);

impl<F: Fn(DVec3) -> f64 + Send + Sync> DensityField for Field<F> {
    fn sample(&self, p: DVec3) -> VoxelSample {
        let d = (self.0)(p);
        VoxelSample {
            density: d as f32,
            material: if d > 0.0 { 5 } else { 9 },
        }
    }
}

fn samples_of(key: ChunkKey, f: impl Fn(DVec3) -> f64 + Send + Sync) -> ChunkSamples {
    let mut s = ChunkSamples::new();
    Field(f).sample_chunk(key, &mut s);
    s
}

fn plane(p: DVec3) -> f64 {
    // Ligeramente inclinado para que no sea paralelo a la rejilla.
    17.37 - p.y + 0.11 * p.x - 0.07 * p.z
}

const SPHERE_C: DVec3 = DVec3::new(16.21, 15.93, 16.47);

fn sphere_small(p: DVec3) -> f64 {
    9.37 - (p - SPHERE_C).length()
}

fn sphere_big(p: DVec3) -> f64 {
    19.13 - (p - SPHERE_C).length()
}

/// Onda periódica suave a trozos en `[-0.5, 0.5]` (sin trigonometría).
fn wave(t: f64) -> f64 {
    let f = t - t.floor();
    4.0 * f * (1.0 - f) - 0.5
}

/// Campo "tipo ruido": suma de productos de ondas, superficie en todas partes.
fn noise_like(p: DVec3) -> f64 {
    wave(p.x / 11.3) + wave(p.y / 9.7) + wave(p.z / 13.1) - 0.17
        + 0.8 * wave(p.x / 7.1 + 0.3) * wave(p.z / 5.3 + 0.1)
        + 0.6 * wave(p.y / 6.7) * wave((p.x + p.z) / 8.9)
}

/// Densidad pseudoaleatoria por punto entero de la rejilla (mismo valor en cualquier chunk).
fn random_field(seed: u64) -> impl Fn(DVec3) -> f64 + Send + Sync {
    move |p: DVec3| {
        let (x, y, z) = (
            p.x.round() as i64 as u64,
            p.y.round() as i64 as u64,
            p.z.round() as i64 as u64,
        );
        let mut h = seed ^ 0x9E37_79B9_7F4A_7C15;
        for v in [x, y, z] {
            h ^= v.wrapping_mul(0xBF58_476D_1CE4_E5B9);
            h = h.rotate_left(27).wrapping_mul(0x94D0_49BB_1331_11EB);
            h ^= h >> 31;
        }
        ((h % 2001) as f64 - 1000.5) / 1000.0
    }
}

fn key0() -> ChunkKey {
    ChunkKey::new(0, I64Vec3::ZERO)
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f64; 3] {
    [
        f64::from(a[0]) - f64::from(b[0]),
        f64::from(a[1]) - f64::from(b[1]),
        f64::from(a[2]) - f64::from(b[2]),
    ]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn on_boundary_plane(p: [f32; 3], extent: f64) -> [Option<(usize, bool)>; 2] {
    // Devuelve hasta dos planos (no hacen falta más para emparejar aristas).
    let mut out = [None; 2];
    let mut k = 0;
    for axis in 0..3 {
        let v = f64::from(p[axis]);
        for (hi, plane) in [(false, 0.0), (true, extent)] {
            if (v - plane).abs() < 1e-5 * extent.max(1.0) && k < 2 {
                out[k] = Some((axis, hi));
                k += 1;
            }
        }
    }
    out
}

fn share_plane(a: [f32; 3], b: [f32; 3], extent: f64) -> bool {
    let pa = on_boundary_plane(a, extent);
    let pb = on_boundary_plane(b, extent);
    pa.iter()
        .flatten()
        .any(|x| pb.iter().flatten().any(|y| x == y))
}

/// Comprobaciones estructurales: tamaños, sin degenerados, sin vértices duplicados, cada
/// arista interior compartida por exactamente 2 triángulos con orientación opuesta y las
/// aristas abiertas solo en las caras del chunk. Devuelve el número de aristas abiertas.
fn check_mesh(mesh: &TerrainMesh, key: ChunkKey) -> usize {
    let n = mesh.positions.len();
    assert_eq!(mesh.normals.len(), n);
    assert_eq!(mesh.materials.len(), n);
    assert_eq!(mesh.indices.len() % 3, 0);
    let mut seen = BTreeMap::new();
    for (i, p) in mesh.positions.iter().enumerate() {
        let k = (p[0].to_bits(), p[1].to_bits(), p[2].to_bits());
        assert!(seen.insert(k, i).is_none(), "vértice duplicado en {p:?}");
    }
    let vs = key.voxel_size();
    let mut directed: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    for tri in mesh.indices.as_chunks::<3>().0 {
        for &i in tri {
            assert!((i as usize) < n);
        }
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| mesh.positions[i as usize]);
        let area2 = cross(sub(b, a), sub(c, a));
        assert!(
            dot(area2, area2).sqrt() > 1e-9 * vs * vs,
            "triángulo degenerado {a:?} {b:?} {c:?}"
        );
        for (x, y) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
            *directed.entry((x, y)).or_default() += 1;
        }
    }
    let mut open = 0;
    for (&(a, b), &count) in &directed {
        assert_eq!(
            count, 1,
            "arista dirigida repetida (orientación inconsistente)"
        );
        let back = directed.get(&(b, a)).copied().unwrap_or(0);
        if back == 0 {
            open += 1;
            let pa = mesh.positions[a as usize];
            let pb = mesh.positions[b as usize];
            assert!(
                share_plane(pa, pb, key.extent()),
                "arista abierta dentro del chunk: {pa:?} -> {pb:?}"
            );
        }
    }
    open
}

/// Normales de vértice y de triángulo apuntan al aire (`air_dir` en posición local).
fn check_orientation(mesh: &TerrainMesh, air_dir: impl Fn([f64; 3]) -> [f64; 3]) {
    for (p, nrm) in mesh.positions.iter().zip(&mesh.normals) {
        let pd = p.map(f64::from);
        let nd = nrm.map(f64::from);
        assert!((dot(nd, nd) - 1.0).abs() < 1e-4, "normal no unitaria");
        assert!(
            dot(nd, air_dir(pd)) > 0.5,
            "normal no apunta al aire en {p:?}"
        );
    }
    for tri in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| mesh.positions[i as usize]);
        let g = cross(sub(b, a), sub(c, a));
        let centroid =
            [0, 1, 2].map(|k| (f64::from(a[k]) + f64::from(b[k]) + f64::from(c[k])) / 3.0);
        assert!(
            dot(g, air_dir(centroid)) > 0.0,
            "triángulo no CCW visto desde el aire"
        );
    }
}

fn sphere_air(key: ChunkKey) -> impl Fn([f64; 3]) -> [f64; 3] {
    let o = key.origin_f64();
    move |p| {
        let d = DVec3::from(p) + o - SPHERE_C;
        [d.x, d.y, d.z]
    }
}

#[test]
fn tables_are_consistent() {
    for case in 0..256 {
        let class = REGULAR_CELL_CLASS[case] as usize;
        let data = REGULAR_CELL_DATA[class];
        assert_eq!(case == 0 || case == 255, data.triangle_count() == 0);
        for &code in REGULAR_VERTEX_DATA[case].iter().take(data.vertex_count()) {
            let (v0, v1) = ((code >> 4) & 0xF, code & 0xF);
            // Arista real del cubo con cambio de signo.
            assert_eq!((v0 ^ v1).count_ones(), 1);
            assert_ne!(case >> v0 & 1, case >> v1 & 1);
        }
    }
    for case in 0..512_usize {
        let class = TRANSITION_CELL_CLASS[case];
        let data = TRANSITION_CELL_DATA[usize::from(class & 0x7F)];
        assert_eq!(case == 0 || case == 511, data.triangle_count() == 0);
        for &code in TRANSITION_VERTEX_DATA[case]
            .iter()
            .take(data.vertex_count())
        {
            let (v0, v1) = (usize::from((code >> 4) & 0xF), usize::from(code & 0xF));
            assert!(v0 <= 12 && v1 <= 12 && v0 != v1);
        }
    }
}

#[test]
fn uniform_chunk_is_empty() {
    let solid = samples_of(key0(), |_| 1.0);
    let air = samples_of(key0(), |_| -1.0);
    for t in [TransitionFaces::NONE, TransitionFaces(0b11_1111)] {
        assert!(mesh_chunk(key0(), &solid, t).is_empty());
        assert!(mesh_chunk(key0(), &air, t).is_empty());
    }
}

#[test]
fn plane_is_closed_and_faces_air() {
    for t in [0_u8, 0b11_1111, 0b00_0101, 0b10_1010] {
        let key = key0();
        let mesh = mesh_chunk(key, &samples_of(key, plane), TransitionFaces(t));
        assert!(!mesh.is_empty());
        assert!(check_mesh(&mesh, key) > 0);
        // Aire = +y (y gradiente del plano).
        let n = {
            let v = DVec3::new(-0.11, 1.0, 0.07).normalize();
            [v.x, v.y, v.z]
        };
        check_orientation(&mesh, |_| n);
        assert!(mesh.materials.iter().all(|&m| m == 5));
    }
}

#[test]
fn sphere_inside_chunk_is_watertight() {
    let key = key0();
    let mesh = mesh_chunk(key, &samples_of(key, sphere_small), TransitionFaces::NONE);
    assert_eq!(
        check_mesh(&mesh, key),
        0,
        "esfera interior debe ser cerrada"
    );
    check_orientation(&mesh, sphere_air(key));
}

#[test]
fn sphere_crossing_faces_with_transitions() {
    for t in [0_u8, 0b11_1111, 0b01_0110, 0b10_1001] {
        for lod in [0_u8, 2] {
            let key = ChunkKey::new(lod, I64Vec3::ZERO);
            let s = samples_of(key, |p| {
                let q = p / key.voxel_size();
                sphere_big(q) * key.voxel_size()
            });
            let mesh = mesh_chunk(key, &s, TransitionFaces(t));
            assert!(check_mesh(&mesh, key) > 0);
            let vs = key.voxel_size();
            check_orientation(&mesh, |p| {
                let d = DVec3::from(p) / vs - SPHERE_C;
                [d.x, d.y, d.z]
            });
        }
    }
}

#[test]
fn random_fields_stay_closed_with_all_transition_cases() {
    // Densidades aleatorias: recorren (casi) todos los casos regulares y de transición.
    let mut seen_cases = [false; 512];
    for seed in 0..24_u64 {
        let key = ChunkKey::new(0, I64Vec3::new(seed as i64, -3, 7));
        let f = random_field(seed);
        let s = samples_of(key, &f);
        let t = TransitionFaces(match seed % 4 {
            0 => 0b11_1111,
            1 => 0b00_0001,
            2 => 0b10_1000,
            _ => 0b01_0110,
        });
        let mesh = mesh_chunk(key, &s, t);
        check_mesh(&mesh, key);
        // Registrar los casos de la cara -Y vistos (si está marcada).
        let origin = key.origin_f64();
        for cv in 0..CHUNK_SIZE / 2 {
            for cu in 0..CHUNK_SIZE / 2 {
                let mut case = 0;
                let bits = [0x01, 0x02, 0x04, 0x80, 0x100, 0x08, 0x40, 0x20, 0x10];
                for (i, bit) in bits.iter().enumerate() {
                    let p =
                        origin + DVec3::new((cu * 2 + i % 3) as f64, 0.0, (cv * 2 + i / 3) as f64);
                    if f(p) as f32 > 0.0 {
                        case |= bit;
                    }
                }
                seen_cases[case] = true;
            }
        }
    }
    let covered = seen_cases.iter().filter(|&&b| b).count();
    assert!(
        covered > 500,
        "solo {covered} casos de transición cubiertos"
    );
}

/// Aristas abiertas de `mesh` contenidas en el plano `axis = plane` (mundo), en metros
/// absolutos.
fn open_edges_on_plane(
    mesh: &TerrainMesh,
    key: ChunkKey,
    axis: usize,
    plane: f64,
) -> Vec<[DVec3; 2]> {
    let o = key.origin_f64();
    let world = |i: u32| {
        let p = mesh.positions[i as usize];
        o + DVec3::new(f64::from(p[0]), f64::from(p[1]), f64::from(p[2]))
    };
    let mut directed = BTreeSet::new();
    for tri in mesh.indices.as_chunks::<3>().0 {
        for (a, b) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
            directed.insert((a, b));
        }
    }
    let mut out = Vec::new();
    for &(a, b) in &directed {
        if directed.contains(&(b, a)) {
            continue;
        }
        let (pa, pb) = (world(a), world(b));
        if (pa[axis] - plane).abs() < 1e-4 && (pb[axis] - plane).abs() < 1e-4 {
            out.push([pa, pb]);
        }
    }
    out
}

/// Chunk fino LOD0 pegado por su cara `face` al chunk grueso LOD1 `(0,0,0)` (`[0,64]³`).
/// Devuelve (clave fina, eje, plano compartido en metros).
fn fine_neighbor(face: usize) -> (ChunkKey, usize, f64) {
    let axis = face / 2;
    let positive = face % 2 == 1;
    let mut c = I64Vec3::new(1, 1, 0);
    // Cara negativa del fino toca al grueso -> el fino está a +eje del grueso.
    let (along, plane) = if positive { (-1, 0.0) } else { (2, 64.0) };
    c[axis] = along;
    // Que las otras dos coordenadas queden dentro de [0, 1].
    for a in 0..3 {
        if a != axis {
            c[a] = c[a].clamp(0, 1);
        }
    }
    (ChunkKey::new(0, c), axis, plane)
}

fn assert_no_cracks(f: &(impl Fn(DVec3) -> f64 + Send + Sync), label: &str) {
    for face in 0..6 {
        assert_no_cracks_on_face(f, label, face);
    }
}

/// Malla el chunk grueso LOD1 `(0,0,0)` y el fino pegado por su cara `face` (con transición
/// en esa cara) y compara las aristas de borde de ambos en la cara compartida.
fn assert_no_cracks_on_face(f: &(impl Fn(DVec3) -> f64 + Send + Sync), label: &str, face: usize) {
    let coarse = ChunkKey::new(1, I64Vec3::ZERO);
    let coarse_mesh = mesh_chunk(coarse, &samples_of(coarse, f), TransitionFaces::NONE);
    {
        let (fine, axis, plane) = fine_neighbor(face);
        let fine_mesh = mesh_chunk(fine, &samples_of(fine, f), TransitionFaces(1 << face));
        check_mesh(&fine_mesh, fine);
        let fine_edges = open_edges_on_plane(&fine_mesh, fine, axis, plane);
        // Aristas del grueso dentro del rectángulo de la cara fina.
        let lo = fine.origin_f64();
        let hi = lo + DVec3::splat(fine.extent());
        let inside =
            |p: DVec3| (0..3).all(|a| a == axis || (p[a] >= lo[a] - 1e-4 && p[a] <= hi[a] + 1e-4));
        let coarse_edges: Vec<_> = open_edges_on_plane(&coarse_mesh, coarse, axis, plane)
            .into_iter()
            .filter(|[a, b]| inside(*a) && inside(*b))
            .collect();
        assert!(
            !fine_edges.is_empty(),
            "{label} cara {face}: sin aristas de borde"
        );
        assert_eq!(
            fine_edges.len(),
            coarse_edges.len(),
            "{label} cara {face}: distinto número de aristas de borde"
        );
        for [a, b] in &fine_edges {
            let found = coarse_edges.iter().any(|[c, d]| {
                ((*a - *c).length() < 1e-4 && (*b - *d).length() < 1e-4)
                    || ((*a - *d).length() < 1e-4 && (*b - *c).length() < 1e-4)
            });
            assert!(found, "{label} cara {face}: grieta en {a:?} - {b:?}");
        }
    }
}

#[test]
fn no_cracks_lod0_lod1_plane() {
    // Para cada cara, un plano inclinado (no alineado con la rejilla) por su centro.
    let n = DVec3::new(0.61, 0.52, 0.63).normalize();
    for face in 0..6 {
        let (fine, axis, plane) = fine_neighbor(face);
        let mut q = fine.origin_f64() + DVec3::splat(fine.extent() * 0.5 + 0.137);
        q[axis] = plane;
        assert_no_cracks_on_face(&move |p: DVec3| (q - p).dot(n), "plano", face);
    }
}

#[test]
fn no_cracks_lod0_lod1_noise_like() {
    assert_no_cracks(&noise_like, "ruido");
}

#[test]
fn no_cracks_lod0_lod1_random() {
    for seed in 0..4 {
        assert_no_cracks(&random_field(seed), "aleatorio");
    }
}

#[test]
fn deterministic_output() {
    let key = ChunkKey::new(1, I64Vec3::new(-2, 0, 5));
    let s = samples_of(key, noise_like);
    let a = mesh_chunk(key, &s, TransitionFaces(0b10_0101));
    let b = mesh_chunk(key, &s, TransitionFaces(0b10_0101));
    assert_eq!(a, b);
}

#[test]
#[ignore = "benchmark: cargo test -p omega_terrain --release -- --ignored --nocapture"]
fn bench_mesh_dense_chunk() {
    let key = key0();
    // Retícula de blobs de ~5 m: superficie muy densa.
    let s = samples_of(key, |p| {
        wave(p.x / 5.3) + wave(p.y / 4.7) + wave(p.z / 6.1) + 0.05
    });
    let iters = 200;
    let mut tris = 0;
    let start = std::time::Instant::now();
    for _ in 0..iters {
        let m = mesh_chunk(key, std::hint::black_box(&s), TransitionFaces::NONE);
        tris = m.triangle_count();
    }
    let regular = start.elapsed() / iters;
    let start = std::time::Instant::now();
    for _ in 0..iters {
        let m = mesh_chunk(key, std::hint::black_box(&s), TransitionFaces(0b11_1111));
        tris = tris.max(m.triangle_count());
    }
    let all = start.elapsed() / iters;
    let terrain = samples_of(key, |p| plane(p) + 6.0 * noise_like(p));
    let start = std::time::Instant::now();
    let mut terrain_tris = 0;
    for _ in 0..iters {
        let m = mesh_chunk(key, std::hint::black_box(&terrain), TransitionFaces::NONE);
        terrain_tris = m.triangle_count();
    }
    let typical = start.elapsed() / iters;
    println!("mesh_chunk terreno típico: {typical:?}/chunk ({terrain_tris} tris)");
    println!(
        "mesh_chunk denso: {regular:?}/chunk sin transiciones, {all:?} con 6 caras ({tris} tris)"
    );
}
