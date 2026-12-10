//! Running a behaviour: one signal reaching one entity (docs/design/behaviours.md §4).

use std::sync::Arc;

use glam::{EulerRot, Quat, Vec3};

use crate::graph::{Event, EventPin, Expr, Graph, Kind, Pure, Target, TransformField};
use crate::value::Value;

/// At most this many actions in one run (exec wires don't loop, but a
/// graph of many diamonds could still run a lot): the rest are skipped.
pub const MAX_ACTIONS: usize = 10_000;

/// What a behaviour reads: the world as it was when the step began.
pub trait World {
    type Entity: Copy + PartialEq;
    /// An entity's `Transform`: translation, rotation, scale.
    fn transform(&self, entity: Self::Entity) -> Option<(Vec3, Quat, Vec3)>;
    fn parent(&self, entity: Self::Entity) -> Option<Self::Entity>;
    fn children(&self, entity: Self::Entity, each: &mut dyn FnMut(Self::Entity));
    /// The entity of `me`'s scene (instance) called `name`.
    fn named(&self, me: Self::Entity, name: &str) -> Option<Self::Entity>;
    /// `me`'s variable `var` (its index in [`Graph::variables`]).
    fn variable(&self, me: Self::Entity, var: usize) -> Value<Self::Entity>;
}

/// What reaches an entity.
#[derive(Debug, Clone, PartialEq)]
pub enum Signal<E> {
    /// Every step: the step's length and the scene's time, in seconds, and
    /// its number.
    Tick { dt: f32, time: f32, step: u64 },
    /// The first step the entity has its behaviour.
    Start,
    /// Sent by a behaviour (`from`), with a value.
    Named { name: Arc<str>, value: Value<E>, from: E },
}

impl<E> Signal<E> {
    fn event(&self) -> Event {
        match self {
            Signal::Tick { .. } => Event::Tick,
            Signal::Start => Event::Start,
            Signal::Named { name, .. } => Event::Signal(name.clone()),
        }
    }
}

/// What a run did, applied after the step's last wave (or, for `Send`,
/// delivered in the next wave).
#[derive(Debug, Clone, PartialEq)]
pub enum Effect<E> {
    Set { entity: E, component: Arc<str>, field: Arc<str>, value: Value<E> },
    SetVar { var: usize, value: Value<E> },
    Play { animation: Arc<str> },
    Stop { animation: Arc<str> },
    Fire { machine: Arc<str>, trigger: Arc<str> },
    Send { to: E, signal: Arc<str>, value: Value<E> },
}

/// Run `graph` for `signal` reaching `me`: every event node waiting for it
/// (in name order), each down its exec wires. What it does is pushed on
/// `effects`; nothing else changes.
pub fn run<W: World>(graph: &Graph, world: &W, me: W::Entity, signal: &Signal<W::Entity>, effects: &mut Vec<Effect<W::Entity>>) {
    let event = signal.event();
    let mut run = Run { graph, world, me, signal, cache: vec![None; graph.nodes.len()], effects };
    let mut budget = MAX_ACTIONS;
    for &start in &graph.events {
        if matches!(&graph.nodes[start].kind, Kind::Event(e) if *e == event) {
            run.exec(&graph.nodes[start].then, &mut budget);
        }
    }
}

struct Run<'a, W: World> {
    graph: &'a Graph,
    world: &'a W,
    me: W::Entity,
    signal: &'a Signal<W::Entity>,
    /// Each pure node's value, once asked for: the same all run long.
    cache: Vec<Option<Value<W::Entity>>>,
    effects: &'a mut Vec<Effect<W::Entity>>,
}

