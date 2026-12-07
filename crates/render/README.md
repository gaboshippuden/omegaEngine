# omega_render

Dispositivo wgpu, render graph, materiales, GPU culling e instancing.

**API pública (M0):**
- `gpu::Gpu`: instancia, adapter, device, queue y surface; `new(window, w, h)`, `resize(w, h)`.
- `gpu::Gpu::clear(color)`: pase que limpia la pantalla. Gestiona surface lost/outdated/timeout sin `unwrap`.
- `RenderError`.
- Re-exporta `wgpu`.
