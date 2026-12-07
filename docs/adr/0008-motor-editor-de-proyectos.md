# ADR 0008 — El motor como editor de proyectos, con gameplay en Rust y recarga en caliente

- Estado: aceptado
- Fecha: 2026-12-07
- Amplía: ADR 0005 (motor genérico)

## Contexto

Hasta M4 la hoja de ruta asumía que la lógica del juego de referencia (zombies) se escribía como código dentro del repositorio del motor (`crates/game`). El usuario quiere un motor tipo Unity/Godot: un editor con todas las herramientas para que **él** construya sus juegos, sin que el juego viva en el motor. Para escribir la lógica eligió **Rust con recarga en caliente** frente a nodos visuales o un lenguaje de script.

## Decisión

1. **Proyectos.** Cada juego es una carpeta de proyecto independiente del repositorio del motor:

   ```
   MiJuego/
     project.oeproj        RON: nombre, versión del motor, escena inicial, ajustes
     editor_layout.ron     layout del editor de este proyecto
     scenes/*.oescene      escenas (RON, generadas con la reflexión)
     prefabs/*.oeprefab    entidades reutilizables
     worlds/*.oef          mundos: semilla + grafo + deltas (formato de M4)
     worldgen/*.ron        grafos de densidad del proyecto
     assets/               fuentes (glTF, texturas, audio)
     game/                 crate Rust del proyecto (cdylib): componentes y sistemas
   ```

   El editor arranca en un gestor de proyectos (crear / abrir / recientes).

2. **Gameplay en Rust.** El crate `game/` del proyecto se genera desde una plantilla, depende de los crates del motor y registra sus componentes (`#[derive(Component, Reflect)]`) y sistemas con una macro. El editor lo compila con `cargo build` y lo carga como librería dinámica; los errores de compilación salen en la Consola.

3. **Recarga en caliente.** Al guardar un `.rs` del proyecto el editor recompila. Antes de descargar la librería serializa con la reflexión los componentes de tipos del proyecto, quita sus registros (reflexión, ECS, sistemas), descarga, carga la nueva versión, vuelve a registrar y deserializa. Nada del motor puede conservar punteros (`&'static TypeInfo`, `fn`, drop de columnas) a código de una librería descargada.

4. **ABI.** Rust no tiene ABI estable: editor y librería deben compilarse con el mismo `rustc` y la misma versión del motor. La librería exporta una función de entrada con una huella (versión de rustc + versión del motor); el editor rechaza cargarla si no coincide. La carga dinámica usa FFI propia sobre `LoadLibraryW` / `dlopen` (módulo FFI, `unsafe` permitido con `// SAFETY:`), sin dependencias nuevas.

5. **Runtime.** `apps/game` deja de ser el juego de zombies y pasa a ser el runtime genérico que carga un proyecto exportado. `crates/game` se elimina; su papel lo toma la plantilla de proyecto.

6. **Juego de referencia.** El juego de zombies será el primer proyecto del usuario, fuera del repositorio del motor, construido con las herramientas del editor. Los objetivos de rendimiento (500 agentes a 60 fps) se validan con él.

## Alternativas

- **Nodos visuales (tipo Blueprints).** Reutilizaría el editor de nodos, pero limita lo complejo y es lento en caliente. Puede añadirse después encima de la misma API.
- **Lenguaje de script embebido (Lua, Rhai) o propio.** Añade una dependencia o meses de trabajo y una frontera de rendimiento.
- **Lógica en el repositorio del motor (plan anterior).** Obliga a tocar el motor para cada juego; descartada.

## Consecuencias

- Hoja de ruta reordenada (spec §10): M5 Proyectos y escenas, M6 Gameplay en Rust con recarga en caliente, M7 Jugador y play-in-editor, M8 Assets, M9 Agentes y multitudes, M10 Población y ciudades, M11 Exportar y sistemas de juego.
- Rutas fijas al repositorio del motor (`assets/worldgen/default.ron`, `editor_layout.ron` en el directorio actual) pasan a ser relativas al proyecto; el grafo por defecto queda como plantilla del motor.
- La lógica del editor sale de `apps/editor` a `omega_editor`, que expone la app completa.
- El registro de reflexión y el ECS necesitan poder **quitar** tipos (protocolo de descarga, M6).
- Para editar lógica hace falta el toolchain de Rust instalado; el juego exportado no lo necesita.
- Workspaces con nombres de un juego concreto se renombran a la capacidad genérica ("Horde / AI" → "AI").
