// Grid infinito en el plano XZ (Y arriba) con triángulo a pantalla completa.
// Cada píxel lanza un rayo desde la cámara y lo corta con y = 0. Líneas antialias con fwidth,
// cada 1 m (menores) y 10 m (mayores), eje X en rojo y eje Z en azul, desvanecidas con la
// distancia. El target es Rgba8Unorm leído por egui como gamma: los colores ya van en gamma.

struct Uniforms {
    inv_view_proj: mat4x4<f32>,
    view_proj: mat4x4<f32>,
    // xyz: posición del ojo.
    eye: vec4<f32>,
    // x: distancia de desvanecimiento, y: paso menor, z: paso mayor.
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VsOut {
    // (-1,-1), (3,-1), (-1,3): cubre la pantalla con un solo triángulo.
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    let ndc = uv * 2.0 - 1.0;
    var out: VsOut;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.ndc = ndc;
    return out;
}

fn unproject(ndc: vec2<f32>, z: f32) -> vec3<f32> {
    let p = u.inv_view_proj * vec4<f32>(ndc, z, 1.0);
    return p.xyz / p.w;
}

// Intensidad de línea para una rejilla de paso `spacing`, con antialias y desvanecida cuando
// las líneas se juntan más que un píxel.
fn grid_lines(coord: vec2<f32>, spacing: f32) -> f32 {
    let c = coord / spacing;
    let d = max(fwidth(c), vec2<f32>(1e-6));
    let g = abs(fract(c - 0.5) - 0.5) / d;
    let line = 1.0 - min(min(g.x, g.y), 1.0);
    let density = max(d.x, d.y);
    return line * (1.0 - smoothstep(0.15, 0.5, density));
}

// Intensidad de una línea de eje en `value == 0`.
fn axis_line(value: f32) -> f32 {
    let d = max(fwidth(value), 1e-6);
    return 1.0 - min(abs(value) / (1.5 * d), 1.0);
}

struct FsOut {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

@fragment
fn fs_main(in: VsOut) -> FsOut {
    let near = unproject(in.ndc, 0.0);
    let far = unproject(in.ndc, 1.0);
    let dir = far - near;
    // Sin ramas antes de las derivadas: fwidth exige control de flujo uniforme.
    let safe_dy = select(dir.y, 1e-6, abs(dir.y) < 1e-6);
    let t = -near.y / safe_dy;
    let world = near + dir * t;

    let minor = grid_lines(world.xz, u.params.y) * 0.45;
    let major = grid_lines(world.xz, u.params.z) * 0.8;
    let x_axis = axis_line(world.z);
    let z_axis = axis_line(world.x);

    let dist = length(world.xz - u.eye.xz);
    let fade = 1.0 - smoothstep(u.params.x * 0.25, u.params.x, dist);
    // Ángulos rasantes: menos contraste para evitar moiré.
    let grazing = smoothstep(0.0, 0.2, abs(normalize(dir).y));

    let line_color = vec3<f32>(0.33, 0.33, 0.33);
    let red = vec3<f32>(1.0, 0.2, 0.32);
    let blue = vec3<f32>(0.16, 0.56, 1.0);
    var color = line_color;
    color = mix(color, red, x_axis);
    color = mix(color, blue, z_axis);
    let alpha = max(max(minor, major) * grazing, max(x_axis, z_axis)) * fade;

    if (t <= 0.0 || abs(dir.y) < 1e-6 || alpha <= 0.001) {
        discard;
    }

    let clip = u.view_proj * vec4<f32>(world, 1.0);
    var out: FsOut;
    out.color = vec4<f32>(color, alpha);
    out.depth = clamp(clip.z / clip.w, 0.0, 1.0);
    return out;
}
