//! Árbol binario de áreas del editor (estilo Blender).
//!
//! Cada workspace tiene un [`AreaNode`] raíz. Una hoja es un área con un tipo de editor;
//! un nodo `Split` divide su rectángulo en dos hijos según un eje y una proporción.
//!
//! Todas las operaciones son puras (sin egui) para poder testearlas sin GPU. Los
//! [`AreaId`] nuevos salen de un [`AreaIdGen`] monótono que guarda el dueño del árbol
//! (normalmente [`crate::workspace::Workspaces`]), así los ids son deterministas y únicos
//! entre todos los workspaces.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::AreaId;

/// Proporción mínima que puede ocupar un hijo de un `Split`.
pub const MIN_RATIO: f32 = 0.05;
/// Proporción máxima que puede ocupar un hijo de un `Split`.
pub const MAX_RATIO: f32 = 0.95;

/// Tipos de editor que puede mostrar un área (spec §8.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum EditorType {
    Viewport3d,
    Outliner,
    Properties,
    NodeEditor,
    AssetBrowser,
    Map2d,
    SeedBrowser,
    Timeline,
    Console,
    Profiler,
    TextEditor,
}

impl EditorType {
    /// Todos los tipos, en el orden en que aparecen en el selector de la cabecera.
    pub const ALL: [Self; 11] = [
        Self::Viewport3d,
        Self::Outliner,
        Self::Properties,
        Self::NodeEditor,
        Self::AssetBrowser,
        Self::Map2d,
        Self::SeedBrowser,
        Self::Timeline,
        Self::Console,
        Self::Profiler,
        Self::TextEditor,
    ];

    /// Nombre visible en la UI.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Viewport3d => "Viewport 3D",
            Self::Outliner => "Outliner",
            Self::Properties => "Propiedades",
            Self::NodeEditor => "Editor de nodos",
            Self::AssetBrowser => "Explorador de assets",
            Self::Map2d => "Mapa 2D",
            Self::SeedBrowser => "Navegador de semillas",
            Self::Timeline => "Línea de tiempo",
            Self::Console => "Consola",
            Self::Profiler => "Profiler",
            Self::TextEditor => "Editor de texto",
        }
    }
}

impl std::fmt::Display for EditorType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Eje de un `Split`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SplitAxis {
    /// Hijos lado a lado: `a` a la izquierda, `b` a la derecha (borde vertical).
    /// En Blender es "Vertical Split".
    LeftRight,
    /// Hijos apilados: `a` arriba, `b` abajo (borde horizontal).
    /// En Blender es "Horizontal Split".
    TopBottom,
}

/// Generador monótono de [`AreaId`]. Nunca reutiliza un id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AreaIdGen {
    next: u64,
}

impl AreaIdGen {
    /// Generador que empieza en `next`.
    #[must_use]
    pub const fn starting_at(next: u64) -> Self {
        Self { next }
    }

    /// Siguiente id libre (lo consume).
    pub fn next_id(&mut self) -> AreaId {
        let id = AreaId(self.next);
        self.next = self.next.saturating_add(1);
        id
    }

    /// Valor que devolverá el próximo [`Self::next_id`].
    #[must_use]
    pub const fn peek(&self) -> u64 {
        self.next
    }

    /// Garantiza que los próximos ids sean mayores que `id` (reparación tras cargar).
    pub fn ensure_above(&mut self, id: AreaId) {
        if self.next <= id.0 {
            self.next = id.0.saturating_add(1);
        }
    }
}

/// Errores de las operaciones sobre el árbol de áreas.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AreaError {
    #[error("no existe el área {0:?}")]
    NotFound(AreaId),
    #[error("no se puede unir: es la única área del workspace")]
    LastArea,
    #[error("no se puede unir {remove:?} con {keep:?}: no son vecinas")]
    NotAdjacent { keep: AreaId, remove: AreaId },
    #[error("id de área duplicado {0:?}")]
    DuplicateId(AreaId),
    #[error("proporción de división inválida: {0}")]
    InvalidRatio(String),
}

/// Nodo del árbol de áreas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AreaNode {
    /// Un área visible con un editor.
    Leaf { id: AreaId, editor: EditorType },
    /// División del rectángulo en dos hijos. `ratio` es la fracción que ocupa `a`.
    Split {
        axis: SplitAxis,
        ratio: f32,
        a: Box<AreaNode>,
        b: Box<AreaNode>,
    },
}

/// Ajusta una proporción al rango permitido. `NaN` pasa a 0.5.
#[must_use]
pub fn clamp_ratio(ratio: f32) -> f32 {
    if ratio.is_nan() {
        0.5
    } else {
        ratio.clamp(MIN_RATIO, MAX_RATIO)
    }
}

