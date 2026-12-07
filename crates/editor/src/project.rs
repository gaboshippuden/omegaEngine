//! Proyectos (spec §7.12, ADR 0008): cada juego es una carpeta independiente del motor.
//!
//! ```text
//! MiJuego/
//!   MiJuego.oeproj      manifiesto RON (este módulo)
//!   editor_layout.ron   layout del editor de este proyecto
//!   scenes/             escenas .oescene
//!   prefabs/            prefabs .oeprefab
//!   worlds/main.oef     mundo inicial (semilla + grafo + ediciones)
//!   worldgen/           grafos de densidad del proyecto
//!   assets/             fuentes (glTF, texturas, audio)
//! ```
//!
//! Todas las rutas que guarda el proyecto son relativas a su carpeta y se resuelven con
//! [`Project::resolve`], que rechaza rutas absolutas o que salgan de la carpeta.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use omega_procgen::graph::DEFAULT_GRAPH_RON;
use omega_world::save::{WorldSave, save_to};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::layout::LAYOUT_FILE_NAME;
use crate::worldgen::DEFAULT_SEED;

/// Extensión del manifiesto de proyecto.
pub const PROJECT_EXTENSION: &str = "oeproj";
/// Versión actual del formato del manifiesto.
pub const PROJECT_FORMAT_VERSION: u32 = 1;
/// Escena inicial de un proyecto nuevo.
pub const DEFAULT_SCENE: &str = "scenes/main.oescene";
/// Mundo inicial de un proyecto nuevo.
pub const DEFAULT_WORLD: &str = "worlds/main.oef";
/// Grafo de densidad inicial de un proyecto nuevo.
pub const DEFAULT_GRAPH: &str = "worldgen/default.ron";
/// Carpetas que crea la plantilla.
pub const TEMPLATE_DIRS: [&str; 5] = ["scenes", "prefabs", "worlds", "worldgen", "assets"];
/// Proyectos recientes que se recuerdan.
pub const MAX_RECENT: usize = 10;

/// Errores de proyecto.
#[derive(Debug, Error)]
pub enum ProjectError {
    #[error("nombre de proyecto no válido: «{0}» (vacío o con caracteres no permitidos)")]
    InvalidName(String),
    #[error("ya existe una carpeta no vacía en {0}")]
    AlreadyExists(PathBuf),
    #[error("no hay ningún .{PROJECT_EXTENSION} en {0}")]
    NotFound(PathBuf),
    #[error("hay varios .{PROJECT_EXTENSION} en {0}; abre uno concreto")]
    Ambiguous(PathBuf),
    #[error("manifiesto dañado en {path}: {reason}")]
    Parse { path: PathBuf, reason: String },
    #[error(
        "versión de proyecto {found} no soportada (este editor lee hasta la {PROJECT_FORMAT_VERSION})"
    )]
    UnsupportedVersion { found: u32 },
    #[error("ruta no válida dentro del proyecto: {0}")]
    InvalidPath(String),
    #[error("no se pudo crear el mundo inicial: {0}")]
    World(String),
    #[error("E/S en {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> ProjectError + '_ {
    move |source| ProjectError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Contenido del `.oeproj`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectManifest {
    pub format_version: u32,
    pub name: String,
    /// Versión del motor que creó o guardó el proyecto por última vez (informativa).
    pub engine_version: String,
    /// Escena que se abre al cargar el proyecto (relativa al proyecto).
    pub startup_scene: String,
}

impl ProjectManifest {
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self {
            format_version: PROJECT_FORMAT_VERSION,
            name: name.to_owned(),
            engine_version: env!("CARGO_PKG_VERSION").to_owned(),
            startup_scene: DEFAULT_SCENE.to_owned(),
        }
    }
}

/// Proyecto abierto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    root: PathBuf,
    manifest_path: PathBuf,
    manifest: ProjectManifest,
}

