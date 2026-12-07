//! Chunks de voxels, octree LOD, mallado Transvoxel y ediciones SDF.
//!
//! - [`mesh`]: mallado Transvoxel propio ([`mesh::mesh_chunk`]).
//! - [`lod`]: selección de chunks por octree centrado en un punto ([`lod::select_chunks`]).

pub mod lod;
pub mod mesh;

pub use lod::{LodParams, select_chunks};
pub use mesh::mesh_chunk;
