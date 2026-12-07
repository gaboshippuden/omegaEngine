//! Guardado del mundo (spec §7.11): semilla + generador + deltas.
//!
//! Formato `.oef` (omegaEngine file):
//!
//! ```text
//! [4]  magia "OMWS"
//! [4]  versión del formato (u32 LE)
//! [..] lz4 (tamaño antepuesto) de bincode(WorldSaveV1)
//! ```
//!
//! El grafo de generación se guarda completo como texto RON: el mundo se reproduce igual
//! aunque cambie el grafo por defecto del motor, y un cambio de esquema del grafo se migra
//! como texto. Un archivo corrupto, demasiado grande o de una versión desconocida da un
//! [`SaveError`]; nunca un panic.

use std::io::Write;
use std::path::Path;

use omega_terrain::TerrainEdit;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Extensión de los saves de mundo.
pub const SAVE_EXTENSION: &str = "oef";
/// Primeros bytes de un save.
pub const MAGIC: [u8; 4] = *b"OMWS";
/// Versión actual del formato.
pub const FORMAT_VERSION: u32 = 1;
/// Tamaño máximo descomprimido aceptado (evita reservar memoria absurda con un archivo
/// corrupto o malicioso).
pub const MAX_PAYLOAD: usize = 256 * 1024 * 1024;

/// Contenido de un mundo guardado.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldSave {
    pub seed: u64,
    /// Grafo de densidad en RON (`omega_procgen::DensityGraph`).
    pub graph_ron: String,
    /// Ediciones de terreno en orden.
    pub edits: Vec<TerrainEdit>,
    /// Versión del motor que escribió el save (informativa).
    pub engine_version: String,
}