impl AreaNode {
    /// Hoja nueva.
    #[must_use]
    pub const fn leaf(id: AreaId, editor: EditorType) -> Self {
        Self::Leaf { id, editor }
    }

    /// Split nuevo (la proporción se ajusta con [`clamp_ratio`]).
    #[must_use]
    pub fn split_node(axis: SplitAxis, ratio: f32, a: Self, b: Self) -> Self {
        Self::Split {
            axis,
            ratio: clamp_ratio(ratio),
            a: Box::new(a),
            b: Box::new(b),
        }
    }

    /// Hojas en orden (izquierda/arriba primero).
    #[must_use]
    pub fn leaves(&self) -> Vec<(AreaId, EditorType)> {
        let mut out = Vec::new();
        self.collect_leaves(&mut out);
        out
    }

    fn collect_leaves(&self, out: &mut Vec<(AreaId, EditorType)>) {
        match self {
            Self::Leaf { id, editor } => out.push((*id, *editor)),
            Self::Split { a, b, .. } => {
                a.collect_leaves(out);
                b.collect_leaves(out);
            }
        }
    }

    /// Número de hojas.
    #[must_use]
    pub fn leaf_count(&self) -> usize {
        match self {
            Self::Leaf { .. } => 1,
            Self::Split { a, b, .. } => a.leaf_count() + b.leaf_count(),
        }
    }

    /// ¿Contiene una hoja con `id`?
    #[must_use]
    pub fn contains(&self, id: AreaId) -> bool {
        match self {
            Self::Leaf { id: leaf, .. } => *leaf == id,
            Self::Split { a, b, .. } => a.contains(id) || b.contains(id),
        }
    }

    /// Tipo de editor de la hoja `id`.
    #[must_use]
    pub fn editor_of(&self, id: AreaId) -> Option<EditorType> {
        match self {
            Self::Leaf { id: leaf, editor } => (*leaf == id).then_some(*editor),
            Self::Split { a, b, .. } => a.editor_of(id).or_else(|| b.editor_of(id)),
        }
    }

    /// Mayor id del árbol.
    #[must_use]
    pub fn max_id(&self) -> AreaId {
        match self {
            Self::Leaf { id, .. } => *id,
            Self::Split { a, b, .. } => a.max_id().max(b.max_id()),
        }
    }

    fn find_leaf_mut(&mut self, target: AreaId) -> Option<&mut Self> {
        match self {
            Self::Leaf { id, .. } if *id == target => Some(self),
            Self::Leaf { .. } => None,
            Self::Split { a, b, .. } => {
                if a.contains(target) {
                    a.find_leaf_mut(target)
                } else {
                    b.find_leaf_mut(target)
                }
            }
        }
    }

    /// Divide la hoja `target` en dos. La original queda en `a` (izquierda/arriba) y la
    /// nueva, con el mismo tipo de editor, en `b`. Devuelve el id de la nueva.
    ///
    /// # Errors
    /// [`AreaError::NotFound`] si `target` no existe.
    pub fn split(
        &mut self,
        target: AreaId,
        axis: SplitAxis,
        ratio: f32,
        ids: &mut AreaIdGen,
    ) -> Result<AreaId, AreaError> {
        let leaf = self
            .find_leaf_mut(target)
            .ok_or(AreaError::NotFound(target))?;
        let Self::Leaf { editor, .. } = *leaf else {
            return Err(AreaError::NotFound(target));
        };
        let new_id = ids.next_id();
        *leaf = Self::split_node(
            axis,
            ratio,
            Self::leaf(target, editor),
            Self::leaf(new_id, editor),
        );
        Ok(new_id)
    }

    /// Une: elimina la hoja `remove` y su hermano ocupa el espacio del padre.
    ///
    /// # Errors
    /// [`AreaError::LastArea`] si `remove` es la única hoja, [`AreaError::NotFound`] si no existe.
    pub fn join(&mut self, remove: AreaId) -> Result<(), AreaError> {
        if let Self::Leaf { id, .. } = self {
            return Err(if *id == remove {
                AreaError::LastArea
            } else {
                AreaError::NotFound(remove)
            });
        }
        if self.remove_leaf(remove, None) {
            Ok(())
        } else {
            Err(AreaError::NotFound(remove))
        }
    }

    /// Une estilo Blender: `keep` absorbe a su vecina `remove`. Solo se permite si el
    /// hermano de `remove` en el árbol contiene a `keep` (comparten borde completo).
    ///
    /// # Errors
    /// [`AreaError::NotAdjacent`] si no son vecinas, [`AreaError::NotFound`] si alguna no existe.
    pub fn join_into(&mut self, keep: AreaId, remove: AreaId) -> Result<(), AreaError> {
        if keep == remove || !self.contains(keep) {
            return Err(AreaError::NotFound(keep));
        }
        if !self.contains(remove) {
            return Err(AreaError::NotFound(remove));
        }
        if self.remove_leaf(remove, Some(keep)) {
            Ok(())
        } else {
            Err(AreaError::NotAdjacent { keep, remove })
        }
    }

