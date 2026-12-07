# 0007 — Render forward para el terreno (M3)

**Estado:** aceptado (M3, 2026-12-07). Revisable cuando haya muchas luces o sombras.

## Contexto
La spec (§7.7) deja abierto "deferred o forward+, decidir en ADR tras el prototipo". En M3
solo hay terreno opaco con una luz direccional, ambiente y niebla, dibujado en el target
offscreen de cada viewport (`Rgba8Unorm` + `Depth32Float`, ADR 0004) después del pase que
limpia y pinta el grid. Hace falta también un render graph mínimo propio.

## Decisión
- **Forward simple** en un solo pase: cada chunk se dibuja con su buffer de vértices/índices
  y el fragment shader calcula color triplanar por material, sol + ambiente hemisférico y
  niebla, y codifica a sRGB (el target lo muestra egui como gamma).
- El pase de terreno usa `LoadOp::Load` en color y profundidad: no limpia; quien lo llama
  ordena los pases (en el editor, primero grid con `Clear`).
- **Origen flotante en el render:** el offset de cada chunk es `origen_chunk - camera_origin`
  calculado en `f64` y pasado como `f32` en un uniform con offset dinámico; las posiciones de
  malla son relativas al chunk. La variación procedural usa el origen del chunk módulo
  1024 m (entero exacto) más la posición local, con ruido periódico, así que no pierde
  precisión lejos del origen del mundo.
- **Render graph mínimo:** pases con nombre que declaran recursos leídos/escritos (nombres,
  sin asignación de memoria todavía), recursos importados para targets externos, orden
  topológico determinista (Kahn con desempate por inserción) y detección de ciclos.

## Alternativas
- **Deferred:** G-buffer (albedo, normal, profundidad) y pase de luz. Ventaja con muchas
  luces; hoy cuesta ancho de banda y memoria por viewport sin beneficio (una luz), complica
  transparencias y MSAA.
- **Forward+ (clustered):** culling de luces por tiles/clusters en compute. Es el candidato
  natural cuando lleguen luces puntuales (linternas, disparos, fuegos) porque mantiene el
  forward actual; se pospone hasta que existan esas luces.
- Usar un render graph de terceros o un motor: descartado por la regla "desde cero".

## Consecuencias
- Simple y barato para M3; el mismo shader sirve en todos los viewports.
- Revisar esta decisión al añadir: luces puntuales en cantidad (forward+), sombras en cascada
  (pase de profundidad por cascada, encaja en el graph), SSAO o post-proceso (necesitarán
  recursos transitorios en el graph).
- Pendiente: frustum culling por chunk (hoy se dibujan todos), texturas reales de material
  (hoy colores de paleta) y hot-reload del WGSL.
