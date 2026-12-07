# 0004 — Viewport 3D como render offscreen mostrado en egui

**Estado:** aceptado (M1, 2026-12-07)

## Contexto
Cualquier área puede ser un Viewport 3D (y puede haber varios a la vez). La UI es egui sobre wgpu.
Hay que componer el render 3D con la UI.

## Decisión
Cada área Viewport tiene su propio render target offscreen (color + depth) del tamaño en píxeles
del área. El shell llama a `EditorHost::viewport_3d(ui, area)`, que reserva el rect, procesa el
input de cámara y muestra la textura del target como imagen egui (textura nativa registrada en
`egui-wgpu`). Después del pase de egui la app pide al host que redimensione targets y dibuje la
escena (M1: grid infinito) en cada uno. Una latencia de un frame en el tamaño es aceptable.

## Alternativas
- Callback de pintado de egui (`egui_wgpu::Callback`) dibujando directamente en el pase de egui:
  sin copia, pero el render 3D quedaría dentro del pase de UI, sin depth propio y difícil de
  convertir en render graph.
- Un único viewport a pantalla completa con la UI encima: rompe el modelo de áreas.

## Consecuencias
Coste de memoria por target (aceptable con pocos viewports). El render 3D queda desacoplado de la
UI y encaja con el futuro render graph (§7.7): el target del viewport será la salida del grafo.
