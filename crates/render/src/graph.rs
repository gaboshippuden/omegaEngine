//! Render graph mínimo (spec §7.7): pases con nombre que declaran los recursos que leen y
//! escriben; el grafo calcula un orden topológico determinista y los ejecuta sobre un
//! `wgpu::CommandEncoder`.
//!
//! Reglas de dependencia por recurso `R`:
//! - **Creador:** el pase que escribe `R` sin leerlo. Solo puede haber uno, salvo que `R` sea
//!   **importado** ([`RenderGraph::import`], p. ej. el target del viewport): entonces todos
//!   los que lo escriben son modificadores.
//! - **Modificador:** escribe `R` (y lo lee, o `R` es importado). Los modificadores corren
//!   tras el creador y entre sí en orden de inserción (p. ej. `clear+grid` y luego `terrain`
//!   con `LoadOp::Load`).
//! - **Lector:** solo lee `R`; corre tras el creador y todos los modificadores.
//!
//! A igualdad de dependencias, el orden es el de inserción. Los recursos son nombres: el
//! grafo ordena y valida, pero no asigna memoria (los recursos transitorios llegarán cuando
//! haya pases que los necesiten).

use std::collections::{BTreeMap, BTreeSet};

use thiserror::Error;

/// Errores al construir o compilar el grafo.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum GraphError {
    #[error("pase duplicado: {0}")]
    DuplicatePass(String),
    #[error("el pase `{pass}` usa `{resource}`, que nadie crea ni está importado")]
    MissingProducer { pass: String, resource: String },
    #[error("`{resource}` lo crean dos pases: `{first}` y `{second}`")]
    MultipleCreators {
        resource: String,
        first: String,
        second: String,
    },
    #[error("ciclo entre los pases: {0:?}")]
    Cycle(Vec<String>),
}

/// Función que graba un pase.
pub type PassFn<C> = Box<dyn FnMut(&mut wgpu::CommandEncoder, &mut C)>;

/// Uso de un recurso: creador, modificadores y lectores (índices en orden de inserción).
#[derive(Default)]
struct Usage {
    creator: Option<usize>,
    modifiers: Vec<usize>,
    readers: Vec<usize>,
}

struct PassNode<C> {
    name: String,
    reads: Vec<String>,
    writes: Vec<String>,
    run: PassFn<C>,
}

/// Grafo de pases con contexto de ejecución `C` (lo que los pases necesitan cada frame:
/// vistas, matrices, renderers...).
pub struct RenderGraph<C> {
    imports: BTreeSet<String>,
    passes: Vec<PassNode<C>>,
    order: Option<Vec<usize>>,
}

