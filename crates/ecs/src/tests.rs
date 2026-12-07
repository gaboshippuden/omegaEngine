//! Tests del crate: `World`, queries, recursos, `Commands` y reflexión.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{Commands, EcsError, Entity, Name, With, Without, World};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Pos(f32, f32);
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Vel(f32, f32);
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Tag;
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Label(String);

#[derive(Debug)]
struct Tracked(Arc<AtomicUsize>);
impl Drop for Tracked {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn spawn_get_despawn() {
    let mut world = World::new();
    let a = world.spawn((Pos(1.0, 2.0), Vel(0.5, 0.0)));
    let b = world.spawn((Pos(3.0, 4.0),));
    let empty = world.spawn_empty();
    assert_eq!(world.entity_count(), 3);
    assert_eq!(world.get::<Pos>(a), Some(&Pos(1.0, 2.0)));
    assert_eq!(world.get::<Vel>(b), None);
    assert!(world.is_alive(empty));
    if let Some(p) = world.get_mut::<Pos>(b) {
        p.0 = 10.0;
    }
    assert_eq!(world.get::<Pos>(b), Some(&Pos(10.0, 4.0)));
    assert!(world.despawn(a));
    assert!(!world.despawn(a));
    assert!(!world.is_alive(a));
    assert_eq!(world.get::<Pos>(a), None);
    assert_eq!(world.entity_count(), 2);
    // `b` sigue intacta tras el swap-remove en su arquetipo.
    assert_eq!(world.get::<Pos>(b), Some(&Pos(10.0, 4.0)));
}

#[test]
fn stale_entity_after_reuse() {
    let mut world = World::new();
    let a = world.spawn((Pos(1.0, 0.0),));
    assert!(world.despawn(a));
    let b = world.spawn((Pos(2.0, 0.0),));
    assert_eq!(a.index(), b.index());
    assert_ne!(a.generation(), b.generation());
    assert_eq!(world.get::<Pos>(a), None);
    assert_eq!(
        world.insert(a, Vel(0.0, 0.0)),
        Err(EcsError::NoSuchEntity(a))
    );
    assert_eq!(world.remove::<Pos>(a), None);
}

#[test]
fn entities_in_index_order() {
    let mut world = World::new();
    let es: Vec<Entity> = (0..5).map(|i| world.spawn((Pos(i as f32, 0.0),))).collect();
    assert!(world.despawn(es[1]));
    assert!(world.despawn(es[3]));
    // Lista libre LIFO: se reutiliza primero el último índice liberado.
    let reused = world.spawn_empty();
    assert_eq!(reused.index(), 3);
    let listed: Vec<Entity> = world.entities().collect();
    assert_eq!(listed, vec![es[0], es[2], reused, es[4]]);
}

#[test]
fn insert_remove_move_between_archetypes() {
    let mut world = World::new();
    let a = world.spawn((Pos(1.0, 1.0),));
    let b = world.spawn((Pos(2.0, 2.0),));
    let c = world.spawn((Pos(3.0, 3.0),));
    assert_eq!(world.insert(a, Vel(9.0, 9.0)), Ok(()));
    assert_eq!(world.get::<Vel>(a), Some(&Vel(9.0, 9.0)));
    assert_eq!(world.get::<Pos>(a), Some(&Pos(1.0, 1.0)));
    // `c` pasó a ocupar la fila de `a` en el arquetipo viejo.
    assert_eq!(world.get::<Pos>(c), Some(&Pos(3.0, 3.0)));
    assert_eq!(world.get::<Pos>(b), Some(&Pos(2.0, 2.0)));
    // Reemplazo en sitio.
    assert_eq!(world.insert(a, Vel(1.0, 1.0)), Ok(()));
    assert_eq!(world.get::<Vel>(a), Some(&Vel(1.0, 1.0)));
    // Quitar.
    assert_eq!(world.remove::<Pos>(a), Some(Pos(1.0, 1.0)));
    assert_eq!(world.get::<Pos>(a), None);
    assert_eq!(world.get::<Vel>(a), Some(&Vel(1.0, 1.0)));
    assert_eq!(world.remove::<Pos>(a), None);
    assert_eq!(world.remove::<Vel>(a), Some(Vel(1.0, 1.0)));
    assert!(world.is_alive(a));
    assert!(!world.has::<Vel>(a));
    // Insertar en entidad vacía.
    let e = world.spawn_empty();
    assert_eq!(world.insert(e, Tag), Ok(()));
    assert!(world.has::<Tag>(e));
}

#[test]
fn components_dropped_exactly_once() {
    let drops = Arc::new(AtomicUsize::new(0));
    {
        let mut world = World::new();
        let a = world.spawn((Tracked(drops.clone()), Pos(0.0, 0.0)));
        let b = world.spawn((Tracked(drops.clone()),));
        let _c = world.spawn((Tracked(drops.clone()), Tag));
        // Mover entre arquetipos no destruye.
        assert_eq!(world.insert(a, Vel(0.0, 0.0)), Ok(()));
        assert_eq!(world.remove::<Pos>(a), Some(Pos(0.0, 0.0)));
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        // Reemplazar destruye el viejo.
        assert_eq!(world.insert(b, Tracked(drops.clone())), Ok(()));
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        // Quitar devuelve el valor sin destruirlo.
        let taken = world.remove::<Tracked>(b);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        drop(taken);
        assert_eq!(drops.load(Ordering::SeqCst), 2);
        // Despawn destruye.
        assert!(world.despawn(a));
        assert_eq!(drops.load(Ordering::SeqCst), 3);
    }
    // Drop del mundo destruye el resto (`_c`).
    assert_eq!(drops.load(Ordering::SeqCst), 4);
}

#[test]
fn duplicate_types_in_bundle_last_wins() {
    let mut world = World::new();
    let e = world.spawn((Pos(1.0, 0.0), Pos(2.0, 0.0), Tag));
    assert_eq!(world.get::<Pos>(e), Some(&Pos(2.0, 0.0)));
    assert!(world.has::<Tag>(e));
}

#[test]
fn queries_and_filters() {
    let mut world = World::new();
    let a = world.spawn((Pos(0.0, 0.0), Vel(1.0, 0.0)));
    let b = world.spawn((Pos(0.0, 0.0), Vel(0.0, 1.0), Tag));
    let c = world.spawn((Pos(5.0, 5.0),));
    let _d = world.spawn((Vel(9.0, 9.0),));

    {
        let mut q = world.query::<(&mut Pos, &Vel)>().unwrap();
        assert_eq!(q.len(), 2);
        for (p, v) in q.iter() {
            p.0 += v.0;
            p.1 += v.1;
        }
    }
    assert_eq!(world.get::<Pos>(a), Some(&Pos(1.0, 0.0)));
    assert_eq!(world.get::<Pos>(b), Some(&Pos(0.0, 1.0)));

    let mut with: Vec<Entity> = world
        .query_filtered::<Entity, With<Tag>>()
        .unwrap()
        .iter()
        .collect();
    with.sort();
    assert_eq!(with, vec![b]);

    let mut without: Vec<Entity> = world
        .query_filtered::<Entity, (With<Pos>, Without<Tag>)>()
        .unwrap()
        .iter()
        .collect();
    without.sort();
    assert_eq!(without, vec![a, c]);

    let mut opt: Vec<(Entity, Option<Vel>)> = world
        .query::<(Entity, &Pos, Option<&Vel>)>()
        .unwrap()
        .iter()
        .map(|(e, _, v)| (e, v.copied()))
        .collect();
    opt.sort_by_key(|(e, _)| *e);
    assert_eq!(
        opt,
        vec![
            (a, Some(Vel(1.0, 0.0))),
            (b, Some(Vel(0.0, 1.0))),
            (c, None)
        ]
    );

    let mut q = world.query::<(&Pos, Option<&mut Vel>)>().unwrap();
    assert!(matches!(q.get(c), Some((Pos(..), None))));
    if let Some((_, Some(v))) = q.get(a) {
        v.0 = 7.0;
    }
    drop(q);
    assert_eq!(world.get::<Vel>(a), Some(&Vel(7.0, 0.0)));
}

#[test]
fn query_aliasing_rejected() {
    let mut world = World::new();
    world.spawn((Pos(0.0, 0.0),));
    assert!(matches!(
        world.query::<(&mut Pos, &Pos)>().err(),
        Some(EcsError::AliasedAccess(_))
    ));
    assert!(matches!(
        world.query::<(&mut Pos, &mut Pos)>().err(),
        Some(EcsError::AliasedAccess(_))
    ));
    assert!(matches!(
        world.query::<(&Pos, Option<&mut Pos>)>().err(),
        Some(EcsError::AliasedAccess(_))
    ));
    // Dos lecturas sí.
    assert!(world.query::<(&Pos, &Pos)>().is_ok());
}

#[test]
fn query_iteration_order_is_deterministic() {
    fn build() -> Vec<u32> {
        let mut world = World::new();
        let mut ids = Vec::new();
        for i in 0..50_u32 {
            let e = if i % 3 == 0 {
                world.spawn((Pos(i as f32, 0.0), Tag))
            } else {
                world.spawn((Pos(i as f32, 0.0),))
            };
            ids.push(e);
        }
        for (i, e) in ids.iter().enumerate() {
            if i % 7 == 0 {
                world.despawn(*e);
            } else if i % 5 == 0 {
                world.insert(*e, Vel(0.0, 0.0)).unwrap();
            }
        }
        world
            .query::<&Pos>()
            .unwrap()
            .iter()
            .map(|p| p.0 as u32)
            .collect()
    }
    let first = build();
    assert_eq!(first.len(), 50 - 8);
    for _ in 0..5 {
        assert_eq!(build(), first);
    }
}

#[test]
fn resources() {
    let mut world = World::new();
    assert!(world.resource::<u32>().is_none());
    world.insert_resource(5_u32);
    world.insert_resource(String::from("x"));
    assert_eq!(world.resource::<u32>(), Some(&5));
    if let Some(r) = world.resource_mut::<u32>() {
        *r += 1;
    }
    assert_eq!(world.resource::<u32>(), Some(&6));
    world.insert_resource(1_u32);
    assert_eq!(world.resource::<u32>(), Some(&1));
    assert!(world.contains_resource::<String>());
    assert_eq!(world.remove_resource::<u32>(), Some(1));
    assert_eq!(world.remove_resource::<u32>(), None);
    assert_eq!(world.resource::<String>().map(String::as_str), Some("x"));
}

#[test]
fn events_as_resource() {
    let mut world = World::new();
    world.send_event(1_u8);
    world.send_event(2_u8);
    world.update_events::<u8>();
    world.send_event(3_u8);
    let seen: Vec<u8> = world
        .resource::<crate::Events<u8>>()
        .map_or_else(Vec::new, |e| e.iter().copied().collect());
    assert_eq!(seen, vec![1, 2, 3]);
    world.update_events::<u8>();
    world.update_events::<u8>();
    assert!(
        world
            .resource::<crate::Events<u8>>()
            .is_some_and(crate::Events::is_empty)
    );
}

#[test]
fn commands_are_deferred_and_ordered() {
    let mut world = World::new();
    let a = world.spawn((Pos(0.0, 0.0),));
    let b = world.spawn((Pos(1.0, 0.0),));
    let mut commands = Commands::new();
    commands.insert(a, Vel(1.0, 1.0));
    commands.remove::<Pos>(b);
    commands.spawn((Label("nuevo".into()),));
    commands.spawn_then((Tag,), |world, e| {
        world.insert(e, Label("then".into())).ok();
    });
    commands.insert_resource(42_u64);
    commands.send_event("ev");
    commands.despawn(a);
    assert_eq!(commands.len(), 7);
    // Nada aplicado aún.
    assert!(!world.has::<Vel>(a));
    assert_eq!(commands.apply(&mut world), Ok(()));
    assert!(commands.is_empty());
    assert!(!world.is_alive(a));
    assert!(world.is_alive(b) && !world.has::<Pos>(b));
    let mut labels: Vec<String> = world
        .query::<&Label>()
        .unwrap()
        .iter()
        .map(|l| l.0.clone())
        .collect();
    labels.sort();
    assert_eq!(labels, vec!["nuevo".to_owned(), "then".to_owned()]);
    assert_eq!(world.resource::<u64>(), Some(&42));
    assert!(world.resource::<crate::Events<&str>>().is_some());

    // Errores: se aplica todo y se devuelve el primero.
    commands.despawn(a);
    commands.insert(b, Tag);
    assert_eq!(commands.apply(&mut world), Err(EcsError::NoSuchEntity(a)));
    assert!(world.has::<Tag>(b));
}

// --- reflexión ---

mod reflected {
    use std::any::Any;

