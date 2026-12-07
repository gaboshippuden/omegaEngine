//! Tests de hash dorado: corren en CI en Linux y Windows.

#[test]
fn golden_hashes_match() {
    let text = include_str!("../golden.ron");
    let golden: Vec<(String, u64)> = ron::from_str(text).unwrap_or_default();
    let current = seed_probe::probe().unwrap_or_default();
    assert!(!current.is_empty(), "seed_probe no generó nada");
    assert_eq!(
        current, golden,
        "El mundo generado cambió. Si es intencionado, ejecuta \
         `cargo run -p seed_probe -- --write` y justifica el cambio en el commit (spec §3.6)."
    );
}
