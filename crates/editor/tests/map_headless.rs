//! Mapa 2D y navegador de semillas dibujados sin GPU: no deben hacer panic y los tiles llegan.

use std::time::{Duration, Instant};

use omega_core::math::DVec3;
use omega_editor::map2d::{Map2d, MapLayer};
use omega_editor::seeds::SeedBrowser;
use omega_editor::worldgen::WorldGenState;
use omega_jobs::JobSystem;

fn input() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(320.0, 240.0),
        )),
        ..Default::default()
    }
}

#[test]
fn map_draws_and_receives_tiles() {
    let ctx = egui::Context::default();
    let state = WorldGenState::new().unwrap_or_else(|e| panic!("{e}"));
    let jobs = JobSystem::new(2).unwrap_or_else(|e| panic!("{e}"));
    let mut map = Map2d::new();
    map.set_view(0.0, 0.0, 64.0);
    map.set_marker(Some(DVec3::new(10.0, 0.0, -10.0)));
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        ctx.run_ui(input(), |ui| {
            let _ = map.ui(ui, &state, &jobs);
        })
        .drop_without_applying_deltas();
        if map.tile_counts().0 > 0 {
            break;
        }
        assert!(Instant::now() < deadline, "no llegó ningún tile");
        std::thread::sleep(Duration::from_millis(20));
    }
    for layer in MapLayer::ALL {
        map.set_layer(layer);
        ctx.run_ui(input(), |ui| {
            let _ = map.ui(ui, &state, &jobs);
        })
        .drop_without_applying_deltas();
    }
}

#[test]
fn seed_browser_draws() {
    let ctx = egui::Context::default();
    let mut state = WorldGenState::new().unwrap_or_else(|e| panic!("{e}"));
    let jobs = JobSystem::new(1).unwrap_or_else(|e| panic!("{e}"));
    let path =
        std::env::temp_dir().join(format!("omega_seeds_headless_{}.ron", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let mut browser = SeedBrowser::with_path(path.clone());
    browser.add_favorite("prueba", 99);
    for _ in 0..3 {
        ctx.run_ui(input(), |ui| browser.ui(ui, &mut state, &jobs))
            .drop_without_applying_deltas();
    }
    assert_eq!(browser.favorites().len(), 1);
    let _ = std::fs::remove_file(&path);
}
