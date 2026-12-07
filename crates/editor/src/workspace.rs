//! Workspaces (tabs de la barra superior): cada uno es un layout de áreas con nombre.
//!
//! [`Workspaces`] guarda la lista, el índice activo y el generador de [`AreaId`]
//! compartido, de modo que los ids son únicos entre todos los workspaces (el viewport
//! guarda estado por `AreaId`).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::AreaId;
use crate::area::{AreaError, AreaIdGen, AreaNode, EditorType, SplitAxis};

/// Errores de las operaciones sobre workspaces.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WorkspaceError {
    #[error("no existe el workspace {0}")]
    OutOfRange(usize),
    #[error("no se puede borrar el último workspace")]
    LastWorkspace,
    #[error("el nombre del workspace no puede estar vacío")]
    EmptyName,
    #[error("no hay workspaces")]
    Empty,
    #[error("índice activo {active} fuera de rango ({len} workspaces)")]
    ActiveOutOfRange { active: usize, len: usize },
    #[error("generador de ids atrasado: id máximo {max}, siguiente {next}")]
    IdGenBehind { max: u64, next: u64 },
    #[error("workspace '{name}': {source}")]
    Area {
        name: String,
        #[source]
        source: AreaError,
    },
}

/// Un layout de áreas con nombre.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    pub root: AreaNode,
}

/// Lista ordenada de workspaces con el activo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workspaces {
    list: Vec<Workspace>,
    active: usize,
    ids: AreaIdGen,
}

impl Default for Workspaces {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Atajos para construir los layouts por defecto.
struct Builder<'a> {
    ids: &'a mut AreaIdGen,
}

impl Builder<'_> {
    fn leaf(&mut self, editor: EditorType) -> AreaNode {
        AreaNode::leaf(self.ids.next_id(), editor)
    }
}

fn lr(ratio: f32, a: AreaNode, b: AreaNode) -> AreaNode {
    AreaNode::split_node(SplitAxis::LeftRight, ratio, a, b)
}

fn tb(ratio: f32, a: AreaNode, b: AreaNode) -> AreaNode {
    AreaNode::split_node(SplitAxis::TopBottom, ratio, a, b)
}

impl Workspaces {
    /// Los 9 workspaces de la spec §8.2. Los editores que aún no existen se aproximan
    /// con el tipo más cercano (ver README).
    #[must_use]
    pub fn defaults() -> Self {
        use EditorType as E;
        let mut ids = AreaIdGen::default();
        let mut b = Builder { ids: &mut ids };
        let mut list = Vec::with_capacity(9);
        let mut push = |name: &str, root: AreaNode| {
            list.push(Workspace {
                name: name.to_owned(),
                root,
            });
        };

        // Layout: viewport + (outliner / propiedades) arriba, assets | consola abajo.
        let top = lr(
            0.78,
            b.leaf(E::Viewport3d),
            tb(0.4, b.leaf(E::Outliner), b.leaf(E::Properties)),
        );
        let bottom = lr(0.6, b.leaf(E::AssetBrowser), b.leaf(E::Console));
        push("Layout", tb(0.75, top, bottom));

        // WorldGen: (preview / nodos de densidad) | (semillas / propiedades del nodo).
        let left = tb(0.45, b.leaf(E::Viewport3d), b.leaf(E::NodeEditor));
        let right = tb(0.4, b.leaf(E::SeedBrowser), b.leaf(E::Properties));
        push("WorldGen", lr(0.75, left, right));

        // Terrain: viewport de esculpido (overlay de chunks/LOD dentro) | pincel.
        push(
            "Terrain",
            lr(0.8, b.leaf(E::Viewport3d), b.leaf(E::Properties)),
        );

        // Population: (viewport / editor de reglas) | mapa 2D de densidad.
        let left = tb(0.6, b.leaf(E::Viewport3d), b.leaf(E::NodeEditor));
        push("Population", lr(0.65, left, b.leaf(E::Map2d)));

        // Horde / AI: viewport con overlays | (gráfica del director / lista de hordas).
        let left = b.leaf(E::Viewport3d);
        let right = tb(0.5, b.leaf(E::Timeline), b.leaf(E::Outliner));
        push("Horde / AI", lr(0.72, left, right));

        // Materials: nodos de material | (preview en esfera / código WGSL).
        let left = b.leaf(E::NodeEditor);
        let right = tb(0.45, b.leaf(E::Viewport3d), b.leaf(E::TextEditor));
        push("Materials", lr(0.6, left, right));

        // Animation: (viewport de personaje | lista de clips) / línea de tiempo.
        let top = lr(0.78, b.leaf(E::Viewport3d), b.leaf(E::Outliner));
        push("Animation", tb(0.7, top, b.leaf(E::Timeline)));

        // Play: viewport grande / (consola | profiler mini).
        let top = b.leaf(E::Viewport3d);
        let bottom = lr(0.6, b.leaf(E::Console), b.leaf(E::Profiler));
        push("Play", tb(0.8, top, bottom));

        // Profiler: puffin / (jobs+memoria | GPU timings), todo con el editor Profiler.
        let top = b.leaf(E::Profiler);
        let bottom = lr(0.5, b.leaf(E::Profiler), b.leaf(E::Profiler));
        push("Profiler", tb(0.65, top, bottom));

        Self {
            list,
            active: 0,
            ids,
        }
    }

