//! Mapa 2D (spec §8.3): vista cenital del mundo generado con zoom, pan y saltos por coordenada.
//!
//! La imagen se compone de tiles de [`TILE_PX`]² píxeles que se calculan en jobs
//! ([`render_tile`]) y se suben como texturas egui. La altura de cada píxel es la superficie
//! encontrada con un barrido grueso del campo en Y dentro de [`SCAN_MIN_Y`, `SCAN_MAX_Y`]
//! (paso [`COARSE_STEP`] hacia abajo) refinado con bisección. Los tiles se descartan (y sus
//! jobs se cancelan) cuando cambian la capa, el nivel de zoom o `WorldGenState::revision`, o
//! cuando salen de la vista.

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{
    Color32, ColorImage, DragValue, Pos2, Rect, Sense, TextureHandle, TextureOptions, Vec2,
};
use omega_core::math::DVec3;
use omega_core::voxel::DensityField;
use omega_jobs::{JobHandle, JobSystem, Priority};
use omega_procgen::rng::mix64;

use crate::worldgen::WorldGenState;

/// Límite inferior del barrido de superficie (m).
pub const SCAN_MIN_Y: f64 = -256.0;
/// Límite superior del barrido de superficie (m).
pub const SCAN_MAX_Y: f64 = 512.0;
/// Paso del barrido grueso (m).
pub const COARSE_STEP: f64 = 16.0;
/// Iteraciones de bisección tras el barrido grueso (16 m / 2^7 = 0,125 m).
pub const BISECT_STEPS: u32 = 7;
/// Píxeles por lado de un tile del mapa.
pub const TILE_PX: usize = 64;
/// Zoom mínimo/máximo (metros por píxel).
pub const MIN_MPP: f64 = 0.25;
pub const MAX_MPP: f64 = 1024.0;
/// Escala de densidad para el color de la capa de densidad.
const DENSITY_COLOR_SCALE: f32 = 32.0;

/// Altura de la superficie en `(x, z)`: primer paso aire→sólido bajando desde [`SCAN_MAX_Y`].
///
/// Devuelve `Some(SCAN_MAX_Y)` si la parte superior ya es sólida y `None` si no hay suelo en
/// el rango. Determinista: solo depende del campo.
#[must_use]
pub fn surface_height(field: &dyn DensityField, x: f64, z: f64) -> Option<f64> {
    let solid = |y: f64| field.sample(DVec3::new(x, y, z)).density > 0.0;
    let mut hi = SCAN_MAX_Y;
    if solid(hi) {
        return Some(hi);
    }
    while hi > SCAN_MIN_Y {
        let lo = (hi - COARSE_STEP).max(SCAN_MIN_Y);
        if solid(lo) {
            let (mut air, mut ground) = (hi, lo);
            for _ in 0..BISECT_STEPS {
                let mid = f64::midpoint(air, ground);
                if solid(mid) {
                    ground = mid;
                } else {
                    air = mid;
                }
            }
            return Some(f64::midpoint(air, ground));
        }
        hi = lo;
    }
    None
}

/// Capa que se pinta en el mapa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MapLayer {
    /// Altura de la superficie.
    #[default]
    Height,
    /// Material (bioma) en la superficie.
    Material,
    /// Densidad a una altura fija.
    Density,
}

impl MapLayer {
    pub const ALL: [Self; 3] = [Self::Height, Self::Material, Self::Density];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Height => "Altura",
            Self::Material => "Bioma/material",
            Self::Density => "Densidad",
        }
    }
}

/// Qué tile calcular: esquina mundial `(origin_x, origin_z)` del píxel `(0, 0)`, escala y capa.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileRequest {
    pub origin_x: f64,
    pub origin_z: f64,
    /// Metros por píxel.
    pub mpp: f64,
    /// Píxeles por lado.
    pub size: usize,
    pub layer: MapLayer,
    /// Altura de corte para [`MapLayer::Density`].
    pub density_y: f64,
}

