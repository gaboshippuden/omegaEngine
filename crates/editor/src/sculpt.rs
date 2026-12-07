//! Herramienta de esculpido del terreno (M4, workspace Terrain).
//!
//! Barra de herramienta dentro del viewport (modo, forma, radio, fuerza, material) y pincel
//! sobre el terreno: el ratón lanza un rayo contra el campo real (grafo + ediciones), LMB
//! mantenido aplica "toques" mientras se arrastra y Ctrl invierte excavar/añadir. Un trazo
//! (de pulsar a soltar) es un paso de deshacer ([`StrokeCommand`]).

use egui::{Color32, Rect, Stroke, Ui, UiBuilder, pos2, vec2};
use omega_core::math::{DVec3, Vec3, Vec4};
use omega_terrain::{BrushShape, EditOp, TerrainEdit};

use crate::undo::{Command, UndoError};
use crate::viewport::ViewportCamera;
use crate::worldgen::WorldGenState;

/// Distancia máxima del rayo (m).
const RAY_MAX: f64 = 4000.0;
/// Segundos entre toques con el ratón quieto (excavar más hondo manteniendo). Cada toque
/// parte del fondo nuevo, así que un intervalo corto perfora decenas de metros en segundos.
const DAB_INTERVAL: f32 = 0.25;
/// Fracción del radio que hay que mover el pincel para un toque nuevo.
const DAB_SPACING: f64 = 0.3;

/// Qué hace el clic izquierdo en el viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SculptMode {
    /// Sin herramienta (solo cámara).
    Navigate,
    Dig,
    Add,
    Smooth,
}

/// Materiales ofrecidos al añadir (ids de `default.ron`).
const MATERIALS: [(u8, &str); 5] = [
    (3, "Tierra"),
    (2, "Hierba"),
    (1, "Roca"),
    (4, "Arena"),
    (5, "Nieve"),
];

/// Trazo terminado: ediciones añadidas desde `base_len`.
#[derive(Debug, Clone, PartialEq)]
pub struct StrokeDone {
    pub base_len: usize,
    pub edits: Vec<TerrainEdit>,
}

/// Estado de la herramienta.
#[derive(Debug, Clone)]
pub struct SculptTool {
    pub mode: SculptMode,
    pub shape: BrushShape,
    /// Radio del pincel (m).
    pub radius: f64,
    /// Fuerza por toque en `[0, 1]`.
    pub strength: f64,
    /// Material al añadir.
    pub material: u8,
    stroke: Option<StrokeDone>,
    last_dab: Option<DVec3>,
    since_dab: f32,
    hover: Option<DVec3>,
}

impl Default for SculptTool {
    fn default() -> Self {
        Self {
            mode: SculptMode::Navigate,
            shape: BrushShape::Sphere,
            radius: 4.0,
            strength: 1.0,
            material: 3,
            stroke: None,
            last_dab: None,
            since_dab: 0.0,
            hover: None,
        }
    }
}

impl SculptTool {
    /// Punto del terreno bajo el ratón en el último frame.
    #[must_use]
    pub fn hover(&self) -> Option<DVec3> {
        self.hover
    }

    /// Barra, pincel e input dentro del viewport `rect`. Devuelve el trazo al soltar LMB.
    pub fn viewport_ui(
        &mut self,
        ui: &mut Ui,
        response: &egui::Response,
        camera: &ViewportCamera,
        rect: Rect,
        worldgen: &mut WorldGenState,
    ) -> Option<StrokeDone> {
        let over_toolbar = self.toolbar(ui, rect);
        let (primary, secondary, ctrl, dt, pointer) = ui.input(|i| {
            (
                i.pointer.primary_down(),
                i.pointer.secondary_down(),
                i.modifiers.command,
                i.stable_dt,
                i.pointer.hover_pos(),
            )
        });

        if self.mode == SculptMode::Navigate {
            self.hover = None;
            return self.finish();
        }

        self.hover = None;
        if response.hovered()
            && !over_toolbar
            && let Some(pos) = pointer
        {
            let (origin, dir) = pointer_ray(camera, rect, pos);
            // Durante un trazo el rayo ve el terreno de antes del trazo: si no, cada toque
            // apuntaría al fondo del anterior y el trazo se hundiría en escalera.
            let count = self
                .stroke
                .as_ref()
                .map_or(worldgen.edits().len(), |s| s.base_len);
            self.hover = raycast_before(worldgen, origin, dir, count);
        }

        let painting = primary && !secondary && response.is_pointer_button_down_on();
        if painting {
            if self.stroke.is_none() {
                self.stroke = Some(StrokeDone {
                    base_len: worldgen.edits().len(),
                    edits: Vec::new(),
                });
                self.last_dab = None;
                self.since_dab = DAB_INTERVAL;
            }
            self.since_dab += dt;
            if let Some(hit) = self.hover {
                let moved = self
                    .last_dab
                    .is_none_or(|last| last.distance(hit) > self.radius * DAB_SPACING);
                if moved || self.since_dab >= DAB_INTERVAL {
                    let edit = self.edit_at(hit, ctrl);
                    worldgen.push_edits(&[edit]);
                    if let Some(stroke) = &mut self.stroke {
                        stroke.edits.push(edit);
                    }
                    self.last_dab = Some(hit);
                    self.since_dab = 0.0;
                }
            }
            ui.ctx().request_repaint();
        }

        if let Some(hit) = self.hover {
            self.draw_brush(ui, camera, rect, hit, ctrl);
            ui.ctx().request_repaint();
        }

        if painting { None } else { self.finish() }
    }

