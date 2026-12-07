//! Biomas por clima (spec §7.4): temperatura y humedad a partir de ruido de baja frecuencia,
//! la temperatura baja con la altitud, y cada bioma ocupa un punto del plano
//! (temperatura, humedad). La selección da pesos suaves (continuos en el espacio) y el
//! material de una muestra se elige con tramado determinista según esos pesos, así que las
//! fronteras entre biomas se mezclan en vez de cortar en seco.

use serde::{Deserialize, Serialize};

use crate::graph::GraphError;
use crate::noise::{FractalParams, OpenSimplex2, fbm};
use crate::rng::{derive_seed, hash_to_unit, hash3};

/// Un bioma: su clima ideal y sus materiales.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Biome {
    pub name: String,
    /// Temperatura ideal (unidades normalizadas, ~`[-1, 1]`).
    pub temperature: f64,
    /// Humedad ideal (~`[-1, 1]`).
    pub humidity: f64,
    /// Material de la capa superficial.
    pub surface: u8,
    /// Material bajo la superficie.
    pub subsurface: u8,
}

/// Conjunto de biomas y parámetros de clima. Va dentro de `MaterialRules` del grafo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BiomeSet {
    /// Semilla relativa del clima.
    pub seed: u32,
    /// Frecuencia (ciclos/m) del ruido de temperatura.
    pub temperature_frequency: f64,
    /// Frecuencia (ciclos/m) del ruido de humedad.
    pub humidity_frequency: f64,
    /// Altura (m) a partir de la cual baja la temperatura.
    pub sea_level: f64,
    /// Temperatura perdida por metro sobre `sea_level`.
    pub lapse_rate: f64,
    /// Anchura de transición en el plano de clima: biomas a menos de
    /// `distancia_mínima + blend` participan en la mezcla.
    pub blend: f64,
    /// Grosor (m) de la capa superficial.
    pub surface_depth: f64,
    /// Profundidad (m) hasta la que llega el subsuelo; más abajo, `rock`.
    pub subsurface_depth: f64,
    /// Material de roca profunda (y paredes de cuevas).
    pub rock: u8,
    pub biomes: Vec<Biome>,
}

impl BiomeSet {
    /// Comprueba parámetros.
    ///
    /// # Errors
    /// [`GraphError::InvalidBiomes`] con el motivo.
    pub fn validate(&self) -> Result<(), GraphError> {
        let bad = |m: &str| Err(GraphError::InvalidBiomes(m.to_owned()));
        if self.biomes.is_empty() {
            return bad("la lista de biomas está vacía");
        }
        for (name, v) in [
            ("temperature_frequency", self.temperature_frequency),
            ("humidity_frequency", self.humidity_frequency),
            ("blend", self.blend),
        ] {
            if !(v.is_finite() && v > 0.0) {
                return bad(&format!("`{name}` debe ser finito y > 0 (es {v})"));
            }
        }
        for (name, v) in [
            ("sea_level", self.sea_level),
            ("lapse_rate", self.lapse_rate),
            ("surface_depth", self.surface_depth),
            ("subsurface_depth", self.subsurface_depth),
        ] {
            if !v.is_finite() {
                return bad(&format!("`{name}` debe ser finito (es {v})"));
            }
        }
        for b in &self.biomes {
            if !(b.temperature.is_finite() && b.humidity.is_finite()) {
                return bad(&format!("clima no finito en el bioma `{}`", b.name));
            }
        }
        Ok(())
    }
}

/// Clima en un punto.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Climate {
    pub temperature: f64,
    pub humidity: f64,
}

const CLIMATE_FRACTAL: FractalParams = FractalParams {
    octaves: 3,
    lacunarity: 2.0,
    gain: 0.5,
};

/// [`BiomeSet`] sembrado y listo para evaluar.
#[derive(Debug, Clone)]
pub struct BiomeSampler {
    set: BiomeSet,
    temperature: OpenSimplex2,
    humidity: OpenSimplex2,
    dither_seed: u64,
}