/// Resultado de un tile: imagen y valor por píxel (altura, o densidad en la capa de densidad;
/// `NaN` si no hay suelo), fila a fila.
#[derive(Debug, Clone)]
pub struct TileData {
    pub size: usize,
    pub values: Vec<f32>,
    pub image: ColorImage,
}

/// Calcula un tile. `cancelled` se consulta por fila; si devuelve `true` se aborta con `None`.
#[must_use]
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)] // índices pequeños; valores f32 de lectura
pub fn render_tile(
    field: &dyn DensityField,
    req: &TileRequest,
    cancelled: &dyn Fn() -> bool,
) -> Option<TileData> {
    omega_core::profile_scope!("map2d_tile");
    let n = req.size;
    let mut values = Vec::with_capacity(n * n);
    let mut pixels = Vec::with_capacity(n * n);
    for j in 0..n {
        if cancelled() {
            return None;
        }
        let z = req.origin_z + (j as f64 + 0.5) * req.mpp;
        for i in 0..n {
            let x = req.origin_x + (i as f64 + 0.5) * req.mpp;
            let (value, color) = match req.layer {
                MapLayer::Height => {
                    let h = surface_height(field, x, z);
                    (h, height_color(h))
                }
                MapLayer::Material => {
                    let h = surface_height(field, x, z);
                    (h, material_color(field, x, z, h))
                }
                MapLayer::Density => {
                    let d = field.sample(DVec3::new(x, req.density_y, z)).density;
                    (Some(f64::from(d)), density_color(d))
                }
            };
            values.push(value.map_or(f32::NAN, |v| v as f32));
            pixels.push(color);
        }
    }
    Some(TileData {
        size: n,
        values,
        image: ColorImage::new([n, n], pixels),
    })
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // t en [0, 1]
fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f64) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |i: usize| (f64::from(a[i]) + (f64::from(b[i]) - f64::from(a[i])) * t).round() as u8;
    Color32::from_rgb(ch(0), ch(1), ch(2))
}

/// Color de altura: agua bajo 0, verde → marrón → gris → nieve hasta [`SCAN_MAX_Y`].
#[must_use]
pub fn height_color(h: Option<f64>) -> Color32 {
    const STOPS: [(f64, [u8; 3]); 4] = [
        (0.0, [70, 140, 60]),
        (0.25, [140, 125, 70]),
        (0.55, [120, 112, 108]),
        (1.0, [245, 245, 245]),
    ];
    let Some(h) = h else {
        return Color32::from_gray(12);
    };
    if h < 0.0 {
        return lerp_rgb([70, 130, 210], [10, 25, 80], h / SCAN_MIN_Y);
    }
    let t = (h / SCAN_MAX_Y).clamp(0.0, 1.0);
    for w in STOPS.windows(2) {
        let ((t0, c0), (t1, c1)) = (w[0], w[1]);
        if t <= t1 {
            return lerp_rgb(c0, c1, (t - t0) / (t1 - t0));
        }
    }
    Color32::from_rgb(245, 245, 245)
}

/// Color por material en la superficie (hash estable del índice), sombreado por altura.
fn material_color(field: &dyn DensityField, x: f64, z: f64, h: Option<f64>) -> Color32 {
    let Some(h) = h else {
        return Color32::from_gray(12);
    };
    let m = field.sample(DVec3::new(x, h - 0.25, z)).material;
    let bytes = mix64(u64::from(m) + 1).to_le_bytes();
    let shade = 0.7 + 0.3 * ((h - SCAN_MIN_Y) / (SCAN_MAX_Y - SCAN_MIN_Y)).clamp(0.0, 1.0);
    let ch = |b: u8| f64::from(b / 2 + 90) * shade;
    rgb_f64(ch(bytes[0]), ch(bytes[1]), ch(bytes[2]))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // valores en [0, 255]
fn rgb_f64(r: f64, g: f64, b: f64) -> Color32 {
    let c = |v: f64| v.clamp(0.0, 255.0).round() as u8;
    Color32::from_rgb(c(r), c(g), c(b))
}

/// Densidad: sólido en rojo, aire en azul, superficie en gris.
fn density_color(d: f32) -> Color32 {
    let t = f64::from((d / DENSITY_COLOR_SCALE).tanh());
    if t >= 0.0 {
        lerp_rgb([128, 128, 128], [220, 60, 40], t)
    } else {
        lerp_rgb([128, 128, 128], [40, 80, 220], -t)
    }
}

type TileKey = (i64, i64);

struct Tile {
    texture: TextureHandle,
    data_size: usize,
    values: Vec<f32>,
}

/// Lo que invalida todos los tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ViewKey {
    revision: u64,
    layer: MapLayer,
    density_y_bits: u64,
    level: i32,
}

