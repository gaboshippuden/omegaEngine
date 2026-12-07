//! Inicialización de logging con `tracing`.

use tracing_subscriber::EnvFilter;

use crate::CoreError;

/// Filtro por defecto si no hay `RUST_LOG`: info para el motor, warn para el ruido de wgpu.
const DEFAULT_FILTER: &str = "info,wgpu_core=warn,wgpu_hal=warn,naga=warn";

/// Instala el subscriber global de `tracing`. El filtro se lee de `RUST_LOG`.
///
/// # Errors
/// Devuelve [`CoreError::LogInit`] si ya había un subscriber global instalado.
pub fn init() -> Result<(), CoreError> {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .try_init()
        .map_err(|e| CoreError::LogInit(e.to_string()))
}
