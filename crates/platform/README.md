# omega_platform

Ventana, input, tiempo y bucle principal sobre `winit`.

**API pública (M0):**
- Trait `App` (`init`, `resize`, `frame`, `window_event`) que implementa cada binario.
- `run(WindowConfig, app)`: crea la ventana, corre el bucle y devuelve el primer error de la app.
- `Time` (delta, elapsed, frame) e `Input` (teclas pulsadas / recién pulsadas).
- Re-exporta `winit` para que los binarios usen la misma versión.