/// `true` si `name` sirve como nombre de proyecto y de carpeta en cualquier sistema.
#[must_use]
pub fn is_valid_name(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed == name
        && trimmed != "."
        && trimmed != ".."
        && !trimmed.ends_with('.')
        && trimmed.len() <= 64
        && !trimmed.chars().any(|c| {
            c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
}

impl Project {
    /// Crea `parent/name/` desde la plantilla y lo abre.
    ///
    /// # Errors
    /// Nombre no válido, carpeta existente no vacía o fallo de E/S.
    pub fn create(parent: &Path, name: &str) -> Result<Self, ProjectError> {
        if !is_valid_name(name) {
            return Err(ProjectError::InvalidName(name.to_owned()));
        }
        let root = parent.join(name);
        if root.exists() {
            let mut entries = fs::read_dir(&root).map_err(io_err(&root))?;
            if entries.next().is_some() {
                return Err(ProjectError::AlreadyExists(root));
            }
        }
        for dir in TEMPLATE_DIRS {
            let p = root.join(dir);
            fs::create_dir_all(&p).map_err(io_err(&p))?;
        }
        let graph = root.join(DEFAULT_GRAPH);
        fs::write(&graph, DEFAULT_GRAPH_RON).map_err(io_err(&graph))?;
        let world = WorldSave {
            seed: DEFAULT_SEED,
            graph_ron: DEFAULT_GRAPH_RON.to_owned(),
            edits: Vec::new(),
            engine_version: env!("CARGO_PKG_VERSION").to_owned(),
        };
        save_to(&root.join(DEFAULT_WORLD), &world)
            .map_err(|e| ProjectError::World(e.to_string()))?;
        let project = Self {
            manifest_path: root.join(format!("{name}.{PROJECT_EXTENSION}")),
            root,
            manifest: ProjectManifest::new(name),
        };
        project.save_manifest()?;
        Ok(project)
    }

    /// Abre un proyecto a partir de su `.oeproj` o de la carpeta que contiene uno solo.
    ///
    /// # Errors
    /// Sin manifiesto, varios manifiestos, manifiesto dañado o versión no soportada.
    pub fn open(path: &Path) -> Result<Self, ProjectError> {
        let manifest_path = if path.is_dir() {
            find_manifest(path)?
        } else {
            path.to_path_buf()
        };
        let text = fs::read_to_string(&manifest_path).map_err(io_err(&manifest_path))?;
        let manifest: ProjectManifest = ron::from_str(&text).map_err(|e| ProjectError::Parse {
            path: manifest_path.clone(),
            reason: e.to_string(),
        })?;
        if manifest.format_version > PROJECT_FORMAT_VERSION {
            return Err(ProjectError::UnsupportedVersion {
                found: manifest.format_version,
            });
        }
        let root = manifest_path
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        Ok(Self {
            root,
            manifest_path,
            manifest,
        })
    }

    /// Escribe el manifiesto (temporal + renombrado).
    ///
    /// # Errors
    /// Serialización o E/S.
    pub fn save_manifest(&self) -> Result<(), ProjectError> {
        let text = ron::ser::to_string_pretty(&self.manifest, ron::ser::PrettyConfig::default())
            .map_err(|e| ProjectError::Parse {
                path: self.manifest_path.clone(),
                reason: e.to_string(),
            })?;
        let tmp = self
            .manifest_path
            .with_extension(format!("{PROJECT_EXTENSION}.tmp"));
        fs::write(&tmp, text).map_err(io_err(&tmp))?;
        fs::rename(&tmp, &self.manifest_path).map_err(io_err(&self.manifest_path))
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    #[must_use]
    pub fn manifest_path(&self) -> &Path {
        &self.manifest_path
    }

    #[must_use]
    pub fn manifest(&self) -> &ProjectManifest {
        &self.manifest
    }

    pub fn manifest_mut(&mut self) -> &mut ProjectManifest {
        &mut self.manifest
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.manifest.name
    }

    /// Ruta absoluta de `relative` dentro del proyecto.
    ///
    /// # Errors
    /// [`ProjectError::InvalidPath`] si es absoluta, sale de la carpeta (`..`) o usa `\`/`:`.
    pub fn resolve(&self, relative: &str) -> Result<PathBuf, ProjectError> {
        let rel = Path::new(relative);
        // Siempre con `/`: sin `\` ni `:` el resultado es igual en Windows y en Linux.
        let ok = !relative.is_empty()
            && !relative.contains(['\\', ':'])
            && rel
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
        if ok {
            Ok(self.root.join(rel))
        } else {
            Err(ProjectError::InvalidPath(relative.to_owned()))
        }
    }

    /// Ruta relativa (con `/`) de `path` si está dentro del proyecto.
    #[must_use]
    pub fn relative(&self, path: &Path) -> Option<String> {
        let rel = path.strip_prefix(&self.root).ok()?;
        let parts: Vec<String> = rel
            .components()
            .map(|c| match c {
                Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Option<_>>()?;
        (!parts.is_empty()).then(|| parts.join("/"))
    }

    #[must_use]
    pub fn layout_path(&self) -> PathBuf {
        self.root.join(LAYOUT_FILE_NAME)
    }

    /// Mundo por defecto del proyecto.
    #[must_use]
    pub fn default_world_path(&self) -> PathBuf {
        self.root.join(DEFAULT_WORLD)
    }

    /// Grafo de densidad por defecto del proyecto.
    #[must_use]
    pub fn default_graph_path(&self) -> PathBuf {
        self.root.join(DEFAULT_GRAPH)
    }

    /// Carpeta de mundos (para los diálogos de abrir/guardar `.oef`).
    #[must_use]
    pub fn worlds_dir(&self) -> PathBuf {
        self.root.join("worlds")
    }
}

fn find_manifest(dir: &Path) -> Result<PathBuf, ProjectError> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).map_err(io_err(dir))? {
        let path = entry.map_err(io_err(dir))?.path();
        if path.is_file() && path.extension().is_some_and(|e| e == PROJECT_EXTENSION) {
            found.push(path);
        }
    }
    match found.len() {
        0 => Err(ProjectError::NotFound(dir.to_path_buf())),
        1 => Ok(found.remove(0)),
        _ => Err(ProjectError::Ambiguous(dir.to_path_buf())),
    }
}

/// Lista de proyectos recientes (rutas a `.oeproj`, el más reciente primero).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentProjects {
    pub paths: Vec<PathBuf>,
}

impl RecentProjects {
    /// Archivo por usuario: `%APPDATA%\omegaEngine\recent.ron` (o `~/.config/omegaEngine`).
    #[must_use]
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("omegaEngine").join("recent.ron"))
    }

    /// Carga la lista; si no existe o está dañada, lista vacía.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|t| ron::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Guarda la lista.
    ///
    /// # Errors
    /// Serialización o E/S.
    pub fn save(&self, path: &Path) -> Result<(), ProjectError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        let text =
            ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).map_err(|e| {
                ProjectError::Parse {
                    path: path.to_path_buf(),
                    reason: e.to_string(),
                }
            })?;
        fs::write(path, text).map_err(io_err(path))
    }

    /// Pone `manifest` el primero (sin duplicados) y recorta a [`MAX_RECENT`].
    pub fn touch(&mut self, manifest: &Path) {
        self.paths.retain(|p| p != manifest);
        self.paths.insert(0, manifest.to_path_buf());
        self.paths.truncate(MAX_RECENT);
    }

    /// Quita una entrada (p. ej. un proyecto que ya no existe).
    pub fn remove(&mut self, manifest: &Path) {
        self.paths.retain(|p| p != manifest);
    }
}

