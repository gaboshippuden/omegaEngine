//! Binario del editor: inicializa el logging y arranca [`omega_editor::app`].

fn main() -> anyhow::Result<()> {
    omega_core::log::init()?;
    omega_core::profiling::set_enabled(true);
    tracing::info!("omegaEngine editor");
    // `editor [proyecto]`: ruta a un .oeproj o a su carpeta.
    omega_editor::app::run(std::env::args_os().nth(1).map(std::path::PathBuf::from))?;
    Ok(())
}