/// Errores de guardado y carga.
#[derive(Debug, Error)]
pub enum SaveError {
    #[error("no es un mundo de omegaEngine (cabecera incorrecta)")]
    BadMagic,
    #[error("versión de formato {0} no soportada (este motor lee hasta la {FORMAT_VERSION})")]
    UnsupportedVersion(u32),
    #[error("el mundo es demasiado grande ({0} bytes descomprimidos)")]
    TooLarge(usize),
    #[error("datos comprimidos dañados: {0}")]
    Compression(String),
    #[error("datos del mundo dañados: {0}")]
    Encoding(String),
    #[error("el mundo contiene ediciones con valores no válidos")]
    InvalidEdit,
    #[error("error de E/S: {0}")]
    Io(#[from] std::io::Error),
}

/// Esquema de la versión 1 (lo que va dentro del lz4).
#[derive(Serialize, Deserialize)]
struct WorldSaveV1 {
    engine_version: String,
    seed: u64,
    graph_ron: String,
    edits: Vec<TerrainEdit>,
}

fn bincode_config() -> bincode::config::Configuration {
    bincode::config::standard()
}

/// Codifica un mundo a bytes.
///
/// # Errors
/// [`SaveError::Encoding`] si bincode falla, [`SaveError::TooLarge`] si excede
/// [`MAX_PAYLOAD`].
pub fn encode(save: &WorldSave) -> Result<Vec<u8>, SaveError> {
    let v1 = WorldSaveV1 {
        engine_version: save.engine_version.clone(),
        seed: save.seed,
        graph_ron: save.graph_ron.clone(),
        edits: save.edits.clone(),
    };
    let payload = bincode::serde::encode_to_vec(&v1, bincode_config())
        .map_err(|e| SaveError::Encoding(e.to_string()))?;
    if payload.len() > MAX_PAYLOAD {
        return Err(SaveError::TooLarge(payload.len()));
    }
    let compressed = lz4_flex::compress_prepend_size(&payload);
    let mut out = Vec::with_capacity(8 + compressed.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&compressed);
    Ok(out)
}

/// Decodifica un mundo (con migraciones de versiones anteriores cuando existan).
///
/// # Errors
/// Ver [`SaveError`].
pub fn decode(bytes: &[u8]) -> Result<WorldSave, SaveError> {
    let (magic, rest) = bytes.split_at_checked(4).ok_or(SaveError::BadMagic)?;
    if magic != MAGIC {
        return Err(SaveError::BadMagic);
    }
    let (version, body) = rest.split_at_checked(4).ok_or(SaveError::BadMagic)?;
    let mut v = [0_u8; 4];
    v.copy_from_slice(version);
    let version = u32::from_le_bytes(v);
    match version {
        1 => decode_v1(body),
        other => Err(SaveError::UnsupportedVersion(other)),
    }
}

fn decode_v1(body: &[u8]) -> Result<WorldSave, SaveError> {
    // El tamaño descomprimido va antepuesto (u32 LE): comprobarlo antes de reservar.
    let (size, _) = body
        .split_at_checked(4)
        .ok_or_else(|| SaveError::Compression("faltan datos".into()))?;
    let mut s = [0_u8; 4];
    s.copy_from_slice(size);
    let size = usize::try_from(u32::from_le_bytes(s)).unwrap_or(usize::MAX);
    if size > MAX_PAYLOAD {
        return Err(SaveError::TooLarge(size));
    }
    let payload = lz4_flex::decompress_size_prepended(body)
        .map_err(|e| SaveError::Compression(e.to_string()))?;
    let (v1, used): (WorldSaveV1, usize) =
        bincode::serde::decode_from_slice(&payload, bincode_config())
            .map_err(|e| SaveError::Encoding(e.to_string()))?;
    if used != payload.len() {
        return Err(SaveError::Encoding("sobran bytes al final".into()));
    }
    if !v1.edits.iter().all(TerrainEdit::is_finite) {
        return Err(SaveError::InvalidEdit);
    }
    Ok(WorldSave {
        seed: v1.seed,
        graph_ron: v1.graph_ron,
        edits: v1.edits,
        engine_version: v1.engine_version,
    })
}

/// Guarda en `path` de forma atómica (escribe un temporal y lo renombra).
///
/// # Errors
/// Ver [`SaveError`].
pub fn save_to(path: &Path, save: &WorldSave) -> Result<(), SaveError> {
    let bytes = encode(save)?;
    let tmp = path.with_extension(format!("{SAVE_EXTENSION}.tmp"));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Carga desde `path`.
///
/// # Errors
/// Ver [`SaveError`].
pub fn load_from(path: &Path) -> Result<WorldSave, SaveError> {
    let bytes = std::fs::read(path)?;
    decode(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use omega_terrain::{BrushShape, EditOp};

    fn sample() -> WorldSave {
        WorldSave {
            seed: 13_478_418_381_427_711_195,
            graph_ron: "(nodes: [], output: 0)".into(),
            edits: vec![
                TerrainEdit {
                    op: EditOp::Dig,
                    shape: BrushShape::Sphere,
                    center: [10.5, -3.25, 7.0],
                    radius: 4.0,
                    strength: 1.0,
                },
                TerrainEdit {
                    op: EditOp::Add { material: 3 },
                    shape: BrushShape::Box,
                    center: [-31_250.0, 12.0, 31_250.0],
                    radius: 2.5,
                    strength: 0.4,
                },
            ],
            engine_version: "0.1.0".into(),
        }
    }

    #[test]
    fn roundtrip_is_exact() {
        let s = sample();
        let bytes = encode(&s).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(&bytes[..4], b"OMWS");
        let back = decode(&bytes).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(back, s);
    }

    #[test]
    fn rejects_bad_magic_version_and_garbage() {
        let mut bytes = encode(&sample()).unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(decode(b"xx"), Err(SaveError::BadMagic)));
        assert!(matches!(
            decode(b"NOPE\x01\0\0\0"),
            Err(SaveError::BadMagic)
        ));
        let mut future = bytes.clone();
        future[4] = 99;
        assert!(matches!(
            decode(&future),
            Err(SaveError::UnsupportedVersion(99))
        ));
        // Datos dañados en el cuerpo: error, nunca panic.
        let last = bytes.len() - 1;
        bytes.truncate(last - 3);
        assert!(decode(&bytes).is_err());
        assert!(decode(b"OMWS\x01\0\0\0").is_err());
    }

    #[test]
    fn rejects_huge_declared_size() {
        let mut bytes = b"OMWS\x01\0\0\0".to_vec();
        bytes.extend_from_slice(&u32::MAX.to_le_bytes());
        bytes.extend_from_slice(&[0; 16]);
        assert!(matches!(decode(&bytes), Err(SaveError::TooLarge(_))));
    }

    #[test]
    fn save_and_load_file() {
        let path = std::env::temp_dir().join(format!(
            "omega_save_test_{}.{SAVE_EXTENSION}",
            std::process::id()
        ));
        let s = sample();
        save_to(&path, &s).unwrap_or_else(|e| panic!("{e}"));
        let back = load_from(&path).unwrap_or_else(|e| panic!("{e}"));
        let _ = std::fs::remove_file(&path);
        assert_eq!(back, s);
    }
}
