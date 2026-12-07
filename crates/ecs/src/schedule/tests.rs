use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]
struct A(u64);
#[derive(Debug, Clone, Copy, PartialEq)]
struct B(u64);
#[derive(Debug, Clone, Copy, PartialEq)]
struct C(u64);
#[derive(Debug, Default)]
struct Log(Vec<&'static str>);

#[allow(clippy::unnecessary_wraps)]
fn noop(_: &mut SystemContext<'_>) -> Result<(), EcsError> {
    Ok(())
}

#[test]
fn phases_run_in_order() {
    let mut world = World::new();
    world.insert_resource(Log::default());
    let mut schedule = Schedule::new();
    for (phase, label) in [
        (Phase::Render, "render"),
        (Phase::PostUpdate, "post"),
        (Phase::Update, "update"),
        (Phase::PreUpdate, "pre"),
    ] {
        schedule.add_system(
            phase,
            system(label, move |ctx| {
                ctx.resource_mut::<Log>()?.0.push(label);
                Ok(())
            })
            .writes_resource::<Log>(),
        );
    }
    assert_eq!(schedule.system_count(), 4);
    assert_eq!(schedule.run(&mut world), Ok(()));
    assert_eq!(
        world.resource::<Log>().map(|l| l.0.clone()),
        Some(vec!["pre", "update", "post", "render"])
    );
}

#[test]
fn batching_by_conflicts_in_insertion_order() {
    let mut schedule = Schedule::new();
    schedule
        .add_system(Phase::Update, system("w_a", noop).writes::<A>())
        .add_system(Phase::Update, system("w_b", noop).writes::<B>())
        .add_system(Phase::Update, system("r_c", noop).reads::<C>())
        .add_system(Phase::Update, system("r_a", noop).reads::<A>())
        .add_system(Phase::Update, system("r_c2", noop).reads::<C>())
        .add_exclusive_system(Phase::Update, "excl", |_| Ok(()))
        .add_system(Phase::Update, system("r_a2", noop).reads::<A>())
        .add_system(
            Phase::Update,
            system("res_w", noop).writes_resource::<Log>(),
        )
        .add_system(Phase::Update, system("res_r", noop).reads_resource::<Log>());
    let batches = schedule.batches(Phase::Update);
    let expected: Vec<Vec<&str>> = vec![
        vec!["w_a", "w_b", "r_c"],
        vec!["r_a", "r_c2"],
        vec!["excl"],
        vec!["r_a2", "res_w"],
        vec!["res_r"],
    ];
    assert_eq!(batches, expected);
    assert_eq!(schedule.batches(Phase::Render), Vec::<Vec<String>>::new());
}

#[test]
fn non_conflicting_systems_run_concurrently() {
    let parallelism = std::thread::available_parallelism().map_or(1, usize::from);
    if parallelism < 2 || rayon::current_num_threads() < 2 {
        return; // Sin hilos suficientes no se puede observar la concurrencia.
    }
    let arrived = Arc::new(AtomicUsize::new(0));
    let met = Arc::new([AtomicBool::new(false), AtomicBool::new(false)]);
    let mut world = World::new();
    world.spawn((A(0), B(0)));
    let mut schedule = Schedule::new();
    for i in 0..2 {
        let arrived = arrived.clone();
        let met = met.clone();
        let sys = system(format!("s{i}"), move |ctx| {
            // Cada sistema toma su columna y espera a que el otro llegue.
            let _a;
            let _b;
            if i == 0 {
                _a = ctx.query::<&mut A>()?;
            } else {
                _b = ctx.query::<&mut B>()?;
            }
            arrived.fetch_add(1, Ordering::SeqCst);
            let start = Instant::now();
            while arrived.load(Ordering::SeqCst) < 2 && start.elapsed() < Duration::from_secs(5) {
                std::hint::spin_loop();
            }
            met[i].store(arrived.load(Ordering::SeqCst) >= 2, Ordering::SeqCst);
            Ok(())
        });
        let sys = if i == 0 {
            sys.writes::<A>()
        } else {
            sys.writes::<B>()
        };
        schedule.add_system(Phase::Update, sys);
    }
    assert_eq!(schedule.batches(Phase::Update).len(), 1);
    assert_eq!(schedule.run(&mut world), Ok(()));
    assert!(met[0].load(Ordering::SeqCst) && met[1].load(Ordering::SeqCst));
}

#[test]
fn conflicting_systems_are_serialized_in_order() {
    let inside = Arc::new(AtomicUsize::new(0));
    let overlap = Arc::new(AtomicBool::new(false));
    let mut world = World::new();
    for i in 0..100 {
        world.spawn((A(i),));
    }
    let mut schedule = Schedule::new();
    let make = |name: &'static str, op: fn(u64) -> u64| {
        let inside = inside.clone();
        let overlap = overlap.clone();
        system(name, move |ctx| {
            if inside.fetch_add(1, Ordering::SeqCst) != 0 {
                overlap.store(true, Ordering::SeqCst);
            }
            for a in ctx.query::<&mut A>()?.iter() {
                a.0 = op(a.0);
            }
            std::thread::sleep(Duration::from_millis(5));
            inside.fetch_sub(1, Ordering::SeqCst);
            Ok(())
        })
        .writes::<A>()
    };
    schedule.add_system(Phase::Update, make("double", |x| x * 2));
    schedule.add_system(Phase::Update, make("inc", |x| x + 1));
    assert_eq!(schedule.batches(Phase::Update).len(), 2);
    assert_eq!(schedule.run(&mut world), Ok(()));
    assert!(!overlap.load(Ordering::SeqCst));
    let mut values: Vec<u64> = world.query::<&A>().unwrap().iter().map(|a| a.0).collect();
    values.sort_unstable();
    assert_eq!(values, (0..100).map(|i| i * 2 + 1).collect::<Vec<_>>());
}

