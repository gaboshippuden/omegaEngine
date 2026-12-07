//! Eventos con doble buffer.
//!
//! `Events<T>` se guarda como recurso. Cada frame se llama a [`Events::update`]: los eventos
//! del frame anterior se descartan y los del actual pasan a ser "anteriores". Así un evento
//! vive dos frames y cualquier sistema que se ejecute una vez por frame lo ve, sea cual sea su
//! orden respecto al emisor. Con un [`EventCursor`] cada lector ve cada evento una sola vez.

/// Posición de lectura de un lector de eventos.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EventCursor {
    next: u64,
}

/// Doble buffer de eventos de tipo `T`.
#[derive(Debug)]
pub struct Events<T> {
    previous: Vec<T>,
    current: Vec<T>,
    /// Id del primer evento de `previous`.
    previous_start: u64,
    /// Id del primer evento de `current`.
    current_start: u64,
}

impl<T> Default for Events<T> {
    fn default() -> Self {
        Self::new()
    }
}

fn to_usize(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

impl<T> Events<T> {
    #[must_use]
    pub fn new() -> Self {
        Self {
            previous: Vec::new(),
            current: Vec::new(),
            previous_start: 0,
            current_start: 0,
        }
    }

    /// Envía un evento al buffer del frame actual.
    pub fn send(&mut self, event: T) {
        self.current.push(event);
    }

    /// Cambio de frame: descarta los eventos anteriores y rota los actuales.
    pub fn update(&mut self) {
        self.previous = std::mem::take(&mut self.current);
        self.previous_start = self.current_start;
        self.current_start += self.previous.len() as u64;
    }

    /// Todos los eventos guardados (anteriores primero, luego actuales).
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.previous.iter().chain(self.current.iter())
    }

    /// Saca todos los eventos guardados, en orden.
    pub fn drain(&mut self) -> impl Iterator<Item = T> + '_ {
        let next = self.end_id();
        self.previous_start = next;
        self.current_start = next;
        self.previous.drain(..).chain(self.current.drain(..))
    }

    /// Eventos que el lector aún no ha visto; avanza el cursor.
    pub fn read(&self, cursor: &mut EventCursor) -> impl Iterator<Item = &T> {
        let start = cursor.next.max(self.previous_start);
        let skip_previous = to_usize(start.saturating_sub(self.previous_start));
        let skip_current = to_usize(start.saturating_sub(self.current_start));
        cursor.next = self.end_id();
        self.previous
            .iter()
            .skip(skip_previous)
            .chain(self.current.iter().skip(skip_current))
    }

    /// Cursor que solo verá eventos enviados a partir de ahora.
    #[must_use]
    pub fn cursor_at_end(&self) -> EventCursor {
        EventCursor {
            next: self.end_id(),
        }
    }

    fn end_id(&self) -> u64 {
        self.current_start + self.current.len() as u64
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.previous.len() + self.current.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.previous.is_empty() && self.current.is_empty()
    }

    /// Descarta todo.
    pub fn clear(&mut self) {
        let next = self.end_id();
        self.previous.clear();
        self.current.clear();
        self.previous_start = next;
        self.current_start = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_live_two_frames() {
        let mut events = Events::new();
        events.send(1);
        events.send(2);
        assert_eq!(events.iter().copied().collect::<Vec<_>>(), vec![1, 2]);
        events.update();
        events.send(3);
        assert_eq!(events.iter().copied().collect::<Vec<_>>(), vec![1, 2, 3]);
        events.update();
        assert_eq!(events.iter().copied().collect::<Vec<_>>(), vec![3]);
        events.update();
        assert!(events.is_empty());
    }

    #[test]
    fn cursor_reads_each_event_once() {
        let mut events = Events::new();
        let mut cursor = EventCursor::default();
        events.send("a");
        assert_eq!(
            events.read(&mut cursor).copied().collect::<Vec<_>>(),
            vec!["a"]
        );
        assert_eq!(events.read(&mut cursor).count(), 0);
        events.update();
        events.send("b");
        assert_eq!(
            events.read(&mut cursor).copied().collect::<Vec<_>>(),
            vec!["b"]
        );
        events.update();
        events.update();
        events.send("c");
        assert_eq!(
            events.read(&mut cursor).copied().collect::<Vec<_>>(),
            vec!["c"]
        );
        let late = events.cursor_at_end();
        events.send("d");
        let mut late = late;
        assert_eq!(
            events.read(&mut late).copied().collect::<Vec<_>>(),
            vec!["d"]
        );
    }

    #[test]
    fn drain_and_clear() {
        let mut events = Events::new();
        let mut cursor = EventCursor::default();
        events.send(1);
        events.update();
        events.send(2);
        assert_eq!(events.drain().collect::<Vec<_>>(), vec![1, 2]);
        assert!(events.is_empty());
        events.send(3);
        assert_eq!(
            events.read(&mut cursor).copied().collect::<Vec<_>>(),
            vec![3]
        );
        events.clear();
        assert_eq!(events.len(), 0);
        assert_eq!(events.read(&mut cursor).count(), 0);
    }
}
