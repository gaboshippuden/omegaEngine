//! Viewport 3D: cámara orbit/fly por área y render offscreen del grid, mostrado en egui.
//!
//! Flujo por frame:
//! 1. Durante el pase de egui el shell llama a [`EditorHost::viewport_3d`] por cada área de
//!    tipo viewport: reserva el rectángulo, guarda el tamaño deseado en píxeles, procesa el
//!    input de cámara y pinta la textura del área.
//! 2. Después del pase de egui y antes de pintarlo, la app llama a [`ViewportHost::render`],
//!    que crea/redimensiona los targets y dibuja el grid en cada uno.
//!
//! Controles (estilo Blender): rueda = zoom, MMB = orbitar, Shift+MMB = desplazar,
//! RMB mantenido = fly (ratón para mirar, WASD mover, Q/E bajar/subir, Shift rápido,
//! rueda cambia la velocidad).

pub mod camera;
pub mod grid;

use std::collections::BTreeMap;

use egui::{Color32, PointerButton, Rect, Sense, pos2};
use omega_core::math::{DVec3, Vec3};
use omega_editor_ui::EguiIntegration;
use omega_render::{Gpu, RenderTarget, wgpu};

use crate::terrain_view::TerrainView;
use crate::{AreaId, EditorHost};
pub use camera::ViewportCamera;
use grid::{GridBindings, GridPipeline};

/// Radianes por punto de arrastre al orbitar o mirar.
const ROTATE_SPEED: f32 = 0.008;
/// Zoom por punto de rueda (factor exponencial).
const ZOOM_SPEED: f32 = 0.0025;
/// Velocidad de fly por defecto en m/s y límites.
const FLY_SPEED: f32 = 8.0;
const FLY_SPEED_RANGE: (f32, f32) = (0.25, 500.0);
const FLY_BOOST: f32 = 4.0;
/// Paso máximo de tiempo para el movimiento fly (evita saltos tras un frame largo).
const MAX_DT: f32 = 0.1;

/// Estado de un viewport (una área).
struct Viewport {
    camera: ViewportCamera,
    fly_speed: f32,
    /// Tamaño deseado en píxeles físicos, según el último `viewport_3d`.
    desired_size: (u32, u32),
    /// Se pintó en el frame actual (si no, se liberan sus recursos de GPU).
    seen: bool,
    gpu: Option<ViewportGpu>,
}

/// Recursos de GPU de un viewport.
struct ViewportGpu {
    target: RenderTarget,
    texture: egui::TextureId,
    bindings: GridBindings,
}

impl Viewport {
    fn new(camera: ViewportCamera) -> Self {
        Self {
            camera,
            fly_speed: FLY_SPEED,
            desired_size: (0, 0),
            seen: false,
            gpu: None,
        }
    }
}

/// Implementa [`EditorHost`]: viewports 3D con render offscreen por área.
pub struct ViewportHost {
    viewports: BTreeMap<AreaId, Viewport>,
    grid: Option<GridPipeline>,
    /// Cámara inicial de los viewports nuevos.
    default_camera: ViewportCamera,
    /// Terreno procedural (si la app lo activó).
    terrain: Option<TerrainView>,
    /// Fondo en sRGB 8 bits (el target guarda valores gamma).
    background: [u8; 3],
}

impl Default for ViewportHost {
    fn default() -> Self {
        Self::new([57, 57, 57])
    }
}

impl ViewportHost {
    /// Crea el host con color de fondo `background` (sRGB, p. ej. `Theme::viewport_bg`).
    #[must_use]
    pub fn new(background: [u8; 3]) -> Self {
        Self {
            viewports: BTreeMap::new(),
            grid: None,
            default_camera: ViewportCamera::default(),
            terrain: None,
            background,
        }
    }

    /// Cambia el color de fondo (sRGB).
    pub fn set_background(&mut self, background: [u8; 3]) {
        self.background = background;
    }

