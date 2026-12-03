//! The entity hierarchy, world transforms, dynamic deltas and the
//! component registry (docs/design/scenes.md S6, S10, S11).

use enso_asset::Transform;
use enso_block::{Block, In, Io, Nothing, Out, Phased, Ports, Workstream};
use enso_ecs::{
    Children, Component, ComponentError, ComponentRegistry, DatabaseDelta, DynamicDelta, Ecs, EcsParallel, Entity,
    Name, Parent, Query, Spawn, Store, Without, World, WorldTransform, propagate_transforms,
};
use glam::Vec3;

fn children(world: &World, e: Entity) -> Vec<Entity> {
    world.get::<Children>(e).map(|c| c.iter().collect()).unwrap_or_default()
}

fn at(x: f32) -> Transform {
    Transform::from_translation(Vec3::new(x, 0.0, 0.0))
}

fn world_x(world: &World, e: Entity) -> Option<f32> {
    world.get::<WorldTransform>(e).map(|w| w.matrix().w_axis.x)
}

// ---- the hierarchy ------------------------------------------------------------------

#[test]
fn the_world_keeps_children_in_step_with_parents() {
    let mut world = World::new();
    let [a, b, c] = [world.spawn(), world.spawn(), world.spawn()];
    assert!(world.insert(b, Parent::new(a)));
    assert!(world.insert(c, Parent::new(a)));
    assert_eq!(children(&world, a), [b, c], "in the order they got their parent");

    // Moving c under b.
    assert!(world.insert(c, Parent::new(b)));
    assert_eq!(children(&world, a), [b]);
    assert_eq!(children(&world, b), [c]);

    // Removing the parent makes a root; an empty Children goes away.
    assert_eq!(world.remove::<Parent>(c), Some(Parent::new(b)));
    assert!(world.get::<Children>(b).is_none());
}

#[test]
fn cycles_missing_parents_and_hand_made_children_are_refused() {
    let mut world = World::new();
    let [a, b, c] = [world.spawn(), world.spawn(), world.spawn()];
    world.insert(b, Parent::new(a));
    world.insert(c, Parent::new(b));
    assert!(!world.insert(a, Parent::new(c)), "a under its own grandchild");
    assert!(!world.insert(a, Parent::new(a)), "a under itself");
    assert!(world.get::<Parent>(a).is_none());

    let gone = world.spawn();
    world.despawn(gone);
    assert!(!world.insert(a, Parent::new(gone)));

    assert!(!world.insert(c, Children::default()), "the world keeps Children");
    assert!(world.remove::<Children>(a).is_none());
    assert_eq!(children(&world, a), [b]);
}

#[test]
fn despawning_takes_the_descendants() {
    let mut world = World::new();
    let [root, a, b, a1, other] = [world.spawn(), world.spawn(), world.spawn(), world.spawn(), world.spawn()];
    world.insert(a, Parent::new(root));
    world.insert(b, Parent::new(root));
    world.insert(a1, Parent::new(a));

    assert!(world.despawn(a));
    assert!(!world.contains(a1), "a's child went with it");
    assert_eq!(children(&world, root), [b], "and root no longer lists a");

    assert!(world.despawn(root));
    assert!(!world.contains(b));
    assert_eq!(world.len(), 1);
    assert!(world.contains(other));
}

/// Spawns a parent and a child in one step, the child's `Parent` naming
/// the parent's placeholder.
#[derive(Ports, Default)]
struct SpawnFamily {
    #[output]
    spawn: Out<Spawn>,
    #[output]
    parents: Out<Store<Parent>>,
    #[output]
    names: Out<Store<Name>>,
    done: bool,
}

impl Block for SpawnFamily {
    fn process(&mut self, io: &Io) {
        if std::mem::replace(&mut self.done, true) {
            return;
        }
        let mut spawn = io.write(self.spawn);
        let (parent, child) = (spawn.spawn(), spawn.spawn());
        io.write(self.parents).set(child, Parent::new(parent));
        let mut names = io.write(self.names);
        names.set(parent, Name::new("parent"));
        names.set(child, Name::new("child"));
    }
}

