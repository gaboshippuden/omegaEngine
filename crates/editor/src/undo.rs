//! Pila de undo/redo genérica sobre un contexto `Ctx` (el mundo, un documento...).
//!
//! - [`Command`]: una edición reversible (`apply`/`revert`), con fusión opcional para
//!   ediciones continuas (arrastrar un slider produce un único paso de undo).
//! - [`UndoStack`]: pilas undo/redo con límite (256 por defecto). Un `apply`/`revert` que
//!   falla deja la pila como estaba.
//! - [`SetValue`]: comando listo para usar que escribe un valor reflejado (antes/después).
//!
//! No depende de `omega_ecs`: los comandos concretos los escribe quien integra.

use std::any::Any;
use std::collections::VecDeque;
use std::fmt;

use omega_reflect::{Reflect, ReflectError};
use thiserror::Error;

/// Límite por defecto de pasos de undo.
pub const DEFAULT_UNDO_LIMIT: usize = 256;

/// Errores de comandos de undo.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum UndoError {
    /// El objetivo del comando ya no existe en el contexto (p. ej. entidad borrada).
    #[error("objetivo no encontrado: {0}")]
    TargetNotFound(String),
    /// Fallo de reflexión al escribir el valor.
    #[error(transparent)]
    Reflect(#[from] ReflectError),
    /// Otro fallo del comando.
    #[error("{0}")]
    Failed(String),
}

/// Edición reversible sobre `Ctx`.
pub trait Command<Ctx>: Send {
    /// Texto para el menú (`Deshacer <label>`).
    fn label(&self) -> &str;

    /// Aplica (o reaplica tras un undo) la edición.
    ///
    /// # Errors
    /// Si el contexto no permite aplicarla; el comando no debe dejar cambios a medias.
    fn apply(&mut self, ctx: &mut Ctx) -> Result<(), UndoError>;

    /// Deshace la edición.
    ///
    /// # Errors
    /// Si el contexto no permite deshacerla; el comando no debe dejar cambios a medias.
    fn revert(&mut self, ctx: &mut Ctx) -> Result<(), UndoError>;

    /// Intenta absorber `next` (ya aplicado) en `self`, que está en la cima de la pila.
    /// Devuelve `true` si lo absorbió: entonces `next` se descarta y `self` debe revertir
    /// ambos de golpe. Por defecto no fusiona.
    fn merge(&mut self, _next: &dyn Command<Ctx>) -> bool {
        false
    }

    /// Acceso como `Any` para que `merge` pueda hacer downcast de `next`. Por defecto
    /// `None` (comando no fusionable).
    fn as_any(&self) -> Option<&dyn Any> {
        None
    }
}

/// Pilas de undo/redo.
pub struct UndoStack<Ctx> {
    undo: VecDeque<Box<dyn Command<Ctx>>>,
    redo: Vec<Box<dyn Command<Ctx>>>,
    limit: usize,
    /// Si `true`, el siguiente comando no se fusiona con la cima.
    sealed: bool,
}

impl<Ctx> Default for UndoStack<Ctx> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Ctx> fmt::Debug for UndoStack<Ctx> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UndoStack")
            .field("undo", &self.undo.len())
            .field("redo", &self.redo.len())
            .field("limit", &self.limit)
            .field("sealed", &self.sealed)
            .finish()
    }
}

impl<Ctx> UndoStack<Ctx> {
    /// Pila con el límite por defecto ([`DEFAULT_UNDO_LIMIT`]).
    #[must_use]
    pub fn new() -> Self {
        Self::with_limit(DEFAULT_UNDO_LIMIT)
    }

