//! CLI: genera y hashea regiones fijas para los tests de hash dorado.
//!
//! `seed_probe` imprime los hashes; `seed_probe --write` reescribe `golden.ron`.

use std::path::Path;

fn main() -> anyhow::Result<()> {
    let hashes = seed_probe::probe()?;
    for (name, hash) in &hashes {
        println!("{hash:016x}  {name}");
    }
    if std::env::args().any(|a| a == "--write") {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("golden.ron");
        let text = ron::ser::to_string_pretty(&hashes, ron::ser::PrettyConfig::default())?;
        std::fs::write(&path, text + "\n")?;
        println!("escrito {}", path.display());
    }
    Ok(())
}