#[test]
fn undeclared_access_is_an_error() {
    let mut world = World::new();
    world.spawn((A(1),));
    world.insert_resource(Log::default());
    let mut schedule = Schedule::new();
    schedule.add_system(
        Phase::Update,
        system("sneaky", |ctx| {
            // Declaró lectura, pide escritura.
            for a in ctx.query::<&mut A>()?.iter() {
                a.0 = 99;
            }
            Ok(())
        })
        .reads::<A>(),
    );
    schedule.add_system(
        Phase::Update,
        system("res", |ctx| {
            ctx.resource_mut::<Log>()?.0.push("x");
            Ok(())
        })
        .reads_resource::<Log>(),
    );
    let err = schedule.run(&mut world);
    assert!(matches!(
        err,
        Err(EcsError::System { ref system, ref source })
            if system == "sneaky" && matches!(**source, EcsError::UndeclaredAccess { .. })
    ));
    assert_eq!(world.query::<&A>().unwrap().iter().next(), Some(&A(1)));
    assert!(world.resource::<Log>().is_some_and(|l| l.0.is_empty()));
}

#[test]
fn context_get_and_borrow_conflicts() {
    let mut world = World::new();
    let e = world.spawn((A(1), B(2)));
    let mut schedule = Schedule::new();
    schedule.add_system(
        Phase::Update,
        system("get", move |ctx| {
            let b = *ctx.get::<B>(e)?;
            {
                let mut a = ctx.get_mut::<A>(e)?;
                a.0 += b.0;
                // Préstamo dinámico: no se puede tomar otra vez mientras `a` vive.
                assert!(matches!(
                    ctx.get::<A>(e).err(),
                    Some(EcsError::BorrowConflict(_))
                ));
            }
            assert!(matches!(
                ctx.get::<C>(e).err(),
                Some(EcsError::UndeclaredAccess { .. })
            ));
            Ok(())
        })
        .writes::<A>()
        .reads::<B>(),
    );
    assert_eq!(schedule.run(&mut world), Ok(()));
    assert_eq!(world.get::<A>(e), Some(&A(3)));
}

