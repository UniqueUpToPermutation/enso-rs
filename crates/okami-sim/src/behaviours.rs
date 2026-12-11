//! [`RunBehaviours`]: entities' behaviours, run in waves until no signal
//! is left (docs/design/behaviours.md §4).

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use okami_behaviour::{Effect, Event, Signal, Value, World};
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Behaviour, Children, DynamicStore, Entity, Parent, Query, QueryView, Store, TrackControl};
use okami_visual::Transform;
use glam::{EulerRot, Quat, Vec3};
use rayon::prelude::*;

use crate::{SIM_STEP, SimStep};

/// At most this many waves a step: past it the signals still pending are
/// dropped (a behaviour that keeps signalling itself mustn't hang the sim).
pub const MAX_WAVES: usize = 64;

/// Runs every entity's [`Behaviour`]: the sim's one "dynamic" block, whose
/// work comes from the world rather than from its links.
///
/// - **Wave 0:** each behaviour with an `on_start` gets `start` the first
///   step it's seen, and each with an `on_tick` gets `tick` (the scene's
///   step: `dt`, `time`, `step`).
/// - **Each wave** runs the entities with signals pending **in parallel**
///   (rayon), each its signals in the order they came. A run reads only
///   the world as it was when the step began, and returns what it did;
///   the signals it sent are the next wave's (dropped if the receiver
///   doesn't handle them).
/// - **Waves go on until no signal is pending** ([`MAX_WAVES`] at most).
/// - **Then** what they did is applied, in order (wave, entity, the order a
///   run did it; a later write of a field wins): `Transform` fields through
///   a typed store (so [`PropagateTransforms`](okami_ecs::PropagateTransforms)
///   places them this step), other components through a [`DynamicStore`]
///   (made over the file's value), animations and state machines through
///   [`TrackControl`] to [`Animate`](crate::Animate) (the behaviour's own
///   scene instance), and the behaviours' variables.
#[derive(Ports, Default)]
pub struct RunBehaviours {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub behaviours: In<Query<(Behaviour,)>>,
    #[input]
    pub transforms: In<Query<(Transform,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub children: In<Query<(Children,)>>,
    /// The `Transform`s behaviours set. Named like the input it updates.
    #[output(name = "transforms")]
    pub set_transforms: Out<Store<Transform>>,
    /// Every other component behaviours set.
    #[output]
    pub components: Out<DynamicStore>,
    /// Animations played and triggers fired, linked to `animate` by
    /// [`TrackControlLinks`](okami_ecs::TrackControlLinks).
    #[output]
    pub control: Out<TrackControl>,
    /// The behaviours whose variables changed.
    #[output(name = "behaviours")]
    pub set_behaviours: Out<Store<Behaviour>>,
    /// The entities that have had `start`.
    #[state]
    started: HashSet<Entity>,
    /// Whether it said that a step ran out of waves.
    #[state]
    warned: bool,
}

/// Fields set on one component of one entity: the entity, the component,
/// the behaviour that set it last (whose scene's file value it's made
/// over), the fields in order.
type ComponentSets = (Entity, Arc<str>, Entity, Vec<(Arc<str>, toml::Value)>);

/// The start-of-step world, as behaviours read it.
struct View<'a> {
    behaviours: &'a QueryView<'a, (Behaviour,)>,
    transforms: &'a QueryView<'a, (Transform,)>,
    parents: &'a QueryView<'a, (Parent,)>,
    children: &'a QueryView<'a, (Children,)>,
}

impl View<'_> {
    fn transform(&self, entity: Entity) -> Option<(Vec3, Quat, Vec3)> {
        self.transforms.get(entity).map(|(t,)| (t.translation, t.rotation, t.scale))
    }

    fn parent(&self, entity: Entity) -> Option<Entity> {
        self.parents.get(entity).map(|(p,)| p.get())
    }

    fn children(&self, entity: Entity, each: &mut dyn FnMut(Entity)) {
        if let Some((children,)) = self.children.get(entity) {
            children.iter().for_each(each);
        }
    }

    fn named(&self, me: Entity, name: &str) -> Option<Entity> {
        self.behaviours.get(me)?.0.named(name)
    }
}

/// The world as one of an entity's behaviours (`run`, its place in the
/// entity's list) reads it: its own variables.
struct RunView<'a> {
    world: &'a View<'a>,
    run: usize,
}

