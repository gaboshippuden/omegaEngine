// Terreno: iluminación direccional + ambiente hemisférico, color triplanar por material con
// variación procedural, niebla por distancia. Forward (ADR 0007).
//
// Espacios:
// - Las posiciones de vértice son relativas al origen del chunk (f32 exactas).
// - `chunk.offset` = origen del chunk - origen flotante de la cámara (calculado en f64 en CPU):
//   `rel` es la posición relativa al origen flotante, la misma en la que está `view_proj`.
// - `chunk.wrapped` = origen del chunk módulo PERIOD (entero exacto en CPU). La variación
//   procedural usa `posición local + wrapped`, con ruido periódico de periodo PERIOD: no hay
//   pérdida de precisión lejos del origen del mundo y no hay costuras entre chunks.
//
// El target es Rgba8Unorm leído por egui como gamma: se ilumina en lineal y se codifica a
// sRGB al final.

const PERIOD: f32 = 1024.0;
const MAX_MATERIAL: u32 = 255u;

struct Frame {
    view_proj: mat4x4<f32>,
    // xyz: ojo relativo al origen flotante.
    eye: vec4<f32>,
    // xyz: dirección hacia el sol (unitaria).
    sun_dir: vec4<f32>,
    // rgb: color * intensidad del sol (lineal).
    sun_color: vec4<f32>,
    // rgb: ambiente del cielo; w: factor del ambiente de suelo (rebote).
    ambient: vec4<f32>,
    // rgb: color de la niebla (lineal); w: densidad (1/m).
    fog_color: vec4<f32>,
    // x: nitidez triplanar, y: fuerza de la variación, z: inicio de la niebla (m).
    params: vec4<f32>,
};

// Por material `m`: colors[2m] = color de las caras hacia arriba, colors[2m + 1] = laterales.
struct Palette {
    colors: array<vec4<f32>, 512>,
};

struct Chunk {
    offset: vec4<f32>,
    wrapped: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<uniform> palette: Palette;
@group(1) @binding(0) var<uniform> chunk: Chunk;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) material: u32,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) rel: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) pattern: vec3<f32>,
    // Colores del material interpolados entre vértices: suaviza las fronteras entre
    // materiales (con `flat` cada triángulo tomaba un material y salía un damero).
    @location(3) top: vec3<f32>,
    @location(4) side: vec3<f32>,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    let rel = in.position + chunk.offset.xyz;
    out.clip = frame.view_proj * vec4<f32>(rel, 1.0);
    out.rel = rel;
    out.normal = in.normal;
    out.pattern = in.position + chunk.wrapped.xyz;
    let m = min(in.material, MAX_MATERIAL);
    out.top = palette.colors[m * 2u].rgb;
    out.side = palette.colors[m * 2u + 1u].rgb;
    return out;
}

fn hash3(c: vec3<i32>) -> f32 {
    var h = (u32(c.x) * 73856093u) ^ (u32(c.y) * 19349663u) ^ (u32(c.z) * 83492791u);
    h = (h ^ (h >> 13u)) * 1274126177u;
    h = h ^ (h >> 16u);
    return f32(h & 0xffffu) / 65535.0;
}

fn wrap_cell(i: vec2<i32>, period: i32) -> vec2<i32> {
    return ((i % period) + vec2<i32>(period)) % period;
}

// Value noise 2D periódico (periodo PERIOD metros) en [0, 1]; `plane` decorrela los planos.
fn value_noise(p: vec2<f32>, cell: f32, plane: i32) -> f32 {
    let period = i32(PERIOD / cell);
    let q = p / cell;
    let i = floor(q);
    let f = q - i;
    let u = f * f * (3.0 - 2.0 * f);
    let i0 = vec2<i32>(i);
    let c00 = wrap_cell(i0, period);
    let c11 = wrap_cell(i0 + vec2<i32>(1, 1), period);
    let a = hash3(vec3<i32>(c00.x, c00.y, plane));
    let b = hash3(vec3<i32>(c11.x, c00.y, plane));
    let c = hash3(vec3<i32>(c00.x, c11.y, plane));
    let d = hash3(vec3<i32>(c11.x, c11.y, plane));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn pattern_noise(p: vec2<f32>, plane: i32) -> f32 {
    return value_noise(p, 2.0, plane) * 0.6 + value_noise(p, 16.0, plane + 3) * 0.4;
}

// Aproximación ACES (Narkowicz 2015): evita quemar a blanco con sol intenso.
fn tonemap(c: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let cc = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((c * (a * c + b)) / (c * (cc * c + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn srgb_encode(c: vec3<f32>) -> vec3<f32> {
    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = x * 12.92;
    let hi = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, x <= vec3<f32>(0.0031308));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);

    // Pesos triplanares.
    var w = pow(abs(n), vec3<f32>(frame.params.x));
    w = w / max(w.x + w.y + w.z, 1e-5);

    let top = in.top;
    let side = in.side;
    let up = w.y * smoothstep(0.05, 0.4, n.y);
    let base = mix(side, top, up);

    let p = in.pattern;
    let v = pattern_noise(p.zy, 0) * w.x + pattern_noise(p.xz, 1) * w.y + pattern_noise(p.xy, 2) * w.z;
    let albedo = base * (1.0 + (v - 0.5) * 2.0 * frame.params.y);

    let ndl = max(dot(n, frame.sun_dir.xyz), 0.0);
    let ground = frame.ambient.rgb * frame.ambient.w;
    let ambient = mix(ground, frame.ambient.rgb, n.y * 0.5 + 0.5);
    var color = albedo * (frame.sun_color.rgb * ndl + ambient);

    let dist = length(in.rel - frame.eye.xyz);
    let fog_d = max(dist - frame.params.z, 0.0) * frame.fog_color.w;
    let fog = 1.0 - exp(-fog_d * fog_d);
    color = mix(color, frame.fog_color.rgb, fog);

    return vec4<f32>(srgb_encode(tonemap(color)), 1.0);
}