#[test]
fn a_parent_spawned_the_same_step_resolves() {
    let ecs = Ecs::new();
    let mut ws = Workstream::build(enso_ecs::phased(&ecs, Nothing, SpawnFamily::default(), Nothing)).unwrap();
    ws.step();
    let world = ecs.world();
    assert_eq!(world.dropped(), 0);
    let named = |name: &str| world.storage::<Name>().unwrap().iter().find(|(_, n)| n.as_str() == name).unwrap().0;
    let (parent, child) = (named("parent"), named("child"));
    assert_eq!(world.get::<Parent>(child), Some(&Parent::new(parent)));
    assert_eq!(children(&world, parent), [child]);
}

#[test]
fn a_delta_carries_the_hierarchy_to_another_world() {
    type Tree = (Parent, Transform);
    let mut sender = World::new();
    let [a, b] = [sender.spawn(), sender.spawn()];
    sender.insert(a, at(1.0));
    sender.insert(b, Parent::new(a));
    let mut delta = DatabaseDelta::<Tree>::new();
    sender.collect(&mut delta);

    let mut receiver = World::new();
    receiver.spawn(); // so the receiver's entities aren't numbered as the sender's
    receiver.apply_delta(&mut delta);
    let (la, lb) = (receiver.mirrored::<Tree>(a).unwrap(), receiver.mirrored::<Tree>(b).unwrap());
    assert_ne!(la, a);
    assert_eq!(receiver.get::<Parent>(lb), Some(&Parent::new(la)), "the parent, mapped");
    assert_eq!(children(&receiver, la), [lb], "and Children rebuilt");
}

// ---- world transforms ---------------------------------------------------------------

#[test]
fn world_transforms_compose_down_the_hierarchy() {
    let mut world = World::new();
    let [root, group, leaf, loose] = [world.spawn(), world.spawn(), world.spawn(), world.spawn()];
    world.insert(root, at(1.0).with_uniform_scale(2.0));
    world.insert(group, Parent::new(root)); // no Transform: follows root
    world.insert(leaf, Parent::new(group));
    world.insert(leaf, at(3.0));
    world.insert(loose, at(5.0));
    propagate_transforms(&mut world);

    assert_eq!(world_x(&world, root), Some(1.0));
    assert_eq!(world_x(&world, group), Some(1.0));
    assert_eq!(world_x(&world, leaf), Some(7.0), "1 + 2 × 3: the parent's scale applies");
    assert_eq!(world_x(&world, loose), Some(5.0));

    // Unparented and untransformed: no world transform any more.
    world.remove::<Parent>(group);
    propagate_transforms(&mut world);
    assert!(world.get::<WorldTransform>(group).is_none());
    assert_eq!(world_x(&world, leaf), Some(3.0));
}

#[test]
fn only_changed_world_transforms_are_written() {
    let mut world = World::new();
    let [a, b] = [world.spawn(), world.spawn()];
    world.insert(a, at(1.0));
    world.insert(b, at(2.0));
    propagate_transforms(&mut world);
    let mut delta = DatabaseDelta::<(WorldTransform,)>::new();
    world.collect(&mut delta); // the first: everything

    propagate_transforms(&mut world);
    world.collect(&mut delta);
    assert!(delta.is_empty(), "nothing moved, nothing written");

    world.insert(a, at(4.0));
    propagate_transforms(&mut world);
    world.collect(&mut delta);
    let changes: Vec<_> = delta.changes::<WorldTransform>().unwrap().iter().map(|(e, _)| e).collect();
    assert_eq!(changes, [a]);
}

/// Moves every root one unit along x each step.
#[derive(Ports, Default)]
struct Slide {
    #[input]
    roots: In<Query<(Transform, Without<Parent>)>>,
    #[output]
    moved: Out<Store<Transform>>,
}

impl Block for Slide {
    fn process(&mut self, io: &Io) {
        let roots = io.read(self.roots);
        let mut moved = io.write(self.moved);
        for (e, (t, ())) in roots.view().iter() {
            moved.set(e, t.with_translation(t.translation + Vec3::X));
        }
    }
}

