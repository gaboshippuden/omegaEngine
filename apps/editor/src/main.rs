//! Binario del editor: inicializa el logging y arranca [`omega_editor::app`].

fn main() -> anyhow::Result<()> {
    omega_core::log::init()?;
    omega_core::profiling::set_enabled(true);
    tracing::info!("omegaEngine editor");
    omega_editor::app::run()?;
    Ok(())
}