    use omega_reflect::{
        FieldInfo, FieldMeta, RangeMeta, Reflect, ReflectError, ReflectMut, ReflectRef, Struct,
        StructInfo, TypeInfo, TypeKind, Typed, apply_struct,
    };

    /// Componente de prueba con `Reflect` manual.
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Health {
        pub current: f32,
        pub max: f32,
    }

    static FIELDS: [FieldInfo; 2] = [
        FieldInfo {
            name: "current",
            type_name: "f32",
            meta: FieldMeta {
                range: Some(RangeMeta {
                    min: 0.0,
                    max: 1000.0,
                }),
                ..FieldMeta::DEFAULT
            },
        },
        FieldInfo {
            name: "max",
            type_name: "f32",
            meta: FieldMeta::DEFAULT,
        },
    ];

    static INFO: TypeInfo = TypeInfo {
        type_name: "omega_ecs::tests::Health",
        short_name: "Health",
        kind: TypeKind::Struct(StructInfo { fields: &FIELDS }),
    };

    impl Typed for Health {
        fn static_info() -> &'static TypeInfo {
            &INFO
        }
    }

    impl Reflect for Health {
        fn type_info(&self) -> &'static TypeInfo {
            &INFO
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn as_any_mut(&mut self) -> &mut dyn Any {
            self
        }
        fn as_reflect(&self) -> &dyn Reflect {
            self
        }
        fn as_reflect_mut(&mut self) -> &mut dyn Reflect {
            self
        }
        fn reflect_ref(&self) -> ReflectRef<'_> {
            ReflectRef::Struct(self)
        }
        fn reflect_mut(&mut self) -> ReflectMut<'_> {
            ReflectMut::Struct(self)
        }
        fn clone_value(&self) -> Box<dyn Reflect> {
            Box::new(self.clone())
        }
        fn apply(&mut self, value: &dyn Reflect) -> Result<(), ReflectError> {
            apply_struct(self, value)
        }
    }

    impl Struct for Health {
        fn field_count(&self) -> usize {
            2
        }
        fn field_at(&self, index: usize) -> Option<&dyn Reflect> {
            match index {
                0 => Some(&self.current),
                1 => Some(&self.max),
                _ => None,
            }
        }
        fn field_at_mut(&mut self, index: usize) -> Option<&mut dyn Reflect> {
            match index {
                0 => Some(&mut self.current),
                1 => Some(&mut self.max),
                _ => None,
            }
        }
    }
}

