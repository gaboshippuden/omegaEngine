use omega_core::math::{EulerRot, Mat4, Quat, Vec3};
use omega_reflect::Reflect;

/// Posición, rotación y escala locales de una entidad (relativas al origen flotante).
#[derive(Debug, Clone, Copy, PartialEq, Reflect)]
pub struct Transform {
    #[reflect(step = 0.1, tooltip = "Metros, relativo al origen flotante")]
    pub translation: Vec3,
    #[reflect(step = 1.0, tooltip = "Euler XYZ en grados")]
    pub rotation_deg: Vec3,
    #[reflect(step = 0.01)]
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation_deg: Vec3::ZERO,
            scale: Vec3::ONE,
        }
    }
}

impl Transform {
    #[must_use]
    pub fn from_translation(translation: Vec3) -> Self {
        Self {
            translation,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn rotation(&self) -> Quat {
        let r = self.rotation_deg * (std::f32::consts::PI / 180.0);
        Quat::from_euler(EulerRot::XYZ, r.x, r.y, r.z)
    }

    #[must_use]
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation(), self.translation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_identity() {
        assert_eq!(Transform::default().matrix(), Mat4::IDENTITY);
    }

    #[test]
    fn reflect_exposes_fields() {
        let t = Transform::default();
        let r: &dyn omega_reflect::Reflect = &t;
        assert_eq!(r.type_info().short_name, "Transform");
        assert!(r.field("scale").is_some());
        assert_eq!(r.type_info().fields().len(), 3);
    }
}
