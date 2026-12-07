//! Contrato M3 compartido entre generación (`omega_procgen`), mallado (`omega_terrain`),
//! streaming (`omega_world`) y render (`omega_render`). Ver `docs/m3-contract.md`.
//!
//! Convenciones:
//! - Unidad: 1.0 = 1 metro. Voxel de LOD 0 = 1 m; cada nivel dobla el tamaño.
//! - **Densidad > 0 = sólido**, < 0 = aire, superficie en 0.
//! - Las posiciones de generación son `f64` absolutas en metros (sin origen flotante):
//!   misma posición = mismo valor en cualquier máquina.
//! - Un chunk de LOD `l` y coordenada `c` cubre `[c * extent, (c + 1) * extent)` por eje,
//!   con `extent = CHUNK_SIZE * 2^l` metros.

use glam::{DVec3, I64Vec3};

/// Celdas por eje de un chunk.
pub const CHUNK_SIZE: usize = 32;

/// Muestras por eje que necesita el mallador: esquinas `0..=CHUNK_SIZE` más un borde de 1
/// a cada lado para normales por gradiente. La muestra `[0]` está en la celda `-1`.
pub const SAMPLES_PER_AXIS: usize = CHUNK_SIZE + 3;

/// Desplazamiento (en voxels) de la muestra `[0]` respecto al origen del chunk.
pub const SAMPLE_OFFSET: i64 = -1;

/// LOD máximo soportado (voxel de `2^MAX_LOD` m).
pub const MAX_LOD: u8 = 16;

/// Valor de un punto del campo.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VoxelSample {
    /// > 0 sólido, < 0 aire.
    pub density: f32,
    /// Material (índice en la paleta del proyecto; 0 = por defecto).
    pub material: u8,
}

/// Campo de densidad evaluable en cualquier punto. Debe ser determinista y `Send + Sync`
/// (se evalúa desde jobs en paralelo).
pub trait DensityField: Send + Sync {
    /// Densidad y material en `p` (metros, absoluto).
    fn sample(&self, p: DVec3) -> VoxelSample;

    /// Rellena las muestras de un chunk. La implementación por defecto llama a `sample`
    /// para cada punto; los campos pueden optimizarla (debe dar el mismo resultado).
    fn sample_chunk(&self, key: ChunkKey, out: &mut ChunkSamples) {
        let step = key.voxel_size();
        let origin = key.origin_f64();
        for z in 0..SAMPLES_PER_AXIS {
            for y in 0..SAMPLES_PER_AXIS {
                for x in 0..SAMPLES_PER_AXIS {
                    let p = origin + sample_offset(x, y, z) * step;
                    out.set(x, y, z, self.sample(p));
                }
            }
        }
    }
}

/// Posición relativa (en voxels) de la muestra `(x, y, z)` respecto al origen del chunk.
#[must_use]
#[allow(clippy::cast_precision_loss)] // valores pequeños (< SAMPLES_PER_AXIS), exactos en f64
pub fn sample_offset(x: usize, y: usize, z: usize) -> DVec3 {
    let v = DVec3::new(x as f64, y as f64, z as f64);
    v + DVec3::splat(SAMPLE_OFFSET as f64)
}

/// Identifica un chunk: nivel de detalle y coordenada en la rejilla de ese nivel.
/// Orden total `(lod, x, y, z)` para usarlo en `BTreeMap` (determinismo).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChunkKey {
    pub lod: u8,
    pub coord: I64Vec3,
}

impl Ord for ChunkKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.lod, self.coord.x, self.coord.y, self.coord.z).cmp(&(
            other.lod,
            other.coord.x,
            other.coord.y,
            other.coord.z,
        ))
    }
}

impl PartialOrd for ChunkKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl ChunkKey {
    #[must_use]
    pub const fn new(lod: u8, coord: I64Vec3) -> Self {
        Self { lod, coord }
    }

    /// Tamaño de voxel en metros (`2^lod`).
    #[must_use]
    pub fn voxel_size(self) -> f64 {
        f64::from(1_u32 << self.lod.min(MAX_LOD))
    }

    /// Lado del chunk en metros.
    #[must_use]
    pub fn extent(self) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let n = CHUNK_SIZE as f64;
        n * self.voxel_size()
    }

    /// Esquina mínima en metros (absoluta).
    #[must_use]
    pub fn origin_f64(self) -> DVec3 {
        #[allow(clippy::cast_precision_loss)]
        let c = self.coord.as_dvec3();
        c * self.extent()
    }

    /// Chunk padre (LOD + 1) que contiene a este.
    #[must_use]
    pub fn parent(self) -> Self {
        Self {
            lod: self.lod.saturating_add(1),
            coord: I64Vec3::new(
                self.coord.x.div_euclid(2),
                self.coord.y.div_euclid(2),
                self.coord.z.div_euclid(2),
            ),
        }
    }

    /// Los 8 hijos (LOD - 1); `None` en LOD 0.
    #[must_use]
    pub fn children(self) -> Option<[Self; 8]> {
        let lod = self.lod.checked_sub(1)?;
        let base = self.coord * 2;
        let mut out = [Self::new(lod, base); 8];
        for (i, child) in out.iter_mut().enumerate() {
            let o = I64Vec3::new(
                i64::from(i & 1 != 0),
                i64::from(i & 2 != 0),
                i64::from(i & 4 != 0),
            );
            child.coord = base + o;
        }
        Some(out)
    }
}

