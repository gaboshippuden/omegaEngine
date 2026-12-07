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