    /// Construye desde partes (p. ej. tests). Repara el generador y valida.
    ///
    /// # Errors
    /// Ver [`Self::validate`].
    pub fn from_parts(list: Vec<Workspace>, active: usize) -> Result<Self, WorkspaceError> {
        let mut ws = Self {
            list,
            active,
            ids: AreaIdGen::default(),
        };
        ws.repair_id_gen();
        ws.validate()?;
        Ok(ws)
    }

    /// Workspaces en orden.
    #[must_use]
    pub fn list(&self) -> &[Workspace] {
        &self.list
    }

    /// Número de workspaces.
    #[must_use]
    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// `true` solo si la lista está vacía (estado inválido; `validate` lo rechaza).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Índice del workspace activo.
    #[must_use]
    pub const fn active_index(&self) -> usize {
        self.active
    }

    /// Workspace activo.
    #[must_use]
    pub fn active(&self) -> Option<&Workspace> {
        self.list.get(self.active)
    }

    /// Workspace activo, mutable.
    pub fn active_mut(&mut self) -> Option<&mut Workspace> {
        self.list.get_mut(self.active)
    }

    /// Workspace activo y generador de ids a la vez (para operar sobre su árbol).
    pub fn active_with_ids(&mut self) -> Option<(&mut Workspace, &mut AreaIdGen)> {
        let ws = self.list.get_mut(self.active)?;
        Some((ws, &mut self.ids))
    }

    /// Generador de ids (solo lectura).
    #[must_use]
    pub const fn id_gen(&self) -> &AreaIdGen {
        &self.ids
    }

    fn check(&self, idx: usize) -> Result<(), WorkspaceError> {
        if idx < self.list.len() {
            Ok(())
        } else {
            Err(WorkspaceError::OutOfRange(idx))
        }
    }

    /// Activa el workspace `idx`.
    ///
    /// # Errors
    /// [`WorkspaceError::OutOfRange`].
    pub fn set_active(&mut self, idx: usize) -> Result<(), WorkspaceError> {
        self.check(idx)?;
        self.active = idx;
        Ok(())
    }

    /// Crea un workspace nuevo con un único Viewport 3D, al final, y lo activa.
    /// Devuelve su índice.
    ///
    /// # Errors
    /// [`WorkspaceError::EmptyName`].
    pub fn create(&mut self, name: &str) -> Result<usize, WorkspaceError> {
        let name = clean_name(name)?;
        let root = AreaNode::leaf(self.ids.next_id(), EditorType::Viewport3d);
        self.list.push(Workspace { name, root });
        self.active = self.list.len() - 1;
        Ok(self.active)
    }

    /// Nombre libre derivado de `base` ("Nuevo", "Nuevo.001", ...).
    #[must_use]
    pub fn unique_name(&self, base: &str) -> String {
        if !self.list.iter().any(|w| w.name == base) {
            return base.to_owned();
        }
        (1u32..=9999)
            .map(|n| format!("{base}.{n:03}"))
            .find(|candidate| !self.list.iter().any(|w| &w.name == candidate))
            .unwrap_or_else(|| base.to_owned())
    }

