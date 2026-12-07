//! Coordenadas de mundo de gran escala y origen flotante (spec §7.1).
//!
//! Una posición de mundo es un sector entero (`i64` por eje, de [`SECTOR_SIZE`] metros) más un
//! desplazamiento local `f32` dentro del sector, siempre normalizado a `[0, SECTOR_SIZE)`.
//! Así la precisión es la misma (~0,06 mm) en cualquier punto del mundo.
//!
//! El render y la física trabajan en `f32` relativo al sector de un [`FloatingOrigin`]
//! (normalmente el de la cámara); al cruzar de sector se re-basa con [`FloatingOrigin::rebase`].

use glam::{DVec3, I64Vec3, Vec3};

/// Lado de un sector en metros.
pub const SECTOR_SIZE: f32 = 1024.0;

const SECTOR_SIZE_F64: f64 = 1024.0;

/// Posición absoluta en el mundo: sector entero + desplazamiento local normalizado.
///
/// Invariante (si se construye con [`WorldPos::new`] o se modifica con sus métodos):
/// cada componente de `local` está en `[0, SECTOR_SIZE)`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WorldPos {
    pub sector: I64Vec3,
    pub local: Vec3,
}

/// Normaliza un eje expresado como `sector + local` (local en f64, en metros).
/// Devuelve el sector corregido y el local en `[0, SECTOR_SIZE)`.
#[allow(
    clippy::cast_possible_truncation,
    reason = "floor() de un valor acotado; i64 satura en valores absurdos"
)]
fn normalize_axis(sector: i64, local: f64) -> (i64, f32) {
    if !local.is_finite() {
        return (sector, 0.0);
    }
    let shift = (local / SECTOR_SIZE_F64).floor();
    let mut sector = sector.saturating_add(shift as i64);
    // Exacto en f64: `shift * SECTOR_SIZE` es múltiplo de una potencia de dos cercano a `local`.
    let rest = local - shift * SECTOR_SIZE_F64;
    let mut out = rest as f32;
    // Redondeo f64 -> f32 (o error de floor) puede dejar el valor justo en el borde.
    if out >= SECTOR_SIZE {
        out -= SECTOR_SIZE;
        sector = sector.saturating_add(1);
        if out >= SECTOR_SIZE || out < 0.0 {
            out = 0.0;
        }
    } else if out < 0.0 {
        let wrapped = out + SECTOR_SIZE;
        if wrapped >= SECTOR_SIZE {
            // Negativo minúsculo: es el borde inferior del sector actual.
            out = 0.0;
        } else {
            out = wrapped;
            sector = sector.saturating_sub(1);
        }
    }
    (sector, out)
}

#[allow(
    clippy::cast_precision_loss,
    reason = "sectores > 2^53 no son alcanzables en la práctica"
)]
fn sector_to_f64(sector: i64) -> f64 {
    sector as f64
}

impl WorldPos {
    /// Construye una posición normalizada: `local` puede estar fuera del sector (incluso
    /// negativo); se traslada al sector que corresponde.
    ///
    /// Componentes no finitas (`NaN`, `inf`) de `local` se tratan como `0`.
    #[must_use]
    pub fn new(sector: I64Vec3, local: Vec3) -> Self {
        Self::from_parts_f64(sector, local.as_dvec3())
    }

    fn from_parts_f64(sector: I64Vec3, local: DVec3) -> Self {
        let (sx, lx) = normalize_axis(sector.x, local.x);
        let (sy, ly) = normalize_axis(sector.y, local.y);
        let (sz, lz) = normalize_axis(sector.z, local.z);
        Self {
            sector: I64Vec3::new(sx, sy, sz),
            local: Vec3::new(lx, ly, lz),
        }
    }

    /// Vuelve a normalizar (útil si se editaron los campos a mano).
    #[must_use]
    pub fn normalized(self) -> Self {
        Self::new(self.sector, self.local)
    }

    /// Posición desde coordenadas absolutas en metros (`f64`).
    #[must_use]
    pub fn from_f64(pos: DVec3) -> Self {
        Self::from_parts_f64(I64Vec3::ZERO, pos)
    }

    /// Coordenadas absolutas en metros (`f64`). Exacto mientras `|sector| < 2^43`.
    #[must_use]
    pub fn to_f64(&self) -> DVec3 {
        DVec3::new(
            sector_to_f64(self.sector.x),
            sector_to_f64(self.sector.y),
            sector_to_f64(self.sector.z),
        ) * SECTOR_SIZE_F64
            + self.local.as_dvec3()
    }

    /// `self - other` en metros (`f64`), sin pasar por coordenadas absolutas: la precisión
    /// solo depende de la distancia entre ambas, no de lo lejos que estén del origen.
    #[must_use]
    pub fn delta_f64(&self, other: &Self) -> DVec3 {
        let ds = self.sector.saturating_sub(other.sector);
        DVec3::new(
            sector_to_f64(ds.x),
            sector_to_f64(ds.y),
            sector_to_f64(ds.z),
        ) * SECTOR_SIZE_F64
            + (self.local.as_dvec3() - other.local.as_dvec3())
    }

