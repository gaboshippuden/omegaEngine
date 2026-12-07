//! Chunks de voxels, octree LOD, mallado Transvoxel y ediciones SDF.
//!
//! - [`mesh`]: mallado Transvoxel propio ([`mesh::mesh_chunk`]).
//! - [`edit`]: ediciones SDF ([`edit::EditLog`], [`edit::apply_edits`]).
//! - [`lod`]: selección de chunks por octree centrado en un punto ([`lod::select_chunks`]).

pub mod edit;
pub mod lod;
pub mod mesh;

pub use edit::{BrushShape, EditLog, EditOp, TerrainEdit, apply_edits, edit_sample};
pub use lod::{LodParams, select_chunks};
pub use mesh::mesh_chunk;