    /// Renombra el workspace `idx` (se recortan espacios).
    ///
    /// # Errors
    /// [`WorkspaceError::OutOfRange`], [`WorkspaceError::EmptyName`].
    pub fn rename(&mut self, idx: usize, name: &str) -> Result<(), WorkspaceError> {
        let name = clean_name(name)?;
        let ws = self
            .list
            .get_mut(idx)
            .ok_or(WorkspaceError::OutOfRange(idx))?;
        ws.name = name;
        Ok(())
    }

    /// Duplica el workspace `idx` con `AreaId` nuevos, lo inserta justo después y lo
    /// activa. Devuelve el índice de la copia.
    ///
    /// # Errors
    /// [`WorkspaceError::OutOfRange`].
    pub fn duplicate(&mut self, idx: usize) -> Result<usize, WorkspaceError> {
        let src = self.list.get(idx).ok_or(WorkspaceError::OutOfRange(idx))?;
        let mut copy = src.clone();
        copy.name = self.unique_name(&src.name);
        copy.root.reassign_ids(&mut self.ids);
        self.list.insert(idx + 1, copy);
        self.active = idx + 1;
        Ok(idx + 1)
    }

    /// Mueve el workspace `idx` una posición a la izquierda. El activo sigue siendo el
    /// mismo workspace. Devuelve el nuevo índice (sin cambios si ya está el primero).
    ///
    /// # Errors
    /// [`WorkspaceError::OutOfRange`].
    pub fn move_left(&mut self, idx: usize) -> Result<usize, WorkspaceError> {
        self.check(idx)?;
        if idx == 0 {
            return Ok(0);
        }
        self.swap(idx, idx - 1);
        Ok(idx - 1)
    }

    /// Mueve el workspace `idx` una posición a la derecha. Ver [`Self::move_left`].
    ///
    /// # Errors
    /// [`WorkspaceError::OutOfRange`].
    pub fn move_right(&mut self, idx: usize) -> Result<usize, WorkspaceError> {
        self.check(idx)?;
        if idx + 1 >= self.list.len() {
            return Ok(idx);
        }
        self.swap(idx, idx + 1);
        Ok(idx + 1)
    }

    fn swap(&mut self, i: usize, j: usize) {
        self.list.swap(i, j);
        if self.active == i {
            self.active = j;
        } else if self.active == j {
            self.active = i;
        }
    }

    /// Borra el workspace `idx` (nunca el último). El activo se ajusta para seguir
    /// apuntando al mismo workspace, o al vecino si se borró el activo.
    ///
    /// # Errors
    /// [`WorkspaceError::OutOfRange`], [`WorkspaceError::LastWorkspace`].
    pub fn delete(&mut self, idx: usize) -> Result<Workspace, WorkspaceError> {
        self.check(idx)?;
        if self.list.len() <= 1 {
            return Err(WorkspaceError::LastWorkspace);
        }
        let removed = self.list.remove(idx);
        // Si se borra el activo pasa al vecino de la izquierda (o al nuevo primero).
        if self.active >= idx {
            self.active = self.active.saturating_sub(1);
        }
        Ok(removed)
    }

    /// Divide un área del workspace activo.
    ///
    /// # Errors
    /// [`WorkspaceError::Empty`] o el error del árbol.
    pub fn split_area(&mut self, area: AreaId, axis: SplitAxis) -> Result<AreaId, WorkspaceError> {
        self.split_area_at(area, axis, 0.5)
    }

    /// Divide un área del workspace activo; `ratio` es la fracción que conserva el área
    /// original (izquierda/arriba).
    ///
    /// # Errors
    /// [`WorkspaceError::Empty`] o el error del árbol.
    pub fn split_area_at(
        &mut self,
        area: AreaId,
        axis: SplitAxis,
        ratio: f32,
    ) -> Result<AreaId, WorkspaceError> {
        let (ws, ids) = self.active_with_ids().ok_or(WorkspaceError::Empty)?;
        ws.root
            .split(area, axis, ratio, ids)
            .map_err(|source| WorkspaceError::Area {
                name: ws.name.clone(),
                source,
            })
    }

