//! Ediciones de terreno como operaciones SDF (spec §7.5).
//!
//! Una edición no guarda voxels: guarda la operación (excavar, añadir o suavizar con una
//! esfera o una caja). [`EditLog`] las conserva en orden y las indexa por región para
//! encontrar rápido las que tocan un chunk; [`apply_edits`] las aplica sobre las muestras
//! ya generadas de un chunk, en cualquier LOD. Así el guardado ocupa muy poco y una
//! excavación se ve también desde lejos.
//!
//! Determinismo (spec §3.6): solo `+ - * /`, `abs`, `min`/`max`, `floor`/`ceil` y `sqrt`.
//! La densidad del grafo por defecto es aproximadamente "metros bajo la superficie", así
//! que la distancia con signo de la forma (en metros) se combina directamente con ella.

use std::collections::BTreeMap;

use omega_core::math::{DVec3, I64Vec3};
use omega_core::voxel::{ChunkKey, ChunkSamples, SAMPLE_OFFSET, SAMPLES_PER_AXIS, VoxelSample};
use serde::{Deserialize, Serialize};

/// Lado (m) de las celdas del índice espacial de [`EditLog`].
pub const INDEX_CELL: f64 = 32.0;

/// Radio máximo de una edición (m); evita índices gigantes por error.
pub const MAX_RADIUS: f64 = 256.0;

/// Forma del pincel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrushShape {
    Sphere,
    /// Cubo alineado a los ejes de semilado `radius`.
    Box,
}

/// Qué hace la edición.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditOp {
    /// Quita material (aire dentro de la forma).
    Dig,
    /// Añade material sólido con el material indicado.
    Add { material: u8 },
    /// Suaviza la superficie dentro de la forma (promedio con los vecinos de la rejilla).
    Smooth,
}

/// Una edición: operación + forma + posición absoluta (m).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TerrainEdit {
    pub op: EditOp,
    pub shape: BrushShape,
    /// Centro en metros absolutos.
    pub center: [f64; 3],
    /// Radio (esfera) o semilado (caja) en metros.
    pub radius: f64,
    /// Intensidad en `[0, 1]` (1 = la operación completa).
    pub strength: f64,
}

impl TerrainEdit {
    /// Centro como vector.
    #[must_use]
    pub fn center(&self) -> DVec3 {
        DVec3::from_array(self.center)
    }

    /// Radio saneado: finito, en `(0, MAX_RADIUS]`.
    #[must_use]
    pub fn radius(&self) -> f64 {
        if self.radius.is_finite() {
            self.radius.clamp(0.01, MAX_RADIUS)
        } else {
            0.01
        }
    }

    /// Intensidad saneada en `[0, 1]`.
    #[must_use]
    pub fn strength(&self) -> f64 {
        if self.strength.is_finite() {
            self.strength.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// `true` si todos los números son finitos (las ediciones de un save se validan con esto).
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.center.iter().all(|c| c.is_finite())
            && self.radius.is_finite()
            && self.strength.is_finite()
    }

    /// Distancia con signo a la forma (negativa dentro), en metros.
    #[must_use]
    pub fn sdf(&self, p: DVec3) -> f64 {
        let d = p - self.center();
        let r = self.radius();
        match self.shape {
            BrushShape::Sphere => d.length() - r,
            BrushShape::Box => {
                let q = d.abs() - DVec3::splat(r);
                q.max(DVec3::ZERO).length() + q.max_element().min(0.0)
            }
        }
    }

    /// Caja envolvente `(min, max)` en metros.
    #[must_use]
    pub fn bounds(&self) -> (DVec3, DVec3) {
        let c = self.center();
        let r = DVec3::splat(self.radius());
        (c - r, c + r)
    }
}

/// Registro ordenado de ediciones con índice espacial por celdas de [`INDEX_CELL`] m.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EditLog {
    edits: Vec<TerrainEdit>,
    /// Celda -> índices de ediciones que la tocan (en orden). Se reconstruye al cargar.
    #[serde(skip)]
    index: BTreeMap<I64Vec3Key, Vec<u32>>,
}

/// `I64Vec3` con orden total para el índice (`I64Vec3` no implementa `Ord`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct I64Vec3Key(i64, i64, i64);

impl EditLog {
    /// Registro vacío.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Crea el registro a partir de ediciones (p. ej. al cargar un save); descarta las que
    /// tengan números no finitos.
    #[must_use]
    pub fn from_edits(edits: Vec<TerrainEdit>) -> Self {
        let mut log = Self::new();
        for e in edits {
            log.push(e);
        }
        log
    }

