//! Pipeline del grid infinito del Viewport 3D.

use std::num::NonZeroU64;

use omega_render::wgpu;
use omega_render::{RenderTarget, TARGET_COLOR_FORMAT, TARGET_DEPTH_FORMAT};

use super::camera::ViewportCamera;

/// Código WGSL del grid.
pub const GRID_WGSL: &str = include_str!("grid.wgsl");

/// Tamaño del bloque de uniforms: 2 `mat4` + 2 `vec4` de `f32`.
pub const GRID_UNIFORM_SIZE: usize = (16 + 16 + 4 + 4) * 4;

/// Paso de las líneas menores y mayores en metros.
const MINOR_SPACING: f32 = 1.0;
const MAJOR_SPACING: f32 = 10.0;

/// Uniforms del grid para `camera` con relación de aspecto `aspect`, en el layout de
/// `grid.wgsl` (`inv_view_proj`, `view_proj`, `eye`, `params`).
#[must_use]
pub fn grid_uniforms(camera: &ViewportCamera, aspect: f32) -> [u8; GRID_UNIFORM_SIZE] {
    let view_proj = camera.view_projection(aspect);
    let inv_view_proj = view_proj.inverse();
    let eye = camera.eye();
    // El grid se desvanece más lejos cuanto más alta está la cámara.
    let fade_distance = (eye.y.abs() * 30.0).clamp(60.0, camera.far * 0.5);
    let mut floats = [0.0_f32; GRID_UNIFORM_SIZE / 4];
    floats[..16].copy_from_slice(&inv_view_proj.to_cols_array());
    floats[16..32].copy_from_slice(&view_proj.to_cols_array());
    floats[32..36].copy_from_slice(&[eye.x, eye.y, eye.z, 1.0]);
    floats[36..40].copy_from_slice(&[fade_distance, MINOR_SPACING, MAJOR_SPACING, 0.0]);
    let mut bytes = [0_u8; GRID_UNIFORM_SIZE];
    for (chunk, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(floats) {
        chunk.copy_from_slice(&value.to_ne_bytes());
    }
    bytes
}

/// Pipeline compartido por todos los viewports.
pub struct GridPipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

/// Recursos de uniforms de un viewport.
pub struct GridBindings {
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

impl GridPipeline {
    #[must_use]
    pub fn new(device: &wgpu::Device) -> Self {
        omega_core::profile_function!();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("viewport_grid"),
            source: wgpu::ShaderSource::Wgsl(GRID_WGSL.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("viewport_grid"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(GRID_UNIFORM_SIZE as u64),
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("viewport_grid"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("viewport_grid"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: TARGET_DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: TARGET_COLOR_FORMAT,
                    // Alfa del target siempre 1: egui lo muestra opaco.
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendState::ALPHA_BLENDING.color,
                        alpha: wgpu::BlendComponent::OVER,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline, layout }
    }

    /// Crea el buffer de uniforms y su bind group para un viewport.
    #[must_use]
    pub fn create_bindings(&self, device: &wgpu::Device) -> GridBindings {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("viewport_grid_uniforms"),
            size: GRID_UNIFORM_SIZE as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("viewport_grid"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        GridBindings { buffer, bind_group }
    }

    /// Limpia `target` con `background` (color en gamma) y dibuja el grid de `camera`.
    pub fn draw(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        bindings: &GridBindings,
        target: &RenderTarget,
        camera: &ViewportCamera,
        background: Option<wgpu::Color>,
    ) {
        omega_core::profile_function!();
        // `None`: el target ya tiene contenido (p. ej. terreno) y el grid se compone encima
        // con test de profundidad.
        let (color_load, depth_load) = match background {
            Some(color) => (wgpu::LoadOp::Clear(color), wgpu::LoadOp::Clear(1.0)),
            None => (wgpu::LoadOp::Load, wgpu::LoadOp::Load),
        };
        queue.write_buffer(&bindings.buffer, 0, &grid_uniforms(camera, target.aspect()));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("viewport_grid"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target.color_view(),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: color_load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: target.depth_view(),
                depth_ops: Some(wgpu::Operations {
                    load: depth_load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bindings.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Limpia color y profundidad de `target`.
pub fn clear_target(
    encoder: &mut wgpu::CommandEncoder,
    target: &RenderTarget,
    background: wgpu::Color,
) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("viewport_clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target.color_view(),
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(background),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: target.depth_view(),
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use omega_render::wgpu::naga;

    #[test]
    fn grid_shader_parses_and_validates() {
        let module = naga::front::wgsl::parse_str(GRID_WGSL).expect("WGSL del grid parsea");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .expect("WGSL del grid válido");
    }

    #[test]
    fn uniforms_layout_matches_camera() {
        let camera = ViewportCamera::default();
        let bytes = grid_uniforms(&camera, 1.5);
        let read = |i: usize| {
            let mut b = [0_u8; 4];
            b.copy_from_slice(&bytes[i * 4..i * 4 + 4]);
            f32::from_ne_bytes(b)
        };
        let eye = camera.eye();
        assert!((read(32) - eye.x).abs() < 1e-5);
        assert!((read(33) - eye.y).abs() < 1e-5);
        assert!((read(34) - eye.z).abs() < 1e-5);
        assert!((read(37) - MINOR_SPACING).abs() < f32::EPSILON);
        assert!((read(38) - MAJOR_SPACING).abs() < f32::EPSILON);
        // inv_view_proj * view_proj = identidad (columna 0, fila 0 del producto ~ 1).
        let vp = camera.view_projection(1.5);
        let inv = omega_core::math::Mat4::from_cols_array(&std::array::from_fn(read));
        let id = inv * vp;
        assert!(id.abs_diff_eq(omega_core::math::Mat4::IDENTITY, 1e-3));
    }
}