    /// Une (elimina) un área del workspace activo; su hermana ocupa el espacio.
    ///
    /// # Errors
    /// [`WorkspaceError::Empty`] o el error del árbol (p. ej. última área).
    pub fn join_area(&mut self, area: AreaId) -> Result<(), WorkspaceError> {
        let ws = self.active_mut().ok_or(WorkspaceError::Empty)?;
        ws.root.join(area).map_err(|source| WorkspaceError::Area {
            name: ws.name.clone(),
            source,
        })
    }

    /// `keep` absorbe a su vecina `remove` en el workspace activo.
    ///
    /// # Errors
    /// [`WorkspaceError::Empty`] o el error del árbol.
    pub fn join_area_into(&mut self, keep: AreaId, remove: AreaId) -> Result<(), WorkspaceError> {
        let ws = self.active_mut().ok_or(WorkspaceError::Empty)?;
        ws.root
            .join_into(keep, remove)
            .map_err(|source| WorkspaceError::Area {
                name: ws.name.clone(),
                source,
            })
    }

    /// Cambia el tipo de editor de un área del workspace activo.
    ///
    /// # Errors
    /// [`WorkspaceError::Empty`] o el error del árbol.
    pub fn set_editor(&mut self, area: AreaId, editor: EditorType) -> Result<(), WorkspaceError> {
        let ws = self.active_mut().ok_or(WorkspaceError::Empty)?;
        ws.root
            .set_editor(area, editor)
            .map_err(|source| WorkspaceError::Area {
                name: ws.name.clone(),
                source,
            })
    }

    /// Ajusta el generador para que supere todos los ids existentes.
    pub fn repair_id_gen(&mut self) {
        for ws in &self.list {
            self.ids.ensure_above(ws.root.max_id());
        }
    }

    /// Comprueba: lista no vacía, activo en rango, nombres no vacíos, árboles válidos e
    /// ids únicos entre todos los workspaces, generador por encima de todos los ids.
    ///
    /// # Errors
    /// El primer problema encontrado.
    pub fn validate(&self) -> Result<(), WorkspaceError> {
        if self.list.is_empty() {
            return Err(WorkspaceError::Empty);
        }
        if self.active >= self.list.len() {
            return Err(WorkspaceError::ActiveOutOfRange {
                active: self.active,
                len: self.list.len(),
            });
        }
        let mut seen = BTreeSet::new();
        for ws in &self.list {
            if ws.name.trim().is_empty() {
                return Err(WorkspaceError::EmptyName);
            }
            ws.root
                .validate_into(&mut seen)
                .map_err(|source| WorkspaceError::Area {
                    name: ws.name.clone(),
                    source,
                })?;
        }
        if let Some(max) = seen.last()
            && max.0 >= self.ids.peek()
        {
            return Err(WorkspaceError::IdGenBehind {
                max: max.0,
                next: self.ids.peek(),
            });
        }
        Ok(())
    }
}

