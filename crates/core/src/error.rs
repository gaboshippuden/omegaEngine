//! Errores base del motor.

use thiserror::Error;

/// Errores de `omega_core`.
#[derive(Debug, Error)]
pub enum CoreError {
    /// El subscriber global de `tracing` ya estaba instalado o no pudo instalarse.
    #[error("no se pudo inicializar el logging: {0}")]
    LogInit(String),
}
