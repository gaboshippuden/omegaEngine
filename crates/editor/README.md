# omega_editor

Editor estilo Blender: workspaces, áreas, herramientas, undo y play-in-editor.

## Módulos (M1)

| Módulo | Responsabilidad |
|---|---|
| `area` | Árbol binario de áreas (`AreaNode::Leaf` / `Split`), `EditorType`, `SplitAxis`, `AreaIdGen`. Dividir, unir, cambiar editor, proporciones. Puro, sin egui. |
| `workspace` | `Workspace { name, root }` y `Workspaces` (lista, activo, generador de ids compartido). Crear, renombrar, duplicar, reordenar, borrar. Los 9 workspaces por defecto de la spec §8.2. |
| `layout` | Persistencia RON versionada (`editor_layout.ron`). |
| `shell` | `EditorShell`: barra superior, árbol de áreas y barra de estado con egui. |
| `viewport` | Viewport 3D (implementa `EditorHost`). |
| `host` | Contrato `EditorHost`, `AreaId`, `FrameStats`. |

## API pública del shell

```rust
// Arranque
let path = std::path::Path::new(omega_editor::layout::LAYOUT_FILE_NAME);
let (workspaces, warning) = omega_editor::layout::load_or_default(path);
let mut shell = omega_editor::shell::EditorShell::new(workspaces);
if let Some(w) = warning { shell.set_message(w); }

// Cada frame, dentro de Context::run_pass (o begin_pass/end_pass):
shell.ui(ctx, &mut host, &stats);
// ...o dentro de Context::run_ui, con la Ui raíz:
shell.ui_in(ui, &mut host, &stats);

// Tras el frame:
if let Some(reason) = shell.take_save_request() {
    match omega_editor::layout::save(path, shell.workspaces()) {
        Ok(()) if reason == SaveRequest::User => shell.set_message("Layout guardado"),
        Ok(()) => {}
        Err(e) => shell.set_message(e.to_string()),
    }
}
if shell.take_quit_request() { /* cerrar la app (guardar antes) */ }
```

- `ShellAction` + `EditorShell::apply` permiten disparar las mismas acciones desde atajos.
- `set_workspaces` / `workspaces` para cargar/guardar a mano.

## Decisiones

- `SplitAxis::LeftRight` = hijos lado a lado ("Dividir vertical" en Blender);
  `TopBottom` = apilados. `ratio` es la fracción de `a` (izquierda/arriba), en `[0.05, 0.95]`.
- Los `AreaId` salen de un contador monótono en `Workspaces`: únicos entre todos los
  workspaces (el viewport guarda estado por `AreaId`). Duplicar asigna ids nuevos.
  "Restaurar layout por defecto" reinicia los ids desde 0.
- Unir por menú elimina el área y su hermana ocupa el sitio. Unir arrastrando la esquina
  solo se permite si el área destino es hermana (comparten borde completo); si no, se
  muestra un aviso.
- Gesto de esquina: zona de 12 px arriba-izquierda de cada área. Arrastrar hacia dentro
  divide en la dirección dominante; soltar sobre otra área la absorbe.
- Archivo inexistente: layout por defecto sin aviso. Corrupto, de otra versión o con ids
  duplicados: por defecto + aviso. Se guarda escribiendo un `.ron.tmp` y renombrando.
- Editores aún inexistentes en los layouts por defecto: editor de reglas → `NodeEditor`,
  preview en esfera → `Viewport3d`, gráfica del director → `Timeline`, lista de hordas y
  de clips → `Outliner`, jobs/memoria/GPU → `Profiler`.
