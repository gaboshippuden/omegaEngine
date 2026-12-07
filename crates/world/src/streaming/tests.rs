//! Tests del streamer con un pipeline falso. Sin dependencias de tiempo: las esperas son
//! bucles acotados (10 s) que solo terminan antes si se cumple la condición.

use std::collections::BTreeSet;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use omega_core::math::{DVec3, I64Vec3};
use omega_core::voxel::{ChunkKey, TerrainMesh, TransitionFaces};
use omega_jobs::{CancelToken, JobSystem};

use super::*;

const TIMEOUT: Duration = Duration::from_secs(10);

fn key(lod: u8, x: i64, y: i64, z: i64) -> ChunkKey {
    ChunkKey::new(lod, I64Vec3::new(x, y, z))
}

#[derive(Default)]
struct GateState {
    open: bool,
    allowed: BTreeSet<ChunkKey>,
}

/// Pipeline falso: registra cada llamada, espera a que su clave esté permitida (o la
/// puerta abierta) y devuelve una malla que depende solo de `(key, transitions)`.
/// Los chunks con `y >= 100` son aire (vacíos); `x == 99` falla.
#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<(ChunkKey, TransitionFaces)>>,
    gate: Mutex<GateState>,
    signal: Condvar,
}

impl Fake {
    fn open() -> Arc<Self> {
        let fake = Self::default();
        fake.gate.lock().unwrap().open = true;
        Arc::new(fake)
    }

    fn closed() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn set_open(&self, open: bool) {
        self.gate.lock().unwrap().open = open;
        self.signal.notify_all();
    }

    fn allow(&self, key: ChunkKey) {
        self.gate.lock().unwrap().allowed.insert(key);
        self.signal.notify_all();
    }

    fn calls(&self) -> Vec<(ChunkKey, TransitionFaces)> {
        self.calls.lock().unwrap().clone()
    }

    fn mesh_for(key: ChunkKey, transitions: TransitionFaces) -> TerrainMesh {
        #[allow(clippy::cast_precision_loss)]
        let x = key.coord.x as f32;
        let t = f32::from(transitions.0);
        TerrainMesh {
            positions: vec![[x, 0.0, 0.0], [1.0, t, 0.0], [0.0, 0.0, 1.0]],
            normals: vec![[0.0, 1.0, 0.0]; 3],
            materials: vec![key.lod; 3],
            indices: vec![0, 1, 2],
        }
    }
}

impl ChunkPipeline for Fake {
    fn build(
        &self,
        key: ChunkKey,
        transitions: TransitionFaces,
        cancel: &CancelToken,
    ) -> Result<Option<TerrainMesh>, PipelineError> {
        self.calls.lock().unwrap().push((key, transitions));
        let start = Instant::now();
        let mut gate = self.gate.lock().unwrap();
        while !(gate.open || gate.allowed.contains(&key)) {
            if cancel.is_cancelled() {
                return Err(PipelineError::Cancelled);
            }
            if start.elapsed() > TIMEOUT {
                return Err(PipelineError::Failed("timeout en el test".into()));
            }
            // El token no avisa a la condvar: esperas cortas para verlo.
            gate = self
                .signal
                .wait_timeout(gate, Duration::from_millis(2))
                .unwrap()
                .0;
        }
        drop(gate);
        if cancel.is_cancelled() {
            return Err(PipelineError::Cancelled);
        }
        if key.coord.x == 99 {
            return Err(PipelineError::Failed("fallo provocado".into()));
        }
        if key.coord.y >= 100 {
            return Ok(None);
        }
        Ok(Some(Self::mesh_for(key, transitions)))
    }
}

fn streamer(fake: &Arc<Fake>, threads: usize, params: StreamParams) -> Streamer {
    let jobs = Arc::new(JobSystem::new(threads).unwrap());
    Streamer::new(jobs, Arc::clone(fake) as Arc<dyn ChunkPipeline>, params)
}

fn none(keys: &[ChunkKey]) -> Vec<(ChunkKey, TransitionFaces)> {
    keys.iter().map(|k| (*k, TransitionFaces::NONE)).collect()
}