use reflected::Health;

#[test]
fn reflect_bridge_edit_remove_reinsert() {
    let mut world = World::new();
    world.register_reflect::<Health>();
    world.register_reflect::<Name>();
    assert_eq!(world.type_registry().len(), 2);
    assert!(world.type_registry().get("omega_ecs::Name").is_some());

    let e = world.spawn((
        Health {
            current: 50.0,
            max: 100.0,
        },
        Name::new("jugador"),
        Pos(0.0, 0.0),
    ));

    // Ordenados por type_name; `Pos` no está registrado.
    let names: Vec<&str> = world
        .reflect_components(e)
        .iter()
        .map(|i| i.type_name)
        .collect();
    assert_eq!(names, vec!["omega_ecs::Name", "omega_ecs::tests::Health"]);

    // Lectura.
    let read = world
        .reflect_component(e, "omega_ecs::tests::Health")
        .and_then(|r| r.field("current"))
        .and_then(|f| f.downcast_ref::<f32>().copied());
    assert_eq!(read, Some(50.0));

    // Edición vía `apply` (como haría el undo).
    let target = Health {
        current: 75.0,
        max: 100.0,
    };
    let applied = world
        .reflect_component_mut(e, "omega_ecs::tests::Health")
        .map(|r| r.apply(&target));
    assert_eq!(applied, Some(Ok(())));
    assert_eq!(world.get::<Health>(e), Some(&target));

    // Edición de un campo.
    if let Some(name) = world
        .reflect_component_mut(e, "omega_ecs::Name")
        .and_then(|r| r.field_mut("value"))
        .and_then(|f| f.downcast_mut::<String>())
    {
        name.push_str("_1");
    }
    assert_eq!(world.get::<Name>(e).map(Name::as_str), Some("jugador_1"));

    // Quitar y reinsertar (undo de "quitar componente").
    let removed = world.remove_reflect(e, "omega_ecs::tests::Health");
    assert!(removed.is_some());
    assert!(!world.has::<Health>(e));
    assert_eq!(world.reflect_components(e).len(), 1);
    if let Some(value) = removed {
        assert_eq!(world.insert_reflect(e, value), Ok(()));
    }
    assert_eq!(world.get::<Health>(e), Some(&target));
    assert_eq!(world.get::<Pos>(e), Some(&Pos(0.0, 0.0)));

    // Errores.
    assert!(world.reflect_component(e, "no::Existe").is_none());
    assert_eq!(
        world.insert_reflect(e, Box::new(5_i32)),
        Err(EcsError::NotRegistered("i32".into()))
    );
    let dead = world.spawn_empty();
    world.despawn(dead);
    assert_eq!(
        world.insert_reflect(dead, Box::new(Name::new("x"))),
        Err(EcsError::NoSuchEntity(dead))
    );
    assert!(world.remove_reflect(dead, "omega_ecs::Name").is_none());
    assert!(world.reflect_components(dead).is_empty());
}

#[test]
#[ignore = "benchmark manual: cargo test -p omega_ecs --release -- --ignored --nocapture"]
fn bench_spawn_and_iterate() {
    use std::time::Instant;
    const N: usize = 1_000_000;
    let mut world = World::new();
    let t = Instant::now();
    for i in 0..N {
        world.spawn((Pos(i as f32, 0.0), Vel(1.0, 1.0)));
    }
    let spawn = t.elapsed();
    let t = Instant::now();
    for (p, v) in world.query::<(&mut Pos, &Vel)>().unwrap().iter() {
        p.0 += v.0;
        p.1 += v.1;
    }
    let iterate = t.elapsed();
    let t = Instant::now();
    let es: Vec<Entity> = world.entities().collect();
    for e in es.iter().step_by(2) {
        world.insert(*e, Tag).unwrap();
    }
    let moves = t.elapsed();
    println!(
        "spawn {N}: {spawn:?}, iterar: {iterate:?}, mover {}: {moves:?}",
        N / 2
    );
}