    /// Pila con `limit` pasos de undo como máximo (mínimo 1).
    #[must_use]
    pub fn with_limit(limit: usize) -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            limit: limit.max(1),
            sealed: true,
        }
    }

    #[must_use]
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Cambia el límite; descarta los pasos más antiguos si sobran.
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit.max(1);
        self.trim();
    }

    /// Aplica `cmd` y lo apila. Si `apply` falla, la pila no cambia.
    ///
    /// # Errors
    /// El error de [`Command::apply`].
    pub fn push_and_apply(
        &mut self,
        mut cmd: Box<dyn Command<Ctx>>,
        ctx: &mut Ctx,
    ) -> Result<(), UndoError> {
        cmd.apply(ctx)?;
        self.push_applied(cmd);
        Ok(())
    }

    /// Apila un comando ya aplicado (p. ej. una edición del inspector). Vacía el redo e
    /// intenta fusionarlo con la cima salvo que la pila esté sellada ([`Self::seal`]).
    pub fn push_applied(&mut self, cmd: Box<dyn Command<Ctx>>) {
        self.redo.clear();
        if !self.sealed
            && let Some(top) = self.undo.back_mut()
            && top.merge(cmd.as_ref())
        {
            return;
        }
        self.undo.push_back(cmd);
        self.sealed = false;
        self.trim();
    }

    /// Impide que el próximo comando se fusione con la cima (fin de un arrastre).
    pub fn seal(&mut self) {
        self.sealed = true;
    }

    /// Deshace el último comando. `Ok(false)` si no había nada. Si `revert` falla, el
    /// comando sigue en la pila de undo.
    ///
    /// # Errors
    /// El error de [`Command::revert`].
    pub fn undo(&mut self, ctx: &mut Ctx) -> Result<bool, UndoError> {
        let Some(mut cmd) = self.undo.pop_back() else {
            return Ok(false);
        };
        self.sealed = true;
        if let Err(e) = cmd.revert(ctx) {
            self.undo.push_back(cmd);
            return Err(e);
        }
        self.redo.push(cmd);
        Ok(true)
    }

    /// Rehace el último comando deshecho. `Ok(false)` si no había nada. Si `apply` falla,
    /// el comando sigue en la pila de redo.
    ///
    /// # Errors
    /// El error de [`Command::apply`].
    pub fn redo(&mut self, ctx: &mut Ctx) -> Result<bool, UndoError> {
        let Some(mut cmd) = self.redo.pop() else {
            return Ok(false);
        };
        self.sealed = true;
        if let Err(e) = cmd.apply(ctx) {
            self.redo.push(cmd);
            return Err(e);
        }
        self.undo.push_back(cmd);
        self.trim();
        Ok(true)
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    #[must_use]
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.back().map(|c| c.label())
    }

    #[must_use]
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|c| c.label())
    }

    /// Número de pasos deshacibles.
    #[must_use]
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// Número de pasos rehacibles.
    #[must_use]
    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    /// Vacía solo el redo (otra parte del editor hizo una acción nueva).
    pub fn clear_redo(&mut self) {
        self.redo.clear();
    }

    /// Vacía ambas pilas (p. ej. al cargar otra escena).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.sealed = true;
    }

    fn trim(&mut self) {
        while self.undo.len() > self.limit {
            self.undo.pop_front();
        }
    }
}

/// Resuelve el valor objetivo de un [`SetValue`] dentro del contexto.
pub type Resolver<Ctx> = Box<dyn Fn(&mut Ctx) -> Option<&mut dyn Reflect> + Send>;

/// Escribe un valor reflejado: `apply` copia `after`, `revert` copia `before`.
///
/// Dos `SetValue` con la misma `key` se fusionan (un arrastre continuo = un paso).
pub struct SetValue<Ctx> {
    label: String,
    key: String,
    before: Box<dyn Reflect>,
    after: Box<dyn Reflect>,
    resolve: Resolver<Ctx>,
}

impl<Ctx> SetValue<Ctx> {
    /// - `key`: identifica el objetivo (p. ej. `"42/Transform/position"`); decide la fusión.
    /// - `resolve`: encuentra el valor en el contexto; `None` si ya no existe.
    pub fn new<F>(
        label: impl Into<String>,
        key: impl Into<String>,
        before: Box<dyn Reflect>,
        after: Box<dyn Reflect>,
        resolve: F,
    ) -> Self
    where
        F: Fn(&mut Ctx) -> Option<&mut dyn Reflect> + Send + 'static,
    {
        Self {
            label: label.into(),
            key: key.into(),
            before,
            after,
            resolve: Box::new(resolve),
        }
    }

    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    #[must_use]
    pub fn before(&self) -> &dyn Reflect {
        self.before.as_ref()
    }

