use std::sync::mpsc;

use omega_core::math::{DVec3, I64Vec3, Mat4, Vec3};
use omega_core::voxel::{ChunkKey, TerrainMesh};

use super::*;
use crate::graph::RenderGraph;
use crate::target::{TARGET_COLOR_FORMAT, TARGET_DEPTH_FORMAT};
use omega_core::math::camera::rh::{proj::directx, view};

#[test]
fn terrain_shader_parses_and_validates() {
    let module = wgpu::naga::front::wgsl::parse_str(TERRAIN_WGSL).expect("WGSL del terreno parsea");
    wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .expect("WGSL del terreno válido");
}

#[test]
fn floating_origin_offsets_keep_precision_far_away() {
    // Chunk a ~10 000 km: en f32 absoluto el paso sería de 1 m; relativo es exacto.
    let key = ChunkKey::new(0, I64Vec3::new(312_500_000, -3, 7));
    let origin = key.origin_f64() + DVec3::new(0.25, -0.5, 1024.0);
    let offset = chunk_offset(key, origin);
    assert_eq!(offset, Vec3::new(-0.25, 0.5, -1024.0));
    // LOD alto y coordenadas negativas.
    let key = ChunkKey::new(3, I64Vec3::new(-2, 0, 1));
    assert_eq!(
        chunk_offset(key, DVec3::ZERO),
        Vec3::new(-512.0, 0.0, 256.0)
    );
}

#[test]
fn wrapped_origin_is_periodic_and_exact() {
    let near = ChunkKey::new(0, I64Vec3::new(3, -1, 40));
    assert_eq!(wrapped_origin(near), Vec3::new(96.0, 992.0, 256.0));
    // Desplazar un número entero de periodos no cambia el patrón.
    let far = ChunkKey::new(0, I64Vec3::new(3 + 32 * 1_000_000, -1 - 32 * 7, 40));
    assert_eq!(wrapped_origin(far), wrapped_origin(near));
    // Chunks de 1024 m o más: el origen siempre es múltiplo del periodo.
    let big = ChunkKey::new(5, I64Vec3::new(-123_456, 9, 1));
    assert_eq!(wrapped_origin(big), Vec3::ZERO);
    for v in wrapped_origin(ChunkKey::new(2, I64Vec3::new(-5, 11, 1 << 40))).to_array() {
        assert!((0.0..1024.0).contains(&v));
    }
}

#[test]
fn eye_is_recovered_from_view_proj() {
    let eye = Vec3::new(12.0, -3.0, 40.0);
    let view = view::look_at_mat4(eye, Vec3::new(0.0, 0.0, 0.0), Vec3::Y);
    let proj = directx::perspective(0.9, 1.5, 0.05, 10_000.0);
    let got = eye_from_view_proj(proj * view);
    assert!((got - eye).abs().max_element() < 1e-2, "{got:?}");
}

#[test]
fn vertex_bytes_layout_and_validation() {
    let mesh = quad_mesh(3);
    let mut out = Vec::new();
    write_vertices(&mesh, &mut out).unwrap();
    assert_eq!(out.len() as u64, 4 * VERTEX_STRIDE);
    let read_f32 = |at: usize| f32::from_ne_bytes(out[at..at + 4].try_into().unwrap());
    let read_int = |at: usize| u32::from_ne_bytes(out[at..at + 4].try_into().unwrap());
    // Segundo vértice: posición, normal, material.
    let v = usize::try_from(VERTEX_STRIDE).unwrap();
    assert_eq!(read_f32(v), mesh.positions[1][0]);
    assert_eq!(read_f32(v + 20), mesh.normals[1][2]);
    assert_eq!(read_int(v + 24), 3);

    let mut bad = mesh.clone();
    bad.indices.push(9);
    assert!(write_vertices(&bad, &mut out).is_err());
    let mut bad = mesh;
    bad.normals.pop();
    assert!(write_vertices(&bad, &mut out).is_err());
}

/// Cuadrado de 32×32 m en z = 0 del chunk, visto desde +Z (CCW hacia +Z).
fn quad_mesh(material: u8) -> TerrainMesh {
    TerrainMesh {
        positions: vec![
            [0.0, 0.0, 0.0],
            [32.0, 0.0, 0.0],
            [32.0, 32.0, 0.0],
            [0.0, 32.0, 0.0],
        ],
        normals: vec![[0.0, 0.0, 1.0]; 4],
        materials: vec![material; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
    }
}

/// Dispositivo de pruebas, o `None` si no hay adaptador (CI sin GPU: el test se salta).
fn test_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::default();
    let adapter = omega_core::task::block_on(
        instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
    )
    .ok()?;
    omega_core::task::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
}