/// Panel del Mapa 2D.
pub struct Map2d {
    center: [f64; 2],
    mpp: f64,
    layer: MapLayer,
    density_y: f64,
    marker: Option<DVec3>,
    goto: [f64; 2],
    view_key: Option<ViewKey>,
    tiles: BTreeMap<TileKey, Tile>,
    pending: BTreeMap<TileKey, JobHandle<Option<TileData>>>,
}

impl Default for Map2d {
    fn default() -> Self {
        Self::new()
    }
}

impl Map2d {
    #[must_use]
    pub fn new() -> Self {
        Self {
            center: [0.0, 0.0],
            mpp: 4.0,
            layer: MapLayer::Height,
            density_y: 0.0,
            marker: None,
            goto: [0.0, 0.0],
            view_key: None,
            tiles: BTreeMap::new(),
            pending: BTreeMap::new(),
        }
    }

    /// Marca (p. ej. la cámara del viewport) dibujada sobre el mapa.
    pub fn set_marker(&mut self, marker: Option<DVec3>) {
        self.marker = marker;
    }

    /// Centra la vista en `(x, z)` con `mpp` metros por píxel (se limita a [`MIN_MPP`, `MAX_MPP`]).
    pub fn set_view(&mut self, x: f64, z: f64, mpp: f64) {
        self.center = [x, z];
        self.mpp = mpp.clamp(MIN_MPP, MAX_MPP);
    }

    pub fn set_layer(&mut self, layer: MapLayer) {
        self.layer = layer;
    }

    /// Centro `(x, z)` y metros por píxel actuales.
    #[must_use]
    pub fn view(&self) -> ([f64; 2], f64) {
        (self.center, self.mpp)
    }

    /// Tiles listos / en cálculo.
    #[must_use]
    pub fn tile_counts(&self) -> (usize, usize) {
        (self.tiles.len(), self.pending.len())
    }