    fn finish(&mut self) -> Option<StrokeDone> {
        self.last_dab = None;
        self.stroke.take().filter(|s| !s.edits.is_empty())
    }

    /// Edición del modo actual en `center` (Ctrl invierte excavar/añadir).
    #[must_use]
    pub fn edit_at(&self, center: DVec3, invert: bool) -> TerrainEdit {
        let op = match (self.mode, invert) {
            (SculptMode::Dig, false) | (SculptMode::Add, true) => EditOp::Dig,
            (SculptMode::Add, false) | (SculptMode::Dig, true) => EditOp::Add {
                material: self.material,
            },
            (SculptMode::Smooth | SculptMode::Navigate, _) => EditOp::Smooth,
        };
        TerrainEdit {
            op,
            shape: self.shape,
            center: center.to_array(),
            radius: self.radius,
            strength: self.strength,
        }
    }

    /// Barra de herramienta arriba a la derecha. `true` si el ratón está sobre ella.
    fn toolbar(&mut self, ui: &mut Ui, rect: Rect) -> bool {
        let width = 250.0;
        let bar = Rect::from_min_size(
            pos2(rect.right() - width - 8.0, rect.top() + 6.0),
            vec2(width, 150.0),
        );
        let mut child = ui.new_child(UiBuilder::new().max_rect(bar));
        let inner = egui::Frame::popup(child.style()).show(&mut child, |ui| {
            ui.horizontal(|ui| {
                for (mode, label, tip) in [
                    (SculptMode::Navigate, "Navegar", "Solo cámara"),
                    (SculptMode::Dig, "Excavar", "LMB excava (Ctrl: añade)"),
                    (SculptMode::Add, "Añadir", "LMB añade (Ctrl: excava)"),
                    (SculptMode::Smooth, "Suavizar", "LMB suaviza"),
                ] {
                    ui.selectable_value(&mut self.mode, mode, label)
                        .on_hover_text(tip);
                }
            });
            if self.mode != SculptMode::Navigate {
                ui.horizontal(|ui| {
                    ui.label("Forma");
                    ui.selectable_value(&mut self.shape, BrushShape::Sphere, "Esfera");
                    ui.selectable_value(&mut self.shape, BrushShape::Box, "Caja");
                });
                ui.add(egui::Slider::new(&mut self.radius, 0.5..=32.0).text("Radio (m)"));
                ui.add(egui::Slider::new(&mut self.strength, 0.05..=1.0).text("Fuerza"));
                if self.mode == SculptMode::Add || self.mode == SculptMode::Dig {
                    let current = MATERIALS
                        .iter()
                        .find(|(id, _)| *id == self.material)
                        .map_or("?", |(_, n)| n);
                    egui::ComboBox::from_label("Material")
                        .selected_text(current)
                        .show_ui(ui, |ui| {
                            for (id, name) in MATERIALS {
                                ui.selectable_value(&mut self.material, id, name);
                            }
                        });
                }
            }
        });
        inner.response.hovered() || inner.response.contains_pointer()
    }

    /// Anillo del pincel proyectado sobre el terreno.
    fn draw_brush(&self, ui: &Ui, camera: &ViewportCamera, rect: Rect, hit: DVec3, invert: bool) {
        let digging = matches!(self.edit_at(hit, invert).op, EditOp::Dig | EditOp::Smooth);
        let color = if digging {
            Color32::from_rgb(255, 140, 60)
        } else {
            Color32::from_rgb(90, 200, 255)
        };
        let view_proj = camera.view_projection(rect.width() / rect.height().max(1.0));
        let project = |p: DVec3| -> Option<egui::Pos2> {
            let clip = view_proj * Vec4::from((p.as_vec3(), 1.0));
            if clip.w <= 1e-4 {
                return None;
            }
            let ndc = clip.truncate() / clip.w;
            Some(pos2(
                rect.center().x + ndc.x * rect.width() * 0.5,
                rect.center().y - ndc.y * rect.height() * 0.5,
            ))
        };
        let painter = ui.painter_at(rect);
        let segments = 40;
        let mut points = Vec::with_capacity(segments + 1);
        for i in 0..=segments {
            #[allow(clippy::cast_precision_loss)]
            let a = std::f64::consts::TAU * i as f64 / segments as f64;
            let p = hit + DVec3::new(a.cos(), 0.0, a.sin()) * self.radius;
            if let Some(s) = project(p) {
                points.push(s);
            }
        }
        painter.add(egui::Shape::line(points, Stroke::new(1.5, color)));
        if let Some(c) = project(hit) {
            painter.circle_filled(c, 2.5, color);
        }
    }
}