    /// Busca el `Split` cuyo hijo directo es la hoja `remove` y lo sustituye por el otro
    /// hijo. Si `sibling_must_contain` es `Some`, el hermano tiene que contener ese id.
    fn remove_leaf(&mut self, remove: AreaId, sibling_must_contain: Option<AreaId>) -> bool {
        let Self::Split { a, b, .. } = self else {
            return false;
        };
        let a_is = matches!(**a, Self::Leaf { id, .. } if id == remove);
        let b_is = matches!(**b, Self::Leaf { id, .. } if id == remove);
        if a_is || b_is {
            let sibling = if a_is { &mut **b } else { &mut **a };
            if sibling_must_contain.is_some_and(|keep| !sibling.contains(keep)) {
                return false;
            }
            let placeholder = Self::leaf(remove, EditorType::Viewport3d);
            let taken = std::mem::replace(sibling, placeholder);
            *self = taken;
            return true;
        }
        if a.contains(remove) {
            a.remove_leaf(remove, sibling_must_contain)
        } else {
            b.remove_leaf(remove, sibling_must_contain)
        }
    }

    /// Cambia el tipo de editor de la hoja `target`.
    ///
    /// # Errors
    /// [`AreaError::NotFound`] si `target` no existe.
    pub fn set_editor(&mut self, target: AreaId, editor: EditorType) -> Result<(), AreaError> {
        match self.find_leaf_mut(target) {
            Some(Self::Leaf { editor: e, .. }) => {
                *e = editor;
                Ok(())
            }
            _ => Err(AreaError::NotFound(target)),
        }
    }

    /// Cambia la proporción si el nodo es un `Split` (ajustada con [`clamp_ratio`]).
    /// Devuelve `true` si el valor cambió.
    pub fn set_ratio(&mut self, new_ratio: f32) -> bool {
        if let Self::Split { ratio, .. } = self {
            let clamped = clamp_ratio(new_ratio);
            if (*ratio - clamped).abs() > f32::EPSILON {
                *ratio = clamped;
                return true;
            }
        }
        false
    }

    /// Reasigna ids nuevos a todas las hojas (para duplicar un workspace).
    pub fn reassign_ids(&mut self, ids: &mut AreaIdGen) {
        match self {
            Self::Leaf { id, .. } => *id = ids.next_id(),
            Self::Split { a, b, .. } => {
                a.reassign_ids(ids);
                b.reassign_ids(ids);
            }
        }
    }

    /// Añade los ids del árbol a `seen`; falla si alguno ya estaba.
    ///
    /// # Errors
    /// [`AreaError::DuplicateId`] o [`AreaError::InvalidRatio`].
    pub fn validate_into(&self, seen: &mut BTreeSet<AreaId>) -> Result<(), AreaError> {
        match self {
            Self::Leaf { id, .. } => {
                if seen.insert(*id) {
                    Ok(())
                } else {
                    Err(AreaError::DuplicateId(*id))
                }
            }
            Self::Split { ratio, a, b, .. } => {
                if !ratio.is_finite() || !(MIN_RATIO..=MAX_RATIO).contains(ratio) {
                    return Err(AreaError::InvalidRatio(ratio.to_string()));
                }
                a.validate_into(seen)?;
                b.validate_into(seen)
            }
        }
    }