/// Carpeta por defecto para proyectos nuevos: `Documentos/omegaEngine Projects`.
#[must_use]
pub fn default_projects_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    home.join("Documents").join("omegaEngine Projects")
}

#[cfg(test)]
mod tests {
    use super::*;
    use omega_world::save::{SAVE_EXTENSION, load_from};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("omega_project_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        dir
    }

    #[test]
    fn names() {
        assert!(is_valid_name("MiJuego"));
        assert!(is_valid_name("Zombies 2"));
        for bad in ["", " x", "x ", ".", "..", "a/b", "a\\b", "a:b", "x.", "a*"] {
            assert!(!is_valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn create_then_open_roundtrip() {
        let dir = temp_dir("create");
        let p = Project::create(&dir, "Demo").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(p.name(), "Demo");
        assert!(p.manifest_path().ends_with("Demo.oeproj"));
        for d in TEMPLATE_DIRS {
            assert!(p.root().join(d).is_dir(), "{d}");
        }
        let world = load_from(&p.default_world_path()).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(world.seed, DEFAULT_SEED);
        assert_eq!(world.edits.len(), 0);
        assert!(p.default_graph_path().is_file());
        assert_eq!(
            p.default_world_path().extension().and_then(|e| e.to_str()),
            Some(SAVE_EXTENSION)
        );

        let by_file = Project::open(p.manifest_path()).unwrap_or_else(|e| panic!("{e}"));
        let by_dir = Project::open(p.root()).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(by_file, p);
        assert_eq!(by_dir, p);

        // Una carpeta no vacía no se pisa.
        assert!(matches!(
            Project::create(&dir, "Demo"),
            Err(ProjectError::AlreadyExists(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_errors() {
        let dir = temp_dir("errors");
        assert!(matches!(
            Project::open(&dir),
            Err(ProjectError::NotFound(_))
        ));
        let bad = dir.join("x.oeproj");
        fs::write(&bad, "esto no es ron (").unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(
            Project::open(&bad),
            Err(ProjectError::Parse { .. })
        ));
        let mut m = ProjectManifest::new("x");
        m.format_version = 99;
        fs::write(&bad, ron::to_string(&m).unwrap_or_default()).unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(
            Project::open(&bad),
            Err(ProjectError::UnsupportedVersion { found: 99 })
        ));
        fs::write(dir.join("y.oeproj"), "").unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(
            Project::open(&dir),
            Err(ProjectError::Ambiguous(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths_stay_inside_project() {
        let dir = temp_dir("paths");
        let p = Project::create(&dir, "P").unwrap_or_else(|e| panic!("{e}"));
        assert!(p.resolve("scenes/main.oescene").is_ok());
        for bad in ["", "../x", "scenes/../../x", "/etc/passwd", "C:\\x"] {
            assert!(p.resolve(bad).is_err(), "{bad:?}");
        }
        let abs = p.root().join("scenes").join("a.oescene");
        assert_eq!(p.relative(&abs).as_deref(), Some("scenes/a.oescene"));
        assert_eq!(p.relative(&dir.join("fuera.txt")), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recent_list() {
        let dir = temp_dir("recent");
        let file = dir.join("recent.ron");
        let mut r = RecentProjects::load(&file);
        assert_eq!(r.paths.len(), 0);
        for i in 0..12 {
            r.touch(Path::new(&format!("p{i}.oeproj")));
        }
        r.touch(Path::new("p5.oeproj"));
        assert_eq!(r.paths.len(), MAX_RECENT);
        assert_eq!(r.paths[0], Path::new("p5.oeproj"));
        r.save(&file).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(RecentProjects::load(&file), r);
        let _ = fs::remove_dir_all(&dir);
    }
}