#[test]
fn commands_applied_at_end_of_phase() {
    let mut world = World::new();
    let seen = Arc::new(AtomicUsize::new(usize::MAX));
    let seen_update = Arc::new(AtomicUsize::new(usize::MAX));
    let mut schedule = Schedule::new();
    schedule.add_system(
        Phase::PreUpdate,
        system("spawner", |ctx| {
            ctx.commands().spawn((A(1),));
            ctx.commands().spawn((A(2),));
            Ok(())
        }),
    );
    let s = seen.clone();
    schedule.add_system(
        Phase::PreUpdate,
        system("same_phase", move |ctx| {
            s.store(ctx.entity_count(), Ordering::SeqCst);
            Ok(())
        }),
    );
    let s = seen_update.clone();
    schedule.add_system(
        Phase::Update,
        system("next_phase", move |ctx| {
            s.store(ctx.query::<&A>()?.len(), Ordering::SeqCst);
            Ok(())
        })
        .reads::<A>(),
    );
    assert_eq!(schedule.run(&mut world), Ok(()));
    assert_eq!(seen.load(Ordering::SeqCst), 0);
    assert_eq!(seen_update.load(Ordering::SeqCst), 2);
    assert_eq!(world.entity_count(), 2);
}

fn simulate(parallel: bool) -> Vec<(u64, u64, u64)> {
    let mut world = World::new();
    world.insert_resource(Log::default());
    for i in 0..500 {
        world.spawn((A(i), B(i * 3), C(0)));
    }
    let mut schedule = Schedule::new();
    schedule.set_parallel(parallel);
    schedule
        .add_system(
            Phase::Update,
            system("a", |ctx| {
                for a in ctx.query::<&mut A>()?.iter() {
                    a.0 = a.0.wrapping_mul(31).wrapping_add(7);
                }
                Ok(())
            })
            .writes::<A>(),
        )
        .add_system(
            Phase::Update,
            system("b", |ctx| {
                for b in ctx.query::<&mut B>()?.iter() {
                    b.0 = b.0.rotate_left(3) ^ 0x55;
                }
                Ok(())
            })
            .writes::<B>(),
        )
        .add_system(
            Phase::Update,
            system("c_from_ab", |ctx| {
                for (a, b, c) in ctx.query::<(&A, &B, &mut C)>()?.iter() {
                    c.0 = c.0.wrapping_add(a.0 ^ b.0);
                }
                ctx.resource_mut::<Log>()?.0.push("c");
                Ok(())
            })
            .reads::<A>()
            .reads::<B>()
            .writes::<C>()
            .writes_resource::<Log>(),
        )
        .add_system(
            Phase::PostUpdate,
            system("spawn_some", |ctx| {
                let n = ctx.entity_count() as u64;
                if n.is_multiple_of(2) {
                    ctx.commands().spawn((A(n), B(n), C(n)));
                }
                Ok(())
            }),
        );
    for _ in 0..20 {
        assert_eq!(schedule.run(&mut world), Ok(()));
    }
    let entities: Vec<Entity> = world.entities().collect();
    entities
        .iter()
        .filter_map(|e| {
            Some((
                world.get::<A>(*e)?.0,
                world.get::<B>(*e)?.0,
                world.get::<C>(*e)?.0,
            ))
        })
        .collect()
}

#[test]
fn parallel_results_are_deterministic() {
    let reference = simulate(false);
    assert_eq!(reference.len(), 501);
    for _ in 0..5 {
        assert_eq!(simulate(true), reference);
    }
}

#[test]
fn exclusive_system_gets_world() {
    let mut world = World::new();
    let mut schedule = Schedule::new();
    schedule.add_exclusive_system(Phase::PreUpdate, "spawn", |world| {
        world.spawn((A(5),));
        Ok(())
    });
    schedule.add_exclusive_system(Phase::Update, "fail", |_| Err(EcsError::Storage("prueba")));
    let result = schedule.run(&mut world);
    assert!(matches!(result, Err(EcsError::System { ref system, .. }) if system == "fail"));
    assert_eq!(world.entity_count(), 1);
}
