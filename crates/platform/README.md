# omega_platform

Ventana, input, tiempo y bucle principal sobre `winit`.

**API pública:**
- Trait `App` (`init`, `resize`, `frame`, `window_event`) que implementa cada binario.
  `window_event` devuelve `true` si la app consumió el evento (p. ej. egui lo capturó); entonces
  no llega a `Input`. Cerrar, resize, redraw, foco y teclas soltadas se procesan siempre.
- `run(WindowConfig, app)`: crea la ventana, corre el bucle y devuelve el primer error de la app.
- `Time` (delta, elapsed, frame) e `Input` (teclas pulsadas / recién pulsadas).
- Re-exporta `winit` para que los binarios usen la misma versión.
