//! Tiempo de frame.
//!
//! Tiempo real: válido para bucle, UI y simulación interactiva, **nunca** para generación
//! procedural (regla de determinismo).

use std::time::{Duration, Instant};

/// Tiempo del frame actual.
#[derive(Debug, Clone)]
pub struct Time {
    start: Instant,
    last: Instant,
    delta: Duration,
    frame: u64,
}

impl Time {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            start: now,
            last: now,
            delta: Duration::ZERO,
            frame: 0,
        }
    }

    pub(crate) fn advance(&mut self, now: Instant) {
        self.delta = now.saturating_duration_since(self.last);
        self.last = now;
        self.frame += 1;
    }

    /// Duración del último frame.
    #[must_use]
    pub fn delta(&self) -> Duration {
        self.delta
    }

    /// Duración del último frame en segundos.
    #[must_use]
    pub fn delta_secs(&self) -> f32 {
        self.delta.as_secs_f32()
    }

    /// Tiempo desde el arranque hasta el inicio del frame actual.
    #[must_use]
    pub fn elapsed(&self) -> Duration {
        self.last.saturating_duration_since(self.start)
    }

    /// Número de frame (empieza en 1 en el primer frame).
    #[must_use]
    pub fn frame(&self) -> u64 {
        self.frame
    }
}

#[cfg(test)]
mod tests {
    use super::Time;
    use std::time::{Duration, Instant};

    #[test]
    fn advance_updates_delta_elapsed_and_frame() {
        let t0 = Instant::now();
        let mut time = Time::new(t0);
        time.advance(t0 + Duration::from_millis(16));
        time.advance(t0 + Duration::from_millis(40));
        assert_eq!(time.frame(), 2);
        assert_eq!(time.delta(), Duration::from_millis(24));
        assert_eq!(time.elapsed(), Duration::from_millis(40));
    }
}