    #[must_use]
    pub fn after(&self) -> &dyn Reflect {
        self.after.as_ref()
    }

    fn write(&self, ctx: &mut Ctx, value: &dyn Reflect) -> Result<(), UndoError> {
        let target =
            (self.resolve)(ctx).ok_or_else(|| UndoError::TargetNotFound(self.key.clone()))?;
        target.apply(value)?;
        Ok(())
    }
}

impl<Ctx> fmt::Debug for SetValue<Ctx> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SetValue")
            .field("label", &self.label)
            .field("key", &self.key)
            .field("type", &self.after.type_info().type_name)
            .finish_non_exhaustive()
    }
}

impl<Ctx: 'static> Command<Ctx> for SetValue<Ctx> {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, ctx: &mut Ctx) -> Result<(), UndoError> {
        self.write(ctx, self.after.as_ref())
    }

    fn revert(&mut self, ctx: &mut Ctx) -> Result<(), UndoError> {
        self.write(ctx, self.before.as_ref())
    }

    fn merge(&mut self, next: &dyn Command<Ctx>) -> bool {
        let Some(next) = next.as_any().and_then(|a| a.downcast_ref::<Self>()) else {
            return false;
        };
        if next.key != self.key
            || next.after.type_info().type_name != self.after.type_info().type_name
        {
            return false;
        }
        self.after = next.after.clone_value();
        true
    }

    fn as_any(&self) -> Option<&dyn Any> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Doc {
        a: f32,
        b: i32,
        text: String,
    }

    fn set_a(before: f32, after: f32) -> Box<dyn Command<Doc>> {
        Box::new(SetValue::new(
            "Editar a",
            "a",
            Box::new(before),
            Box::new(after),
            |d: &mut Doc| Some(&mut d.a as &mut dyn Reflect),
        ))
    }

    fn set_b(before: i32, after: i32) -> Box<dyn Command<Doc>> {
        Box::new(SetValue::new(
            "Editar b",
            "b",
            Box::new(before),
            Box::new(after),
            |d: &mut Doc| Some(&mut d.b as &mut dyn Reflect),
        ))
    }

    /// Comando que falla a voluntad.
    struct Flaky {
        fail_apply: bool,
        fail_revert: bool,
    }

    impl Command<Doc> for Flaky {
        fn label(&self) -> &'static str {
            "flaky"
        }
        fn apply(&mut self, d: &mut Doc) -> Result<(), UndoError> {
            if self.fail_apply {
                return Err(UndoError::Failed("apply".into()));
            }
            d.text.push('x');
            Ok(())
        }
        fn revert(&mut self, d: &mut Doc) -> Result<(), UndoError> {
            if self.fail_revert {
                return Err(UndoError::Failed("revert".into()));
            }
            d.text.pop();
            Ok(())
        }
    }

    #[test]
    fn undo_redo_roundtrip() {
        let mut doc = Doc::default();
        let mut stack = UndoStack::new();
        assert!(!stack.can_undo() && !stack.can_redo());
        stack
            .push_and_apply(set_a(0.0, 1.0), &mut doc)
            .expect("apply");
        stack.push_and_apply(set_b(0, 5), &mut doc).expect("apply");
        assert_eq!((doc.a, doc.b), (1.0, 5));
        assert_eq!(stack.undo_label(), Some("Editar b"));

        assert_eq!(stack.undo(&mut doc), Ok(true));
        assert_eq!((doc.a, doc.b), (1.0, 0));
        assert_eq!(stack.redo_label(), Some("Editar b"));
        assert_eq!(stack.undo(&mut doc), Ok(true));
        assert_eq!(doc.a, 0.0);
        assert_eq!(stack.undo(&mut doc), Ok(false));

        assert_eq!(stack.redo(&mut doc), Ok(true));
        assert_eq!(stack.redo(&mut doc), Ok(true));
        assert_eq!((doc.a, doc.b), (1.0, 5));
        assert_eq!(stack.redo(&mut doc), Ok(false));
    }

    #[test]
    fn new_push_clears_redo() {
        let mut doc = Doc::default();
        let mut stack = UndoStack::new();
        stack
            .push_and_apply(set_a(0.0, 1.0), &mut doc)
            .expect("apply");
        stack.undo(&mut doc).expect("undo");
        assert!(stack.can_redo());
        stack.push_and_apply(set_b(0, 2), &mut doc).expect("apply");
        assert!(!stack.can_redo());
        assert_eq!(stack.redo_label(), None);
    }

    #[test]
    fn limit_drops_oldest() {
        let mut doc = Doc::default();
        let mut stack = UndoStack::with_limit(3);
        for i in 0..5 {
            stack
                .push_and_apply(set_b(i, i + 1), &mut doc)
                .expect("apply");
            stack.seal();
        }
        assert_eq!(stack.undo_len(), 3);
        while stack.undo(&mut doc).expect("undo") {}
        assert_eq!(doc.b, 2);
        assert_eq!(UndoStack::<Doc>::new().limit(), DEFAULT_UNDO_LIMIT);
    }

    #[test]
    fn continuous_edits_merge_until_sealed() {
        let mut doc = Doc::default();
        let mut stack = UndoStack::new();
        // Arrastre: tres pasos ya aplicados por el inspector.
        for (before, after) in [(0.0, 0.5), (0.5, 0.8), (0.8, 1.0)] {
            doc.a = after;
            stack.push_applied(set_a(before, after));
        }
        assert_eq!(stack.undo_len(), 1);
        // Otro campo no se fusiona.
        doc.b = 3;
        stack.push_applied(set_b(0, 3));
        assert_eq!(stack.undo_len(), 2);
        // Tras sellar, el mismo campo empieza un paso nuevo.
        stack.seal();
        doc.b = 4;
        stack.push_applied(set_b(3, 4));
        assert_eq!(stack.undo_len(), 3);

        stack.undo(&mut doc).expect("undo");
        stack.undo(&mut doc).expect("undo");
        assert_eq!(doc.b, 0);
        stack.undo(&mut doc).expect("undo");
        assert_eq!(doc.a, 0.0);
        stack.redo(&mut doc).expect("redo");
        assert_eq!(doc.a, 1.0);
    }

    #[test]
    fn failing_commands_do_not_corrupt_stack() {
        let mut doc = Doc::default();
        let mut stack = UndoStack::new();
        let bad = Box::new(Flaky {
            fail_apply: true,
            fail_revert: false,
        });
        assert!(stack.push_and_apply(bad, &mut doc).is_err());
        assert!(!stack.can_undo());

        let failing_revert = Box::new(Flaky {
            fail_apply: false,
            fail_revert: true,
        });
        stack
            .push_and_apply(failing_revert, &mut doc)
            .expect("apply");
        assert_eq!(
            stack.undo(&mut doc),
            Err(UndoError::Failed("revert".into()))
        );
        assert!(stack.can_undo());
        assert!(!stack.can_redo());
        assert_eq!(doc.text, "x");
    }

    #[test]
    fn missing_target_and_type_mismatch_error() {
        let mut doc = Doc::default();
        let mut stack: UndoStack<Doc> = UndoStack::new();
        let gone = Box::new(SetValue::new(
            "x",
            "gone",
            Box::new(0_i32),
            Box::new(1_i32),
            |_: &mut Doc| None,
        ));
        assert_eq!(
            stack.push_and_apply(gone, &mut doc),
            Err(UndoError::TargetNotFound("gone".into()))
        );
        let wrong = Box::new(SetValue::new(
            "x",
            "a",
            Box::new(0_i32),
            Box::new(1_i32),
            |d: &mut Doc| Some(&mut d.a as &mut dyn Reflect),
        ));
        assert!(matches!(
            stack.push_and_apply(wrong, &mut doc),
            Err(UndoError::Reflect(_))
        ));
        assert!(!stack.can_undo());
    }

    #[test]
    fn clear_empties_both() {
        let mut doc = Doc::default();
        let mut stack = UndoStack::new();
        stack
            .push_and_apply(set_a(0.0, 1.0), &mut doc)
            .expect("apply");
        stack.push_and_apply(set_b(0, 1), &mut doc).expect("apply");
        stack.undo(&mut doc).expect("undo");
        stack.clear();
        assert!(!stack.can_undo() && !stack.can_redo());
    }
}