/// Rayo (origen, dirección unitaria) desde la cámara por el punto `pos` del viewport.
#[must_use]
pub fn pointer_ray(camera: &ViewportCamera, rect: Rect, pos: egui::Pos2) -> (DVec3, DVec3) {
    let aspect = rect.width() / rect.height().max(1.0);
    let x = (pos.x - rect.center().x) / (rect.width() * 0.5).max(1.0);
    let y = -(pos.y - rect.center().y) / (rect.height() * 0.5).max(1.0);
    let t = (camera.fov_y * 0.5).tan();
    let dir: Vec3 = camera.forward() + camera.right() * (x * t * aspect) + camera.up() * (y * t);
    (
        camera.eye().as_dvec3(),
        dir.as_dvec3().try_normalize().unwrap_or(DVec3::NEG_Y),
    )
}

/// Primer punto sólido del campo (grafo + ediciones) a lo largo del rayo.
#[must_use]
pub fn raycast(worldgen: &WorldGenState, origin: DVec3, dir: DVec3) -> Option<DVec3> {
    raycast_before(worldgen, origin, dir, worldgen.edits().len())
}

/// Como [`raycast`] contando solo las primeras `count` ediciones.
#[must_use]
pub fn raycast_before(
    worldgen: &WorldGenState,
    origin: DVec3,
    dir: DVec3,
    count: usize,
) -> Option<DVec3> {
    let density = |p: DVec3| worldgen.density_before(p, count);
    let mut t = 0.0;
    let mut prev_t = 0.0;
    let mut d = density(origin)?;
    if d > 0.0 {
        return None; // la cámara está dentro del terreno
    }
    while t < RAY_MAX {
        // La densidad es ~metros bajo la superficie: pasos proporcionales, acotados.
        let step = (d.abs() * 0.5).clamp(0.25, 16.0);
        prev_t = t;
        t += step;
        d = density(origin + dir * t)?;
        if d > 0.0 {
            break;
        }
    }
    if d <= 0.0 {
        return None;
    }
    // Bisección entre el último aire y el primer sólido.
    let (mut lo, mut hi) = (prev_t, t);
    for _ in 0..12 {
        let mid = f64::midpoint(lo, hi);
        if density(origin + dir * mid)? > 0.0 {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    Some(origin + dir * hi)
}

/// Un trazo como paso de deshacer.
pub struct StrokeCommand {
    stroke: StrokeDone,
}

impl StrokeCommand {
    #[must_use]
    pub fn new(stroke: StrokeDone) -> Self {
        Self { stroke }
    }
}

impl Command<WorldGenState> for StrokeCommand {
    fn label(&self) -> &'static str {
        "Esculpir"
    }

    fn apply(&mut self, ctx: &mut WorldGenState) -> Result<(), UndoError> {
        if ctx.edits().len() != self.stroke.base_len {
            return Err(UndoError::Failed(
                "las ediciones del terreno no coinciden con el historial".into(),
            ));
        }
        ctx.push_edits(&self.stroke.edits);
        Ok(())
    }

    fn revert(&mut self, ctx: &mut WorldGenState) -> Result<(), UndoError> {
        if ctx.edits().len() != self.stroke.base_len + self.stroke.edits.len() {
            return Err(UndoError::Failed(
                "las ediciones del terreno no coinciden con el historial".into(),
            ));
        }
        ctx.truncate_edits(self.stroke.base_len);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ray_hits_default_terrain_from_above() {
        let state = WorldGenState::new().unwrap_or_else(|e| panic!("{e}"));
        let hit = raycast(&state, DVec3::new(0.0, 400.0, 0.0), DVec3::NEG_Y);
        let hit = hit.unwrap_or_else(|| panic!("el rayo debe tocar el suelo"));
        // Justo en la superficie: un poco más abajo es sólido, un poco más arriba aire.
        let below = state.density_at(hit - DVec3::Y * 0.1).unwrap_or(-1.0);
        let above = state.density_at(hit + DVec3::Y * 0.1).unwrap_or(1.0);
        assert!(below > 0.0 && above <= 0.0, "{below} {above}");
    }

    #[test]
    fn stroke_command_undo_redo() {
        let mut state = WorldGenState::new().unwrap_or_else(|e| panic!("{e}"));
        let tool = SculptTool {
            mode: SculptMode::Dig,
            ..SculptTool::default()
        };
        let edits = vec![tool.edit_at(DVec3::ZERO, false); 3];
        state.push_edits(&edits);
        let mut cmd = StrokeCommand::new(StrokeDone { base_len: 0, edits });
        cmd.revert(&mut state).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(state.edits().len(), 0);
        cmd.apply(&mut state).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(state.edits().len(), 3);
        // Ctrl invierte.
        assert!(matches!(
            tool.edit_at(DVec3::ZERO, true).op,
            EditOp::Add { .. }
        ));
    }

    #[test]
    fn pointer_ray_center_is_forward() {
        let camera = ViewportCamera::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let (_, dir) = pointer_ray(&camera, rect, rect.center());
        assert!((dir - camera.forward().as_dvec3()).length() < 1e-5);
    }
}