fn clean_name(name: &str) -> Result<String, WorkspaceError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        Err(WorkspaceError::EmptyName)
    } else {
        Ok(trimmed.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [&str; 9] = [
        "Layout",
        "WorldGen",
        "Terrain",
        "Population",
        "Horde / AI",
        "Materials",
        "Animation",
        "Play",
        "Profiler",
    ];

    fn names(ws: &Workspaces) -> Vec<&str> {
        ws.list().iter().map(|w| w.name.as_str()).collect()
    }

    #[test]
    fn defaults_have_nine_valid_workspaces() {
        let ws = Workspaces::defaults();
        assert_eq!(names(&ws), NAMES);
        ws.validate().unwrap();
        // Ids en orden de lectura, sin huecos.
        let all: Vec<u64> = ws
            .list()
            .iter()
            .flat_map(|w| w.root.leaves())
            .map(|(id, _)| id.0)
            .collect();
        assert_eq!(all, (0..ws.id_gen().peek()).collect::<Vec<_>>());
        assert_eq!(ws.active_index(), 0);
        let layout = &ws.list()[0].root;
        let kinds: Vec<_> = layout.leaves().into_iter().map(|(_, e)| e).collect();
        assert_eq!(
            kinds,
            [
                EditorType::Viewport3d,
                EditorType::Outliner,
                EditorType::Properties,
                EditorType::AssetBrowser,
                EditorType::Console
            ]
        );
    }

    #[test]
    fn defaults_are_deterministic() {
        assert_eq!(Workspaces::defaults(), Workspaces::defaults());
    }

    #[test]
    fn create_rename_and_empty_name() {
        let mut ws = Workspaces::defaults();
        let idx = ws.create("  Mío ").unwrap();
        assert_eq!(idx, 9);
        assert_eq!(ws.active_index(), 9);
        assert_eq!(ws.list()[9].name, "Mío");
        assert_eq!(ws.create("   "), Err(WorkspaceError::EmptyName));
        ws.rename(9, "Otro").unwrap();
        assert_eq!(ws.list()[9].name, "Otro");
        assert_eq!(ws.rename(99, "x"), Err(WorkspaceError::OutOfRange(99)));
        ws.validate().unwrap();
    }

    #[test]
    fn duplicate_uses_fresh_ids() {
        let mut ws = Workspaces::defaults();
        let idx = ws.duplicate(0).unwrap();
        assert_eq!(idx, 1);
        assert_eq!(ws.list()[1].name, "Layout.001");
        assert_eq!(ws.duplicate(0).unwrap(), 1);
        assert_eq!(ws.list()[1].name, "Layout.002");
        ws.validate().unwrap();
        let a: Vec<_> = ws.list()[0].root.leaves().iter().map(|l| l.1).collect();
        let b: Vec<_> = ws.list()[1].root.leaves().iter().map(|l| l.1).collect();
        assert_eq!(a, b);
    }

    #[test]
    fn reorder_keeps_active_workspace() {
        let mut ws = Workspaces::defaults();
        ws.set_active(1).unwrap();
        assert_eq!(ws.move_left(1).unwrap(), 0);
        assert_eq!(ws.active().unwrap().name, "WorldGen");
        assert_eq!(ws.active_index(), 0);
        assert_eq!(ws.move_left(0).unwrap(), 0);
        assert_eq!(ws.move_right(8).unwrap(), 8);
        assert_eq!(ws.move_right(1).unwrap(), 2);
        assert_eq!(ws.active().unwrap().name, "WorldGen");
        assert_eq!(names(&ws)[..3], ["WorldGen", "Terrain", "Layout"]);
    }

    #[test]
    fn delete_never_last_and_active_follows() {
        let mut ws = Workspaces::defaults();
        ws.set_active(3).unwrap();
        ws.delete(0).unwrap();
        assert_eq!(ws.active().unwrap().name, "Population");
        ws.delete(ws.active_index()).unwrap();
        assert_eq!(ws.active().unwrap().name, "Terrain");
        ws.set_active(ws.len() - 1).unwrap();
        ws.delete(ws.len() - 1).unwrap();
        assert_eq!(ws.active_index(), ws.len() - 1);
        while ws.len() > 1 {
            ws.delete(0).unwrap();
            ws.validate().unwrap();
        }
        assert_eq!(ws.delete(0), Err(WorkspaceError::LastWorkspace));
    }

    #[test]
    fn area_ops_through_workspaces() {
        let mut ws = Workspaces::defaults();
        ws.set_active(2).unwrap(); // Terrain: 2 áreas
        let first = ws.active().unwrap().root.leaves()[0].0;
        let new = ws.split_area(first, SplitAxis::TopBottom).unwrap();
        ws.set_editor(new, EditorType::Map2d).unwrap();
        ws.validate().unwrap();
        ws.join_area(new).unwrap();
        ws.join_area(first).unwrap();
        assert!(matches!(
            ws.join_area(ws.active().unwrap().root.leaves()[0].0),
            Err(WorkspaceError::Area {
                source: AreaError::LastArea,
                ..
            })
        ));
    }

    #[test]
    fn validate_detects_cross_workspace_duplicates() {
        let leaf = AreaNode::leaf(AreaId(3), EditorType::Console);
        let list = vec![
            Workspace {
                name: "A".into(),
                root: leaf.clone(),
            },
            Workspace {
                name: "B".into(),
                root: leaf,
            },
        ];
        assert!(Workspaces::from_parts(list, 0).is_err());
    }
}
