# omega_editor_ui

Capa sobre egui: integración winit/wgpu, tema y widgets del editor.

**API pública (M1):**
- `EguiIntegration::new(&window, &gpu)`: contexto egui + `egui-winit::State` + `egui-wgpu::Renderer`
  (pinta en `Gpu::ui_format()`, sin sRGB, como prefiere egui).
- `on_window_event(&window, &event) -> bool` (consumido), `run(&window, |ctx| ..) -> EguiOutput`,
  `paint(&gpu, &mut frame, output, clear: Option<wgpu::Color>)` sobre `frame.ui_view`.
- `register_native_texture` / `update_native_texture` / `free_texture` para mostrar
  `omega_render::RenderTarget` en egui.
- `Theme` (serde/RON): `load_or_default(path)` (archivo ausente o inválido: aviso y tema por
  defecto), `apply(&ctx)`, `visuals()`. Archivo: `assets/editor/theme.ron` (`DEFAULT_THEME_PATH`).
- Re-exporta `egui` (con `default_fonts`).