impl BiomeSampler {
    #[must_use]
    pub fn new(set: &BiomeSet, world_seed: u64) -> Self {
        let rel = i64::from(set.seed);
        Self {
            set: set.clone(),
            temperature: OpenSimplex2::new(derive_seed(world_seed, "procgen.biome.temp", &[rel])),
            humidity: OpenSimplex2::new(derive_seed(world_seed, "procgen.biome.hum", &[rel])),
            dither_seed: derive_seed(world_seed, "procgen.biome.dither", &[rel]),
        }
    }

    #[must_use]
    pub fn set(&self) -> &BiomeSet {
        &self.set
    }

    /// Clima a nivel del mar en la columna `(x, z)` (solo depende de `x`, `z`).
    #[must_use]
    pub fn base_climate(&self, x: f64, z: f64) -> Climate {
        let tf = self.set.temperature_frequency;
        let hf = self.set.humidity_frequency;
        Climate {
            temperature: fbm(CLIMATE_FRACTAL, x * tf, 0.0, z * tf, |a, _, c| {
                self.temperature.noise2(a, c)
            }),
            humidity: fbm(CLIMATE_FRACTAL, x * hf, 0.0, z * hf, |a, _, c| {
                self.humidity.noise2(a, c)
            }),
        }
    }

    /// Aplica la altitud `y` a un clima de columna.
    #[must_use]
    pub fn with_altitude(&self, base: Climate, y: f64) -> Climate {
        let above = (y - self.set.sea_level).max(0.0);
        Climate {
            temperature: base.temperature - above * self.set.lapse_rate,
            humidity: base.humidity,
        }
    }

    /// Clima completo en `p`.
    #[must_use]
    pub fn climate(&self, p: [f64; 3]) -> Climate {
        self.with_altitude(self.base_climate(p[0], p[2]), p[1])
    }

    fn distance(b: &Biome, c: Climate) -> f64 {
        let dt = b.temperature - c.temperature;
        let dh = b.humidity - c.humidity;
        (dt * dt + dh * dh).sqrt()
    }

    fn raw_weight(&self, b: &Biome, c: Climate, dmin: f64) -> f64 {
        let w = (dmin + self.set.blend - Self::distance(b, c)).max(0.0);
        w * w
    }

    fn min_distance(&self, c: Climate) -> f64 {
        self.set
            .biomes
            .iter()
            .map(|b| Self::distance(b, c))
            .fold(f64::INFINITY, f64::min)
    }

    /// Pesos normalizados de cada bioma (mismo orden que `BiomeSet::biomes`, suman 1).
    /// Continuos respecto al clima.
    pub fn weights(&self, c: Climate, out: &mut Vec<f64>) {
        out.clear();
        let dmin = self.min_distance(c);
        out.extend(self.set.biomes.iter().map(|b| self.raw_weight(b, c, dmin)));
        let sum: f64 = out.iter().sum();
        if sum > 0.0 {
            for w in out.iter_mut() {
                *w /= sum;
            }
        }
    }

    /// Índice del bioma en `p` con tramado determinista por voxel según los pesos.
    #[must_use]
    pub fn select(&self, p: [f64; 3], c: Climate) -> usize {
        let dmin = self.min_distance(c);
        let sum: f64 = self
            .set
            .biomes
            .iter()
            .map(|b| self.raw_weight(b, c, dmin))
            .sum();
        // Saturante y determinista; posiciones en metros, lejos de i64::MAX.
        #[allow(clippy::cast_possible_truncation)]
        let cell = (
            p[0].floor() as i64,
            p[1].floor() as i64,
            p[2].floor() as i64,
        );
        let r = hash_to_unit(hash3(self.dither_seed, cell.0, cell.1, cell.2)) * sum;
        let mut acc = 0.0;
        let mut last = 0;
        for (i, b) in self.set.biomes.iter().enumerate() {
            let w = self.raw_weight(b, c, dmin);
            if w > 0.0 {
                last = i;
                acc += w;
                if r < acc {
                    return i;
                }
            }
        }
        last
    }

