//! Estado de teclado básico. El sistema de input completo (acciones, gamepad) llega en M5.

use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

/// Teclas pulsadas y recién pulsadas en este frame (por código físico).
#[derive(Debug, Default, Clone)]
pub struct Input {
    pressed: Vec<KeyCode>,
    just_pressed: Vec<KeyCode>,
}

impl Input {
    /// `true` mientras la tecla está pulsada.
    #[must_use]
    pub fn is_pressed(&self, key: KeyCode) -> bool {
        self.pressed.contains(&key)
    }

    /// `true` solo en el frame en que la tecla pasó a pulsada.
    #[must_use]
    pub fn just_pressed(&self, key: KeyCode) -> bool {
        self.just_pressed.contains(&key)
    }

    pub(crate) fn on_key(&mut self, event: &KeyEvent) {
        let PhysicalKey::Code(code) = event.physical_key else {
            return;
        };
        match event.state {
            ElementState::Pressed => {
                if !self.pressed.contains(&code) {
                    self.pressed.push(code);
                    self.just_pressed.push(code);
                }
            }
            ElementState::Released => self.pressed.retain(|&k| k != code),
        }
    }

    /// Se llama al terminar cada frame.
    pub(crate) fn end_frame(&mut self) {
        self.just_pressed.clear();
    }

    /// Al perder el foco no recibimos los `Released`: soltamos todo.
    pub(crate) fn clear(&mut self) {
        self.pressed.clear();
        self.just_pressed.clear();
    }
}
