# ADR 0005 — Alcance: motor procedural genérico

- Estado: aceptado (ampliado por ADR 0008: el juego vive en un proyecto del usuario, fuera del motor; `crates/game` se elimina)
- Fecha: 2026-12-07

## Contexto

La especificación original describía "un motor procedural de zombies". El usuario aclaró que el motor se usará en muchos proyectos futuros; el juego de supervivencia de zombies es solo el primero.

## Decisión

- omegaEngine es un **motor procedural genérico**.
- Los crates del motor (`core`, `ecs`, `reflect`, `jobs`, `platform`, `render`, `procgen`, `world`, `physics`, `ai`, `audio`, `assets`, `save`, `editor_ui`, `editor`) no contienen lógica, nombres ni contenido específicos de ningún juego.
- El juego de zombies es el **proyecto de referencia**: vive en `crates/game` + `apps/game` y, más adelante, fuera del repositorio del motor.
- Donde la spec menciona zombies/hordas en un sistema del motor, se implementa la capacidad genérica (agentes, multitudes, LOD de simulación, grupos abstractos) y el juego la especializa.
- Los objetivos de rendimiento con zombies (500 activos a 60 fps) se mantienen como criterio de validación con el proyecto de referencia.

## Consecuencias

- Las APIs del motor se diseñan pensando en reutilización (p. ej. componentes y sistemas registrables por el juego, no tipos fijos en el motor).
- Los workspaces del editor específicos de un juego (p. ej. "Horde / AI") deben poder registrarse desde el proyecto, no estar cableados en el motor.
- Cuando el juego salga del repositorio, el motor se consumirá como dependencia de Cargo.
