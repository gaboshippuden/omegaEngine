//! Widget genérico de grafo de nodos (spec §8.3, "Editor de nodos").
//!
//! No conoce el dominio: lo usan `WorldGen` (densidad) y, más adelante, Population y Materials.
//! El grafo se ve a través de [`NodeGraphView`]; el widget guarda solo estado de vista
//! ([`NodeEditorState`]: pan, zoom, posiciones y selección) en `BTreeMap` (orden
//! determinista, sin `HashMap`).
//!
//! Controles: arrastrar el fondo (botón izquierdo o central) desplaza, la rueda hace zoom,
//! arrastrar un nodo lo mueve, arrastrar desde una salida hasta una entrada conecta, clic
//! derecho en una entrada la desconecta, clic derecho en un nodo abre su menú (borrar y lo que
//! añada la vista) y clic derecho en el fondo abre el menú de la vista (añadir nodos).
//! Pasar el ratón por un nodo muestra [`NodeGraphView::hover_text`] (preview de valor).

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::hash::Hash;

use egui::epaint::CubicBezierShape;
use egui::{
    Align2, Color32, FontId, Key, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
    pos2, vec2,
};

/// Tipo de un socket. Solo se conectan sockets del mismo tipo (por defecto).
pub type SocketType = u32;

/// Socket de entrada de un nodo.
#[derive(Debug, Clone, PartialEq)]
pub struct InputSocket<K> {
    pub name: String,
    pub ty: SocketType,
    /// Puede quedar sin conectar.
    pub optional: bool,
    pub tooltip: String,
    /// Salida conectada: `(nodo, índice de salida)`.
    pub source: Option<(K, usize)>,
}

/// Socket de salida de un nodo.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputSocket {
    pub name: String,
    pub ty: SocketType,
    pub tooltip: String,
}

/// Vista de un grafo editable. `Key` identifica nodos de forma estable.
pub trait NodeGraphView {
    type Key: Copy + Ord + Hash + Debug;

    /// Nodos, en orden estable.
    fn node_keys(&self) -> Vec<Self::Key>;
    fn title(&self, node: Self::Key) -> String;
    fn inputs(&self, node: Self::Key) -> Vec<InputSocket<Self::Key>>;
    fn outputs(&self, node: Self::Key) -> Vec<OutputSocket>;

    /// ¿Se puede conectar la salida `from` a la entrada `to`? Por defecto: mismos tipos y
    /// nodos distintos.
    fn can_connect(&self, from: (Self::Key, usize), to: (Self::Key, usize)) -> bool {
        if from.0 == to.0 {
            return false;
        }
        let out = self.outputs(from.0).get(from.1).map(|s| s.ty);
        let inp = self.inputs(to.0).get(to.1).map(|s| s.ty);
        out.is_some() && out == inp
    }

    /// Conecta la salida `from` a la entrada `to` (sustituye la conexión previa).
    /// Devuelve `true` si cambió el grafo.
    fn connect(&mut self, from: (Self::Key, usize), to: (Self::Key, usize)) -> bool;

    /// Desconecta la entrada `to`. Devuelve `true` si cambió el grafo.
    fn disconnect(&mut self, to: (Self::Key, usize)) -> bool;

    /// Borra un nodo. Devuelve `true` si cambió el grafo.
    fn remove_node(&mut self, node: Self::Key) -> bool;

    /// Color de cabecera (p. ej. para marcar el nodo de salida).
    fn header_color(&self, _node: Self::Key) -> Option<Color32> {
        None
    }

    /// Color de un tipo de socket.
    fn socket_color(&self, ty: SocketType) -> Color32 {
        const PALETTE: [Color32; 6] = [
            Color32::from_rgb(160, 160, 160),
            Color32::from_rgb(99, 199, 99),
            Color32::from_rgb(199, 199, 41),
            Color32::from_rgb(99, 99, 199),
            Color32::from_rgb(199, 99, 199),
            Color32::from_rgb(199, 120, 60),
        ];
        let i = usize::try_from(ty).unwrap_or(0) % PALETTE.len();
        PALETTE.get(i).copied().unwrap_or(Color32::GRAY)
    }

