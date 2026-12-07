//! El shell se dibuja sin GPU con un `egui::Context` por defecto y no hace panic.

use omega_editor::area::{EditorType, SplitAxis};
use omega_editor::layout;
use omega_editor::shell::{EditorShell, SaveRequest, ShellAction};
use omega_editor::workspace::Workspaces;
use omega_editor::{AreaId, EditorHost, FrameStats};

#[derive(Default)]
struct DummyHost {
    viewport_calls: Vec<AreaId>,
    last_rect: Option<egui::Rect>,
}

impl EditorHost for DummyHost {
    fn viewport_3d(&mut self, ui: &mut egui::Ui, area: AreaId) {
        self.viewport_calls.push(area);
        self.last_rect = Some(ui.max_rect());
        ui.label("viewport");
    }
}

fn input(width: f32, height: f32) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(width, height),
        )),
        ..Default::default()
    }
}

const STATS: FrameStats = FrameStats {
    fps: 60.0,
    frame_ms: 16.6,
    seed: 1234,
    entities: 0,
    jobs_queued: 0,
    jobs_running: 0,
};

fn frame_ui(ctx: &egui::Context, shell: &mut EditorShell, host: &mut DummyHost) {
    ctx.run_ui(input(1280.0, 720.0), |ui| shell.ui_in(ui, host, &STATS))
        .drop_without_applying_deltas();
}

#[test]
fn draws_every_default_workspace_without_panic() {
    let ctx = egui::Context::default();
    let mut shell = EditorShell::default();
    let mut host = DummyHost::default();
    for index in 0..shell.workspaces().len() {
        shell.apply(ShellAction::ActivateWorkspace(index));
        for _ in 0..2 {
            frame_ui(&ctx, &mut shell, &mut host);
        }
    }
    // Todos los Viewport 3D de los workspaces se pintaron a través del host.
    let expected: Vec<AreaId> = shell
        .workspaces()
        .list()
        .iter()
        .flat_map(|w| w.root.leaves())
        .filter(|(_, e)| *e == EditorType::Viewport3d)
        .map(|(id, _)| id)
        .collect();
    for id in expected {
        assert!(
            host.viewport_calls.contains(&id),
            "viewport {id:?} no pintado"
        );
    }
}

#[test]
fn ui_via_context_run_pass() {
    let ctx = egui::Context::default();
    let mut shell = EditorShell::default();
    let mut host = DummyHost::default();
    for _ in 0..3 {
        ctx.run_pass(input(800.0, 600.0), |ctx| shell.ui(ctx, &mut host, &STATS))
            .drop_without_applying_deltas();
    }
    assert!(host.viewport_calls.contains(&AreaId(0)));
}

#[test]
fn tiny_window_and_deep_tree_do_not_panic() {
    let ctx = egui::Context::default();
    let mut shell = EditorShell::default();
    let mut host = DummyHost::default();
    // Divide muchas veces el mismo área para forzar rectángulos diminutos.
    let mut target = AreaId(0);
    for step in 0..12 {
        let axis = if step % 2 == 0 {
            SplitAxis::LeftRight
        } else {
            SplitAxis::TopBottom
        };
        shell.apply(ShellAction::SplitArea {
            area: target,
            axis,
            ratio: 0.5,
        });
        target = shell.workspaces().active().unwrap().root.max_id();
    }
    for size in [(1280.0, 720.0), (120.0, 80.0), (1.0, 1.0)] {
        ctx.run_ui(input(size.0, size.1), |ui| {
            shell.ui_in(ui, &mut host, &STATS);
        })
        .drop_without_applying_deltas();
    }
}

