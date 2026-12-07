//! Cámara del Viewport 3D: orbit estilo Blender y modo fly. Y hacia arriba, mano derecha.
//!
//! La cámara se define por un punto objetivo, yaw/pitch y distancia. Orbitar gira alrededor
//! del objetivo; fly gira alrededor del ojo y mueve ambos a la vez.

use omega_core::math::camera::rh::{proj::directx, view};
use omega_core::math::{Mat4, Vec3};

/// Pitch máximo (evita el gimbal en los polos).
const MAX_PITCH: f32 = 89.0_f32.to_radians();
const MIN_DISTANCE: f32 = 0.05;
const MAX_DISTANCE: f32 = 100_000.0;

/// Estado de la cámara de un viewport.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportCamera {
    /// Punto alrededor del que se orbita.
    pub target: Vec3,
    /// Giro alrededor de Y en radianes (0 = el ojo en +Z mirando a -Z).
    pub yaw: f32,
    /// Elevación en radianes (positivo = el ojo por encima del objetivo).
    pub pitch: f32,
    /// Distancia del ojo al objetivo.
    pub distance: f32,
    /// Campo de visión vertical en radianes.
    pub fov_y: f32,
    pub near: f32,
    pub far: f32,
}

impl Default for ViewportCamera {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            yaw: 45.0_f32.to_radians(),
            pitch: 30.0_f32.to_radians(),
            distance: 15.0,
            fov_y: 50.0_f32.to_radians(),
            near: 0.05,
            far: 10_000.0,
        }
    }
}

impl ViewportCamera {
    /// Dirección del objetivo al ojo (unitaria).
    #[must_use]
    pub fn back(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        Vec3::new(cp * sy, sp, cp * cy)
    }

    /// Dirección de la mirada (unitaria).
    #[must_use]
    pub fn forward(&self) -> Vec3 {
        -self.back()
    }

    /// Derecha de la cámara (unitaria, horizontal).
    #[must_use]
    pub fn right(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        Vec3::new(cy, 0.0, -sy)
    }

    /// Arriba de la cámara (unitaria, perpendicular a `forward` y `right`).
    #[must_use]
    pub fn up(&self) -> Vec3 {
        self.right().cross(self.forward())
    }

    /// Posición del ojo.
    #[must_use]
    pub fn eye(&self) -> Vec3 {
        self.target + self.back() * self.distance
    }

    /// Orbita alrededor del objetivo `delta_yaw`/`delta_pitch` radianes.
    pub fn orbit(&mut self, delta_yaw: f32, delta_pitch: f32) {
        self.yaw = wrap_angle(self.yaw + delta_yaw);
        self.pitch = (self.pitch + delta_pitch).clamp(-MAX_PITCH, MAX_PITCH);
    }

    /// Desplaza objetivo y ojo en el plano de la pantalla. `dx`/`dy` en píxeles (y hacia abajo);
    /// `viewport_height` en píxeles. El punto bajo el cursor (a la distancia del objetivo)
    /// sigue al ratón.
    pub fn pan(&mut self, dx: f32, dy: f32, viewport_height: f32) {
        let world_per_pixel =
            2.0 * self.distance * (self.fov_y * 0.5).tan() / viewport_height.max(1.0);
        self.target += (self.up() * dy - self.right() * dx) * world_per_pixel;
    }

    /// Acerca (`factor < 1`) o aleja (`factor > 1`) el ojo del objetivo.
    pub fn zoom(&mut self, factor: f32) {
        if factor.is_finite() && factor > 0.0 {
            self.distance = (self.distance * factor).clamp(MIN_DISTANCE, MAX_DISTANCE);
        }
    }

    /// Gira la vista alrededor del ojo (modo fly): el ojo no se mueve.
    pub fn look(&mut self, delta_yaw: f32, delta_pitch: f32) {
        let eye = self.eye();
        self.orbit(delta_yaw, delta_pitch);
        self.target = eye - self.back() * self.distance;
    }

    /// Mueve ojo y objetivo en ejes de cámara: `x` derecha, `y` arriba (mundo), `z` adelante.
    pub fn fly(&mut self, local: Vec3) {
        let delta = self.right() * local.x + Vec3::Y * local.y + self.forward() * local.z;
        self.target += delta;
    }

    /// Matriz de vista.
    #[must_use]
    pub fn view(&self) -> Mat4 {
        view::look_at_mat4(self.eye(), self.target, Vec3::Y)
    }

    /// Matriz de proyección perspectiva (profundidad `0..1` de wgpu).
    #[must_use]
    pub fn projection(&self, aspect: f32) -> Mat4 {
        let fov = self.fov_y.clamp(0.01, 3.1);
        let near = self.near.max(1e-4);
        directx::perspective(fov, aspect.max(1e-4), near, self.far.max(near * 2.0))
    }

    /// `projection * view`.
    #[must_use]
    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        self.projection(aspect) * self.view()
    }
}

fn wrap_angle(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (angle + PI).rem_euclid(TAU) - PI
}

#[cfg(test)]
mod tests {
    use super::*;
    use omega_core::math::Vec4;

