//! Ruido propio, grafos de densidad, biomas y RNG determinista.
//!
//! - [`rng`]: `SplitMix64` y [`rng::derive_seed`] (`xxh3`).
//! - [`noise`]: `OpenSimplex2` 2D/3D, Perlin 3D, Worley 3D, fBm/ridged/billow, domain warping.
//! - [`graph`]: grafo de densidad en RON, validación y [`graph::CompiledGraph`] (implementa
//!   [`omega_core::voxel::DensityField`]).
//! - [`biome`]: biomas por clima con transiciones suaves.
//!
//! Determinismo (spec §3.6): solo `+ - * /`, `floor`, `abs`, `min`/`max`, `clamp` y `sqrt`;
//! nada de FMA, trigonometría ni funciones de la libm; sin estado global ni tiempo.
//!
//! Uso típico:
//!
//! ```
//! use omega_core::voxel::{ChunkKey, ChunkSamples, DensityField};
//! use omega_core::math::I64Vec3;
//! use omega_procgen::graph::DensityGraph;
//!
//! let field = DensityGraph::default_graph()?.compile(1234)?;
//! let mut samples = ChunkSamples::new();
//! field.sample_chunk(ChunkKey::new(0, I64Vec3::ZERO), &mut samples);
//! # Ok::<(), omega_procgen::graph::GraphError>(())
//! ```

// Las fórmulas de ruido usan nombres de una letra (x, y, z, i, j, k...) como en los papers.
#![allow(clippy::many_single_char_names)]

pub mod biome;
pub mod graph;
pub mod noise;
pub mod rng;

pub use graph::{CompiledGraph, DensityGraph, GraphError};