    /// Posición en `f32` relativa al origen del sector `sector` (lo que usa el render).
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        reason = "pensado para posiciones cercanas al sector dado"
    )]
    pub fn relative_to(&self, sector: I64Vec3) -> Vec3 {
        let origin = Self {
            sector,
            local: Vec3::ZERO,
        };
        self.delta_f64(&origin).as_vec3()
    }

    /// Desplaza la posición `delta` metros y renormaliza.
    pub fn translate(&mut self, delta: Vec3) {
        *self = Self::from_parts_f64(self.sector, self.local.as_dvec3() + delta.as_dvec3());
    }

    /// Copia desplazada `delta` metros.
    #[must_use]
    pub fn translated(mut self, delta: Vec3) -> Self {
        self.translate(delta);
        self
    }
}

/// Origen flotante: sector respecto al que se expresan las posiciones de render/física.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FloatingOrigin {
    pub sector: I64Vec3,
}

impl FloatingOrigin {
    #[must_use]
    pub fn new(sector: I64Vec3) -> Self {
        Self { sector }
    }

    /// Posición de render (`f32`, relativa al origen) de una posición de mundo.
    #[must_use]
    pub fn to_render(&self, pos: &WorldPos) -> Vec3 {
        pos.relative_to(self.sector)
    }

    /// Posición de mundo a partir de una posición de render.
    #[must_use]
    pub fn to_world(&self, render: Vec3) -> WorldPos {
        WorldPos::new(self.sector, render)
    }

    /// Si la cámara salió del sector del origen, mueve el origen a su sector y devuelve el
    /// desplazamiento en sectores (`nuevo - viejo`). Las posiciones de render ya calculadas
    /// deben restar [`FloatingOrigin::render_shift`] de ese desplazamiento.
    pub fn rebase(&mut self, camera: &WorldPos) -> Option<I64Vec3> {
        if camera.sector == self.sector {
            return None;
        }
        let shift = camera.sector.saturating_sub(self.sector);
        self.sector = camera.sector;
        Some(shift)
    }

