//! Mallado Transvoxel propio (Eric Lengyel, "Voxel-Based Terrain for Real-Time Virtual
//! Simulations", 2010; <https://transvoxel.org/>).
//!
//! - **Celdas regulares:** Marching Cubes con las tablas modificadas de Transvoxel
//!   (`REGULAR_*`, sin ambigüedades en caras). Una celda por voxel, `CHUNK_SIZE³` celdas.
//! - **Celdas de transición:** en cada cara marcada en [`TransitionFaces`] (vecino LOD + 1).
//!   Viven en el chunk fino: cada celda cubre 2×2 celdas de la cara. Su cara de media
//!   resolución (4 muestras pares) queda **en el borde del chunk**, donde coincide arista a
//!   arista con las celdas regulares del vecino grueso; su cara de resolución completa
//!   (9 muestras) queda a [`TRANSITION_WIDTH`] voxels hacia dentro y comparte vértices con
//!   las celdas regulares de esa capa, que se encogen.
//! - **Encogimiento (sección 4.4 de la tesis):** los vértices regulares a menos de un voxel
//!   de una cara de transición se desplazan hacia dentro (`Δ = w·(1 - d)`, con `d` la
//!   distancia a la cara en voxels) y el desplazamiento se proyecta sobre el plano tangente
//!   (`Δ' = Δ - n (n·Δ)`) para no deformar la superficie. La proyección nunca saca un vértice
//!   de una cara del chunk sin transición (así los vecinos del mismo LOD siguen cosidos).
//!
//! Convenciones (ver `omega_core::voxel`): densidad > 0 = sólido; la esquina `(x, y, z)` del
//! chunk es la muestra `(x + 1, y + 1, z + 1)`; posiciones relativas al origen del chunk en
//! metros; triángulos CCW vistos desde el aire; normal = `-∇densidad` normalizado
//! (diferencias centrales); material = el de la esquina sólida de la arista.
//!
//! Reutilización de vértices: cada arista de la rejilla tiene como mucho un vértice. Las
//! aristas regulares se cachean en dos capas de índices (`z` y `z + 1`) que rotan; las de las
//! caras de transición se registran además en una rejilla 2D por cara (solo si hay
//! transiciones), que también comparte las aristas de media resolución entre caras.
//!
//! Determinismo: solo `+ - * /`, `sqrt`, `min`/`max`; sin FMA ni trigonometría.

pub mod tables;

#[cfg(test)]
mod tests;

use omega_core::voxel::{
    CHUNK_SIZE, ChunkKey, ChunkSamples, SAMPLES_PER_AXIS, TerrainMesh, TransitionFaces, VoxelSample,
};

use tables::{
    REGULAR_CELL_CLASS, REGULAR_CELL_DATA, REGULAR_VERTEX_DATA, TRANSITION_CELL_CLASS,
    TRANSITION_CELL_DATA, TRANSITION_VERTEX_DATA,
};

/// Ancho de las celdas de transición, en voxels del chunk fino (fracción de celda).
pub const TRANSITION_WIDTH: f64 = 0.5;

/// Celdas por eje.
const N: usize = CHUNK_SIZE;
/// Esquinas por eje.
const C: usize = CHUNK_SIZE + 1;
/// `t` se limita a `[T_EPS, 1 - T_EPS]` para que dos aristas nunca den el mismo punto
/// (densidad exactamente 0 en una esquina) y no salgan triángulos degenerados.
const T_EPS: f64 = 1.0 / 1024.0;
const NO_VERTEX: u32 = u32::MAX;
/// Desplazamiento lineal (en muestras) de la esquina `i` de una celda regular
/// (`i` -> `(i & 1, (i >> 1) & 1, (i >> 2) & 1)`, figura 3.7).
const CORNER_OFFSETS: [usize; 8] = {
    let mut out = [0; 8];
    let mut i = 0;
    while i < 8 {
        out[i] = ChunkSamples::index(i & 1, (i >> 1) & 1, (i >> 2) & 1);
        i += 1;
    }
    out
};
/// Bit del caso de transición de cada muestra `0..=8` de la cara completa (figura 4.17):
/// perímetro 0, 1, 2, 5, 8, 7, 6, 3 y centro 4.
const TRANSITION_CASE_BITS: [usize; 9] = [0x01, 0x02, 0x04, 0x80, 0x100, 0x08, 0x40, 0x20, 0x10];