    /// Número de ediciones.
    #[must_use]
    pub fn len(&self) -> usize {
        self.edits.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    /// Ediciones en orden.
    #[must_use]
    pub fn edits(&self) -> &[TerrainEdit] {
        &self.edits
    }

    /// Añade una edición al final. Devuelve `false` (y no la añade) si no es finita.
    pub fn push(&mut self, edit: TerrainEdit) -> bool {
        if !edit.is_finite() {
            return false;
        }
        let Ok(id) = u32::try_from(self.edits.len()) else {
            return false;
        };
        let (lo, hi) = cell_range(edit.bounds());
        for z in lo.z..=hi.z {
            for y in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    self.index.entry(I64Vec3Key(x, y, z)).or_default().push(id);
                }
            }
        }
        self.edits.push(edit);
        true
    }

    /// Deja solo las primeras `len` ediciones (deshacer).
    pub fn truncate(&mut self, len: usize) {
        if len >= self.edits.len() {
            return;
        }
        self.edits.truncate(len);
        let limit = u32::try_from(len).unwrap_or(u32::MAX);
        self.index.retain(|_, ids| {
            ids.retain(|&id| id < limit);
            !ids.is_empty()
        });
    }

    /// Ediciones cuya caja contiene `p`, en orden de aplicación.
    #[must_use]
    pub fn affecting_point(&self, p: DVec3) -> Vec<&TerrainEdit> {
        self.affecting_point_before(p, self.edits.len())
    }

    /// Como [`EditLog::affecting_point`] pero solo entre las primeras `count` ediciones
    /// (p. ej. el terreno tal como estaba al empezar un trazo).
    #[must_use]
    pub fn affecting_point_before(&self, p: DVec3, count: usize) -> Vec<&TerrainEdit> {
        let (cell, _) = cell_range((p, p));
        let Some(ids) = self.index.get(&I64Vec3Key(cell.x, cell.y, cell.z)) else {
            return Vec::new();
        };
        ids.iter()
            .filter(|&&id| (id as usize) < count)
            .filter_map(|&id| self.edits.get(id as usize))
            .filter(|e| overlaps(e.bounds(), (p, p)))
            .collect()
    }

    /// Ediciones que pueden afectar a las muestras de `key`, en orden de aplicación.
    #[must_use]
    pub fn affecting(&self, key: ChunkKey) -> Vec<&TerrainEdit> {
        if self.edits.is_empty() {
            return Vec::new();
        }
        let (min, max) = sample_bounds(key);
        let (lo, hi) = cell_range((min, max));
        let span = (hi - lo + I64Vec3::ONE).as_dvec3();
        let cells = span.x * span.y * span.z;
        #[allow(clippy::cast_precision_loss)] // solo para comparar órdenes de magnitud
        let linear = cells > self.edits.len() as f64;
        let mut ids: Vec<u32> = if linear {
            (0..self.edits.len())
                .filter_map(|i| u32::try_from(i).ok())
                .collect()
        } else {
            let mut v = Vec::new();
            for z in lo.z..=hi.z {
                for y in lo.y..=hi.y {
                    for x in lo.x..=hi.x {
                        if let Some(list) = self.index.get(&I64Vec3Key(x, y, z)) {
                            v.extend_from_slice(list);
                        }
                    }
                }
            }
            v.sort_unstable();
            v.dedup();
            v
        };
        ids.retain(|&id| {
            self.edits
                .get(id as usize)
                .is_some_and(|e| overlaps(e.bounds(), (min, max)))
        });
        ids.iter()
            .filter_map(|&id| self.edits.get(id as usize))
            .collect()
    }
}

/// Celdas del índice que cubren una caja.
fn cell_range((min, max): (DVec3, DVec3)) -> (I64Vec3, I64Vec3) {
    #[allow(clippy::cast_possible_truncation)] // coordenadas de mundo acotadas
    let cell = |v: DVec3| {
        let c = (v / INDEX_CELL).floor();
        I64Vec3::new(c.x as i64, c.y as i64, c.z as i64)
    };
    (cell(min), cell(max))
}

fn overlaps(a: (DVec3, DVec3), b: (DVec3, DVec3)) -> bool {
    a.0.cmple(b.1).all() && b.0.cmple(a.1).all()
}

