//! Editor estilo Blender: workspaces, áreas, herramientas, undo y play-in-editor.
//!
//! Propiedad de módulos en M1 (para trabajo en paralelo):
//! - `area`, `workspace`, `layout`, `shell`: árbol de áreas, workspaces, persistencia RON, barras.
//! - `viewport`: cámara orbit/fly y render offscreen del Viewport 3D (implementa [`EditorHost`]).
//! - `host`: contrato compartido entre ambos; cambiarlo requiere acuerdo.

pub mod app;
pub mod area;
pub mod history;
pub mod inspector;
pub mod layout;
pub mod map2d;
pub mod node_editor;
pub mod project;
pub mod project_manager;
pub mod scene;
pub mod sculpt;
pub mod seeds;
pub mod shell;
pub mod terrain_view;
pub mod undo;
pub mod viewport;
pub mod workspace;
pub mod world_file;
pub mod worldgen;
pub mod worldgen_ui;

mod host;

pub use host::{AreaId, EditorHost, FrameStats};