impl World for RunView<'_> {
    type Entity = Entity;

    fn transform(&self, entity: Entity) -> Option<(Vec3, Quat, Vec3)> {
        self.world.transform(entity)
    }

    fn parent(&self, entity: Entity) -> Option<Entity> {
        self.world.parent(entity)
    }

    fn children(&self, entity: Entity, each: &mut dyn FnMut(Entity)) {
        self.world.children(entity, each)
    }

    fn named(&self, me: Entity, name: &str) -> Option<Entity> {
        self.world.named(me, name)
    }

    fn variable(&self, me: Entity, var: usize) -> Value<Entity> {
        self.world.behaviours.get(me).map(|(b,)| b.variable(self.run, var)).unwrap_or_default()
    }
}

/// What one entity's behaviours did in a wave: each effect with which of
/// them (its place in the entity's list) did it.
type RunEffects = Vec<(usize, Effect<Entity>)>;

/// What a step's behaviours did: each effect with the entity that did it
/// and which of its behaviours, in order.
struct Waves {
    effects: Vec<(Entity, usize, Effect<Entity>)>,
    /// Signals still pending when [`MAX_WAVES`] ran out.
    dropped: usize,
}

/// Run the step's waves: `first`, each entity's wave-0 signals, then what
/// they send, until nothing is pending. A pure function of the world, so
/// tests can call it.
fn waves(world: &View<'_>, first: BTreeMap<Entity, Vec<Signal<Entity>>>) -> Waves {
    let mut pending = first;
    let mut effects = Vec::new();
    let mut waves = 0;
    while !pending.is_empty() && waves < MAX_WAVES {
        waves += 1;
        // In entity order (a BTreeMap's), and `collect` keeps it: the same
        // result however rayon splits the work.
        let work: Vec<(Entity, Vec<Signal<Entity>>)> = std::mem::take(&mut pending).into_iter().collect();
        let done: Vec<(Entity, RunEffects)> = work
            .par_iter()
            .map(|(entity, signals)| {
                let mut out = Vec::new();
                if let Some((behaviour,)) = world.behaviours.get(*entity) {
                    let mut effects = Vec::new();
                    for signal in signals {
                        // Each of its behaviours, in order (one not handling it does nothing).
                        for (run, graph) in behaviour.graphs().enumerate() {
                            okami_behaviour::run(graph, &RunView { world, run }, *entity, signal, &mut effects);
                            out.extend(effects.drain(..).map(|e| (run, e)));
                        }
                    }
                }
                (*entity, out)
            })
            .collect();
        for (from, out) in done {
            for (run, effect) in out {
                match effect {
                    Effect::Send { to, signal, value } => {
                        let handles = world
                            .behaviours
                            .get(to)
                            .is_some_and(|(b,)| b.handles(&Event::Signal(signal.clone())));
                        if handles {
                            pending.entry(to).or_default().push(Signal::Named { name: signal, value, from });
                        }
                    }
                    other => effects.push((from, run, other)),
                }
            }
        }
    }
    let dropped = pending.values().map(Vec::len).sum();
    Waves { effects, dropped }
}