/// Caja (m) que cubren las muestras de un chunk (con el borde extra y un voxel de margen
/// para el suavizado).
#[must_use]
pub fn sample_bounds(key: ChunkKey) -> (DVec3, DVec3) {
    let step = key.voxel_size();
    let origin = key.origin_f64();
    #[allow(clippy::cast_precision_loss)]
    let first = (SAMPLE_OFFSET - 1) as f64 * step;
    #[allow(clippy::cast_precision_loss)] // valores pequeños, exactos en f64
    let last = (SAMPLE_OFFSET as f64 + SAMPLES_PER_AXIS as f64) * step;
    (origin + DVec3::splat(first), origin + DVec3::splat(last))
}

/// Aplica `edits` (en orden) sobre las muestras de `key` ya generadas.
pub fn apply_edits(key: ChunkKey, samples: &mut ChunkSamples, edits: &[&TerrainEdit]) {
    omega_core::profile_scope!("terrain::apply_edits");
    for edit in edits {
        apply_one(key, samples, edit);
    }
}

/// Rango de índices de muestra `[lo, hi]` por eje que cubre la caja de la edición.
fn sample_range(key: ChunkKey, edit: &TerrainEdit) -> Option<([usize; 3], [usize; 3])> {
    let step = key.voxel_size();
    let origin = key.origin_f64();
    let (min, max) = edit.bounds();
    #[allow(clippy::cast_precision_loss)]
    let offset = SAMPLE_OFFSET as f64;
    let to_index = |v: f64, o: f64| (v - o) / step - offset;
    let mut lo = [0_usize; 3];
    let mut hi = [0_usize; 3];
    #[allow(clippy::cast_precision_loss)]
    let top = (SAMPLES_PER_AXIS - 1) as f64;
    for axis in 0..3 {
        let a = to_index(min[axis], origin[axis]).floor().max(0.0);
        let b = to_index(max[axis], origin[axis]).ceil().min(top);
        if a > b {
            return None;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // en [0, top]
        {
            lo[axis] = a as usize;
            hi[axis] = b as usize;
        }
    }
    Some((lo, hi))
}

fn sample_pos(key: ChunkKey, x: usize, y: usize, z: usize) -> DVec3 {
    key.origin_f64() + omega_core::voxel::sample_offset(x, y, z) * key.voxel_size()
}

#[allow(clippy::cast_possible_truncation)] // densidad f64 -> f32 del contrato
fn apply_one(key: ChunkKey, samples: &mut ChunkSamples, edit: &TerrainEdit) {
    let Some((lo, hi)) = sample_range(key, edit) else {
        return;
    };
    let k = edit.strength();
    if k <= 0.0 {
        return;
    }
    // El suavizado lee una copia para no depender del orden de recorrido.
    let snapshot = matches!(edit.op, EditOp::Smooth).then(|| samples.clone());
    let radius = edit.radius();
    for z in lo[2]..=hi[2] {
        for y in lo[1]..=hi[1] {
            for x in lo[0]..=hi[0] {
                let p = sample_pos(key, x, y, z);
                let s = edit.sdf(p);
                if s > 0.0 {
                    continue;
                }
                let old = samples.get(x, y, z);
                let d = f64::from(old.density);
                let new = match edit.op {
                    EditOp::Dig | EditOp::Add { .. } => combine(edit.op, k, s, old),
                    EditOp::Smooth => {
                        let Some(src) = &snapshot else { continue };
                        let avg = neighbour_average(src, x, y, z);
                        // Más fuerte en el centro, nada en el borde de la forma.
                        let falloff = (-s / radius).clamp(0.0, 1.0);
                        VoxelSample {
                            density: (d + (avg - d) * k * falloff) as f32,
                            material: old.material,
                        }
                    }
                };
                samples.set(x, y, z, new);
            }
        }
    }
}

/// Excavar o añadir sobre una muestra con distancia con signo `s` (dentro: `s <= 0`).
#[allow(clippy::cast_possible_truncation)] // densidad f64 -> f32 del contrato
fn combine(op: EditOp, k: f64, s: f64, old: VoxelSample) -> VoxelSample {
    let d = f64::from(old.density);
    match op {
        EditOp::Dig => VoxelSample {
            density: (d + (d.min(s) - d) * k) as f32,
            material: old.material,
        },
        EditOp::Add { material } => {
            let density = d + (d.max(-s) - d) * k;
            // El material nuevo solo donde la edición vuelve sólido lo que no era.
            let material = if density > 0.0 && d <= 0.0 {
                material
            } else {
                old.material
            };
            VoxelSample {
                density: density as f32,
                material,
            }
        }
        EditOp::Smooth => old,
    }
}

/// Aplica `edits` a una muestra suelta en `p` (raycast, consultas). El suavizado necesita
/// vecinos y aquí se ignora.
#[must_use]
pub fn edit_sample(p: DVec3, mut sample: VoxelSample, edits: &[&TerrainEdit]) -> VoxelSample {
    for edit in edits {
        let k = edit.strength();
        let s = edit.sdf(p);
        if k > 0.0 && s <= 0.0 {
            sample = combine(edit.op, k, s, sample);
        }
    }
    sample
}

/// Media de la muestra y sus 6 vecinas (las de fuera del chunk se sustituyen por ella).
fn neighbour_average(src: &ChunkSamples, x: usize, y: usize, z: usize) -> f64 {
    let center = f64::from(src.get(x, y, z).density);
    let mut sum = center;
    let n = SAMPLES_PER_AXIS - 1;
    let mut add = |cond: bool, xx: usize, yy: usize, zz: usize| {
        sum += if cond {
            f64::from(src.get(xx, yy, zz).density)
        } else {
            center
        };
    };
    add(x > 0, x.saturating_sub(1), y, z);
    add(x < n, x + 1, y, z);
    add(y > 0, x, y.saturating_sub(1), z);
    add(y < n, x, y + 1, z);
    add(z > 0, x, y, z.saturating_sub(1));
    add(z < n, x, y, z + 1);
    sum / 7.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use omega_core::voxel::DensityField;

    /// Suelo plano en y = 0: densidad = -y (metros bajo la superficie).
    struct Flat;
    impl DensityField for Flat {
        #[allow(clippy::cast_possible_truncation)]
        fn sample(&self, p: DVec3) -> VoxelSample {
            VoxelSample {
                density: -p.y as f32,
                material: 1,
            }
        }
    }

    fn dig(center: [f64; 3], radius: f64) -> TerrainEdit {
        TerrainEdit {
            op: EditOp::Dig,
            shape: BrushShape::Sphere,
            center,
            radius,
            strength: 1.0,
        }
    }

    fn chunk_with(key: ChunkKey, log: &EditLog) -> ChunkSamples {
        let mut s = ChunkSamples::new();
        Flat.sample_chunk(key, &mut s);
        apply_edits(key, &mut s, &log.affecting(key));
        s
    }

    fn density_at(key: ChunkKey, s: &ChunkSamples, p: [f64; 3]) -> f32 {
        let step = key.voxel_size();
        let o = key.origin_f64();
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let i = |axis: usize| ((p[axis] - o[axis]) / step - SAMPLE_OFFSET as f64) as usize;
        s.get(i(0), i(1), i(2)).density
    }

    #[test]
    fn sdf_shapes() {
        let mut e = dig([0.0, 0.0, 0.0], 2.0);
        assert!((e.sdf(DVec3::new(3.0, 0.0, 0.0)) - 1.0).abs() < 1e-12);
        assert!((e.sdf(DVec3::ZERO) + 2.0).abs() < 1e-12);
        e.shape = BrushShape::Box;
        assert!((e.sdf(DVec3::new(3.0, 1.0, 0.0)) - 1.0).abs() < 1e-12);
        assert!((e.sdf(DVec3::new(1.0, 0.0, 0.0)) + 1.0).abs() < 1e-12);
    }

    #[test]
    fn dig_makes_air_and_add_makes_solid_with_material() {
        let key = ChunkKey::new(0, I64Vec3::new(0, -1, 0));
        let mut log = EditLog::new();
        log.push(dig([10.0, -3.0, 10.0], 2.5));
        let s = chunk_with(key, &log);
        assert!(
            density_at(key, &s, [10.0, -3.0, 10.0]) < 0.0,
            "centro excavado"
        );
        assert!(
            density_at(key, &s, [20.0, -3.0, 20.0]) > 0.0,
            "lejos intacto"
        );

        let key = ChunkKey::new(0, I64Vec3::new(0, 0, 0));
        let mut log = EditLog::new();
        log.push(TerrainEdit {
            op: EditOp::Add { material: 7 },
            ..dig([10.0, 4.0, 10.0], 2.0)
        });
        let s = chunk_with(key, &log);
        assert!(
            density_at(key, &s, [10.0, 4.0, 10.0]) > 0.0,
            "bola sólida en el aire"
        );
        // Material nuevo en la bola (origen del chunk en 0: índice = metros + 1).
        assert_eq!(s.get(11, 5, 11).material, 7);
    }

    #[test]
    fn strength_zero_changes_nothing_and_order_matters() {
        let key = ChunkKey::new(0, I64Vec3::new(0, -1, 0));
        let mut weak = dig([8.0, -2.0, 8.0], 3.0);
        weak.strength = 0.0;
        let mut log = EditLog::new();
        log.push(weak);
        let mut base = ChunkSamples::new();
        Flat.sample_chunk(key, &mut base);
        assert_eq!(chunk_with(key, &log), base);

        // Excavar y luego rellenar != rellenar y luego excavar.
        let fill = TerrainEdit {
            op: EditOp::Add { material: 2 },
            ..dig([8.0, -2.0, 8.0], 3.0)
        };
        let a = EditLog::from_edits(vec![dig([8.0, -2.0, 8.0], 3.0), fill]);
        let b = EditLog::from_edits(vec![fill, dig([8.0, -2.0, 8.0], 3.0)]);
        assert!(density_at(key, &chunk_with(key, &a), [8.0, -2.0, 8.0]) > 0.0);
        assert!(density_at(key, &chunk_with(key, &b), [8.0, -2.0, 8.0]) < 0.0);
    }

    #[test]
    fn index_finds_only_overlapping_edits_at_any_lod() {
        let mut log = EditLog::new();
        log.push(dig([10.0, -3.0, 10.0], 2.0));
        log.push(dig([5000.0, 0.0, 5000.0], 2.0));
        let near = ChunkKey::new(0, I64Vec3::new(0, -1, 0));
        let far = ChunkKey::new(0, I64Vec3::new(-5, 0, -5));
        assert_eq!(log.affecting(near).len(), 1);
        assert_eq!(log.affecting(far).len(), 0);
        // Un chunk grueso que contiene ambos los ve en orden.
        let coarse = ChunkKey::new(8, I64Vec3::new(0, -1, 0));
        let got = log.affecting(coarse);
        assert_eq!(got.len(), 2);
        assert!((got[0].center[0] - 10.0).abs() < 1e-12);
    }

    #[test]
    fn truncate_and_rebuild_index() {
        let mut log = EditLog::new();
        log.push(dig([10.0, -3.0, 10.0], 2.0));
        log.push(dig([12.0, -3.0, 10.0], 2.0));
        let key = ChunkKey::new(0, I64Vec3::new(0, -1, 0));
        assert_eq!(log.affecting(key).len(), 2);
        log.truncate(1);
        assert_eq!(log.affecting(key).len(), 1);
        let rebuilt = EditLog::from_edits(log.edits().to_vec());
        assert_eq!(rebuilt.affecting(key).len(), 1);
    }

    #[test]
    fn point_sample_matches_chunk_sample() {
        let key = ChunkKey::new(0, I64Vec3::new(0, -1, 0));
        let log = EditLog::from_edits(vec![dig([10.0, -3.0, 10.0], 2.5)]);
        let s = chunk_with(key, &log);
        let p = DVec3::new(10.0, -3.0, 10.0);
        let point = edit_sample(p, Flat.sample(p), &log.affecting_point(p));
        assert!((point.density - density_at(key, &s, [10.0, -3.0, 10.0])).abs() < 1e-6);
    }

    #[test]
    fn rejects_non_finite_edits() {
        let mut log = EditLog::new();
        assert!(!log.push(dig([f64::NAN, 0.0, 0.0], 1.0)));
        assert!(log.is_empty());
    }

    #[test]
    fn smooth_reduces_roughness() {
        let key = ChunkKey::new(0, I64Vec3::new(0, -1, 0));
        // Superficie con un escalón: excavar una caja y suavizar alrededor.
        let mut boxed = dig([16.0, -2.0, 16.0], 3.0);
        boxed.shape = BrushShape::Box;
        let smooth = TerrainEdit {
            op: EditOp::Smooth,
            ..dig([16.0, -2.0, 16.0], 6.0)
        };
        let rough = chunk_with(key, &EditLog::from_edits(vec![boxed]));
        let soft = chunk_with(key, &EditLog::from_edits(vec![boxed, smooth]));
        let edge = |s: &ChunkSamples| {
            (density_at(key, s, [19.0, -2.0, 16.0]) - density_at(key, s, [20.0, -2.0, 16.0])).abs()
        };
        assert!(edge(&soft) < edge(&rough));
    }
}
