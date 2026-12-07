//! Profiling con `puffin`.
//!
//! Toda función de sistema caliente lleva una zona: `omega_core::profile_function!()` o
//! `omega_core::profile_scope!("nombre")`.

pub use puffin;

/// Activa o desactiva la captura de zonas de profiling (desactivada por defecto en puffin).
pub fn set_enabled(enabled: bool) {
    puffin::set_scopes_on(enabled);
}

/// Marca el inicio de un frame nuevo. Llamar una vez por frame desde el bucle principal.
pub fn new_frame() {
    puffin::GlobalProfiler::lock().new_frame();
}

/// Zona de profiling con nombre. Envuelve `puffin::profile_scope!`.
#[macro_export]
macro_rules! profile_scope {
    ($($arg:tt)*) => {
        $crate::profiling::puffin::profile_scope!($($arg)*)
    };
}

/// Zona de profiling con el nombre de la función actual. Envuelve `puffin::profile_function!`.
#[macro_export]
macro_rules! profile_function {
    ($($arg:tt)*) => {
        $crate::profiling::puffin::profile_function!($($arg)*)
    };
}
