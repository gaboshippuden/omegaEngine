# 0003 — Áreas del editor propias (sin `egui_dock`)

**Estado:** aceptado (M1, 2026-12-07)

## Contexto
El editor imita el modelo de Blender (spec §8.1): la ventana central se divide en áreas
rectangulares; cada área tiene una cabecera con selector de tipo de editor; las áreas se dividen y
unen arrastrando esquinas o desde un menú; los bordes se redimensionan. `egui_dock` (aprobado)
resuelve otro problema: paneles con pestañas que se acoplan arrastrando la pestaña.

## Decisión
Árbol binario propio en `omega_editor::area` (`Leaf { id, editor }` / `Split { axis, ratio, a, b }`),
serializable en RON, dibujado con egui en `omega_editor::shell`. Las operaciones del árbol son
funciones puras con tests. `egui_dock` no se usa.

## Alternativas
- `egui_dock`: pestañas y docking gratis, pero no hay "área con selector de tipo" ni dividir/unir
  por esquinas; adaptarlo costaría más que el árbol y la lógica del editor dejaría de ser propia.
- Áreas en rejilla fija: no permite layouts arbitrarios.

## Consecuencias
Más código propio en el shell (bordes, esquinas, menús), a cambio de control total y de que el
layout persistido sea un formato nuestro y estable (`editor_layout.ron` versionado).
`egui_dock` queda en la lista aprobada por si un editor concreto necesita pestañas internas.