    /// Metros que hay que restar a una posición de render tras un `rebase` de `shift` sectores.
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        reason = "desplazamientos de rebase son de pocos sectores"
    )]
    pub fn render_shift(shift: I64Vec3) -> Vec3 {
        Vec3::new(shift.x as f32, shift.y as f32, shift.z as f32) * SECTOR_SIZE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `SplitMix64` mínimo con semilla fija (determinista).
    struct Rng(u64);

    impl Rng {
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        /// Uniforme en `[-range, range)`.
        #[allow(clippy::cast_precision_loss)]
        fn f64_in(&mut self, range: f64) -> f64 {
            let unit = (self.next_u64() >> 11) as f64 / (1_u64 << 53) as f64;
            (unit * 2.0 - 1.0) * range
        }

        #[allow(clippy::cast_possible_truncation)]
        fn f32_in(&mut self, range: f64) -> f32 {
            self.f64_in(range) as f32
        }

        #[allow(clippy::cast_possible_truncation)]
        fn i64_in(&mut self, range: f64) -> i64 {
            self.f64_in(range) as i64
        }

        fn dvec3(&mut self, range: f64) -> DVec3 {
            DVec3::new(self.f64_in(range), self.f64_in(range), self.f64_in(range))
        }

        fn world(&mut self, sector_range: f64, local_range: f64) -> WorldPos {
            WorldPos::new(
                I64Vec3::new(
                    self.i64_in(sector_range),
                    self.i64_in(sector_range),
                    self.i64_in(sector_range),
                ),
                Vec3::new(
                    self.f32_in(local_range),
                    self.f32_in(local_range),
                    self.f32_in(local_range),
                ),
            )
        }
    }

    fn in_range(p: &WorldPos) -> bool {
        p.local
            .to_array()
            .iter()
            .all(|&v| (0.0..SECTOR_SIZE).contains(&v))
    }

    #[test]
    fn normalization_keeps_local_in_range_and_is_idempotent() {
        let mut rng = Rng(0x0E6A_0001);
        for _ in 0..10_000 {
            let p = rng.world(1e6, 1e5);
            assert!(in_range(&p), "{p:?}");
            assert_eq!(p.normalized(), p);
        }
    }

    #[test]
    fn normalization_preserves_position() {
        let mut rng = Rng(7);
        for _ in 0..10_000 {
            let sector = I64Vec3::new(rng.i64_in(1e4), rng.i64_in(1e4), rng.i64_in(1e4));
            let local = Vec3::new(rng.f32_in(5e3), rng.f32_in(5e3), rng.f32_in(5e3));
            let raw = WorldPos { sector, local };
            let norm = WorldPos::new(sector, local);
            let err = (norm.to_f64() - raw.to_f64()).abs().max_element();
            assert!(err < 1e-3, "error {err} en {raw:?}");
        }
    }

    #[test]
    fn exact_boundaries() {
        let p = WorldPos::new(I64Vec3::ZERO, Vec3::splat(SECTOR_SIZE));
        assert_eq!(p.sector, I64Vec3::ONE);
        assert_eq!(p.local, Vec3::ZERO);

        // Negativo minúsculo: f32 redondearía `-tiny + 1024` a 1024.
        let p = WorldPos::new(I64Vec3::ZERO, Vec3::splat(-1e-9));
        assert!(in_range(&p), "{p:?}");
        assert!(p.to_f64().abs().max_element() < 1e-3);

        let p = WorldPos::new(I64Vec3::ZERO, Vec3::splat(-SECTOR_SIZE));
        assert_eq!(p.sector, I64Vec3::NEG_ONE);
        assert_eq!(p.local, Vec3::ZERO);

        // Justo por debajo de 1024 en f64 redondea a 1024 en f32.
        let p = WorldPos::from_f64(DVec3::splat(1024.0 - 1e-9));
        assert!(in_range(&p), "{p:?}");

        let p = WorldPos::new(I64Vec3::ZERO, Vec3::new(f32::NAN, f32::INFINITY, 1.0));
        assert!(in_range(&p), "{p:?}");
    }

    #[test]
    fn negative_coordinates() {
        let p = WorldPos::from_f64(DVec3::new(-1.0, -1024.5, -2048.0));
        assert_eq!(p.sector, I64Vec3::new(-1, -2, -2));
        assert_eq!(p.local, Vec3::new(1023.0, 1023.5, 0.0));
        assert_eq!(p.to_f64(), DVec3::new(-1.0, -1024.5, -2048.0));

        let mut q = WorldPos::default();
        q.translate(Vec3::new(-0.25, 0.0, 0.0));
        assert_eq!(q.sector, I64Vec3::new(-1, 0, 0));
        assert!((q.local.x - 1023.75).abs() < 1e-4);
    }

    #[test]
    fn f64_roundtrip() {
        let mut rng = Rng(42);
        for _ in 0..10_000 {
            let v = rng.dvec3(1e9);
            let p = WorldPos::from_f64(v);
            assert!(in_range(&p));
            // Error máximo: medio ulp de f32 en [0, 1024) ~ 3e-5 m.
            let err = (p.to_f64() - v).abs().max_element();
            assert!(err < 1e-4, "error {err} en {v:?}");
            assert_eq!(WorldPos::from_f64(p.to_f64()), p);
        }
    }

    #[test]
    fn precision_far_from_origin() {
        let mut rng = Rng(1234);
        for _ in 0..10_000 {
            let base = DVec3::splat(1e7) + rng.dvec3(1e3);
            let offset = rng.dvec3(10.0);
            let a = WorldPos::from_f64(base);
            let b = WorldPos::from_f64(base + offset);
            let delta = b.delta_f64(&a);
            assert!((delta - offset).abs().max_element() < 1e-3, "{delta:?}");

            // Movimiento incremental en f32 lejos del origen.
            let moved = a.translated(offset.as_vec3());
            assert!((moved.delta_f64(&a) - offset).abs().max_element() < 1e-3);

            // Render relativo a un origen en la zona: precisión sub-milimétrica.
            let origin = FloatingOrigin::new(a.sector);
            let r = origin.to_render(&b) - origin.to_render(&a);
            assert!((r.as_dvec3() - offset).abs().max_element() < 1e-3);
        }
    }

    #[test]
    fn rebase_shifts_render_positions_consistently() {
        let mut rng = Rng(99);
        for _ in 0..2_000 {
            let mut origin = FloatingOrigin::new(I64Vec3::new(
                rng.i64_in(1e5),
                rng.i64_in(1e5),
                rng.i64_in(1e5),
            ));
            let obj = origin.to_world(Vec3::new(rng.f32_in(3e3), rng.f32_in(3e3), rng.f32_in(3e3)));
            let before = origin.to_render(&obj);

            let camera =
                origin.to_world(Vec3::new(rng.f32_in(4e3), rng.f32_in(4e3), rng.f32_in(4e3)));
            match origin.rebase(&camera) {
                None => assert_eq!(origin.to_render(&obj), before),
                Some(shift) => {
                    assert_eq!(origin.sector, camera.sector);
                    let after = origin.to_render(&obj);
                    let expected = before - FloatingOrigin::render_shift(shift);
                    assert!((after - expected).abs().max_element() < 1e-3);
                    // La cámara queda dentro del sector del origen.
                    let cam = origin.to_render(&camera);
                    assert!(
                        cam.to_array()
                            .iter()
                            .all(|v| (0.0..SECTOR_SIZE).contains(v))
                    );
                }
            }
            assert_eq!(origin.rebase(&camera), None);
        }
    }

    #[test]
    fn render_world_roundtrip() {
        let origin = FloatingOrigin::new(I64Vec3::new(-3, 7, 1_000_000));
        let p = WorldPos::new(I64Vec3::new(-4, 8, 1_000_000), Vec3::new(10.0, 20.0, 30.0));
        let r = origin.to_render(&p);
        assert_eq!(r, Vec3::new(-1014.0, 1044.0, 30.0));
        assert_eq!(origin.to_world(r), p);
    }
}