    /// Texto del tooltip al pasar el ratón por un nodo (preview de valor).
    fn hover_text(&mut self, _node: Self::Key) -> Option<String> {
        None
    }

    /// Entradas extra del menú contextual de un nodo. Devuelve `true` si cambió el grafo.
    fn node_menu(&mut self, _ui: &mut Ui, _node: Self::Key) -> bool {
        false
    }

    /// Menú contextual del fondo (p. ej. añadir nodo). Devuelve el nodo creado, que el
    /// widget coloca donde se abrió el menú.
    fn background_menu(&mut self, _ui: &mut Ui) -> Option<Self::Key> {
        None
    }
}

/// Estado de vista del widget (no forma parte del grafo).
#[derive(Debug, Clone)]
pub struct NodeEditorState<K> {
    /// Desplazamiento del origen del lienzo respecto a la esquina del área (px).
    pub pan: Vec2,
    pub zoom: f32,
    /// Posición de cada nodo en unidades de lienzo (px a zoom 1).
    pub positions: BTreeMap<K, [f32; 2]>,
    pub selected: Option<K>,
    /// Salida desde la que se arrastra un cable.
    pending: Option<(K, usize)>,
    /// Punto del lienzo donde se abrió el menú del fondo.
    menu_at: Option<[f32; 2]>,
}

impl<K> Default for NodeEditorState<K> {
    fn default() -> Self {
        Self {
            pan: vec2(400.0, 60.0),
            zoom: 1.0,
            positions: BTreeMap::new(),
            selected: None,
            pending: None,
            menu_at: None,
        }
    }
}

/// Resultado de un frame del widget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeEditorResponse<K> {
    /// El grafo cambió (conexión, borrado, menú...).
    pub changed: bool,
    /// Nodo creado este frame desde el menú del fondo.
    pub created: Option<K>,
    /// Nodo bajo el puntero.
    pub hovered: Option<K>,
}

impl<K> Default for NodeEditorResponse<K> {
    fn default() -> Self {
        Self {
            changed: false,
            created: None,
            hovered: None,
        }
    }
}

/// Medidas a zoom 1.
const NODE_W: f32 = 150.0;
const HEADER_H: f32 = 22.0;
const ROW_H: f32 = 18.0;
const PAD: f32 = 6.0;
const SOCKET_R: f32 = 5.0;
const COL_W: f32 = 200.0;
const LAYOUT_ROW_H: f32 = 110.0;
const MIN_ZOOM: f32 = 0.2;
const MAX_ZOOM: f32 = 3.0;

/// Geometría de un nodo en pantalla.
struct NodeGeom<K> {
    key: K,
    rect: Rect,
    title: String,
    inputs: Vec<InputSocket<K>>,
    outputs: Vec<OutputSocket>,
}

fn node_height(inputs: usize, outputs: usize) -> f32 {
    let rows = inputs.max(outputs).max(1);
    #[allow(clippy::cast_precision_loss)]
    let rows = rows as f32;
    HEADER_H + rows * ROW_H + PAD
}

impl<K: Copy> NodeGeom<K> {
    fn input_pos(&self, i: usize, zoom: f32) -> Pos2 {
        #[allow(clippy::cast_precision_loss)]
        let y = self.rect.min.y + (HEADER_H + (i as f32 + 0.5) * ROW_H) * zoom;
        pos2(self.rect.min.x, y)
    }

    fn output_pos(&self, i: usize, zoom: f32) -> Pos2 {
        #[allow(clippy::cast_precision_loss)]
        let y = self.rect.min.y + (HEADER_H + (i as f32 + 0.5) * ROW_H) * zoom;
        pos2(self.rect.max.x, y)
    }
}