    /// Cámara con la que nacen los viewports nuevos (los existentes no cambian).
    pub fn set_default_camera(&mut self, camera: ViewportCamera) {
        self.default_camera = camera;
    }

    /// Devuelve todas las cámaras a la cámara por defecto (p. ej. al abrir otro proyecto).
    pub fn reset_cameras(&mut self) {
        for viewport in self.viewports.values_mut() {
            viewport.camera = self.default_camera;
        }
    }

    /// Quita el terreno (los viewports vuelven a mostrar solo el grid).
    pub fn clear_terrain(&mut self) {
        self.terrain = None;
    }

    /// Activa el terreno procedural en todos los viewports.
    pub fn set_terrain(&mut self, terrain: TerrainView) {
        self.terrain = Some(terrain);
    }

    /// Terreno procedural, si está activo.
    #[must_use]
    pub fn terrain(&self) -> Option<&TerrainView> {
        self.terrain.as_ref()
    }

    /// Terreno procedural mutable, si está activo.
    pub fn terrain_mut(&mut self) -> Option<&mut TerrainView> {
        self.terrain.as_mut()
    }

    /// Cámara del viewport principal (el primero pintado en el último frame).
    #[must_use]
    pub fn primary_camera(&self) -> Option<&ViewportCamera> {
        self.viewports
            .values()
            .find(|v| v.seen || v.gpu.is_some())
            .map(|v| &v.camera)
    }

    /// Mueve el objetivo de todas las cámaras a `target` (conservan orientación y distancia)
    /// y el de las cámaras nuevas.
    #[allow(clippy::cast_possible_truncation)] // posiciones del editor en f32
    pub fn jump_to(&mut self, target: DVec3) {
        let t = target.as_vec3();
        self.default_camera.target = t;
        for viewport in self.viewports.values_mut() {
            viewport.camera.target = t;
        }
    }

    /// Cámara de un área, si ya se pintó alguna vez.
    #[must_use]
    pub fn camera(&self, area: AreaId) -> Option<&ViewportCamera> {
        self.viewports.get(&area).map(|v| &v.camera)
    }

    /// Cámara mutable de un área (la crea con valores por defecto si no existe).
    pub fn camera_mut(&mut self, area: AreaId) -> &mut ViewportCamera {
        &mut self
            .viewports
            .entry(area)
            .or_insert_with(|| Viewport::new(self.default_camera))
            .camera
    }

    /// Dibuja los viewports pintados en este frame. Llamar tras el pase de egui
    /// ([`EguiIntegration::run`]) y antes de [`EguiIntegration::paint`], con el encoder del frame.
    ///
    /// Crea o redimensiona los targets al tamaño pedido y actualiza sus texturas en egui.
    /// Los viewports que no se pintaron este frame liberan su GPU (conservan la cámara).
    pub fn render(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        egui: &mut EguiIntegration,
    ) {
        omega_core::profile_function!();
        let grid = self
            .grid
            .get_or_insert_with(|| GridPipeline::new(gpu.device()));
        let background = gamma_color(self.background);
        // El streaming sigue a la cámara del primer viewport visible.
        if let Some(terrain) = &mut self.terrain
            && let Some(camera) = self.viewports.values().find(|v| v.seen).map(|v| v.camera)
        {
            terrain.update(gpu, camera.eye().as_dvec3(), camera.forward().as_dvec3());
        }
        for (area, viewport) in &mut self.viewports {
            let seen = std::mem::take(&mut viewport.seen);
            let (width, height) = viewport.desired_size;
            if !seen || width == 0 || height == 0 {
                if let Some(old) = viewport.gpu.take() {
                    egui.free_texture(old.texture);
                }
                continue;
            }
            let resources = match &mut viewport.gpu {
                Some(res) => {
                    if res.target.resize(gpu.device(), width, height) {
                        egui.update_native_texture(
                            gpu,
                            res.target.color_view(),
                            wgpu::FilterMode::Linear,
                            res.texture,
                        );
                    }
                    res
                }
                slot @ None => {
                    let label = format!("viewport_{}", area.0);
                    let target = RenderTarget::new(gpu.device(), &label, width, height);
                    let texture = egui.register_native_texture(
                        gpu,
                        target.color_view(),
                        wgpu::FilterMode::Linear,
                    );
                    let bindings = grid.create_bindings(gpu.device());
                    slot.insert(ViewportGpu {
                        target,
                        texture,
                        bindings,
                    })
                }
            };
            match &mut self.terrain {
                Some(terrain) if terrain.visible() => {
                    grid::clear_target(encoder, &resources.target, terrain.sky_color());
                    terrain.draw(encoder, &resources.target, &viewport.camera);
                    grid.draw(
                        gpu.queue(),
                        encoder,
                        &resources.bindings,
                        &resources.target,
                        &viewport.camera,
                        None,
                    );
                }
                _ => grid.draw(
                    gpu.queue(),
                    encoder,
                    &resources.bindings,
                    &resources.target,
                    &viewport.camera,
                    Some(background),
                ),
            }
        }
    }
}