#[test]
fn actions_mark_layout_dirty_and_save_requests() {
    let mut shell = EditorShell::default();
    assert_eq!(shell.take_save_request(), None);

    shell.apply(ShellAction::SplitArea {
        area: AreaId(0),
        axis: SplitAxis::LeftRight,
        ratio: 0.5,
    });
    assert!(shell.layout_dirty());
    assert_eq!(shell.take_save_request(), Some(SaveRequest::Changed));
    assert!(!shell.layout_dirty());

    shell.apply(ShellAction::SaveLayout);
    assert_eq!(shell.take_save_request(), Some(SaveRequest::User));
    assert_eq!(shell.take_save_request(), None);

    // Unir la última área se rechaza con mensaje y sin marcar cambios.
    shell.apply(ShellAction::ActivateWorkspace(2));
    let _ = shell.take_save_request();
    let leaves = shell.workspaces().active().unwrap().root.leaves();
    shell.apply(ShellAction::JoinArea(leaves[0].0));
    assert!(shell.take_save_request().is_some());
    shell.apply(ShellAction::JoinArea(leaves[1].0));
    assert!(!shell.layout_dirty());
    assert!(shell.message().contains("única área"));
}

#[test]
fn workspace_actions_and_restore_defaults() {
    let mut shell = EditorShell::default();
    shell.apply(ShellAction::CreateWorkspace);
    assert_eq!(shell.workspaces().len(), 10);
    assert_eq!(shell.workspaces().active().unwrap().name, "Workspace");

    shell.apply(ShellAction::StartRename(9));
    shell.apply(ShellAction::CommitRename {
        index: 9,
        name: "Pruebas".into(),
    });
    assert_eq!(shell.workspaces().list()[9].name, "Pruebas");

    shell.apply(ShellAction::CommitRename {
        index: 9,
        name: "   ".into(),
    });
    assert_eq!(shell.workspaces().list()[9].name, "Pruebas");

    shell.apply(ShellAction::MoveWorkspaceLeft(9));
    assert_eq!(shell.workspaces().list()[8].name, "Pruebas");
    shell.apply(ShellAction::DuplicateWorkspace(8));
    assert_eq!(shell.workspaces().list()[9].name, "Pruebas.001");
    shell.apply(ShellAction::DeleteWorkspace(9));
    shell.apply(ShellAction::SetEditor {
        area: shell.workspaces().active().unwrap().root.max_id(),
        editor: EditorType::Console,
    });
    shell.workspaces().validate().unwrap();

    shell.apply(ShellAction::RestoreDefaultLayout);
    assert_eq!(shell.workspaces(), &Workspaces::defaults());
    assert_eq!(shell.take_save_request(), Some(SaveRequest::Changed));
}

#[test]
fn save_and_reload_through_shell() {
    let path = std::env::temp_dir()
        .join(format!("omega_editor_shell_{}", std::process::id()))
        .join(layout::LAYOUT_FILE_NAME);
    let mut shell = EditorShell::default();
    shell.apply(ShellAction::ActivateWorkspace(4));
    shell.apply(ShellAction::SplitArea {
        area: shell.workspaces().active().unwrap().root.max_id(),
        axis: SplitAxis::TopBottom,
        ratio: 0.3,
    });
    if shell.take_save_request().is_some() {
        layout::save(&path, shell.workspaces()).unwrap();
    }
    let (loaded, warning) = layout::load_or_default(&path);
    assert_eq!(warning, None);
    let reopened = EditorShell::new(loaded);
    assert_eq!(reopened.workspaces(), shell.workspaces());
    let _ = std::fs::remove_file(&path);
}

fn pointer_frame(
    ctx: &egui::Context,
    shell: &mut EditorShell,
    host: &mut DummyHost,
    events: Vec<egui::Event>,
    time: f64,
) {
    let mut raw = input(1280.0, 720.0);
    raw.events = events;
    raw.time = Some(time);
    ctx.run_ui(raw, |ui| shell.ui_in(ui, host, &STATS))
        .drop_without_applying_deltas();
}

