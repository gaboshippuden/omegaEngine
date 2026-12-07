//! Navegador de semillas (spec §8.3): editar la semilla, guardar favoritas (RON) y comparar
//! dos semillas lado a lado con miniaturas de altura calculadas en jobs.

use std::path::{Path, PathBuf};

use egui::{Color32, TextureHandle, TextureOptions, Vec2};
use omega_jobs::{JobHandle, JobSystem, Priority};
use omega_procgen::DensityGraph;
use omega_procgen::rng::SplitMix64;
use serde::{Deserialize, Serialize};

use crate::map2d::{MapLayer, TileData, TileRequest, render_tile};
use crate::worldgen::{DEFAULT_SEED, WorldGenState};

/// Archivo de favoritas (relativo al directorio de trabajo del editor).
pub const FAVORITES_PATH: &str = "seed_favorites.ron";
/// Píxeles por lado de una miniatura de comparación.
pub const THUMB_PX: usize = 96;
/// Metros por píxel de una miniatura (96 px × 32 m ≈ 3 km centrados en el origen).
pub const THUMB_MPP: f64 = 32.0;

/// Semilla favorita con nombre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Favorite {
    pub name: String,
    pub seed: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct FavoritesFile {
    favorites: Vec<Favorite>,
}

/// Errores al leer/escribir favoritas.
#[derive(Debug, thiserror::Error)]
pub enum FavoritesError {
    #[error("E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("RON inválido: {0}")]
    Parse(#[from] ron::error::SpannedError),
    #[error("no se pudo serializar: {0}")]
    Serialize(#[from] ron::Error),
}

/// Lee las favoritas. Un archivo inexistente es una lista vacía.
///
/// # Errors
/// E/S distinta de "no existe" o RON inválido.
pub fn load_favorites(path: &Path) -> Result<Vec<Favorite>, FavoritesError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let file: FavoritesFile = ron::from_str(&text)?;
    Ok(file.favorites)
}

/// Escribe las favoritas de forma atómica (archivo temporal + rename).
///
/// # Errors
/// Fallo de serialización o de E/S.
pub fn save_favorites(path: &Path, favorites: &[Favorite]) -> Result<(), FavoritesError> {
    let file = FavoritesFile {
        favorites: favorites.to_vec(),
    };
    let text = ron::ser::to_string_pretty(&file, ron::ser::PrettyConfig::new())?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Lanza el cálculo de una miniatura de altura: compila `graph` con `seed` y pinta
/// [`THUMB_PX`]² píxeles centrados en el origen.
#[must_use]
pub fn spawn_thumbnail(
    jobs: &JobSystem,
    graph: DensityGraph,
    seed: u64,
) -> JobHandle<Result<TileData, String>> {
    jobs.spawn(Priority::Normal, move |tok| {
        omega_core::profile_scope!("seed_thumbnail");
        let field = graph.compile(seed).map_err(|e| e.to_string())?;
        #[allow(clippy::cast_precision_loss)]
        let half = THUMB_PX as f64 * THUMB_MPP * 0.5;
        let req = TileRequest {
            origin_x: -half,
            origin_z: -half,
            mpp: THUMB_MPP,
            size: THUMB_PX,
            layer: MapLayer::Height,
            density_y: 0.0,
        };
        render_tile(&field, &req, &|| tok.is_cancelled()).ok_or_else(|| "cancelado".to_owned())
    })
}

struct CompareSlot {
    seed: u64,
    rendered: Option<u64>,
    job: Option<JobHandle<Result<TileData, String>>>,
    texture: Option<TextureHandle>,
    error: Option<String>,
}

impl CompareSlot {
    fn new(seed: u64) -> Self {
        Self {
            seed,
            rendered: None,
            job: None,
            texture: None,
            error: None,
        }
    }

    fn invalidate(&mut self) {
        self.rendered = None;
        self.job = None; // soltar el handle cancela el job
        self.texture = None;
        self.error = None;
    }

    fn update(&mut self, ctx: &egui::Context, graph: &DensityGraph, jobs: &JobSystem, salt: usize) {
        if self.rendered != Some(self.seed) {
            self.invalidate();
            self.job = Some(spawn_thumbnail(jobs, graph.clone(), self.seed));
            self.rendered = Some(self.seed);
        }
        if let Some(job) = &mut self.job {
            match job.try_take() {
                Some(Ok(Ok(data))) => {
                    self.texture = Some(ctx.load_texture(
                        format!("seed_thumb_{salt}"),
                        data.image,
                        TextureOptions::LINEAR,
                    ));
                    self.job = None;
                }
                Some(Ok(Err(e))) => {
                    self.error = Some(e);
                    self.job = None;
                }
                Some(Err(e)) => {
                    self.error = Some(e.to_string());
                    self.job = None;
                }
                None => ctx.request_repaint(),
            }
        }
    }
}

enum FavAction {
    Apply(u64),
    Compare(usize, u64),
    Remove(usize),
    Save,
}

/// Panel del navegador de semillas.
pub struct SeedBrowser {
    path: PathBuf,
    favorites: Vec<Favorite>,
    message: Option<String>,
    new_name: String,
    compare: [CompareSlot; 2],
    graph_snapshot: Option<DensityGraph>,
}

impl Default for SeedBrowser {
    fn default() -> Self {
        Self::new()
    }
}

impl SeedBrowser {
    /// Navegador con favoritas en [`FAVORITES_PATH`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_path(PathBuf::from(FAVORITES_PATH))
    }

    /// Navegador con favoritas en `path` (se cargan ya; un error deja la lista vacía y un mensaje).
    #[must_use]
    pub fn with_path(path: PathBuf) -> Self {
        let (favorites, message) = match load_favorites(&path) {
            Ok(f) => (f, None),
            Err(e) => (
                Vec::new(),
                Some(format!(
                    "no se pudieron cargar las favoritas ({}): {e}",
                    path.display()
                )),
            ),
        };
        Self {
            path,
            favorites,
            message,
            new_name: String::new(),
            compare: [
                CompareSlot::new(DEFAULT_SEED),
                CompareSlot::new(DEFAULT_SEED + 1),
            ],
            graph_snapshot: None,
        }
    }

    #[must_use]
    pub fn favorites(&self) -> &[Favorite] {
        &self.favorites
    }

    /// Último mensaje (error de carga/guardado o confirmación).
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Añade una favorita y guarda.
    pub fn add_favorite(&mut self, name: &str, seed: u64) {
        let name = if name.trim().is_empty() {
            format!("Semilla {seed}")
        } else {
            name.trim().to_owned()
        };
        self.favorites.push(Favorite { name, seed });
        self.save();
    }

    /// Quita la favorita `index` (si existe) y guarda.
    pub fn remove_favorite(&mut self, index: usize) {
        if index < self.favorites.len() {
            self.favorites.remove(index);
            self.save();
        }
    }

    fn save(&mut self) {
        self.message = save_favorites(&self.path, &self.favorites)
            .err()
            .map(|e| format!("no se pudieron guardar las favoritas: {e}"));
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, state: &mut WorldGenState, jobs: &JobSystem) {
        self.seed_row(ui, state);
        ui.separator();
        self.favorites_ui(ui, state);
        ui.separator();
        self.compare_ui(ui, state, jobs);
        if let Some(m) = &self.message {
            ui.colored_label(Color32::from_rgb(230, 180, 60), m);
        }
    }

    fn seed_row(&mut self, ui: &mut egui::Ui, state: &mut WorldGenState) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Semilla");
            let mut seed = state.seed();
            if crate::worldgen::seed_edit(ui, "seeds", &mut seed) {
                state.set_seed(seed);
            }
            if ui.button("Aleatoria").clicked() {
                // Determinista: la siguiente semilla depende solo de la actual.
                let mut rng = SplitMix64::new(state.seed());
                state.set_seed(rng.next_u64());
            }
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.new_name)
                    .hint_text("nombre")
                    .desired_width(120.0),
            );
            if ui.button("Añadir a favoritas").clicked() {
                let name = std::mem::take(&mut self.new_name);
                self.add_favorite(&name, state.seed());
            }
        });
    }

    fn favorites_ui(&mut self, ui: &mut egui::Ui, state: &mut WorldGenState) {
        ui.label(format!("Favoritas ({})", self.favorites.len()));
        let mut action = None;
        egui::Grid::new("seed_favorites")
            .striped(true)
            .show(ui, |ui| {
                for (i, fav) in self.favorites.iter_mut().enumerate() {
                    let edit =
                        ui.add(egui::TextEdit::singleline(&mut fav.name).desired_width(120.0));
                    if edit.lost_focus() && action.is_none() {
                        action = Some(FavAction::Save);
                    }
                    ui.monospace(fav.seed.to_string());
                    if ui.button("Usar").clicked() {
                        action = Some(FavAction::Apply(fav.seed));
                    }
                    if ui.button("A").on_hover_text("Comparar en A").clicked() {
                        action = Some(FavAction::Compare(0, fav.seed));
                    }
                    if ui.button("B").on_hover_text("Comparar en B").clicked() {
                        action = Some(FavAction::Compare(1, fav.seed));
                    }
                    if ui.button("Quitar").clicked() {
                        action = Some(FavAction::Remove(i));
                    }
                    ui.end_row();
                }
            });
        match action {
            Some(FavAction::Apply(seed)) => state.set_seed(seed),
            Some(FavAction::Compare(slot, seed)) => self.compare[slot].seed = seed,
            Some(FavAction::Remove(i)) => self.remove_favorite(i),
            Some(FavAction::Save) => self.save(),
            None => {}
        }
    }

    fn compare_ui(&mut self, ui: &mut egui::Ui, state: &mut WorldGenState, jobs: &JobSystem) {
        if self.graph_snapshot.as_ref() != Some(state.graph()) {
            self.graph_snapshot = Some(state.graph().clone());
            for slot in &mut self.compare {
                slot.invalidate();
            }
        }
        let graph = state.graph().clone();
        for (i, slot) in self.compare.iter_mut().enumerate() {
            slot.update(ui.ctx(), &graph, jobs, i);
        }
        ui.label("Comparar");
        let mut use_seed = None;
        #[allow(clippy::cast_precision_loss)]
        let size = Vec2::splat(THUMB_PX as f32 * 1.5);
        ui.columns(2, |cols| {
            for (i, (col, slot)) in cols.iter_mut().zip(self.compare.iter_mut()).enumerate() {
                col.horizontal(|ui| {
                    ui.label(if i == 0 { "A" } else { "B" });
                    crate::worldgen::seed_edit(
                        ui,
                        if i == 0 { "cmp_a" } else { "cmp_b" },
                        &mut slot.seed,
                    );
                });
                if let Some(tex) = &slot.texture {
                    col.add(egui::Image::new((tex.id(), size)));
                } else if let Some(err) = &slot.error {
                    col.colored_label(Color32::from_rgb(230, 80, 60), err);
                } else {
                    col.add_sized(size, egui::Spinner::new());
                }
                if col.button("Usar esta").clicked() {
                    use_seed = Some(slot.seed);
                }
            }
        });
        if let Some(seed) = use_seed {
            state.set_seed(seed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("omega_seeds_{}_{name}.ron", std::process::id()))
    }

    #[test]
    fn favorites_roundtrip() {
        let path = temp_path("roundtrip");
        let favs = vec![
            Favorite {
                name: "montañas".into(),
                seed: 42,
            },
            Favorite {
                name: "llano".into(),
                seed: u64::MAX,
            },
        ];
        save_favorites(&path, &favs).unwrap_or_else(|e| panic!("{e}"));
        let back = load_favorites(&path).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(back, favs);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_and_broken_files() {
        let missing = temp_path("missing");
        let _ = std::fs::remove_file(&missing);
        assert_eq!(
            load_favorites(&missing).unwrap_or_else(|e| panic!("{e}")),
            Vec::new()
        );

        let broken = temp_path("broken");
        std::fs::write(&broken, "no es ron (").unwrap_or_else(|e| panic!("{e}"));
        let b = SeedBrowser::with_path(broken.clone());
        assert_eq!(b.favorites(), &[]);
        assert!(b.message().is_some());
        let _ = std::fs::remove_file(&broken);
    }

    #[test]
    fn browser_add_remove_persists() {
        let path = temp_path("browser");
        let _ = std::fs::remove_file(&path);
        let mut b = SeedBrowser::with_path(path.clone());
        b.add_favorite("", 7);
        b.add_favorite("x", 8);
        b.remove_favorite(0);
        let again = SeedBrowser::with_path(path.clone());
        assert_eq!(
            again.favorites(),
            &[Favorite {
                name: "x".into(),
                seed: 8
            }]
        );
        let _ = std::fs::remove_file(&path);
    }
}