    /// Dibuja el mapa. Devuelve la posición mundial elegida para "saltar" (doble clic o botón
    /// "Saltar"): `y` es la altura de la superficie, o 0 si no hay suelo.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        state: &WorldGenState,
        jobs: &JobSystem,
    ) -> Option<DVec3> {
        let mut jump = None;
        self.toolbar(ui, state, &mut jump);
        let size = ui.available_size().max(Vec2::splat(32.0));
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let hover = self.handle_input(ui, rect, &resp, state, &mut jump);
        self.sync(ui.ctx(), rect, state, jobs);
        self.paint(ui, rect, state, hover);
        jump
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, state: &WorldGenState, jump: &mut Option<DVec3>) {
        ui.horizontal_wrapped(|ui| {
            for layer in MapLayer::ALL {
                ui.selectable_value(&mut self.layer, layer, layer.label());
            }
            if self.layer == MapLayer::Density {
                ui.add(
                    DragValue::new(&mut self.density_y)
                        .speed(1.0)
                        .prefix("y ")
                        .suffix(" m"),
                );
            }
            ui.separator();
            ui.add(DragValue::new(&mut self.goto[0]).speed(4.0).prefix("x "));
            ui.add(DragValue::new(&mut self.goto[1]).speed(4.0).prefix("z "));
            if ui.button("Saltar").clicked() {
                self.center = self.goto;
                *jump = Some(jump_point(state, self.goto[0], self.goto[1]));
            }
            if let Some(m) = self.marker
                && ui.button("Ir al marcador").clicked()
            {
                self.center = [m.x, m.z];
            }
        });
    }

    fn screen_to_world(&self, rect: Rect, p: Pos2) -> [f64; 2] {
        let c = rect.center();
        [
            self.center[0] + f64::from(p.x - c.x) * self.mpp,
            self.center[1] + f64::from(p.y - c.y) * self.mpp,
        ]
    }

    #[allow(clippy::cast_possible_truncation)] // coordenadas de pantalla
    fn world_to_screen(&self, rect: Rect, x: f64, z: f64) -> Pos2 {
        let c = rect.center();
        Pos2::new(
            c.x + ((x - self.center[0]) / self.mpp) as f32,
            c.y + ((z - self.center[1]) / self.mpp) as f32,
        )
    }

    fn handle_input(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        resp: &egui::Response,
        state: &WorldGenState,
        jump: &mut Option<DVec3>,
    ) -> Option<[f64; 2]> {
        if resp.dragged() {
            let d = resp.drag_delta();
            self.center[0] -= f64::from(d.x) * self.mpp;
            self.center[1] -= f64::from(d.y) * self.mpp;
        }
        let hover = resp.hover_pos()?;
        let world = self.screen_to_world(rect, hover);
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            let new_mpp = (self.mpp * (-f64::from(scroll) * 0.0025).exp()).clamp(MIN_MPP, MAX_MPP);
            let c = rect.center();
            self.center[0] = world[0] - f64::from(hover.x - c.x) * new_mpp;
            self.center[1] = world[1] - f64::from(hover.y - c.y) * new_mpp;
            self.mpp = new_mpp;
        }
        if resp.double_clicked() {
            self.goto = world;
            *jump = Some(jump_point(state, world[0], world[1]));
        }
        Some(self.screen_to_world(rect, hover))
    }

    #[allow(clippy::cast_possible_truncation)] // log2 de un mpp acotado
    fn level(&self) -> i32 {
        self.mpp.log2().round() as i32
    }

    #[allow(clippy::cast_precision_loss)]
    fn tile_world_size(level: i32) -> (f64, f64) {
        let tile_mpp = 2f64.powi(level);
        (tile_mpp, TILE_PX as f64 * tile_mpp)
    }

    /// Rango de tiles visibles `(tx0, tz0, tx1, tz1)` inclusive.
    #[allow(clippy::cast_possible_truncation)] // índices de tile acotados por el mundo
    fn visible_range(&self, rect: Rect, world_size: f64) -> (i64, i64, i64, i64) {
        let hw = f64::from(rect.width()) * 0.5 * self.mpp;
        let hh = f64::from(rect.height()) * 0.5 * self.mpp;
        let f = |v: f64| (v / world_size).floor() as i64;
        (
            f(self.center[0] - hw),
            f(self.center[1] - hh),
            f(self.center[0] + hw),
            f(self.center[1] + hh),
        )
    }

    fn sync(&mut self, ctx: &egui::Context, rect: Rect, state: &WorldGenState, jobs: &JobSystem) {
        let Some(field) = state.compiled() else {
            self.tiles.clear();
            self.pending.clear();
            return;
        };
        let key = ViewKey {
            revision: state.revision(),
            layer: self.layer,
            density_y_bits: self.density_y.to_bits(),
            level: self.level(),
        };
        if self.view_key != Some(key) {
            // Soltar los handles cancela sus jobs.
            self.tiles.clear();
            self.pending.clear();
            self.view_key = Some(key);
        }
        let (tile_mpp, ws) = Self::tile_world_size(key.level);

        let mut done = Vec::new();
        for (k, handle) in &mut self.pending {
            if let Some(result) = handle.try_take() {
                done.push((*k, result));
            }
        }
        for (k, result) in done {
            self.pending.remove(&k);
            match result {
                Ok(Some(data)) => {
                    let texture = ctx.load_texture(
                        format!("map2d_{}_{}", k.0, k.1),
                        data.image,
                        TextureOptions::NEAREST,
                    );
                    self.tiles.insert(
                        k,
                        Tile {
                            texture,
                            data_size: data.size,
                            values: data.values,
                        },
                    );
                }
                Ok(None) => {}
                Err(e) => tracing::warn!(%e, "tile del mapa 2D falló"),
            }
        }

        let (tx0, tz0, tx1, tz1) = self.visible_range(rect, ws);
        let inside =
            |k: &TileKey| k.0 >= tx0 - 1 && k.0 <= tx1 + 1 && k.1 >= tz0 - 1 && k.1 <= tz1 + 1;
        self.tiles.retain(|k, _| inside(k));
        self.pending.retain(|k, _| inside(k));

        let max_pending = jobs.threads().max(1) * 4;
        if self.pending.len() < max_pending {
            let mid = (i64::midpoint(tx0, tx1), i64::midpoint(tz0, tz1));
            let mut want = Vec::new();
            for tz in tz0..=tz1 {
                for tx in tx0..=tx1 {
                    let k = (tx, tz);
                    if !self.tiles.contains_key(&k) && !self.pending.contains_key(&k) {
                        want.push(k);
                    }
                }
            }
            want.sort_by_key(|k| ((k.0 - mid.0).abs().max((k.1 - mid.1).abs()), *k));
            for k in want.into_iter().take(max_pending - self.pending.len()) {
                #[allow(clippy::cast_precision_loss)]
                let req = TileRequest {
                    origin_x: k.0 as f64 * ws,
                    origin_z: k.1 as f64 * ws,
                    mpp: tile_mpp,
                    size: TILE_PX,
                    layer: self.layer,
                    density_y: self.density_y,
                };
                let field = Arc::clone(field);
                let handle = jobs.spawn(Priority::Normal, move |tok| {
                    render_tile(field.as_ref(), &req, &|| tok.is_cancelled())
                });
                self.pending.insert(k, handle);
            }
        }
        if !self.pending.is_empty() {
            ctx.request_repaint();
        }
    }

    /// Valor (altura o densidad) del tile cargado bajo `(x, z)`.
    #[allow(clippy::many_single_char_names)]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // índices dentro del tile
    fn value_at(&self, x: f64, z: f64) -> Option<f32> {
        let (tile_mpp, ws) = Self::tile_world_size(self.view_key?.level);
        let k = ((x / ws).floor() as i64, (z / ws).floor() as i64);
        let tile = self.tiles.get(&k)?;
        #[allow(clippy::cast_precision_loss)]
        let (ox, oz) = (k.0 as f64 * ws, k.1 as f64 * ws);
        let n = tile.data_size;
        let i = (((x - ox) / tile_mpp).floor().max(0.0) as usize).min(n - 1);
        let j = (((z - oz) / tile_mpp).floor().max(0.0) as usize).min(n - 1);
        tile.values.get(j * n + i).copied().filter(|v| !v.is_nan())
    }

    fn paint(&self, ui: &egui::Ui, rect: Rect, state: &WorldGenState, hover: Option<[f64; 2]>) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_gray(24));
        if let Some(key) = self.view_key {
            let (_, ws) = Self::tile_world_size(key.level);
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            for (k, tile) in &self.tiles {
                #[allow(clippy::cast_precision_loss)]
                let (x0, z0) = (k.0 as f64 * ws, k.1 as f64 * ws);
                let r = Rect::from_min_max(
                    self.world_to_screen(rect, x0, z0),
                    self.world_to_screen(rect, x0 + ws, z0 + ws),
                );
                if r.intersects(rect) {
                    painter.image(tile.texture.id(), r, uv, Color32::WHITE);
                }
            }
        }
        if let Some(m) = self.marker {
            let p = self.world_to_screen(rect, m.x, m.z);
            painter.circle_filled(p, 5.0, Color32::from_rgb(230, 40, 40));
            painter.circle_stroke(p, 7.0, egui::Stroke::new(1.5, Color32::WHITE));
        }
        let mut text = format!("{:.2} m/px", self.mpp);
        if let Some([x, z]) = hover {
            text = format!("x {x:.1}  z {z:.1}  ·  {text}");
            if let Some(v) = self.value_at(x, z) {
                let name = if self.layer == MapLayer::Density {
                    "densidad"
                } else {
                    "h"
                };
                text = format!("{text}  ·  {name} {v:.2}");
            }
        }
        if !self.pending.is_empty() {
            text = format!("{text}  ·  generando {} tiles", self.pending.len());
        }
        if let Some(err) = state.error() {
            text = format!("{text}  ·  error: {err}");
        }
        let pos = rect.left_bottom() + Vec2::new(6.0, -6.0);
        let font = egui::FontId::monospace(12.0);
        let galley = painter.layout_no_wrap(text, font, Color32::WHITE);
        let bg = Rect::from_min_size(
            pos - Vec2::new(3.0, galley.size().y + 2.0),
            galley.size() + Vec2::new(6.0, 4.0),
        );
        painter.rect_filled(bg, 2.0, Color32::from_black_alpha(160));
        painter.galley(
            pos - Vec2::new(0.0, galley.size().y),
            galley,
            Color32::WHITE,
        );
    }
}

