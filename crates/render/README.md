# omega_render

Dispositivo wgpu, render graph, materiales, GPU culling e instancing.

**API pública (M1):**
- `Gpu`: instancia, adapter, device, queue y surface; `new(window, w, h)`, `resize(w, h)`,
  `surface_format()`, `ui_format()` (superficie sin sRGB, para egui).
- Frame con varios pases: `Gpu::begin_frame() -> Result<Option<Frame>, RenderError>`
  (`None` = saltar frame), grabar pases en `frame.encoder` sobre `frame.view` / `frame.ui_view`,
  `Frame::push_command_buffers` para buffers previos, y `Gpu::end_frame(frame)` (submit + present).
- `Gpu::clear(color)` y `clear_pass(encoder, view, color)`. Surface lost/outdated/suboptimal/timeout
  se gestionan sin `unwrap`.
- `RenderTarget`: color `Rgba8Unorm` + profundidad `Depth32Float` offscreen, redimensionable
  (`resize` devuelve `true` si recreó las texturas). Los shaders que escriben en él codifican a gamma.
- `RenderError`. Re-exporta `wgpu`.

**API pública (M3):**
- `RenderGraph<C>` (`graph`): `import(resource)`, `add_pass(name, reads, writes, fn(&mut
  CommandEncoder, &mut C))`, `compile() -> Vec<&str>` (orden topológico determinista; errores
  `GraphError`: pase duplicado, recurso sin productor, dos creadores, ciclo) y
  `execute(encoder, ctx)`. Creador = escribe sin leer (uno por recurso salvo importados);
  modificadores (leen y escriben, o recurso importado) en orden de inserción; lectores al final.
- `TerrainRenderer` (`terrain`, forward, ADR 0007): `new(&Gpu, color_format, depth_format)` /
  `from_device(..)`, `upsert(key, &TerrainMesh) -> Result<(), TerrainRenderError>`,
  `remove(key)`, `clear()`, `begin_frame()` (una vez por frame si hay varias vistas),
  `render(&mut encoder, color_view, depth_view, view_proj, camera_origin: DVec3)` con
  `LoadOp::Load` (no limpia). Offset por chunk = `key.origin_f64() - camera_origin` en `f64`
  -> `f32` (origen flotante) vía uniform con offset dinámico; `view_proj` debe estar en el
  espacio relativo a `camera_origin`. `set_palette(&[MaterialColor])` (256 materiales, colores
  arriba/lateral en lineal), `set_lighting(TerrainLighting)` (sol, ambiente, niebla).
  Chunks en `BTreeMap` (orden determinista); buffers reutilizados si la malla cabe.
- Shader `terrain.wgsl`: triplanar por material con variación procedural periódica (1024 m,
  sin pérdida de precisión lejos del origen), sol + ambiente hemisférico, niebla exp²,
  salida codificada a sRGB (targets `Rgba8Unorm`).
