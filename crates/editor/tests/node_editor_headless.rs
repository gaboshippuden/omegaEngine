//! Editor de nodos y editor de `WorldGen` sin GPU.

use omega_editor::node_editor::{self, NodeEditorState, NodeGraphView};
use omega_editor::worldgen::WorldGenState;
use omega_editor::worldgen_ui::{DensityGraphView, PreviewCache, WorldGenEditor};
use omega_procgen::graph::{NodeId, NodeOp};

fn state() -> WorldGenState {
    WorldGenState::new().unwrap_or_else(|e| panic!("{e}"))
}

fn input() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200.0, 800.0),
        )),
        ..Default::default()
    }
}

fn op(s: &WorldGenState, id: NodeId) -> NodeOp {
    s.graph()
        .nodes
        .iter()
        .find(|n| n.id == id)
        .map_or_else(|| panic!("no existe el nodo {id}"), |n| n.op.clone())
}

#[test]
fn default_graph_draws() {
    let ctx = egui::Context::default();
    let mut s = state();
    let mut ed = WorldGenEditor::default();
    for _ in 0..3 {
        let mut changed = true;
        ctx.run_ui(input(), |ui| changed = ed.ui(ui, &mut s))
            .drop_without_applying_deltas();
        assert!(!changed);
    }
    // Todos los nodos tienen posición tras el auto-layout.
    for n in &s.graph().nodes {
        assert!(ed.view.positions.contains_key(&n.id), "nodo {}", n.id);
    }
    assert!(s.error().is_none());
}

#[test]
fn generic_widget_draws_with_selection() {
    let ctx = egui::Context::default();
    let mut s = state();
    let mut cache = PreviewCache::default();
    let mut st = NodeEditorState::default();
    st.selected = Some(s.graph().output);
    ctx.run_ui(input(), |ui| {
        let mut view = DensityGraphView::new(&mut s, &mut cache);
        let r = node_editor::show(ui, &mut st, &mut view);
        assert!(!r.changed);
    })
    .drop_without_applying_deltas();
    assert_eq!(st.selected, Some(s.graph().output));
}

#[test]
fn add_connect_disconnect_validate() {
    let mut s = state();
    let mut cache = PreviewCache::default();
    let rev = s.revision();
    let mut view = DensityGraphView::new(&mut s, &mut cache);
    let add = view.add_node("Add").unwrap_or_else(|| panic!("add"));
    let posx = view.add_node("PosX").unwrap_or_else(|| panic!("posx"));
    let NodeOp::Add(a, _) = op(view.state, add) else {
        panic!("no es Add");
    };
    assert!(matches!(op(view.state, a), NodeOp::Constant(_)));

    assert!(view.connect((posx, 0), (add, 0)));
    assert!(matches!(op(view.state, add), NodeOp::Add(x, _) if x == posx));
    assert_eq!(
        view.inputs(add).first().and_then(|i| i.source),
        Some((posx, 0))
    );
    // Una conexión que crearía un ciclo se rechaza.
    assert!(!view.can_connect((add, 0), (add, 1)));

    // Desconectar una entrada obligatoria inserta un Constant(0).
    assert!(view.disconnect((add, 0)));
    let NodeOp::Add(c, _) = op(view.state, add) else {
        panic!("no es Add");
    };
    assert!(matches!(op(view.state, c), NodeOp::Constant(v) if v == 0.0));

    // Entrada opcional: se queda vacía.
    let noise = view.add_node("Noise").unwrap_or_else(|| panic!("noise"));
    assert!(view.connect((posx, 0), (noise, 0)));
    assert!(view.disconnect((noise, 0)));
    assert!(!view.disconnect((noise, 0)));
    assert_eq!(view.inputs(noise).first().and_then(|i| i.source), None);

    assert!(view.changed);
    assert!(s.graph().validate().is_ok());
    assert!(s.error().is_none());
    assert!(s.revision() > rev);
}

#[test]
fn cycle_rejected_and_remove_node() {
    let mut s = state();
    let mut cache = PreviewCache::default();
    let out = s.graph().output;
    let mut view = DensityGraphView::new(&mut s, &mut cache);
    let child = view
        .state
        .graph()
        .nodes
        .iter()
        .find(|n| n.id == out)
        .and_then(|n| n.op.input_ids().first().copied())
        .unwrap_or_else(|| panic!("la salida no tiene entradas"));
    // La salida depende de `child`: conectar la salida a `child` sería un ciclo.
    let child_inputs = view.inputs(child).len();
    if child_inputs > 0 {
        assert!(!view.can_connect((out, 0), (child, 0)));
        assert!(!view.connect((out, 0), (child, 0)));
    }
    // La salida no se borra; otro nodo sí, y quien dependía de él queda conectado.
    assert!(!view.remove_node(out));
    assert!(view.remove_node(child));
    assert!(view.state.graph().nodes.iter().all(|n| n.id != child));
    assert!(view.state.graph().validate().is_ok());
    assert!(s.graph().validate().is_ok());
}

#[test]
fn hover_preview_evaluates_subgraph() {
    let mut s = state();
    let mut cache = PreviewCache::default();
    let mut view = DensityGraphView::new(&mut s, &mut cache);
    let c = view
        .add_node("Constant")
        .unwrap_or_else(|| panic!("constant"));
    if let Some(n) = view.state.graph_mut().nodes.iter_mut().find(|n| n.id == c) {
        n.op = NodeOp::Constant(2.5);
    }
    view.state.touch();
    let text = view.hover_text(c).unwrap_or_default();
    assert!(text.contains("2.5000"), "{text}");
    let out = view.state.graph().output;
    let full = view.hover_text(out).unwrap_or_default();
    assert!(full.contains("valor"), "{full}");
}