impl<W: World> Run<'_, W> {
    /// Run `actions` in order, each followed by what it leads to (depth
    /// first: a sequence's first wire runs to its end before its second).
    fn exec(&mut self, actions: &[usize], budget: &mut usize) {
        for &i in actions {
            if *budget == 0 {
                return;
            }
            *budget -= 1;
            let node = &self.graph.nodes[i];
            let mut next = node.then.as_slice();
            match &node.kind {
                Kind::Set { of, component, field, value } => {
                    if let (Some(entity), value) = (self.eval(of).as_entity(), self.eval(value))
                        && value != Value::None
                    {
                        self.effects.push(Effect::Set { entity, component: component.clone(), field: field.clone(), value });
                    }
                }
                Kind::SetVar { var, value } => {
                    let value = self.eval(value);
                    self.effects.push(Effect::SetVar { var: *var, value });
                }
                Kind::Play { animation, stop: false } => self.effects.push(Effect::Play { animation: animation.clone() }),
                Kind::Play { animation, stop: true } => self.effects.push(Effect::Stop { animation: animation.clone() }),
                Kind::Fire { machine, trigger } => {
                    self.effects.push(Effect::Fire { machine: machine.clone(), trigger: trigger.clone() })
                }
                Kind::Send { signal, to, value } => {
                    let value = value.as_ref().map_or(Value::None, |v| self.eval(v));
                    match to {
                        Target::Children => {
                            let mut children = Vec::new();
                            self.world.children(self.me, &mut |c| children.push(c));
                            for to in children {
                                self.effects.push(Effect::Send { to, signal: signal.clone(), value });
                            }
                        }
                        Target::Entity(to) => {
                            if let Some(to) = self.eval(to).as_entity() {
                                self.effects.push(Effect::Send { to, signal: signal.clone(), value });
                            }
                        }
                    }
                }
                Kind::Branch { cond, otherwise } => {
                    // Anything but `true` goes the `else` way.
                    if self.eval(cond).as_bool() != Some(true) {
                        next = otherwise.as_slice();
                    }
                }
                Kind::Sequence => {}
                Kind::Event(_) | Kind::Pure(_) => {} // never in an exec wire (checked when read)
            }
            self.exec(next, budget);
        }
    }

    fn eval(&mut self, expr: &Expr) -> Value<W::Entity> {
        match *expr {
            Expr::Const(c) => c.constant(),
            Expr::Me => Value::Entity(self.me),
            Expr::Var(var) => self.world.variable(self.me, var),
            Expr::Pin(_, pin) => self.pin(pin),
            Expr::Pure(i) => {
                if let Some(value) = self.cache[i] {
                    return value;
                }
                let value = self.pure(i);
                self.cache[i] = Some(value);
                value
            }
        }
    }

    /// An event's output, from the signal that started the run. (Only the
    /// event that started it can be wired to what it runs; any other reads
    /// as what this signal has.)
    fn pin(&self, pin: EventPin) -> Value<W::Entity> {
        match (pin, self.signal) {
            (EventPin::Dt, Signal::Tick { dt, .. }) => Value::Number(*dt),
            (EventPin::Time, Signal::Tick { time, .. }) => Value::Number(*time),
            (EventPin::Step, Signal::Tick { step, .. }) => Value::Number(*step as f32),
            (EventPin::Value, Signal::Named { value, .. }) => *value,
            (EventPin::From, Signal::Named { from, .. }) => Value::Entity(*from),
            _ => Value::None,
        }
    }

    fn pure(&mut self, i: usize) -> Value<W::Entity> {
        let graph = self.graph;
        let Kind::Pure(pure) = &graph.nodes[i].kind else { return Value::None };
        match pure {
            Pure::Binary(op, a, b) => {
                let (a, b) = (self.eval(a), self.eval(b));
                op.apply(a, b)
            }
            Pure::Unary(op, x) => op.apply(self.eval(x)),
            Pure::Select(c, a, b) => match self.eval(c).as_bool() {
                Some(true) => self.eval(a),
                Some(false) => self.eval(b),
                None => Value::None,
            },
            Pure::Vec3(xs) => {
                let xs = [self.eval(&xs[0]), self.eval(&xs[1]), self.eval(&xs[2])];
                match xs.map(|x| x.as_number()) {
                    [Some(x), Some(y), Some(z)] => Value::Vec3(Vec3::new(x, y, z)),
                    _ => Value::None,
                }
            }
            Pure::Vec4(xs) => {
                let xs = [self.eval(&xs[0]), self.eval(&xs[1]), self.eval(&xs[2]), self.eval(&xs[3])];
                match xs.map(|x| x.as_number()) {
                    [Some(x), Some(y), Some(z), Some(w)] => Value::Vec4(glam::Vec4::new(x, y, z, w)),
                    _ => Value::None,
                }
            }
            Pure::Part(part, of) => {
                let parts: Option<[f32; 4]> = match self.eval(of) {
                    Value::Vec3(v) => Some(v.extend(f32::NAN).to_array()),
                    Value::Vec4(v) => Some(v.to_array()),
                    _ => None,
                };
                match parts.map(|p| p[*part]) {
                    Some(x) if !x.is_nan() || *part < 3 => Value::Number(x),
                    _ => Value::None,
                }
            }
            Pure::Get { of, field } => {
                let Some((t, r, s)) = self.eval(of).as_entity().and_then(|e| self.world.transform(e)) else { return Value::None };
                Value::Vec3(match field {
                    TransformField::Translation => t,
                    TransformField::Scale => s,
                    TransformField::RotationDegrees => {
                        let (x, y, z) = r.to_euler(EulerRot::XYZ);
                        Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
                    }
                })
            }
            Pure::Parent(of) => match self.eval(of).as_entity().and_then(|e| self.world.parent(e)) {
                Some(parent) => Value::Entity(parent),
                None => Value::None,
            },
            Pure::Var(var) => self.world.variable(self.me, *var),
            Pure::Named(name) => match self.world.named(self.me, name) {
                Some(entity) => Value::Entity(entity),
                None => Value::None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Entities 0..n: 0 the parent of the rest, each at x = its number.
    struct Fake {
        names: Vec<&'static str>,
        vars: Vec<Value<usize>>,
    }

    impl World for Fake {
        type Entity = usize;
        fn transform(&self, e: usize) -> Option<(Vec3, Quat, Vec3)> {
            (e < self.names.len()).then(|| (Vec3::new(e as f32, 0.0, 0.0), Quat::from_rotation_y(90f32.to_radians()), Vec3::ONE))
        }
        fn parent(&self, e: usize) -> Option<usize> {
            (e > 0).then_some(0)
        }
        fn children(&self, e: usize, each: &mut dyn FnMut(usize)) {
            if e == 0 {
                (1..self.names.len()).for_each(each);
            }
        }
        fn named(&self, _: usize, name: &str) -> Option<usize> {
            self.names.iter().position(|n| *n == name)
        }
        fn variable(&self, _: usize, var: usize) -> Value<usize> {
            self.vars.get(var).copied().unwrap_or_default()
        }
    }

    fn graph(text: &str) -> Graph {
        Graph::read(&text.parse::<toml::Table>().unwrap()).unwrap()
    }

    fn effects(graph: &Graph, world: &Fake, me: usize, signal: Signal<usize>) -> Vec<Effect<usize>> {
        let mut out = Vec::new();
        run(graph, world, me, &signal, &mut out);
        out
    }

    fn world() -> Fake {
        Fake { names: vec!["root", "a", "b"], vars: vec![Value::Bool(false)] }
    }

    const TICK: Signal<usize> = Signal::Tick { dt: 0.5, time: 2.0, step: 4 };

    #[test]
    fn a_tick_sets_a_field_from_its_time() {
        let g = graph(
            r#"[nodes]
            tick = { op = "on_tick", then = "spin" }
            spin = { op = "set", component = "Transform", field = "rotation_degrees", value = { op = "vec3", x = 0, y = { op = "mul", a = "tick.time", b = 90 }, z = 0 } }
            "#,
        );
        let out = effects(&g, &world(), 1, TICK);
        assert_eq!(
            out,
            [Effect::Set { entity: 1, component: "Transform".into(), field: "rotation_degrees".into(), value: Value::Vec3(Vec3::new(0.0, 180.0, 0.0)) }]
        );
        // Only its signal starts it.
        assert!(effects(&g, &world(), 1, Signal::Start).is_empty());
    }

    #[test]
    fn branches_sequences_and_sends() {
        let g = graph(
            r#"[variables]
            open = false
            [nodes]
            asked = { op = "on", signal = "open", then = "check" }
            check = { op = "branch", if = { op = "not", x = "open" }, then = ["swing", "mark", "reply"], else = "again" }
            swing = { op = "fire", machine = "door", trigger = "open" }
            mark = { op = "set_var", var = "open", value = true }
            reply = { op = "send", signal = "opened", to = "asked.from", value = { op = "get", of = "self", component = "Transform", field = "translation" } }
            again = { op = "send", signal = "already", to = "children" }
            "#,
        );
        let ask = Signal::Named { name: "open".into(), value: Value::None, from: 2 };
        let out = effects(&g, &world(), 0, ask.clone());
        assert_eq!(
            out,
            [
                Effect::Fire { machine: "door".into(), trigger: "open".into() },
                Effect::SetVar { var: 0, value: Value::Bool(true) },
                Effect::Send { to: 2, signal: "opened".into(), value: Value::Vec3(Vec3::ZERO) },
            ]
        );
        // Open already: the `else` way, to each child.
        let opened = Fake { vars: vec![Value::Bool(true)], ..world() };
        let out = effects(&g, &opened, 0, ask.clone());
        let to: Vec<usize> = out.iter().map(|e| if let Effect::Send { to, .. } = e { *to } else { 99 }).collect();
        assert_eq!(to, [1, 2]);
        // A `get_var` node reads the variable as its bare name does.
        let g = graph(
            r#"[variables]
            open = false
            [nodes]
            asked = { op = "on", signal = "open", then = "check" }
            open_now = { op = "get_var", var = "open" }
            check = { op = "branch", if = "open_now", then = "mark" }
            mark = { op = "set_var", var = "open", value = false }
            "#,
        );
        assert!(effects(&g, &world(), 0, ask.clone()).is_empty());
        assert_eq!(effects(&g, &opened, 0, ask), [Effect::SetVar { var: 0, value: Value::Bool(false) }]);
    }

    #[test]
    fn entities_by_name_parents_and_reading_a_transform() {
        let g = graph(
            r#"[nodes]
            tick = { op = "on_tick", then = ["tell", "nobody", "up"] }
            tell = { op = "send", signal = "hi", to = { op = "entity", name = "b" }, value = { op = "y", of = { op = "get", component = "Transform", field = "rotation_degrees" } } }
            nobody = { op = "send", signal = "hi", to = { op = "entity", name = "nobody" } }
            up = { op = "send", signal = "up", to = "parent", value = { op = "x", of = { op = "get", of = { op = "entity", name = "b" }, component = "Transform", field = "translation" } } }
            "#,
        );
        let out = effects(&g, &world(), 1, TICK);
        assert_eq!(out.len(), 2, "no entity is called `nobody`: nothing sent");
        let Effect::Send { to: 2, value: Value::Number(y), .. } = out[0] else { panic!("{out:?}") };
        assert!((y - 90.0).abs() < 1e-3);
        assert_eq!(out[1], Effect::Send { to: 0, signal: "up".into(), value: Value::Number(2.0) });
    }

    #[test]
    fn the_wrong_type_does_nothing() {
        let g = graph(
            r#"[nodes]
            tick = { op = "on_tick", then = ["bad", "odd"] }
            bad = { op = "set", component = "Transform", field = "scale", value = { op = "add", a = true, b = 1 } }
            odd = { op = "branch", if = 3, then = "bad", else = "fine" }
            fine = { op = "play", animation = "spin" }
            "#,
        );
        assert_eq!(effects(&g, &world(), 1, TICK), [Effect::Play { animation: "spin".into() }]);
    }

    #[test]
    fn a_runaway_graph_stops() {
        // 2^20 paths through a chain of diamonds: cut off.
        let mut text = String::from("[nodes]\ntick = { op = \"on_tick\", then = \"n0\" }\n");
        for i in 0..20 {
            text += &format!("n{i} = {{ op = \"sequence\", then = [\"n{0}\", \"n{0}\"] }}\n", i + 1);
        }
        text += "n20 = { op = \"play\", animation = \"x\" }\n";
        let out = effects(&graph(&text), &world(), 1, TICK);
        assert!(out.len() < MAX_ACTIONS, "{}", out.len());
    }
}