    /// Comprueba ids únicos y proporciones válidas.
    ///
    /// # Errors
    /// Ver [`Self::validate_into`].
    pub fn validate(&self) -> Result<(), AreaError> {
        self.validate_into(&mut BTreeSet::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn single() -> (AreaNode, AreaIdGen) {
        let mut ids = AreaIdGen::default();
        let id = ids.next_id();
        (AreaNode::leaf(id, EditorType::Viewport3d), ids)
    }

    #[test]
    fn split_creates_unique_ids_and_keeps_editor() {
        let (mut root, mut ids) = single();
        let b = root
            .split(AreaId(0), SplitAxis::LeftRight, 0.5, &mut ids)
            .unwrap();
        let c = root.split(b, SplitAxis::TopBottom, 0.3, &mut ids).unwrap();
        assert_eq!(b, AreaId(1));
        assert_eq!(c, AreaId(2));
        assert_eq!(root.leaf_count(), 3);
        assert_eq!(root.editor_of(c), Some(EditorType::Viewport3d));
        root.validate().unwrap();
        assert_eq!(root.max_id(), AreaId(2));
    }

    #[test]
    fn split_unknown_fails() {
        let (mut root, mut ids) = single();
        assert_eq!(
            root.split(AreaId(9), SplitAxis::LeftRight, 0.5, &mut ids),
            Err(AreaError::NotFound(AreaId(9)))
        );
        assert_eq!(ids.peek(), 1, "no consume id si falla");
    }

    #[test]
    fn join_removes_leaf_and_sibling_takes_space() {
        let (mut root, mut ids) = single();
        let b = root
            .split(AreaId(0), SplitAxis::LeftRight, 0.5, &mut ids)
            .unwrap();
        let c = root.split(b, SplitAxis::TopBottom, 0.5, &mut ids).unwrap();
        root.set_editor(c, EditorType::Console).unwrap();
        root.join(b).unwrap();
        root.validate().unwrap();
        assert_eq!(
            root.leaves(),
            vec![
                (AreaId(0), EditorType::Viewport3d),
                (c, EditorType::Console)
            ]
        );
        root.join(AreaId(0)).unwrap();
        assert_eq!(root, AreaNode::leaf(c, EditorType::Console));
    }

    #[test]
    fn join_last_leaf_refused() {
        let (mut root, _) = single();
        assert_eq!(root.join(AreaId(0)), Err(AreaError::LastArea));
        assert_eq!(root.join(AreaId(5)), Err(AreaError::NotFound(AreaId(5))));
    }

    #[test]
    fn join_into_requires_adjacency() {
        // [0 | [1 / 2]]
        let (mut root, mut ids) = single();
        let one = root
            .split(AreaId(0), SplitAxis::LeftRight, 0.5, &mut ids)
            .unwrap();
        let two = root
            .split(one, SplitAxis::TopBottom, 0.5, &mut ids)
            .unwrap();
        // 0 no puede absorber a 1 (el hermano de 1 es 2).
        assert_eq!(
            root.join_into(AreaId(0), one),
            Err(AreaError::NotAdjacent {
                keep: AreaId(0),
                remove: one
            })
        );
        // 1 sí puede absorber a 0? El hermano de 0 es el split [1/2], que contiene 1.
        root.join_into(one, AreaId(0)).unwrap();
        assert_eq!(root.leaf_count(), 2);
        root.join_into(two, one).unwrap();
        assert_eq!(root, AreaNode::leaf(two, EditorType::Viewport3d));
    }

    #[test]
    fn many_random_ops_keep_tree_valid() {
        let (mut root, mut ids) = single();
        // Secuencia determinista de operaciones mezcladas.
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        for step in 0..500 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let leaves = root.leaves();
            let pick = leaves[usize::try_from(state % leaves.len() as u64).unwrap()].0;
            if state.is_multiple_of(3) && leaves.len() > 1 {
                root.join(pick).unwrap();
            } else {
                let axis = if step % 2 == 0 {
                    SplitAxis::LeftRight
                } else {
                    SplitAxis::TopBottom
                };
                root.split(pick, axis, 0.5, &mut ids).unwrap();
            }
            root.validate().unwrap();
            assert!(root.max_id().0 < ids.peek());
        }
    }

    #[test]
    fn ratio_is_clamped() {
        assert!((clamp_ratio(2.0) - MAX_RATIO).abs() < f32::EPSILON);
        assert!((clamp_ratio(-1.0) - MIN_RATIO).abs() < f32::EPSILON);
        assert!((clamp_ratio(f32::NAN) - 0.5).abs() < f32::EPSILON);
        let (mut root, mut ids) = single();
        root.split(AreaId(0), SplitAxis::LeftRight, 0.5, &mut ids)
            .unwrap();
        assert!(root.set_ratio(0.0));
        match root {
            AreaNode::Split { ratio, .. } => assert!((ratio - MIN_RATIO).abs() < f32::EPSILON),
            AreaNode::Leaf { .. } => panic!("esperaba split"),
        }
    }

    #[test]
    fn duplicate_ids_detected() {
        let root = AreaNode::split_node(
            SplitAxis::LeftRight,
            0.5,
            AreaNode::leaf(AreaId(1), EditorType::Console),
            AreaNode::leaf(AreaId(1), EditorType::Outliner),
        );
        assert_eq!(root.validate(), Err(AreaError::DuplicateId(AreaId(1))));
    }

    #[test]
    fn reassign_ids_gives_fresh_ids() {
        let (mut root, mut ids) = single();
        root.split(AreaId(0), SplitAxis::LeftRight, 0.5, &mut ids)
            .unwrap();
        let mut copy = root.clone();
        copy.reassign_ids(&mut ids);
        let mut seen = BTreeSet::new();
        root.validate_into(&mut seen).unwrap();
        copy.validate_into(&mut seen).unwrap();
    }

    #[test]
    fn editor_labels_unique() {
        let labels: BTreeSet<_> = EditorType::ALL.iter().map(|e| e.label()).collect();
        assert_eq!(labels.len(), EditorType::ALL.len());
    }
}