#[test]
fn after_writes_runs_in_the_same_step_as_the_writes() {
    let ecs = Ecs::new();
    let (root, child) = {
        let mut world = ecs.world_mut();
        let (root, child) = (world.spawn(), world.spawn());
        world.insert(root, at(0.0));
        world.insert(child, Parent::new(root));
        world.insert(child, at(10.0));
        (root, child)
    };
    let parallel = EcsParallel::new(&ecs, Slide::default()).after_writes(propagate_transforms);
    let mut ws = Workstream::build(Phased::new(Nothing, parallel, Nothing)).unwrap();
    ws.step();
    ws.step();
    let world = ecs.world();
    assert_eq!(world_x(&world, root), Some(2.0));
    assert_eq!(world_x(&world, child), Some(12.0), "this step's root, not last step's");
}

// ---- dynamic deltas and the registry --------------------------------------------------

#[test]
fn a_dynamic_delta_spawns_fresh_instances() {
    let mut scene = DynamicDelta::new();
    let (ring, cube) = (scene.spawn(), scene.spawn());
    scene.set(ring, Name::new("ring"));
    scene.set(cube, Name::new("cube"));
    scene.set(cube, Parent::new(ring));
    scene.set(cube, at(3.0));
    assert_eq!(scene.len(), 2);
    assert_eq!(scene.get::<Name>(cube), Some(&Name::new("cube")));

    let mut world = World::new();
    let first = scene.spawn_into(&mut world);
    let second = scene.spawn_into(&mut world);
    assert_eq!(world.len(), 4);
    assert_ne!(first, second);
    for instance in [&first, &second] {
        assert_eq!(world.get::<Parent>(instance[1]), Some(&Parent::new(instance[0])), "each its own parent");
        assert_eq!(world.get::<Name>(instance[0]).map(Name::as_str), Some("ring"));
    }
    assert_eq!(children(&world, first[0]), [first[1]]);

    // Entities it never made are refused when it can tell (a number past
    // its own, a later generation).
    let mut other = World::new();
    let [_, _, third] = [other.spawn(), other.spawn(), other.spawn()];
    assert!(!scene.set(third, Name::new("x")));
    other.despawn(third);
    assert!(!scene.set(other.spawn(), Name::new("x")), "index 2, generation 1");
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Spin {
    speed: f32,
}
impl Component for Spin {}

#[test]
fn registered_types_are_read_by_name() {
    let mut registry = ComponentRegistry::with_builtins();
    registry.add::<Spin>("Spin").unwrap();
    registry.add::<Spin>("Spin").unwrap(); // again: no change
    assert_eq!(registry.names(), ["Spin", "Transform"]);
    assert_eq!(registry.name_of::<Spin>(), Some("Spin"));

    let file: toml::Table = toml::from_str("[Spin]\nspeed = 2.0\n[Transform]\ntranslation = [1.0, 2.0, 3.0]").unwrap();
    let mut delta = DynamicDelta::new();
    let e = delta.spawn();
    for (name, value) in file {
        registry.set(&mut delta, e, &name, value).unwrap();
    }
    assert_eq!(delta.get::<Spin>(e), Some(&Spin { speed: 2.0 }));
    assert_eq!(delta.get::<Transform>(e).unwrap().translation, Vec3::new(1.0, 2.0, 3.0));

    let value = |s: &str| toml::from_str::<toml::Table>(s).unwrap().into();
    assert_eq!(registry.set(&mut delta, e, "Spinn", value("speed = 1.0")), Err(ComponentError::Unknown("Spinn".into())));
    let invalid = registry.set(&mut delta, e, "Spin", value("sped = 1.0")).unwrap_err();
    assert!(matches!(&invalid, ComponentError::Invalid { name, message } if name == "Spin" && message.contains("sped")), "{invalid}");
    assert!(matches!(registry.add::<Name>("Spin"), Err(ComponentError::NameTaken { .. })));

    assert!(ComponentRegistry::global().read().unwrap().contains("Transform"), "the global one has the builtins");
}