    /// Material de una muestra sólida con profundidad `depth` (m bajo la superficie) y clima
    /// de columna `base`.
    #[must_use]
    pub fn material(&self, p: [f64; 3], base: Climate, depth: f64) -> u8 {
        if depth > self.set.subsurface_depth {
            return self.set.rock;
        }
        let c = self.with_altitude(base, p[1]);
        let Some(b) = self.set.biomes.get(self.select(p, c)) else {
            return self.set.rock;
        };
        if depth <= self.set.surface_depth {
            b.surface
        } else {
            b.subsurface
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::SplitMix64;

    fn set() -> BiomeSet {
        BiomeSet {
            seed: 1,
            temperature_frequency: 0.001,
            humidity_frequency: 0.0013,
            sea_level: 0.0,
            lapse_rate: 0.004,
            blend: 0.2,
            surface_depth: 1.5,
            subsurface_depth: 5.0,
            rock: 1,
            biomes: vec![
                Biome {
                    name: "hot".into(),
                    temperature: 0.6,
                    humidity: -0.5,
                    surface: 4,
                    subsurface: 4,
                },
                Biome {
                    name: "mild".into(),
                    temperature: 0.0,
                    humidity: 0.2,
                    surface: 2,
                    subsurface: 3,
                },
                Biome {
                    name: "cold".into(),
                    temperature: -0.8,
                    humidity: 0.0,
                    surface: 5,
                    subsurface: 3,
                },
            ],
        }
    }

    #[test]
    fn weights_normalized_and_continuous() {
        let s = BiomeSampler::new(&set(), 3);
        let mut r = SplitMix64::new(1);
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for _ in 0..2_000 {
            let p = [
                r.range_f64(-5e3, 5e3),
                r.range_f64(0.0, 300.0),
                r.range_f64(-5e3, 5e3),
            ];
            s.weights(s.climate(p), &mut a);
            let sum: f64 = a.iter().sum();
            assert!((sum - 1.0).abs() < 1e-9);
            s.weights(s.climate([p[0] + 0.01, p[1], p[2]]), &mut b);
            for (wa, wb) in a.iter().zip(&b) {
                assert!((wa - wb).abs() < 1e-2, "salto de peso {wa} -> {wb}");
            }
        }
    }

    #[test]
    fn altitude_cools() {
        let s = BiomeSampler::new(&set(), 3);
        let low = s.climate([10.0, 0.0, 10.0]);
        let high = s.climate([10.0, 250.0, 10.0]);
        assert!((low.temperature - high.temperature - 1.0).abs() < 1e-9);
        assert!((low.humidity - high.humidity).abs() < 1e-12);
    }

    #[test]
    fn all_biomes_appear_and_transitions_mix() {
        let s = BiomeSampler::new(&set(), 5);
        let mut seen = [false; 3];
        let mut mixed = 0;
        let mut w = Vec::new();
        for i in 0..400 {
            for j in 0..400 {
                let p = [f64::from(i) * 50.0, 0.0, f64::from(j) * 50.0];
                let c = s.climate(p);
                let k = s.select(p, c);
                if let Some(slot) = seen.get_mut(k) {
                    *slot = true;
                }
                s.weights(c, &mut w);
                if w.iter().filter(|x| **x > 0.05).count() > 1 {
                    mixed += 1;
                }
            }
        }
        assert!(seen.iter().all(|x| *x), "{seen:?}");
        assert!(mixed > 0);
    }

    #[test]
    fn material_layers() {
        let s = BiomeSampler::new(&set(), 5);
        let p = [100.0, 0.0, 100.0];
        let base = s.base_climate(p[0], p[2]);
        assert_eq!(s.material(p, base, 100.0), 1);
        let surf = s.material(p, base, 0.5);
        assert!([4, 2, 5].contains(&surf));
        assert_eq!(s.material(p, base, 0.5), surf);
    }

    #[test]
    fn validation() {
        let mut b = set();
        assert!(b.validate().is_ok());
        b.blend = 0.0;
        assert!(b.validate().is_err());
        let mut b = set();
        b.biomes.clear();
        assert!(b.validate().is_err());
    }
}