/// Coloca en capas (por profundidad desde los nodos sin consumidores, que quedan a la
/// derecha) los nodos sin posición. Determinista: orden de claves.
pub fn auto_layout<V: NodeGraphView>(view: &V, state: &mut NodeEditorState<V::Key>) {
    let keys = view.node_keys();
    if keys.iter().all(|k| state.positions.contains_key(k)) {
        return;
    }
    // Aristas productor <- consumidor.
    let mut edges = Vec::new();
    for &k in &keys {
        for s in view.inputs(k) {
            if let Some((src, _)) = s.source {
                edges.push((src, k));
            }
        }
    }
    let mut depth: BTreeMap<V::Key, usize> = keys.iter().map(|&k| (k, 0)).collect();
    // Relajación acotada (segura ante ciclos).
    for _ in 0..keys.len() {
        let mut moved = false;
        for &(src, dst) in &edges {
            let d = depth.get(&dst).copied().unwrap_or(0) + 1;
            if let Some(s) = depth.get_mut(&src)
                && *s < d
                && d <= keys.len()
            {
                *s = d;
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    let mut rows: BTreeMap<usize, usize> = BTreeMap::new();
    for &k in &keys {
        let d = depth.get(&k).copied().unwrap_or(0);
        let row = rows.entry(d).or_insert(0);
        #[allow(clippy::cast_precision_loss)]
        let p = [-(d as f32) * COL_W, *row as f32 * LAYOUT_ROW_H];
        state.positions.entry(k).or_insert(p);
        *row += 1;
    }
}

/// Dibuja y edita el grafo en todo el espacio disponible de `ui`.
#[allow(clippy::too_many_lines)]
pub fn show<V: NodeGraphView>(
    ui: &mut Ui,
    state: &mut NodeEditorState<V::Key>,
    view: &mut V,
) -> NodeEditorResponse<V::Key> {
    let mut out = NodeEditorResponse::default();
    let keys = view.node_keys();
    state.positions.retain(|k, _| keys.contains(k));
    if state.selected.is_some_and(|s| !keys.contains(&s)) {
        state.selected = None;
    }
    auto_layout(view, state);

    let size = ui.available_size().max(vec2(64.0, 64.0));
    let (bg, painter) = ui.allocate_painter(size, Sense::click_and_drag());
    let canvas = bg.rect;
    let id = bg.id;
    painter.rect_filled(canvas, 0.0, Color32::from_gray(28));

    // Pan y zoom.
    if bg.dragged_by(PointerButton::Primary) || bg.dragged_by(PointerButton::Middle) {
        state.pan += bg.drag_delta();
    }
    if bg.hovered() || bg.contains_pointer() {
        let (scroll, hover) = ui.input(|i| (i.smooth_scroll_delta.y, i.pointer.hover_pos()));
        if scroll != 0.0
            && let Some(p) = hover
        {
            let old = state.zoom;
            let new = (old * (scroll * 0.002).exp()).clamp(MIN_ZOOM, MAX_ZOOM);
            // Mantiene fijo el punto del lienzo bajo el puntero.
            let rel = p - canvas.min - state.pan;
            state.pan += rel - rel * (new / old);
            state.zoom = new;
        }
    }
    let zoom = state.zoom;
    let origin = canvas.min + state.pan;
    let to_screen = |p: [f32; 2]| origin + vec2(p[0], p[1]) * zoom;
    let to_canvas = |p: Pos2| {
        let v = (p - origin) / zoom;
        [v.x, v.y]
    };

    // Grid.
    let step = 32.0 * zoom;
    if step > 6.0 {
        let grid = Stroke::new(1.0, Color32::from_gray(36));
        let mut x = canvas.min.x + (origin.x - canvas.min.x).rem_euclid(step);
        while x < canvas.max.x {
            painter.line_segment([pos2(x, canvas.min.y), pos2(x, canvas.max.y)], grid);
            x += step;
        }
        let mut y = canvas.min.y + (origin.y - canvas.min.y).rem_euclid(step);
        while y < canvas.max.y {
            painter.line_segment([pos2(canvas.min.x, y), pos2(canvas.max.x, y)], grid);
            y += step;
        }
    }

    // Menú del fondo.
    if bg.secondary_clicked() {
        state.menu_at = bg.interact_pointer_pos().map(to_canvas);
    }
    bg.context_menu(|ui| {
        if let Some(k) = view.background_menu(ui) {
            out.created = Some(k);
            out.changed = true;
            let at = state.menu_at.unwrap_or([0.0, 0.0]);
            state.positions.insert(k, at);
            state.selected = Some(k);
            ui.close();
        }
    });

    // Geometría.
    let geoms: Vec<NodeGeom<V::Key>> = keys
        .iter()
        .map(|&k| {
            let inputs = view.inputs(k);
            let outputs = view.outputs(k);
            let p = state.positions.get(&k).copied().unwrap_or([0.0, 0.0]);
            let h = node_height(inputs.len(), outputs.len());
            NodeGeom {
                key: k,
                rect: Rect::from_min_size(to_screen(p), vec2(NODE_W, h) * zoom),
                title: view.title(k),
                inputs,
                outputs,
            }
        })
        .collect();
    let geom_of = |k: V::Key| geoms.iter().find(|g| g.key == k);

    // Interacción con nodos (después del fondo: tienen prioridad).
    let mut remove = Vec::new();
    for g in &geoms {
        let resp = ui.interact(g.rect, id.with(("node", g.key)), Sense::click_and_drag());
        if resp.dragged_by(PointerButton::Primary) {
            if let Some(p) = state.positions.get_mut(&g.key) {
                let d = resp.drag_delta() / zoom;
                p[0] += d.x;
                p[1] += d.y;
            }
            state.selected = Some(g.key);
        }
        if resp.clicked() || resp.secondary_clicked() {
            state.selected = Some(g.key);
        }
        resp.context_menu(|ui| {
            ui.label(&g.title);
            ui.separator();
            if view.node_menu(ui, g.key) {
                out.changed = true;
                ui.close();
            }
            if ui.button("Borrar nodo").clicked() {
                remove.push(g.key);
                ui.close();
            }
        });
        if resp.hovered() && state.pending.is_none() {
            out.hovered = Some(g.key);
            if let Some(text) = view.hover_text(g.key) {
                resp.on_hover_text(text);
            }
        }
    }

    // Sockets (encima de los nodos).
    let hit = vec2(SOCKET_R, SOCKET_R) * 2.0 * zoom.max(0.6);
    for g in &geoms {
        for (i, s) in g.outputs.iter().enumerate() {
            let r = Rect::from_center_size(g.output_pos(i, zoom), hit);
            let resp = ui.interact(r, id.with(("out", g.key, i)), Sense::drag());
            if resp.drag_started_by(PointerButton::Primary) {
                state.pending = Some((g.key, i));
            }
            if !s.tooltip.is_empty() {
                resp.on_hover_text(&s.tooltip);
            }
        }
        for (i, s) in g.inputs.iter().enumerate() {
            let r = Rect::from_center_size(g.input_pos(i, zoom), hit);
            let resp = ui.interact(r, id.with(("in", g.key, i)), Sense::click());
            if resp.secondary_clicked() && s.source.is_some() && view.disconnect((g.key, i)) {
                out.changed = true;
            }
            let tip = if s.tooltip.is_empty() {
                s.name.clone()
            } else {
                format!("{}: {}", s.name, s.tooltip)
            };
            resp.on_hover_text(format!("{tip}\n(clic derecho: desconectar)"));
        }
    }

    // Soltar un cable.
    let (released, ptr_pos, any_down) = ui.input(|i| {
        (
            i.pointer.primary_released(),
            i.pointer.hover_pos().or(i.pointer.interact_pos()),
            i.pointer.any_down(),
        )
    });
    if let Some(from) = state.pending
        && (released || !any_down)
    {
        if let Some(p) = ptr_pos {
            let target = geoms.iter().find_map(|g| {
                (0..g.inputs.len()).find_map(|i| {
                    (g.input_pos(i, zoom).distance(p) <= SOCKET_R * 2.5 * zoom.max(0.6))
                        .then_some((g.key, i))
                })
            });
            if let Some(to) = target
                && view.can_connect(from, to)
                && view.connect(from, to)
            {
                out.changed = true;
            }
        }
        state.pending = None;
    }

    // Borrar con Supr el seleccionado si el puntero está sobre el lienzo.
    if bg.contains_pointer()
        && ui.input(|i| i.key_pressed(Key::Delete))
        && let Some(s) = state.selected
    {
        remove.push(s);
    }
    for k in remove {
        if view.remove_node(k) {
            out.changed = true;
            state.positions.remove(&k);
            if state.selected == Some(k) {
                state.selected = None;
            }
        }
    }

    // Dibujo: cables, nodos y cable pendiente.
    let wire_w = 2.0 * zoom.max(0.5);
    for g in &geoms {
        for (i, s) in g.inputs.iter().enumerate() {
            if let Some((src, j)) = s.source
                && let Some(sg) = geom_of(src)
            {
                let color = view.socket_color(s.ty);
                draw_wire(
                    &painter,
                    sg.output_pos(j, zoom),
                    g.input_pos(i, zoom),
                    Stroke::new(wire_w, color),
                );
            }
        }
    }
    let font = FontId::proportional(13.0 * zoom);
    let small = FontId::proportional(11.0 * zoom);
    for g in &geoms {
        let selected = state.selected == Some(g.key);
        let stroke = if selected {
            Stroke::new(2.0, Color32::from_rgb(255, 170, 60))
        } else {
            Stroke::new(1.0, Color32::from_gray(15))
        };
        let radius = 4.0 * zoom;
        painter.rect(
            g.rect,
            radius,
            Color32::from_gray(55),
            stroke,
            StrokeKind::Outside,
        );
        let header = Rect::from_min_max(
            g.rect.min,
            pos2(g.rect.max.x, g.rect.min.y + HEADER_H * zoom),
        );
        let hc = view
            .header_color(g.key)
            .unwrap_or(Color32::from_rgb(70, 80, 100));
        painter.rect_filled(header, radius, hc);
        painter.text(
            header.left_center() + vec2(PAD * zoom, 0.0),
            Align2::LEFT_CENTER,
            &g.title,
            font.clone(),
            Color32::WHITE,
        );
        for (i, s) in g.inputs.iter().enumerate() {
            let p = g.input_pos(i, zoom);
            let c = view.socket_color(s.ty);
            if s.source.is_some() {
                painter.circle(p, SOCKET_R * zoom, c, Stroke::new(1.0, Color32::BLACK));
            } else {
                painter.circle(
                    p,
                    SOCKET_R * zoom,
                    Color32::from_gray(40),
                    Stroke::new(1.5, c),
                );
            }
            let label = if s.optional {
                s.name.clone()
            } else {
                format!("{}*", s.name)
            };
            painter.text(
                p + vec2((SOCKET_R + 4.0) * zoom, 0.0),
                Align2::LEFT_CENTER,
                label,
                small.clone(),
                Color32::from_gray(210),
            );
        }
        for (i, s) in g.outputs.iter().enumerate() {
            let p = g.output_pos(i, zoom);
            let c = view.socket_color(s.ty);
            painter.circle(p, SOCKET_R * zoom, c, Stroke::new(1.0, Color32::BLACK));
            painter.text(
                p - vec2((SOCKET_R + 4.0) * zoom, 0.0),
                Align2::RIGHT_CENTER,
                &s.name,
                small.clone(),
                Color32::from_gray(210),
            );
        }
    }
    if let Some((k, i)) = state.pending
        && let Some(g) = geom_of(k)
        && let Some(p) = ptr_pos
    {
        let c = g
            .outputs
            .get(i)
            .map_or(Color32::WHITE, |s| view.socket_color(s.ty));
        draw_wire(&painter, g.output_pos(i, zoom), p, Stroke::new(wire_w, c));
    }

    if out.changed {
        ui.ctx().request_repaint();
    }
    out
}

fn draw_wire(painter: &egui::Painter, a: Pos2, b: Pos2, stroke: Stroke) {
    let dx = ((b.x - a.x).abs() * 0.5).max(30.0);
    let shape = CubicBezierShape::from_points_stroke(
        [a, a + vec2(dx, 0.0), b - vec2(dx, 0.0), b],
        false,
        Color32::TRANSPARENT,
        stroke,
    );
    painter.add(shape);
}