    const EPS: f32 = 1e-4;

    fn approx(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < EPS * a.length().max(b.length()).max(1.0)
    }

    #[test]
    fn basis_is_orthonormal() {
        let mut cam = ViewportCamera::default();
        cam.orbit(0.7, -0.3);
        let (f, r, u) = (cam.forward(), cam.right(), cam.up());
        assert!((f.length() - 1.0).abs() < EPS);
        assert!((r.length() - 1.0).abs() < EPS);
        assert!((u.length() - 1.0).abs() < EPS);
        assert!(f.dot(r).abs() < EPS && f.dot(u).abs() < EPS && r.dot(u).abs() < EPS);
        assert!(u.y > 0.0, "arriba de la cámara apunta hacia +Y");
    }

    #[test]
    fn orbit_keeps_distance_to_target() {
        let mut cam = ViewportCamera {
            target: Vec3::new(3.0, 1.0, -2.0),
            ..ViewportCamera::default()
        };
        for i in 0..50 {
            #[allow(clippy::cast_precision_loss)]
            let k = i as f32;
            cam.orbit(0.37 * k, if i % 2 == 0 { 0.4 } else { -0.55 });
            assert!((cam.eye().distance(cam.target) - cam.distance).abs() < EPS * 10.0);
        }
        assert!(cam.pitch.abs() <= MAX_PITCH);
    }

    #[test]
    fn pitch_is_clamped() {
        let mut cam = ViewportCamera::default();
        cam.orbit(0.0, 10.0);
        assert!((cam.pitch - MAX_PITCH).abs() < EPS);
        cam.orbit(0.0, -20.0);
        assert!((cam.pitch + MAX_PITCH).abs() < EPS);
    }

    #[test]
    fn pan_moves_target_and_eye_together() {
        let mut cam = ViewportCamera::default();
        let (t0, e0) = (cam.target, cam.eye());
        cam.pan(100.0, 0.0, 800.0);
        let moved = cam.target - t0;
        assert!(moved.length() > 0.0);
        assert!(approx(cam.eye() - e0, moved));
        // Arrastrar a la derecha mueve la escena a la derecha: el objetivo va a la izquierda.
        assert!(moved.dot(cam.right()) < 0.0);
        assert!(moved.dot(cam.forward()).abs() < EPS);
    }

    #[test]
    fn pan_follows_cursor_at_target_depth() {
        let mut cam = ViewportCamera::default();
        let height = 600.0;
        let before = cam.target;
        cam.pan(0.0, height, height);
        // Arrastrar una pantalla entera desplaza la altura visible a la distancia del objetivo.
        let visible = 2.0 * cam.distance * (cam.fov_y * 0.5).tan();
        assert!(((cam.target - before).length() - visible).abs() < EPS * 10.0);
    }

    #[test]
    fn zoom_scales_distance_and_clamps() {
        let mut cam = ViewportCamera::default();
        cam.zoom(0.5);
        assert!((cam.distance - 7.5).abs() < EPS);
        cam.zoom(0.0);
        cam.zoom(f32::NAN);
        assert!((cam.distance - 7.5).abs() < EPS);
        cam.zoom(1e-9);
        assert!((cam.distance - MIN_DISTANCE).abs() < EPS);
    }

    #[test]
    fn look_keeps_eye_fixed() {
        let mut cam = ViewportCamera::default();
        let eye = cam.eye();
        cam.look(0.8, -0.2);
        assert!(approx(cam.eye(), eye));
    }

    #[test]
    fn fly_forward_moves_along_view() {
        let mut cam = ViewportCamera::default();
        let eye = cam.eye();
        cam.fly(Vec3::new(0.0, 0.0, 2.0));
        assert!(approx(cam.eye() - eye, cam.forward() * 2.0));
        let eye = cam.eye();
        cam.fly(Vec3::new(0.0, 1.0, 0.0));
        assert!(approx(cam.eye() - eye, Vec3::Y));
    }

    #[test]
    fn view_projection_is_sane() {
        let cam = ViewportCamera::default();
        let vp = cam.view_projection(16.0 / 9.0);
        // El objetivo cae en el centro de la pantalla, dentro del rango de profundidad.
        let clip = vp * Vec4::new(cam.target.x, cam.target.y, cam.target.z, 1.0);
        let ndc = clip / clip.w;
        assert!(ndc.x.abs() < EPS && ndc.y.abs() < EPS);
        assert!(ndc.z > 0.0 && ndc.z < 1.0);
        // Un punto detrás del ojo tiene w negativo.
        let behind = cam.eye() - cam.forward();
        let clip = vp * behind.extend(1.0);
        assert!(clip.w < 0.0);
        // La vista lleva el ojo al origen.
        let eye_view = cam.view() * cam.eye().extend(1.0);
        assert!(eye_view.truncate().length() < EPS * 10.0);
        // Más arriba en el mundo es más arriba en pantalla.
        let up = vp * (cam.target + cam.up()).extend(1.0);
        assert!(up.y / up.w > 0.0);
    }
}