struct Ctx {
    renderer: TerrainRenderer,
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    view_proj: Mat4,
    origin: DVec3,
}

#[test]
#[allow(clippy::too_many_lines)]
fn renders_far_chunk_through_graph_without_validation_errors() {
    let Some((device, queue)) = test_device() else {
        eprintln!("sin adaptador gráfico: test de render saltado");
        return;
    };
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let size = 64_u32;
    let make_texture = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let color = make_texture(
        TARGET_COLOR_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let depth = make_texture(TARGET_DEPTH_FORMAT, wgpu::TextureUsages::RENDER_ATTACHMENT);

    let mut renderer =
        TerrainRenderer::from_device(&device, &queue, TARGET_COLOR_FORMAT, TARGET_DEPTH_FORMAT);
    // Chunk a 10 000 km del origen del mundo; el origen flotante está en su esquina.
    let key = ChunkKey::new(0, I64Vec3::new(312_500_000, 0, 0));
    renderer.upsert(key, &quad_mesh(0)).unwrap();
    // Reemplazo con la misma malla: reutiliza buffers.
    renderer.upsert(key, &quad_mesh(1)).unwrap();
    renderer
        .upsert(ChunkKey::new(0, I64Vec3::new(0, 5, 0)), &quad_mesh(2))
        .unwrap();
    assert_eq!(renderer.chunk_count(), 2);
    assert_eq!(renderer.triangle_count(), 4);

    let view = view::look_at_mat4(
        Vec3::new(16.0, 16.0, 40.0),
        Vec3::new(16.0, 16.0, 0.0),
        Vec3::Y,
    );
    let proj = directx::perspective(1.0, 1.0, 0.1, 1000.0);
    let mut ctx = Ctx {
        renderer,
        color: color.create_view(&wgpu::TextureViewDescriptor::default()),
        depth: depth.create_view(&wgpu::TextureViewDescriptor::default()),
        view_proj: proj * view,
        origin: key.origin_f64(),
    };

    let mut graph = RenderGraph::<Ctx>::new();
    graph.import("color");
    graph.import("depth");
    graph
        .add_pass(
            "clear",
            &[],
            &["color", "depth"],
            |encoder, ctx: &mut Ctx| {
                clear_both(encoder, &ctx.color, &ctx.depth);
            },
        )
        .unwrap();
    graph
        .add_pass(
            "terrain",
            &["color", "depth"],
            &["color", "depth"],
            |encoder, ctx: &mut Ctx| {
                ctx.renderer.begin_frame();
                ctx.renderer
                    .render(encoder, &ctx.color, &ctx.depth, ctx.view_proj, ctx.origin);
                // Segunda vista en el mismo encoder: ranuras propias.
                ctx.renderer
                    .render(encoder, &ctx.color, &ctx.depth, ctx.view_proj, ctx.origin);
            },
        )
        .unwrap();

    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(size * size * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    graph.execute(&mut encoder, &mut ctx).unwrap();
    encoder.copy_texture_to_buffer(
        color.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 4),
                rows_per_image: Some(size),
            },
        },
        wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);

    let (tx, rx) = mpsc::channel();
    readback.map_async(wgpu::MapMode::Read, .., move |r| {
        let _ = tx.send(r);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    rx.recv().expect("callback").expect("map");
    let error = omega_core::task::block_on(scope.pop());
    assert!(error.is_none(), "error de validación: {error:?}");

    let data = readback.get_mapped_range(..).expect("mapped");
    let pixel = |x: u32, y: u32| {
        let i = ((y * size + x) * 4) as usize;
        [data[i], data[i + 1], data[i + 2], data[i + 3]]
    };
    let center = pixel(size / 2, size / 2);
    let corner = pixel(0, 0);
    // El centro es terreno (no el magenta de fondo); la esquina sigue siendo fondo.
    assert_ne!(center, [255, 0, 255, 255], "el terreno no se dibujó");
    assert_eq!(center[3], 255);
    assert_eq!(corner, [255, 0, 255, 255]);
}

fn clear_both(
    encoder: &mut wgpu::CommandEncoder,
    color: &wgpu::TextureView,
    depth: &wgpu::TextureView,
) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: 1.0,
                    g: 0.0,
                    b: 1.0,
                    a: 1.0,
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    });
}
