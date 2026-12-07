//! Render targets offscreen (color + profundidad), redimensionables.
//!
//! Pensados para viewports del editor: se dibuja en el target y su vista de color se muestra
//! como textura en la UI (egui exige `Rgba8Unorm` y espera valores en espacio gamma).

/// Formato de color de [`RenderTarget`]. Los shaders que escriben aquí deben codificar a gamma
/// (sRGB) a mano: la UI muestra la textura sin conversión.
pub const TARGET_COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Formato de profundidad de [`RenderTarget`].
pub const TARGET_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Textura de color + profundidad que se puede usar como attachment y como textura muestreable.
pub struct RenderTarget {
    label: String,
    size: (u32, u32),
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
}

impl RenderTarget {
    /// Crea un target de `width`×`height` (cada lado se ajusta a `1..=max_texture_dimension_2d`).
    #[must_use]
    pub fn new(device: &wgpu::Device, label: &str, width: u32, height: u32) -> Self {
        omega_core::profile_function!();
        let size = clamp_size(width, height, device.limits().max_texture_dimension_2d);
        let (color, color_view, depth, depth_view) = create_textures(device, label, size);
        Self {
            label: label.to_owned(),
            size,
            color,
            color_view,
            depth,
            depth_view,
        }
    }

    /// Ajusta el tamaño. Devuelve `true` si las texturas se recrearon (las vistas anteriores
    /// quedan obsoletas: hay que volver a registrarlas en la UI).
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) -> bool {
        let size = clamp_size(width, height, device.limits().max_texture_dimension_2d);
        if size == self.size {
            return false;
        }
        omega_core::profile_function!();
        let (color, color_view, depth, depth_view) = create_textures(device, &self.label, size);
        self.size = size;
        self.color = color;
        self.color_view = color_view;
        self.depth = depth;
        self.depth_view = depth_view;
        true
    }

    /// Tamaño en píxeles `(ancho, alto)`.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Relación de aspecto ancho / alto.
    #[must_use]
    #[allow(clippy::cast_precision_loss)] // tamaños de textura << 2^24
    pub fn aspect(&self) -> f32 {
        self.size.0 as f32 / self.size.1 as f32
    }

    #[must_use]
    pub fn color_texture(&self) -> &wgpu::Texture {
        &self.color
    }

    #[must_use]
    pub fn color_view(&self) -> &wgpu::TextureView {
        &self.color_view
    }

    #[must_use]
    pub fn depth_texture(&self) -> &wgpu::Texture {
        &self.depth
    }

    #[must_use]
    pub fn depth_view(&self) -> &wgpu::TextureView {
        &self.depth_view
    }
}

/// Ajusta cada lado a `1..=max`.
#[must_use]
pub fn clamp_size(width: u32, height: u32, max: u32) -> (u32, u32) {
    let max = max.max(1);
    (width.clamp(1, max), height.clamp(1, max))
}

fn create_textures(
    device: &wgpu::Device,
    label: &str,
    (width, height): (u32, u32),
) -> (
    wgpu::Texture,
    wgpu::TextureView,
    wgpu::Texture,
    wgpu::TextureView,
) {
    let extent = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let color = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(&format!("{label}_color")),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TARGET_COLOR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(&format!("{label}_depth")),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TARGET_DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let color_view = color.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    (color, color_view, depth, depth_view)
}

#[cfg(test)]
mod tests {
    use super::clamp_size;

    #[test]
    fn clamp_size_avoids_zero_and_respects_max() {
        assert_eq!(clamp_size(0, 0, 8192), (1, 1));
        assert_eq!(clamp_size(640, 480, 8192), (640, 480));
        assert_eq!(clamp_size(10_000, 20, 8192), (8192, 20));
        assert_eq!(clamp_size(5, 5, 0), (1, 1));
    }
}