/// Herramienta que recibe el input y pinta encima de un viewport (p. ej. esculpir):
/// `(ui, respuesta del viewport, cámara, rectángulo)`.
pub type ViewportTool<'a> = dyn FnMut(&mut egui::Ui, &egui::Response, &ViewportCamera, Rect) + 'a;

impl ViewportHost {
    /// Como [`EditorHost::viewport_3d`], y después llama a `tool` con el input del área.
    pub fn viewport_3d_with(
        &mut self,
        ui: &mut egui::Ui,
        area: AreaId,
        tool: &mut ViewportTool<'_>,
    ) {
        let (response, rect) = self.viewport_3d_inner(ui, area);
        if let Some(camera) = self.camera(area).copied() {
            tool(ui, &response, &camera, rect);
        }
    }
}

impl EditorHost for ViewportHost {
    fn viewport_3d(&mut self, ui: &mut egui::Ui, area: AreaId) {
        let _ = self.viewport_3d_inner(ui, area);
    }
}

impl ViewportHost {
    fn viewport_3d_inner(&mut self, ui: &mut egui::Ui, area: AreaId) -> (egui::Response, Rect) {
        omega_core::profile_function!();
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let default_camera = self.default_camera;
        let viewport = self
            .viewports
            .entry(area)
            .or_insert_with(|| Viewport::new(default_camera));
        let pixels_per_point = ui.ctx().pixels_per_point();
        viewport.desired_size = (
            to_pixels(rect.width() * pixels_per_point),
            to_pixels(rect.height() * pixels_per_point),
        );
        viewport.seen = true;

        handle_camera_input(ui, &response, viewport, rect.height() * pixels_per_point);

        let painter = ui.painter_at(rect);
        if let Some(res) = &viewport.gpu {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.image(res.texture, rect, uv, Color32::WHITE);
        } else {
            let [r, g, b] = self.background;
            painter.rect_filled(rect, 0.0, Color32::from_rgb(r, g, b));
        }
        if let Some(terrain) = &self.terrain {
            let eye = viewport.camera.eye();
            let stats = terrain.stats();
            let (chunks, tris) = terrain.gpu_counts();
            let text = format!(
                "x {:.0}  y {:.0}  z {:.0}  ·  {:.0} m/s
chunks {chunks}  ·  {}k tris  ·  en vuelo {}  ·  cola {}",
                eye.x,
                eye.y,
                eye.z,
                viewport.fly_speed,
                tris / 1000,
                stats.in_flight,
                stats.queued,
            );
            painter.text(
                rect.left_top() + egui::vec2(8.0, 6.0),
                egui::Align2::LEFT_TOP,
                text,
                egui::FontId::monospace(11.0),
                Color32::from_black_alpha(200),
            );
        }
        (response, rect)
    }
}