// Orientación: con el bit del caso = esquina sólida (densidad > 0), las tablas regulares de
// Lengyel ya dan triángulos CCW vistos desde el aire. En transición se invierte con el bit
// `0x80` de la clase y en las caras negativas (ver `transition_face`). Verificado por los
// tests de orientación (plano, esfera) y de consistencia de aristas dirigidas.

/// Malla un chunk.
///
/// `samples` son las `SAMPLES_PER_AXIS³` muestras del chunk (con borde para normales);
/// `transitions` marca las caras cuyo vecino es LOD + 1 (llevan celdas de transición).
#[must_use]
pub fn mesh_chunk(
    key: ChunkKey,
    samples: &ChunkSamples,
    transitions: TransitionFaces,
) -> TerrainMesh {
    omega_core::profile_scope!("terrain::mesh_chunk");
    if samples.is_uniform() {
        return TerrainMesh::default();
    }
    let mut m = Mesher::new(samples.as_slice(), key.voxel_size(), transitions);
    m.regular_cells();
    for face in 0..6 {
        if transitions.contains(1 << face) {
            m.transition_face(face);
        }
    }
    m.mesh
}

/// Esquina del chunk en coordenadas de voxel (`0..=CHUNK_SIZE` por eje).
type Corner = [usize; 3];

struct Mesher<'a> {
    samples: &'a [VoxelSample],
    voxel: f64,
    transitions: TransitionFaces,
    mesh: TerrainMesh,
    /// Dos capas de caché de aristas regulares: `[(y * C + x) * 3 + eje]`.
    layers: [Vec<u32>; 2],
    /// Caché de las caras de transición (vacía si no hay):
    /// `[((cara * C + v) * C + u) * 4 + slot]`, slot 0/1 = arista regular en `u`/`v`,
    /// 2/3 = arista de media resolución (longitud 2) en `u`/`v`. Una arista en la junta de
    /// dos caras se guarda en ambas.
    face_edges: Vec<u32>,
}

/// Eje normal y ejes `(u, v)` de una cara (`u × v` apunta a +eje normal).
const fn face_axes(face: usize) -> (usize, usize, usize) {
    match face / 2 {
        0 => (0, 1, 2),
        1 => (1, 2, 0),
        _ => (2, 0, 1),
    }
}

impl<'a> Mesher<'a> {
    fn new(samples: &'a [VoxelSample], voxel: f64, transitions: TransitionFaces) -> Self {
        Self {
            samples,
            voxel,
            transitions,
            mesh: TerrainMesh::default(),
            layers: [vec![NO_VERTEX; C * C * 3], vec![NO_VERTEX; C * C * 3]],
            face_edges: if transitions.0 == 0 {
                Vec::new()
            } else {
                vec![NO_VERTEX; 6 * C * C * 4]
            },
        }
    }

    /// Muestra en coordenadas de muestra (`0..SAMPLES_PER_AXIS`); fuera = aire.
    fn sample_at(&self, x: usize, y: usize, z: usize) -> VoxelSample {
        if x >= SAMPLES_PER_AXIS || y >= SAMPLES_PER_AXIS || z >= SAMPLES_PER_AXIS {
            return VoxelSample {
                density: -1.0,
                material: 0,
            };
        }
        self.samples
            .get(ChunkSamples::index(x, y, z))
            .copied()
            .unwrap_or(VoxelSample {
                density: -1.0,
                material: 0,
            })
    }

    fn corner(&self, c: Corner) -> VoxelSample {
        self.sample_at(c[0] + 1, c[1] + 1, c[2] + 1)
    }

    fn density(&self, c: Corner) -> f64 {
        f64::from(self.corner(c).density)
    }

    /// Densidad por índice lineal de muestra (fuera = aire).
    fn density_at(&self, i: usize) -> f64 {
        self.samples.get(i).map_or(-1.0, |s| f64::from(s.density))
    }