impl Block for RunBehaviours {
    fn process(&mut self, io: &Io) {
        let step = io.read(self.step);
        let (behaviours, transforms) = (io.read(self.behaviours), io.read(self.transforms));
        let (parents, children) = (io.read(self.parents), io.read(self.children));
        let (behaviours, transforms, parents, children) = (behaviours.view(), transforms.view(), parents.view(), children.view());
        let world = View { behaviours: &behaviours, transforms: &transforms, parents: &parents, children: &children };

        // Wave 0: start, then tick.
        let tick = Signal::Tick { dt: step.dt, time: step.time as f32, step: step.index };
        let mut first: BTreeMap<Entity, Vec<Signal<Entity>>> = BTreeMap::new();
        let mut present = HashSet::new();
        for (entity, (behaviour,)) in behaviours.iter() {
            present.insert(entity);
            let mut signals = Vec::new();
            if self.started.insert(entity) && behaviour.handles(&Event::Start) {
                signals.push(Signal::Start);
            }
            if behaviour.handles(&Event::Tick) {
                signals.push(tick.clone());
            }
            if !signals.is_empty() {
                first.insert(entity, signals);
            }
        }
        self.started.retain(|e| present.contains(e));
        if first.is_empty() {
            return;
        }

        let done = waves(&world, first);
        if done.dropped > 0 && !self.warned {
            self.warned = true;
            log::warn!(
                "sim: behaviours still sent signals after {MAX_WAVES} waves in one step; {} dropped (a behaviour signalling itself forever?)",
                done.dropped
            );
        }

        // Applied in order: a later write of a field wins.
        let mut set_transforms: Vec<(Entity, Transform)> = Vec::new();
        let mut components: Vec<ComponentSets> = Vec::new();
        let mut variables: Vec<(Entity, Behaviour)> = Vec::new();
        let mut control = io.write(self.control);
        for (from, run, effect) in done.effects {
            match effect {
                Effect::Set { entity, component, field, value } if &*component == "Transform" => {
                    let at = match set_transforms.iter().position(|(e, _)| *e == entity) {
                        Some(at) => at,
                        None => {
                            let start = transforms.get(entity).map(|(t,)| *t).unwrap_or_default();
                            set_transforms.push((entity, start));
                            set_transforms.len() - 1
                        }
                    };
                    let t = &mut set_transforms[at].1;
                    match (&*field, value.as_vec3()) {
                        ("translation", Some(v)) => t.translation = v,
                        ("scale", Some(v)) => t.scale = v,
                        ("rotation_degrees", Some(d)) => {
                            t.rotation = Quat::from_euler(EulerRot::XYZ, d.x.to_radians(), d.y.to_radians(), d.z.to_radians())
                        }
                        _ => {}
                    }
                }
                Effect::Set { entity, component, field, value } => {
                    let Some(value) = value.to_toml() else { continue };
                    match components.iter_mut().find(|(e, c, ..)| *e == entity && *c == component) {
                        Some((_, _, by, fields)) => {
                            *by = from;
                            fields.push((field, value));
                        }
                        None => components.push((entity, component, from, vec![(field, value)])),
                    }
                }
                Effect::SetVar { var, value } => {
                    let at = match variables.iter().position(|(e, _)| *e == from) {
                        Some(at) => at,
                        None => match behaviours.get(from) {
                            Some((b,)) => {
                                variables.push((from, b.clone()));
                                variables.len() - 1
                            }
                            None => continue,
                        },
                    };
                    variables[at].1.set_variable(run, var, value);
                }
                Effect::Play { animation } => match instance(&world, from) {
                    Some(i) => drop(control.on(i).play(&animation)),
                    None => drop(control.play(&animation)),
                },
                Effect::Stop { animation } => match instance(&world, from) {
                    Some(i) => drop(control.on(i).stop(&animation)),
                    None => drop(control.stop(&animation)),
                },
                Effect::Fire { machine, trigger } => match instance(&world, from) {
                    Some(i) => drop(control.on(i).fire(&machine, &trigger)),
                    None => drop(control.fire(&machine, &trigger)),
                },
                Effect::Send { .. } => {} // delivered by `waves`
            }
        }
        let mut store = io.write(self.set_transforms);
        for (entity, transform) in set_transforms {
            store.set(entity, transform);
        }
        let mut store = io.write(self.components);
        for (entity, component, by, fields) in components {
            let Some((behaviour,)) = behaviours.get(by) else { continue };
            let fields: Vec<(&str, toml::Value)> = fields.iter().map(|(f, v)| (&**f, v.clone())).collect();
            // Not an entity of its scene, or a value the component refuses: skipped.
            if let Some(Ok(value)) = behaviour.make(entity, &component, &fields) {
                store.set(entity, value);
            }
        }
        let mut store = io.write(self.set_behaviours);
        for (entity, behaviour) in variables {
            store.set(entity, behaviour);
        }
    }
}

/// The scene instance `entity`'s behaviour belongs to: its scene's top
/// entity's parent, the entity holding the instance's `Prefab` (the
/// default scene has one too). None only for a scene's entities spawned
/// without an instance: then every instance hears it.
fn instance(world: &View<'_>, entity: Entity) -> Option<Entity> {
    let (behaviour,) = world.behaviours.get(entity)?;
    world.parents.get(behaviour.top()).map(|(p,)| p.get())
}