impl<C> Default for RenderGraph<C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<C> std::fmt::Debug for RenderGraph<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderGraph")
            .field("imports", &self.imports)
            .field(
                "passes",
                &self.passes.iter().map(|p| &p.name).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl<C> RenderGraph<C> {
    #[must_use]
    pub fn new() -> Self {
        Self {
            imports: BTreeSet::new(),
            passes: Vec::new(),
            order: None,
        }
    }

    /// Declara un recurso externo (ya existe antes del grafo).
    pub fn import(&mut self, resource: &str) {
        self.imports.insert(resource.to_owned());
        self.order = None;
    }

    /// Añade un pase.
    ///
    /// # Errors
    /// [`GraphError::DuplicatePass`] si ya hay un pase con ese nombre.
    pub fn add_pass(
        &mut self,
        name: &str,
        reads: &[&str],
        writes: &[&str],
        run: impl FnMut(&mut wgpu::CommandEncoder, &mut C) + 'static,
    ) -> Result<(), GraphError> {
        if self.passes.iter().any(|p| p.name == name) {
            return Err(GraphError::DuplicatePass(name.to_owned()));
        }
        self.passes.push(PassNode {
            name: name.to_owned(),
            reads: reads.iter().map(|s| (*s).to_owned()).collect(),
            writes: writes.iter().map(|s| (*s).to_owned()).collect(),
            run: Box::new(run),
        });
        self.order = None;
        Ok(())
    }

    /// Número de pases.
    #[must_use]
    pub fn len(&self) -> usize {
        self.passes.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.passes.is_empty()
    }

    /// Valida y calcula el orden de ejecución (se cachea hasta el próximo cambio).
    /// Devuelve los nombres de los pases en orden.
    ///
    /// # Errors
    /// Recursos sin productor, dos creadores o ciclos.
    pub fn compile(&mut self) -> Result<Vec<&str>, GraphError> {
        if self.order.is_none() {
            self.order = Some(self.topological_order()?);
        }
        let order = self.order.as_deref().unwrap_or_default();
        Ok(order
            .iter()
            .filter_map(|&i| self.passes.get(i).map(|p| p.name.as_str()))
            .collect())
    }

    /// Ejecuta los pases en orden sobre `encoder`.
    ///
    /// # Errors
    /// Los de [`RenderGraph::compile`].
    pub fn execute(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &mut C,
    ) -> Result<(), GraphError> {
        omega_core::profile_function!();
        if self.order.is_none() {
            self.order = Some(self.topological_order()?);
        }
        let order = self.order.as_deref().unwrap_or_default();
        for &i in order {
            if let Some(pass) = self.passes.get_mut(i) {
                omega_core::profile_scope!("render_pass", &pass.name);
                (pass.run)(encoder, ctx);
            }
        }
        Ok(())
    }

    fn topological_order(&self) -> Result<Vec<usize>, GraphError> {
        let n = self.passes.len();
        let mut usage: BTreeMap<&str, Usage> = BTreeMap::new();
        for (i, pass) in self.passes.iter().enumerate() {
            for w in &pass.writes {
                let u = usage.entry(w.as_str()).or_default();
                if pass.reads.contains(w) || self.imports.contains(w) {
                    u.modifiers.push(i);
                } else if let Some(first) = u.creator {
                    return Err(GraphError::MultipleCreators {
                        resource: w.clone(),
                        first: self.passes[first].name.clone(),
                        second: pass.name.clone(),
                    });
                } else {
                    u.creator = Some(i);
                }
            }
            for r in pass.reads.iter().filter(|r| !pass.writes.contains(r)) {
                usage.entry(r.as_str()).or_default().readers.push(i);
            }
        }

        let mut edges: BTreeSet<(usize, usize)> = BTreeSet::new();
        for (resource, u) in &usage {
            if u.creator.is_none() && !self.imports.contains(*resource) {
                let pass = u
                    .modifiers
                    .first()
                    .or(u.readers.first())
                    .copied()
                    .unwrap_or(0);
                return Err(GraphError::MissingProducer {
                    pass: self
                        .passes
                        .get(pass)
                        .map_or_else(String::new, |p| p.name.clone()),
                    resource: (*resource).to_owned(),
                });
            }
            if let Some(c) = u.creator {
                for &other in u.modifiers.iter().chain(&u.readers) {
                    edges.insert((c, other));
                }
            }
            for pair in u.modifiers.windows(2) {
                edges.insert((pair[0], pair[1]));
            }
            for &m in &u.modifiers {
                for &r in &u.readers {
                    edges.insert((m, r));
                }
            }
        }

        // Kahn: entre los pases listos sale siempre el de menor índice (determinista).
        let mut indegree = vec![0_usize; n];
        for &(_, to) in &edges {
            indegree[to] += 1;
        }
        let mut ready: BTreeSet<usize> = (0..n).filter(|&i| indegree[i] == 0).collect();
        let mut order = Vec::with_capacity(n);
        while let Some(i) = ready.pop_first() {
            order.push(i);
            for &(_, to) in edges.range((i, 0)..=(i, usize::MAX)) {
                indegree[to] -= 1;
                if indegree[to] == 0 {
                    ready.insert(to);
                }
            }
        }
        if order.len() < n {
            let stuck = (0..n)
                .filter(|i| !order.contains(i))
                .map(|i| self.passes[i].name.clone())
                .collect();
            return Err(GraphError::Cycle(stuck));
        }
        Ok(order)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noop() -> impl FnMut(&mut wgpu::CommandEncoder, &mut ()) + 'static {
        |_, ()| {}
    }

    #[test]
    fn orders_by_dependencies_not_insertion() {
        let mut g = RenderGraph::<()>::new();
        g.import("target");
        g.add_pass("composite", &["hdr", "target"], &["target"], noop())
            .unwrap();
        g.add_pass("terrain", &["hdr", "depth"], &["hdr", "depth"], noop())
            .unwrap();
        g.add_pass("clear", &[], &["hdr", "depth"], noop()).unwrap();
        assert_eq!(g.compile().unwrap(), vec!["clear", "terrain", "composite"]);
    }

    #[test]
    fn imported_writers_run_in_insertion_order() {
        let mut g = RenderGraph::<()>::new();
        g.import("color");
        g.import("depth");
        g.add_pass("grid", &[], &["color", "depth"], noop())
            .unwrap();
        g.add_pass("terrain", &["color", "depth"], &["color", "depth"], noop())
            .unwrap();
        g.add_pass("debug_read", &["color"], &[], noop()).unwrap();
        g.add_pass("overlay", &["color"], &["color"], noop())
            .unwrap();
        // El lector va tras todos los modificadores aunque se insertara antes que `overlay`.
        assert_eq!(
            g.compile().unwrap(),
            vec!["grid", "terrain", "overlay", "debug_read"]
        );
    }

    #[test]
    fn detects_cycles() {
        let mut g = RenderGraph::<()>::new();
        g.add_pass("a", &["y"], &["x"], noop()).unwrap();
        g.add_pass("b", &["x"], &["y"], noop()).unwrap();
        g.add_pass("c", &[], &["z"], noop()).unwrap();
        assert_eq!(
            g.compile(),
            Err(GraphError::Cycle(vec!["a".into(), "b".into()]))
        );
    }

    #[test]
    fn validation_errors() {
        let mut g = RenderGraph::<()>::new();
        g.add_pass("a", &[], &["x"], noop()).unwrap();
        assert_eq!(
            g.add_pass("a", &[], &[], noop()),
            Err(GraphError::DuplicatePass("a".into()))
        );
        g.add_pass("b", &[], &["x"], noop()).unwrap();
        assert!(matches!(
            g.compile(),
            Err(GraphError::MultipleCreators { .. })
        ));

        let mut g = RenderGraph::<()>::new();
        g.add_pass("reader", &["missing"], &[], noop()).unwrap();
        assert_eq!(
            g.compile(),
            Err(GraphError::MissingProducer {
                pass: "reader".into(),
                resource: "missing".into()
            })
        );
    }
}
