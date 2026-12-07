//! Persistencia del layout del editor en RON (`editor_layout.ron`).
//!
//! El archivo lleva un campo `version`. Si falta el archivo se usan los workspaces por
//! defecto sin avisar; si está corrupto, tiene otra versión o un árbol inválido, se usan
//! los de defecto y se devuelve un aviso. Nunca hace panic.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::workspace::{WorkspaceError, Workspaces};

/// Nombre de archivo por defecto del layout.
pub const LAYOUT_FILE_NAME: &str = "editor_layout.ron";

/// Versión actual del formato del archivo.
pub const LAYOUT_VERSION: u32 = 1;

/// Errores de persistencia del layout.
#[derive(Debug, Error)]
pub enum LayoutError {
    #[error("no se pudo leer {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("no se pudo escribir {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("error serializando el layout: {0}")]
    Serialize(#[from] ron::Error),
    #[error("layout corrupto: {0}")]
    Parse(#[from] ron::error::SpannedError),
    #[error("versión de layout {found} no soportada (se espera {expected})")]
    UnsupportedVersion { found: u32, expected: u32 },
    #[error("layout inválido: {0}")]
    Invalid(#[from] WorkspaceError),
}

/// Contenido del archivo.
#[derive(Debug, Serialize, Deserialize)]
struct LayoutFile {
    version: u32,
    workspaces: Workspaces,
}

/// Solo la versión (el resto de campos se ignora), para dar un error claro si el
/// formato cambió.
#[derive(Debug, Deserialize)]
#[serde(rename = "LayoutFile")]
struct VersionProbe {
    version: u32,
}

/// Serializa los workspaces a texto RON (con `version`).
///
/// # Errors
/// [`LayoutError::Serialize`].
pub fn to_ron_string(workspaces: &Workspaces) -> Result<String, LayoutError> {
    omega_core::profile_function!();
    let file = LayoutFile {
        version: LAYOUT_VERSION,
        workspaces: workspaces.clone(),
    };
    let config = ron::ser::PrettyConfig::new()
        .depth_limit(64)
        .struct_names(true);
    Ok(ron::ser::to_string_pretty(&file, config)?)
}

/// Lee los workspaces desde texto RON, comprobando versión y validez.
///
/// # Errors
/// [`LayoutError::Parse`], [`LayoutError::UnsupportedVersion`] o [`LayoutError::Invalid`].
pub fn from_ron_str(text: &str) -> Result<Workspaces, LayoutError> {
    omega_core::profile_function!();
    let file: LayoutFile = match ron::from_str(text) {
        Ok(file) => file,
        Err(err) => {
            // Si el formato no encaja pero la versión es otra, ese es el error útil.
            if let Ok(probe) = ron::from_str::<VersionProbe>(text)
                && probe.version != LAYOUT_VERSION
            {
                return Err(LayoutError::UnsupportedVersion {
                    found: probe.version,
                    expected: LAYOUT_VERSION,
                });
            }
            return Err(err.into());
        }
    };
    if file.version != LAYOUT_VERSION {
        return Err(LayoutError::UnsupportedVersion {
            found: file.version,
            expected: LAYOUT_VERSION,
        });
    }
    let mut workspaces = file.workspaces;
    workspaces.repair_id_gen();
    workspaces.validate()?;
    Ok(workspaces)
}

/// Guarda el layout en `path` (escribe a un temporal y renombra, para no dejar el
/// archivo a medias si se corta).
///
/// # Errors
/// [`LayoutError::Serialize`] o [`LayoutError::Write`].
pub fn save(path: &Path, workspaces: &Workspaces) -> Result<(), LayoutError> {
    omega_core::profile_function!();
    let text = to_ron_string(workspaces)?;
    let tmp = path.with_extension("ron.tmp");
    let write_err = |source| LayoutError::Write {
        path: path.to_path_buf(),
        source,
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(write_err)?;
    }
    fs::write(&tmp, text).map_err(write_err)?;
    fs::rename(&tmp, path).map_err(write_err)?;
    tracing::debug!(path = %path.display(), "layout guardado");
    Ok(())
}

/// Carga el layout de `path`.
///
/// # Errors
/// [`LayoutError::Read`] (incluido archivo inexistente) o los de [`from_ron_str`].
pub fn load(path: &Path) -> Result<Workspaces, LayoutError> {
    omega_core::profile_function!();
    let text = fs::read_to_string(path).map_err(|source| LayoutError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    from_ron_str(&text)
}

/// Carga el layout o, si no se puede, devuelve los workspaces por defecto.
///
/// - Archivo inexistente: defecto, sin aviso.
/// - Archivo corrupto / versión distinta / inválido / error de lectura: defecto + aviso.
#[must_use]
pub fn load_or_default(path: &Path) -> (Workspaces, Option<String>) {
    match load(path) {
        Ok(ws) => (ws, None),
        Err(LayoutError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            (Workspaces::defaults(), None)
        }
        Err(err) => {
            let warning = format!("{err}; se usa el layout por defecto");
            tracing::warn!("{warning}");
            (Workspaces::defaults(), Some(warning))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::area::{EditorType, SplitAxis};

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("omega_editor_test_{}", std::process::id()))
            .join(name)
    }

    fn modified() -> Workspaces {
        let mut ws = Workspaces::defaults();
        ws.duplicate(2).unwrap();
        ws.rename(3, "Mi terreno").unwrap();
        let first = ws.active().unwrap().root.leaves()[0].0;
        let new = ws.split_area(first, SplitAxis::TopBottom).unwrap();
        ws.set_editor(new, EditorType::Map2d).unwrap();
        ws.move_left(3).unwrap();
        ws
    }

    #[test]
    fn string_round_trip() {
        let ws = modified();
        let text = to_ron_string(&ws).unwrap();
        assert!(text.contains("version: 1"));
        assert_eq!(from_ron_str(&text).unwrap(), ws);
    }

    #[test]
    fn file_round_trip() {
        let path = temp_path("roundtrip/editor_layout.ron");
        let ws = modified();
        save(&path, &ws).unwrap();
        let (loaded, warning) = load_or_default(&path);
        assert_eq!(warning, None);
        assert_eq!(loaded, ws);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn missing_file_gives_defaults_silently() {
        let (ws, warning) = load_or_default(&temp_path("does_not_exist.ron"));
        assert_eq!(ws, Workspaces::defaults());
        assert_eq!(warning, None);
    }

    #[test]
    fn corrupt_file_gives_defaults_and_warning() {
        let path = temp_path("corrupt/editor_layout.ron");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for garbage in [
            "esto no es ron {{{",
            "",
            "LayoutFile(version: 1, workspaces: Workspaces(list: [], active: 0, ids: AreaIdGen(next: 0)))",
            "LayoutFile(version: 1)",
        ] {
            fs::write(&path, garbage).unwrap();
            let (ws, warning) = load_or_default(&path);
            assert_eq!(ws, Workspaces::defaults());
            assert!(warning.is_some(), "debería avisar con {garbage:?}");
        }
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn other_version_is_rejected() {
        let text = to_ron_string(&Workspaces::defaults())
            .unwrap()
            .replace("version: 1", "version: 99");
        assert!(matches!(
            from_ron_str(&text),
            Err(LayoutError::UnsupportedVersion {
                found: 99,
                expected: 1
            })
        ));
    }

    #[test]
    fn duplicate_ids_in_file_rejected() {
        let ws = Workspaces::defaults();
        let text = to_ron_string(&ws).unwrap();
        // Forzar el id 1 en lugar del 0: queda duplicado.
        let broken = text.replacen("id: AreaId(0)", "id: AreaId(1)", 1);
        assert_ne!(broken, text);
        assert!(matches!(
            from_ron_str(&broken),
            Err(LayoutError::Invalid(_))
        ));
    }

    #[test]
    fn id_gen_repaired_on_load() {
        let ws = Workspaces::defaults();
        let text = to_ron_string(&ws).unwrap();
        let next = ws.id_gen().peek();
        let broken = text.replace(&format!("next: {next}"), "next: 0");
        assert_ne!(broken, text);
        let loaded = from_ron_str(&broken).unwrap();
        assert_eq!(loaded.id_gen().peek(), next);
    }
}