    /// Gradiente de densidad en una esquina por diferencias centrales (usa el borde: las
    /// esquinas `0..=CHUNK_SIZE` tienen vecinas `-1` y `+1` dentro de las muestras).
    fn gradient(&self, c: Corner) -> [f64; 3] {
        const SY: usize = SAMPLES_PER_AXIS;
        const SZ: usize = SAMPLES_PER_AXIS * SAMPLES_PER_AXIS;
        let i = ChunkSamples::index(c[0] + 1, c[1] + 1, c[2] + 1);
        [
            self.density_at(i + 1) - self.density_at(i - 1),
            self.density_at(i + SY) - self.density_at(i - SY),
            self.density_at(i + SZ) - self.density_at(i - SZ),
        ]
    }

    /// Crea un vértice en la arista `lo -> hi` (`lo` es la esquina de menor coordenada, así el
    /// resultado no depende de qué celda o qué chunk lo pida). `shift`: aplicar el
    /// encogimiento de las caras de transición.
    #[allow(
        clippy::cast_precision_loss, // coords <= 32
        clippy::cast_possible_truncation,
        clippy::many_single_char_names
    )]
    fn make_vertex(&mut self, lo: Corner, hi: Corner, shift: bool) -> u32 {
        let slo = self.corner(lo);
        let shi = self.corner(hi);
        let d0 = f64::from(slo.density);
        let d1 = f64::from(shi.density);
        let denom = d0 - d1;
        let t = if denom == 0.0 { 0.5 } else { d0 / denom };
        let t = t.clamp(T_EPS, 1.0 - T_EPS);

        let g0 = self.gradient(lo);
        let g1 = self.gradient(hi);
        let mut n = [0.0_f64; 3];
        let mut p = [0.0_f64; 3];
        for i in 0..3 {
            let a = lo[i] as f64;
            let b = hi[i] as f64;
            p[i] = a + t * (b - a);
            n[i] = -(g0[i] + t * (g1[i] - g0[i]));
        }
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len > 0.0 {
            for v in &mut n {
                *v /= len;
            }
        } else {
            n = [0.0, 1.0, 0.0];
        }

        if shift && self.transitions.0 != 0 {
            p = self.shrink(p, n, lo, hi);
        }

        let material = if d0 > 0.0 { slo.material } else { shi.material };
        let index = u32::try_from(self.mesh.positions.len()).unwrap_or(NO_VERTEX);
        self.mesh.positions.push([
            (p[0] * self.voxel) as f32,
            (p[1] * self.voxel) as f32,
            (p[2] * self.voxel) as f32,
        ]);
        self.mesh
            .normals
            .push([n[0] as f32, n[1] as f32, n[2] as f32]);
        self.mesh.materials.push(material);
        index
    }

    /// Desplazamiento de los vértices regulares cerca de caras de transición (sección 4.4).
    #[allow(clippy::cast_precision_loss, clippy::many_single_char_names)]
    fn shrink(&self, p: [f64; 3], n: [f64; 3], lo: Corner, hi: Corner) -> [f64; 3] {
        let size = N as f64;
        let mut delta = [0.0_f64; 3];
        let mut moved = false;
        // Ejes cuyo valor está en una cara del chunk sin transición: no salir de ella.
        let mut pinned = [false; 3];
        for axis in 0..3 {
            let lo_t = self.transitions.contains(1 << (axis * 2));
            let hi_t = self.transitions.contains(1 << (axis * 2 + 1));
            let v = p[axis];
            if lo_t && v < 1.0 {
                delta[axis] = TRANSITION_WIDTH * (1.0 - v);
                moved = true;
            } else if hi_t && v > size - 1.0 {
                delta[axis] = -TRANSITION_WIDTH * (v - (size - 1.0));
                moved = true;
            }
            // En ese eje la arista no avanza y está en una cara: el vértice está en el plano.
            let (a, b) = (lo.get(axis).copied(), hi.get(axis).copied());
            pinned[axis] = a == b && ((a == Some(0) && !lo_t) || (a == Some(N) && !hi_t));
        }
        if !moved {
            return p;
        }
        let dot = n[0] * delta[0] + n[1] * delta[1] + n[2] * delta[2];
        let mut out = p;
        for axis in 0..3 {
            if !pinned[axis] {
                out[axis] = p[axis] + (delta[axis] - n[axis] * dot);
            }
        }
        out
    }

    /// Posición en `face_edges` de la arista (esquina baja `lo`, eje `axis`) si está contenida
    /// en la cara `face`.
    fn face_slot(face: usize, lo: Corner, axis: usize, half: bool) -> Option<usize> {
        let (n, u, v) = face_axes(face);
        let plane = if face % 2 == 1 { N } else { 0 };
        if lo.get(n).copied() != Some(plane) || axis == n {
            return None;
        }
        let slot = usize::from(axis != u) + if half { 2 } else { 0 };
        Some(((face * C + lo.get(v).copied()?) * C + lo.get(u).copied()?) * 4 + slot)
    }

    fn face_lookup(&self, face: usize, lo: Corner, axis: usize, half: bool) -> u32 {
        Self::face_slot(face, lo, axis, half)
            .and_then(|i| self.face_edges.get(i))
            .copied()
            .unwrap_or(NO_VERTEX)
    }

    /// Registra el vértice en todas las caras de transición que contienen la arista.
    fn face_store(&mut self, lo: Corner, axis: usize, half: bool, vertex: u32) {
        for face in 0..6 {
            if self.transitions.contains(1 << face)
                && let Some(slot) =
                    Self::face_slot(face, lo, axis, half).and_then(|i| self.face_edges.get_mut(i))
            {
                *slot = vertex;
            }
        }
    }

    fn push_triangle(&mut self, a: u32, b: u32, c: u32, flip: bool) {
        if a == b || b == c || a == c || a == NO_VERTEX || b == NO_VERTEX || c == NO_VERTEX {
            return;
        }
        if flip {
            self.mesh.indices.extend_from_slice(&[a, c, b]);
        } else {
            self.mesh.indices.extend_from_slice(&[a, b, c]);
        }
    }

    fn regular_cells(&mut self) {
        omega_core::profile_scope!("terrain::regular_cells");
        let track_planes = self.transitions.0 != 0;
        for z in 0..N {
            // La capa de `z + 1` contenía `z - 1`: se vacía.
            if let Some(layer) = self.layers.get_mut((z + 1) & 1) {
                layer.fill(NO_VERTEX);
            }
            for y in 0..N {
                for x in 0..N {
                    let base = ChunkSamples::index(x + 1, y + 1, z + 1);
                    let mut case = 0_usize;
                    for (i, off) in CORNER_OFFSETS.iter().enumerate() {
                        if self
                            .samples
                            .get(base + off)
                            .is_some_and(|s| s.density > 0.0)
                        {
                            case |= 1 << i;
                        }
                    }
                    if case == 0 || case == 255 {
                        continue;
                    }
                    let class = usize::from(REGULAR_CELL_CLASS.get(case).copied().unwrap_or(0));
                    let Some(data) = REGULAR_CELL_DATA.get(class).copied() else {
                        continue;
                    };
                    let Some(codes) = REGULAR_VERTEX_DATA.get(case) else {
                        continue;
                    };
                    let mut verts = [NO_VERTEX; 12];
                    for (slot, &code) in verts.iter_mut().zip(codes).take(data.vertex_count()) {
                        let v0 = usize::from((code >> 4) & 0x0F);
                        let v1 = usize::from(code & 0x0F);
                        let (lo_i, hi_i) = (v0.min(v1), v0.max(v1));
                        let axis = (lo_i ^ hi_i).trailing_zeros() as usize;
                        let off = |i: usize| [x + (i & 1), y + ((i >> 1) & 1), z + ((i >> 2) & 1)];
                        let lo = off(lo_i);
                        let hi = off(hi_i);
                        let key = (lo[1] * C + lo[0]) * 3 + axis;
                        let layer = lo[2] & 1;
                        let cached = self
                            .layers
                            .get(layer)
                            .and_then(|l| l.get(key))
                            .copied()
                            .unwrap_or(NO_VERTEX);
                        *slot = if cached == NO_VERTEX {
                            let v = self.make_vertex(lo, hi, true);
                            if let Some(s) = self.layers.get_mut(layer).and_then(|l| l.get_mut(key))
                            {
                                *s = v;
                            }
                            if track_planes {
                                self.face_store(lo, axis, false, v);
                            }
                            v
                        } else {
                            cached
                        };
                    }
                    let vi = &data.vertex_index;
                    for t in 0..data.triangle_count() {
                        let get = |k: usize| {
                            vi.get(t * 3 + k)
                                .and_then(|&i| verts.get(usize::from(i)))
                                .copied()
                                .unwrap_or(NO_VERTEX)
                        };
                        self.push_triangle(get(0), get(1), get(2), false);
                    }
                }
            }
        }
    }

    /// Celdas de transición de una cara (`face`: bit de [`TransitionFaces`], 0..6).
    fn transition_face(&mut self, face: usize) {
        omega_core::profile_scope!("terrain::transition_face");
        let positive = face % 2 == 1;
        let (axis, u_axis, v_axis) = face_axes(face);
        let plane = if positive { N } else { 0 };
        // Las tablas suponen que la cara completa mira hacia la de media resolución en el
        // sentido de (u × v); en las caras negativas ese sentido se invierte.
        let face_flip = !positive;

        for cv in 0..N / 2 {
            for cu in 0..N / 2 {
                let at = |i: usize| -> Corner {
                    let mut c = [0; 3];
                    c[axis] = plane;
                    c[u_axis] = cu * 2 + i % 3;
                    c[v_axis] = cv * 2 + i / 3;
                    c
                };
                let mut case = 0_usize;
                for (i, bit) in TRANSITION_CASE_BITS.iter().enumerate() {
                    if self.density(at(i)) > 0.0 {
                        case |= bit;
                    }
                }
                if case == 0 || case == 511 {
                    continue;
                }
                let class = TRANSITION_CELL_CLASS.get(case).copied().unwrap_or(0);
                let inverse = class & 0x80 != 0;
                let Some(data) = TRANSITION_CELL_DATA.get(usize::from(class & 0x7F)).copied()
                else {
                    continue;
                };
                let Some(codes) = TRANSITION_VERTEX_DATA.get(case) else {
                    continue;
                };
                let mut verts = [NO_VERTEX; 12];
                for (slot, &code) in verts.iter_mut().zip(codes).take(data.vertex_count()) {
                    let v0 = usize::from((code >> 4) & 0x0F);
                    let v1 = usize::from(code & 0x0F);
                    *slot = self.transition_vertex(face, v0, v1, &at);
                }
                let flip = inverse ^ face_flip;
                let vi = &data.vertex_index;
                for t in 0..data.triangle_count() {
                    let get = |k: usize| {
                        vi.get(t * 3 + k)
                            .and_then(|&i| verts.get(usize::from(i)))
                            .copied()
                            .unwrap_or(NO_VERTEX)
                    };
                    self.push_triangle(get(0), get(1), get(2), flip);
                }
            }
        }
    }

    /// Vértice de la arista `v0 - v1` de una celda de transición (numeración de la
    /// figura 4.16). Las aristas de la cara completa (`0..=8`) son aristas regulares del plano
    /// del borde y reutilizan el vértice (encogido) de las celdas regulares; las de media
    /// resolución (`9..=C`) se quedan en el borde sin desplazar.
    fn transition_vertex(
        &mut self,
        face: usize,
        v0: usize,
        v1: usize,
        at: &impl Fn(usize) -> Corner,
    ) -> u32 {
        let half = v0 >= 9 || v1 >= 9;
        let map = |v: usize| match v {
            9 => 0,
            10 => 2,
            11 => 6,
            12 => 8,
            other => other.min(8),
        };
        let a = at(map(v0));
        let b = at(map(v1));
        let lo = [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])];
        let hi = [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])];
        let axis = (0..3).find(|&i| lo[i] != hi[i]).unwrap_or(0);
        let cached = self.face_lookup(face, lo, axis, half);
        if cached != NO_VERTEX {
            return cached;
        }
        let v = self.make_vertex(lo, hi, !half);
        self.face_store(lo, axis, half, v);
        v
    }
}