/// Punto de salto: superficie en `(x, z)` (0 si no hay suelo o no hay grafo compilado).
fn jump_point(state: &WorldGenState, x: f64, z: f64) -> DVec3 {
    let y = state
        .compiled()
        .and_then(|f| surface_height(f.as_ref(), x, z))
        .unwrap_or(0.0);
    DVec3::new(x, y, z)
}

#[cfg(test)]
mod tests {
    use super::*;
    use omega_core::voxel::VoxelSample;

    /// Plano con un escalón: suelo a `y = 10` para `x < 0`, a `y = -20` para `x >= 0`.
    struct Step;
    impl DensityField for Step {
        #[allow(clippy::cast_possible_truncation)]
        fn sample(&self, p: DVec3) -> VoxelSample {
            let ground = if p.x < 0.0 { 10.0 } else { -20.0 };
            VoxelSample {
                density: (ground - p.y) as f32,
                material: u8::from(p.x < 0.0),
            }
        }
    }

    struct Air;
    impl DensityField for Air {
        fn sample(&self, _: DVec3) -> VoxelSample {
            VoxelSample {
                density: -1.0,
                material: 0,
            }
        }
    }

    #[test]
    fn surface_height_finds_plane() {
        let h = surface_height(&Step, -5.0, 3.0).unwrap_or(f64::NAN);
        assert!((h - 10.0).abs() < 0.2, "{h}");
        let h = surface_height(&Step, 5.0, 3.0).unwrap_or(f64::NAN);
        assert!((h + 20.0).abs() < 0.2, "{h}");
        assert_eq!(surface_height(&Air, 0.0, 0.0), None);
    }

    #[test]
    fn tile_values_and_cancel() {
        let req = TileRequest {
            origin_x: -8.0,
            origin_z: 0.0,
            mpp: 1.0,
            size: 16,
            layer: MapLayer::Height,
            density_y: 0.0,
        };
        let tile = render_tile(&Step, &req, &|| false).unwrap_or_else(|| panic!("cancelado"));
        assert_eq!(tile.values.len(), 256);
        assert!((tile.values[0] - 10.0).abs() < 0.2);
        assert!((tile.values[15] + 20.0).abs() < 0.2);
        assert_ne!(tile.image.pixels()[0], tile.image.pixels()[15]);
        assert!(render_tile(&Step, &req, &|| true).is_none());
        let dens = render_tile(
            &Step,
            &TileRequest {
                layer: MapLayer::Density,
                ..req
            },
            &|| false,
        )
        .unwrap_or_else(|| panic!("cancelado"));
        assert!((dens.values[0] - 10.0).abs() < 1e-3);
    }
}