/// Muestras de un chunk: `SAMPLES_PER_AXIS³`, orden x más rápido, luego y, luego z.
#[derive(Debug, Clone, PartialEq)]
pub struct ChunkSamples {
    data: Vec<VoxelSample>,
}

impl Default for ChunkSamples {
    fn default() -> Self {
        Self::new()
    }
}

impl ChunkSamples {
    pub const LEN: usize = SAMPLES_PER_AXIS * SAMPLES_PER_AXIS * SAMPLES_PER_AXIS;

    #[must_use]
    pub fn new() -> Self {
        Self {
            data: vec![VoxelSample::default(); Self::LEN],
        }
    }

    #[must_use]
    pub const fn index(x: usize, y: usize, z: usize) -> usize {
        x + SAMPLES_PER_AXIS * (y + SAMPLES_PER_AXIS * z)
    }

    /// Muestra en `(x, y, z)`; fuera de rango devuelve aire.
    #[must_use]
    pub fn get(&self, x: usize, y: usize, z: usize) -> VoxelSample {
        if x >= SAMPLES_PER_AXIS || y >= SAMPLES_PER_AXIS || z >= SAMPLES_PER_AXIS {
            return VoxelSample {
                density: -1.0,
                material: 0,
            };
        }
        self.data
            .get(Self::index(x, y, z))
            .copied()
            .unwrap_or_default()
    }

    /// Escribe una muestra; fuera de rango se ignora.
    pub fn set(&mut self, x: usize, y: usize, z: usize, v: VoxelSample) {
        if x < SAMPLES_PER_AXIS
            && y < SAMPLES_PER_AXIS
            && z < SAMPLES_PER_AXIS
            && let Some(slot) = self.data.get_mut(Self::index(x, y, z))
        {
            *slot = v;
        }
    }

    #[must_use]
    pub fn as_slice(&self) -> &[VoxelSample] {
        &self.data
    }

    /// `true` si todo es sólido o todo aire (no hay superficie que mallar).
    #[must_use]
    pub fn is_uniform(&self) -> bool {
        let solid = |s: &VoxelSample| s.density > 0.0;
        match self.data.first() {
            Some(first) => {
                let f = solid(first);
                self.data.iter().all(|s| solid(s) == f)
            }
            None => true,
        }
    }
}

/// Caras de un chunk, para marcar dónde el vecino es más grueso (LOD + 1) y hacen falta
/// celdas de transición Transvoxel. Bit `i`: 0 = -X, 1 = +X, 2 = -Y, 3 = +Y, 4 = -Z, 5 = +Z.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct TransitionFaces(pub u8);

impl TransitionFaces {
    pub const NONE: Self = Self(0);
    pub const NEG_X: u8 = 1 << 0;
    pub const POS_X: u8 = 1 << 1;
    pub const NEG_Y: u8 = 1 << 2;
    pub const POS_Y: u8 = 1 << 3;
    pub const NEG_Z: u8 = 1 << 4;
    pub const POS_Z: u8 = 1 << 5;

    #[must_use]
    pub const fn contains(self, face_bit: u8) -> bool {
        self.0 & face_bit != 0
    }
}

/// Malla de un chunk lista para subir a GPU.
///
/// Posiciones **relativas al origen del chunk** en metros (f32 sin pérdida: < extent).
/// El render las desplaza con el origen flotante.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub materials: Vec<u8>,
    /// Triángulos en sentido antihorario visto desde el aire (cara exterior).
    pub indices: Vec<u32>,
}

impl TerrainMesh {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    #[must_use]
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_geometry() {
        let k = ChunkKey::new(2, I64Vec3::new(-1, 0, 3));
        assert!((k.voxel_size() - 4.0).abs() < f64::EPSILON);
        assert!((k.extent() - 128.0).abs() < f64::EPSILON);
        assert_eq!(k.origin_f64(), DVec3::new(-128.0, 0.0, 384.0));
        assert_eq!(k.parent(), ChunkKey::new(3, I64Vec3::new(-1, 0, 1)));
    }

    #[test]
    fn children_tile_parent() {
        let k = ChunkKey::new(1, I64Vec3::new(-3, 2, 0));
        let kids = k.children().unwrap_or_else(|| unreachable!());
        for c in kids {
            assert_eq!(c.parent(), k);
        }
        assert!(ChunkKey::new(0, I64Vec3::ZERO).children().is_none());
    }

    #[test]
    fn default_sample_chunk_matches_sample() {
        struct Plane;
        impl DensityField for Plane {
            fn sample(&self, p: DVec3) -> VoxelSample {
                #[allow(clippy::cast_possible_truncation)]
                VoxelSample {
                    density: (-p.y) as f32,
                    material: 1,
                }
            }
        }
        let key = ChunkKey::new(0, I64Vec3::ZERO);
        let mut s = ChunkSamples::new();
        Plane.sample_chunk(key, &mut s);
        // Muestra [1] = voxel 0 del chunk = y 0.
        assert!(s.get(0, 1, 0).density.abs() < f32::EPSILON);
        assert!((s.get(0, 0, 0).density - 1.0).abs() < f32::EPSILON);
        assert!(!s.is_uniform());
    }
}
