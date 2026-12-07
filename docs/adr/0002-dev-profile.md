# 0002 — Perfil de compilación dev

**Estado:** aceptado (M0, 2026-12-07)

## Contexto
En debug puro (`opt-level = 0`) wgpu, el ruido y el mallado son órdenes de magnitud más lentos;
el editor sería inutilizable para iterar sobre generación procedural.

## Decisión
```toml
[profile.dev]
opt-level = 1            # nuestro código: depurable y razonablemente rápido

[profile.dev.package."*"]
opt-level = 3            # dependencias externas: optimizadas (se compilan una vez)
```

## Alternativas
- `opt-level = 0` en todo: compilación incremental algo más rápida, runtime inaceptable.
- Usar siempre `--release`: pierde debug assertions y comprobaciones de overflow.

## Consecuencias
La primera compilación completa es más lenta; las incrementales apenas cambian.
Los tests de hash dorado deben dar el mismo resultado en dev y release (determinismo no depende
del nivel de optimización; ojo con operaciones de punto flotante fusionadas: no usar `mul_add`
implícito ni fast-math).