/// Orbit/pan/zoom con MMB y rueda; fly con RMB mantenido.
fn handle_camera_input(
    ui: &egui::Ui,
    response: &egui::Response,
    viewport: &mut Viewport,
    height_px: f32,
) {
    let (pointer_delta, scroll, shift, secondary_down, dt) = ui.input(|i| {
        (
            i.pointer.delta(),
            i.smooth_scroll_delta.y,
            i.modifiers.shift,
            i.pointer.secondary_down(),
            i.stable_dt.min(MAX_DT),
        )
    });
    let camera = &mut viewport.camera;
    let flying = response.is_pointer_button_down_on() && secondary_down;

    if flying {
        camera.look(
            -pointer_delta.x * ROTATE_SPEED,
            pointer_delta.y * ROTATE_SPEED,
        );
        if response.hovered() && scroll != 0.0 {
            viewport.fly_speed = (viewport.fly_speed * (scroll * ZOOM_SPEED * 2.0).exp())
                .clamp(FLY_SPEED_RANGE.0, FLY_SPEED_RANGE.1);
        }
        let axis = |pos: egui::Key, neg: egui::Key| {
            ui.input(|i| {
                f32::from(u8::from(i.key_down(pos))) - f32::from(u8::from(i.key_down(neg)))
            })
        };
        let local = Vec3::new(
            axis(egui::Key::D, egui::Key::A),
            axis(egui::Key::E, egui::Key::Q),
            axis(egui::Key::W, egui::Key::S),
        );
        if local != Vec3::ZERO {
            let speed = viewport.fly_speed * if shift { FLY_BOOST } else { 1.0 };
            camera.fly(local.normalize() * speed * dt);
        }
        ui.ctx().request_repaint();
        return;
    }

    if response.dragged_by(PointerButton::Middle) {
        let delta = response.drag_delta();
        if shift {
            let ppp = ui.ctx().pixels_per_point();
            camera.pan(delta.x * ppp, delta.y * ppp, height_px);
        } else {
            camera.orbit(-delta.x * ROTATE_SPEED, delta.y * ROTATE_SPEED);
        }
    }
    if response.hovered() && scroll != 0.0 {
        camera.zoom((-scroll * ZOOM_SPEED).exp());
    }
}

/// Puntos físicos redondeados a píxeles (0 si negativo o no finito).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn to_pixels(value: f32) -> u32 {
    if value.is_finite() && value > 0.0 {
        value.round().min(16_384.0) as u32
    } else {
        0
    }
}

/// sRGB 8 bits a `wgpu::Color` sin convertir a lineal (el target guarda gamma).
fn gamma_color([r, g, b]: [u8; 3]) -> wgpu::Color {
    wgpu::Color {
        r: f64::from(r) / 255.0,
        g: f64::from(g) / 255.0,
        b: f64::from(b) / 255.0,
        a: 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_pixels_handles_edge_cases() {
        assert_eq!(to_pixels(-3.0), 0);
        assert_eq!(to_pixels(f32::NAN), 0);
        assert_eq!(to_pixels(799.6), 800);
        assert_eq!(to_pixels(1e9), 16_384);
    }

    #[test]
    fn viewport_3d_records_size_and_keeps_camera_per_area() {
        let ctx = egui::Context::default();
        let mut host = ViewportHost::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                pos2(0.0, 0.0),
                egui::vec2(640.0, 480.0),
            )),
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            host.viewport_3d(ui, AreaId(1));
        })
        .drop_without_applying_deltas();
        let viewport = host.viewports.get(&AreaId(1)).expect("viewport creado");
        assert!(viewport.seen);
        assert!(viewport.desired_size.0 > 0 && viewport.desired_size.1 > 0);
        host.camera_mut(AreaId(2)).distance = 3.0;
        assert!((host.camera(AreaId(2)).expect("existe").distance - 3.0).abs() < f32::EPSILON);
        assert!(
            (host.camera(AreaId(1)).expect("existe").distance - ViewportCamera::default().distance)
                .abs()
                < f32::EPSILON
        );
    }
}