#[test]
fn dragging_a_border_resizes_and_requests_save() {
    use egui::{Event, PointerButton, pos2};
    let ctx = egui::Context::default();
    let mut shell = EditorShell::default();
    let mut host = DummyHost::default();
    // Terrain: Viewport 3D | Propiedades con ratio 0.8 -> borde en x ~= 1023.
    shell.apply(ShellAction::ActivateWorkspace(2));
    let _ = shell.take_save_request();
    let start = pos2(1023.0, 360.0);
    let end = pos2(640.0, 360.0);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let frames = vec![
        vec![Event::PointerMoved(start)],
        vec![button(start, true)],
        vec![Event::PointerMoved(pos2(900.0, 360.0))],
        vec![Event::PointerMoved(end)],
        vec![button(end, false)],
        vec![],
    ];
    for (events, i) in frames.into_iter().zip(0u8..) {
        pointer_frame(&ctx, &mut shell, &mut host, events, f64::from(i) * 0.1);
    }
    let omega_editor::area::AreaNode::Split { ratio, .. } =
        shell.workspaces().active().unwrap().root
    else {
        panic!("Terrain debería empezar con un split");
    };
    assert!((ratio - 0.5).abs() < 0.01, "ratio = {ratio}");
    assert_eq!(shell.take_save_request(), Some(SaveRequest::Changed));
}

/// Arrastra el ratón de `from` a `to` en varios frames con el botón primario.
fn drag(
    ctx: &egui::Context,
    shell: &mut EditorShell,
    host: &mut DummyHost,
    from: egui::Pos2,
    to: egui::Pos2,
    t0: f64,
) {
    use egui::{Event, PointerButton};
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mid = from + (to - from) * 0.5;
    let frames = vec![
        vec![Event::PointerMoved(from)],
        vec![button(from, true)],
        vec![Event::PointerMoved(mid)],
        vec![Event::PointerMoved(to)],
        vec![button(to, false)],
        vec![],
    ];
    for (events, i) in frames.into_iter().zip(0u8..) {
        pointer_frame(ctx, shell, host, events, t0 + f64::from(i) * 0.1);
    }
}

#[test]
fn corner_drag_splits_inside_and_joins_onto_neighbour() {
    let ctx = egui::Context::default();
    let mut shell = EditorShell::default();
    let mut host = DummyHost::default();
    // Terrain: [Viewport 3D (id 9) | Propiedades (id 10)].
    shell.apply(ShellAction::ActivateWorkspace(2));
    frame_ui(&ctx, &mut shell, &mut host);
    let content = host.last_rect.unwrap();
    // La cabecera mide 22 px: la esquina del área está justo encima del contenido.
    let corner = egui::pos2(content.min.x + 4.0, content.min.y - 22.0 + 4.0);

    // Hacia dentro y sobre todo en horizontal: división izquierda | derecha.
    drag(
        &ctx,
        &mut shell,
        &mut host,
        corner,
        corner + egui::vec2(400.0, 100.0),
        10.0,
    );
    let root = &shell.workspaces().active().unwrap().root;
    assert_eq!(root.leaf_count(), 3, "{root:?}");
    let new_id = root.max_id();
    assert_eq!(root.editor_of(new_id), Some(EditorType::Viewport3d));

    // Desde la esquina del área nueva hasta la vecina de la izquierda: unir.
    frame_ui(&ctx, &mut shell, &mut host);
    let leaves = shell.workspaces().active().unwrap().root.leaves();
    assert_eq!(leaves[1].0, new_id);
    let new_content = host.last_rect.unwrap();
    let new_corner = egui::pos2(new_content.min.x + 4.0, new_content.min.y - 22.0 + 4.0);
    drag(
        &ctx,
        &mut shell,
        &mut host,
        new_corner,
        egui::pos2(content.min.x + 50.0, content.center().y),
        20.0,
    );
    let root = &shell.workspaces().active().unwrap().root;
    assert_eq!(root.leaf_count(), 2, "{root:?}");
    assert!(root.contains(new_id));
    assert!(!root.contains(AreaId(9)));
}