/// Llama a `update` hasta que `done` (evaluado tras cada update) sea cierto. Devuelve los
/// eventos de cada frame. Falla el test si se agota el tiempo.
fn pump(
    s: &mut Streamer,
    wanted: &[(ChunkKey, TransitionFaces)],
    camera: DVec3,
    mut done: impl FnMut(&Streamer, &[StreamEvent]) -> bool,
) -> Vec<Vec<StreamEvent>> {
    let start = Instant::now();
    let mut frames = Vec::new();
    loop {
        s.update(wanted, camera, DVec3::X);
        let events = s.drain_events();
        let finished = done(s, &events);
        frames.push(events);
        if finished {
            return frames;
        }
        assert!(
            start.elapsed() < TIMEOUT,
            "pump agotó el tiempo: {:?}",
            s.stats()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn idle(s: &Streamer, _: &[StreamEvent]) -> bool {
    s.is_idle()
}

fn loaded_keys(s: &Streamer) -> Vec<ChunkKey> {
    s.loaded().map(|(k, _)| k).collect()
}

/// Cada voxel-chunk LOD 0 dentro de `region` está cubierto por exactamente un chunk cargado.
fn assert_exact_cover(s: &Streamer, region: ChunkKey) {
    let leaves = 1_i64 << region.lod;
    let base = region.coord * leaves;
    for z in 0..leaves {
        for y in 0..leaves {
            for x in 0..leaves {
                let leaf = ChunkKey::new(0, base + I64Vec3::new(x, y, z));
                let covering = s.loaded().filter(|(k, _)| contains(*k, leaf)).count();
                assert_eq!(
                    covering,
                    1,
                    "{leaf:?} cubierto {covering} veces: {:?}",
                    loaded_keys(s)
                );
            }
        }
    }
}

#[test]
fn builds_in_priority_order_by_distance_and_direction() {
    let fake = Fake::open();
    let params = StreamParams {
        max_in_flight: 1,
        ..StreamParams::default()
    };
    let mut s = streamer(&fake, 1, params);
    let keys: Vec<_> = (-3..=3).map(|x| key(0, x, 0, 0)).collect();
    // Cámara en el centro del chunk 0, mirando a +X.
    let camera = DVec3::splat(16.0);
    pump(&mut s, &none(&keys), camera, idle);
    let order: Vec<i64> = fake.calls().iter().map(|(k, _)| k.coord.x).collect();
    // Puntuaciones: 0:0, +1:16, -1:32 (detrás), +2:48, +3:80, -2:96, -3:160.
    assert_eq!(order, vec![0, 1, -1, 2, 3, -2, -3]);
    assert_eq!(s.stats().loaded, 7);
}

#[test]
fn job_priority_bands() {
    let bands = [10.0, 20.0, 30.0];
    assert_eq!(job_priority(0.0, &bands), Priority::Critical);
    assert_eq!(job_priority(15.0, &bands), Priority::High);
    assert_eq!(job_priority(25.0, &bands), Priority::Normal);
    assert_eq!(job_priority(1e9, &bands), Priority::Low);
    // Delante puntúa menos que detrás a igual distancia; dentro del chunk, cero.
    let camera = DVec3::splat(16.0);
    let front = score(key(0, 2, 0, 0), camera, DVec3::X, 1.0);
    let back = score(key(0, -2, 0, 0), camera, DVec3::X, 1.0);
    assert!(front < back);
    assert!(score(key(0, 0, 0, 0), camera, DVec3::X, 1.0).abs() < f64::EPSILON);
}

#[test]
fn cancels_jobs_that_are_no_longer_wanted() {
    let fake = Fake::closed();
    let jobs = Arc::new(JobSystem::new(1).unwrap());
    let params = StreamParams {
        max_in_flight: 4,
        ..StreamParams::default()
    };
    let mut s = Streamer::new(
        Arc::clone(&jobs),
        Arc::clone(&fake) as Arc<dyn ChunkPipeline>,
        params,
    );
    let keys: Vec<_> = (0..4).map(|x| key(0, x, 0, 0)).collect();
    s.update(&none(&keys), DVec3::ZERO, DVec3::X);
    assert_eq!(s.stats().in_flight, 4);
    // Espera a que el primer job esté bloqueado dentro del pipeline.
    let start = Instant::now();
    while fake.calls().is_empty() {
        assert!(start.elapsed() < TIMEOUT);
        std::thread::yield_now();
    }
    s.update(&[], DVec3::ZERO, DVec3::X);
    assert_eq!(s.stats().in_flight, 0);
    assert_eq!(s.stats().queued, 0);
    fake.set_open(true);
    let start = Instant::now();
    while jobs.queued() > 0 || jobs.running() > 0 {
        assert!(start.elapsed() < TIMEOUT);
        std::thread::yield_now();
    }
    s.update(&[], DVec3::ZERO, DVec3::X);
    // Solo llegó a ejecutarse el que ya estaba en curso; los demás se descartaron.
    assert_eq!(fake.calls().len(), 1);
    assert_eq!(s.drain_events(), Vec::new());
    assert_eq!(s.stats(), StreamStats::default());
}

#[test]
fn respects_job_and_integration_budgets() {
    let fake = Fake::closed();
    let params = StreamParams {
        max_in_flight: 2,
        max_integrations_per_frame: 1,
        ..StreamParams::default()
    };
    let mut s = streamer(&fake, 4, params);
    let keys: Vec<_> = (0..6).map(|x| key(0, x, 0, 0)).collect();
    let wanted = none(&keys);
    s.update(&wanted, DVec3::ZERO, DVec3::X);
    let stats = s.stats();
    assert_eq!((stats.in_flight, stats.queued), (2, 4));
    fake.set_open(true);
    let frames = pump(&mut s, &wanted, DVec3::ZERO, |s, _| {
        assert!(s.stats().in_flight <= 2);
        s.is_idle()
    });
    for events in &frames {
        assert!(
            events.len() <= 1,
            "más de una integración en un frame: {events:?}"
        );
    }
    let loaded: usize = frames.iter().map(Vec::len).sum();
    assert_eq!(loaded, 6);
    assert_eq!(s.stats().loaded, 6);
}

#[test]
fn unload_uses_hysteresis_and_rewanting_does_not_rebuild() {
    let fake = Fake::open();
    let params = StreamParams {
        unload_delay_frames: 3,
        ..StreamParams::default()
    };
    let mut s = streamer(&fake, 2, params);
    let a = key(0, 0, 0, 0);
    pump(&mut s, &none(&[a]), DVec3::ZERO, idle);
    assert!(matches!(s.drain_events().as_slice(), []));

    for _ in 0..2 {
        s.update(&[], DVec3::ZERO, DVec3::X);
        assert_eq!(s.drain_events(), Vec::new());
        assert_eq!(loaded_keys(&s), vec![a]);
    }
    // Vuelve a quererse dentro de la ventana: no se reconstruye y el contador se reinicia.
    s.update(&none(&[a]), DVec3::ZERO, DVec3::X);
    assert_eq!(fake.calls().len(), 1);
    for _ in 0..2 {
        s.update(&[], DVec3::ZERO, DVec3::X);
        assert_eq!(s.drain_events(), Vec::new());
    }
    s.update(&[], DVec3::ZERO, DVec3::X);
    assert_eq!(s.drain_events(), vec![StreamEvent::Unloaded(a)]);
    assert_eq!(loaded_keys(&s), Vec::new());
}

#[test]
fn refining_keeps_parent_until_all_children_are_ready() {
    let fake = Fake::closed();
    let parent = key(1, 0, 0, 0);
    fake.allow(parent);
    let mut s = streamer(&fake, 9, StreamParams::default());
    pump(&mut s, &none(&[parent]), DVec3::ZERO, idle);
    assert_eq!(loaded_keys(&s), vec![parent]);

    let children = parent.children().unwrap();
    let wanted = none(&children);
    for (i, child) in children.iter().enumerate() {
        fake.allow(*child);
        let frames = pump(&mut s, &wanted, DVec3::ZERO, |s, _| {
            assert_exact_cover(s, parent);
            if i < 7 {
                s.stats().ready == i + 1
            } else {
                s.is_idle()
            }
        });
        if i < 7 {
            assert_eq!(loaded_keys(&s), vec![parent]);
            assert!(frames.iter().all(Vec::is_empty));
        } else {
            // El padre sale en el mismo frame en que entran los 8 hijos.
            let last = frames.last().unwrap();
            assert_eq!(last.len(), 9);
            assert!(last.contains(&StreamEvent::Unloaded(parent)));
            let mut now: Vec<_> = loaded_keys(&s);
            now.sort();
            let mut expected = children.to_vec();
            expected.sort();
            assert_eq!(now, expected);
        }
    }
}

#[test]
fn coarsening_keeps_children_until_parent_is_ready() {
    let fake = Fake::closed();
    let parent = key(1, -1, 0, 0);
    let children = parent.children().unwrap();
    for c in children {
        fake.allow(c);
    }
    let mut s = streamer(&fake, 4, StreamParams::default());
    pump(&mut s, &none(&children), DVec3::ZERO, idle);
    assert_eq!(s.stats().loaded, 8);

    let wanted = none(&[parent]);
    for _ in 0..5 {
        s.update(&wanted, DVec3::ZERO, DVec3::X);
        assert_eq!(s.drain_events(), Vec::new());
        assert_exact_cover(&s, parent);
    }
    fake.allow(parent);
    let frames = pump(&mut s, &wanted, DVec3::ZERO, |s, _| {
        assert_exact_cover(s, parent);
        s.is_idle()
    });
    let last = frames.last().unwrap();
    assert_eq!(last.len(), 9);
    assert_eq!(loaded_keys(&s), vec![parent]);
}

#[test]
fn transition_change_rebuilds_without_unloading() {
    let fake = Fake::open();
    let mut s = streamer(&fake, 2, StreamParams::default());
    let k = key(0, 0, 0, 0);
    pump(&mut s, &none(&[k]), DVec3::ZERO, idle);
    let faces = TransitionFaces(TransitionFaces::POS_X | TransitionFaces::NEG_Y);
    let frames = pump(&mut s, &[(k, faces)], DVec3::ZERO, |s, _| {
        assert_eq!(loaded_keys(s), vec![k]);
        s.is_idle()
    });
    let events: Vec<_> = frames.into_iter().flatten().collect();
    assert_eq!(events.len(), 1);
    match &events[0] {
        StreamEvent::Loaded(key, mesh) => {
            assert_eq!(*key, k);
            assert_eq!(**mesh, Fake::mesh_for(k, faces));
        }
        StreamEvent::Unloaded(_) => panic!("no debe descargarse"),
    }
    assert_eq!(s.loaded().next(), Some((k, faces)));
    assert_eq!(fake.calls(), vec![(k, TransitionFaces::NONE), (k, faces)]);
}

#[test]
fn empty_and_failed_chunks() {
    let fake = Fake::open();
    let mut s = streamer(&fake, 2, StreamParams::default());
    let air = key(0, 0, 100, 0);
    let bad = key(0, 99, 0, 0);
    let good = key(0, 0, 0, 0);
    let wanted = none(&[air, bad, good]);
    let frames = pump(&mut s, &wanted, DVec3::ZERO, idle);
    let events: Vec<_> = frames.into_iter().flatten().collect();
    // Solo el chunk con superficie genera evento; el vacío cuenta como cargado.
    assert!(matches!(events.as_slice(), [StreamEvent::Loaded(k, _)] if *k == good));
    let stats = s.stats();
    assert_eq!((stats.loaded, stats.failed), (2, 1));
    // El fallo no se reintenta mientras se siga queriendo igual.
    for _ in 0..3 {
        s.update(&wanted, DVec3::ZERO, DVec3::X);
    }
    assert_eq!(fake.calls().iter().filter(|(k, _)| *k == bad).count(), 1);
    assert_eq!(s.stage(good), Some(Stage::Active));
    assert_eq!(s.stage(bad), None);
}

/// Escenario con refinado y engrosado: el conjunto final no depende de hilos ni presupuestos.
fn run_scenario(
    threads: usize,
    params: StreamParams,
) -> Vec<(ChunkKey, TransitionFaces, Option<TerrainMesh>)> {
    let fake = Fake::open();
    let mut s = streamer(&fake, threads, params);
    let coarse: Vec<_> = (-2..2)
        .flat_map(|x| (-1..1).map(move |z| key(1, x, 0, z)))
        .collect();
    // Fase 1: todo grueso.
    pump(&mut s, &none(&coarse), DVec3::ZERO, idle);
    // Fase 2: refina el padre que contiene la cámara, con transiciones en sus hijos.
    let refined_parent = key(1, 0, 0, 0);
    let mut phase2: Vec<_> = coarse
        .iter()
        .filter(|k| **k != refined_parent)
        .map(|k| (*k, TransitionFaces::NONE))
        .collect();
    for c in refined_parent.children().unwrap() {
        phase2.push((c, TransitionFaces(TransitionFaces::NEG_X)));
    }
    pump(&mut s, &phase2, DVec3::splat(8.0), idle);
    // Fase 3: se aleja; parte del conjunto sale y vuelve a engrosar.
    let phase3: Vec<_> = coarse
        .iter()
        .take(5)
        .map(|k| (*k, TransitionFaces::NONE))
        .collect();
    pump(&mut s, &phase3, DVec3::new(-40.0, 0.0, 0.0), |s, _| {
        s.is_idle() && s.stats().loaded == 5
    });
    s.loaded()
        .map(|(k, t)| (k, t, s.mesh(k).map(|m| (**m).clone())))
        .collect()
}

#[test]
fn final_set_is_deterministic() {
    let slow = StreamParams {
        max_in_flight: 1,
        max_integrations_per_frame: 1,
        unload_delay_frames: 2,
        ..StreamParams::default()
    };
    let fast = StreamParams {
        max_in_flight: 64,
        max_integrations_per_frame: 64,
        unload_delay_frames: 0,
        ..StreamParams::default()
    };
    let a = run_scenario(1, slow);
    let b = run_scenario(8, fast);
    assert_eq!(a.len(), 5);
    assert_eq!(a, b);
}

#[test]
fn clear_unloads_everything() {
    let fake = Fake::open();
    let mut s = streamer(&fake, 2, StreamParams::default());
    let keys = [key(0, 0, 0, 0), key(0, 1, 100, 0)];
    pump(&mut s, &none(&keys), DVec3::ZERO, idle);
    s.drain_events();
    s.clear();
    // Solo el que tenía malla emite `Unloaded`.
    assert_eq!(s.drain_events(), vec![StreamEvent::Unloaded(keys[0])]);
    assert_eq!(s.stats(), StreamStats::default());
}

#[test]
fn stages_are_ordered() {
    let mut stage = Stage::Density;
    let mut seen = vec![stage];
    while let Some(next) = stage.next() {
        assert!(next > stage);
        seen.push(next);
        stage = next;
    }
    assert_eq!(seen, Stage::ALL.to_vec());
    assert!(Stage::Mesh.in_build() && !Stage::Collision.in_build());
}

#[test]
fn invalidate_rebuilds_affected_chunks_without_unloading() {
    let fake = Fake::open();
    let mut s = streamer(&fake, 2, StreamParams::default());
    let a = key(0, 0, 0, 0);
    let b = key(0, 5, 0, 0);
    let wanted = none(&[a, b]);
    pump(&mut s, &wanted, DVec3::ZERO, |s, _| {
        s.stats().loaded == 2 && s.is_idle()
    });
    let calls_before = fake.calls().len();

    // Edición dentro de `a`: solo `a` se reconstruye y nunca se descarga mientras tanto.
    fake.set_open(false);
    s.invalidate(DVec3::splat(4.0), DVec3::splat(6.0));
    for _ in 0..5 {
        s.update(&wanted, DVec3::ZERO, DVec3::X);
        let events = s.drain_events();
        assert!(
            events
                .iter()
                .all(|e| !matches!(e, StreamEvent::Unloaded(_)))
        );
        assert!(
            s.mesh(a).is_some(),
            "la malla vieja sigue hasta tener la nueva"
        );
    }
    fake.set_open(true);
    let frames = pump(&mut s, &wanted, DVec3::ZERO, |s, _| s.is_idle());
    let reloaded: Vec<ChunkKey> = frames
        .iter()
        .flatten()
        .filter_map(|e| match e {
            StreamEvent::Loaded(k, _) => Some(*k),
            StreamEvent::Unloaded(_) => None,
        })
        .collect();
    assert_eq!(reloaded, vec![a]);
    let rebuilt: Vec<ChunkKey> = fake.calls()[calls_before..].iter().map(|c| c.0).collect();
    assert!(rebuilt.iter().all(|k| *k == a), "{rebuilt:?}");
    assert_eq!(s.stats().loaded, 2);
}

#[test]
fn replace_pipeline_keeps_loaded_chunks() {
    let fake = Fake::open();
    let mut s = streamer(&fake, 1, StreamParams::default());
    let a = key(0, 0, 0, 0);
    let wanted = none(&[a]);
    pump(&mut s, &wanted, DVec3::ZERO, |s, _| {
        s.stats().loaded == 1 && s.is_idle()
    });
    let other = Fake::open();
    s.replace_pipeline(Arc::clone(&other) as Arc<dyn ChunkPipeline>);
    s.update(&wanted, DVec3::ZERO, DVec3::X);
    assert_eq!(s.drain_events().len(), 0);
    assert!(s.mesh(a).is_some());
    assert!(
        other.calls().is_empty(),
        "sin invalidar no se reconstruye nada"
    );
}
