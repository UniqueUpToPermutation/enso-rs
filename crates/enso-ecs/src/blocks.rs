//! ECS load and ECS store: the blocks built last (design E2), and
//! [`phased`], a workstream root with both.

use std::any::{Any, TypeId};

use enso_block::{
    AnyPort, Block, Child, InterfaceKind, Io, LateScope, MergeMode, Phased, Ports, Registrar, Unlinked,
};

use crate::{
    Ecs,
    query::{QueryInfo, QueryKind, RefreshFn},
    store::{ApplyFn, Resolve, Stage, StoreInfo, StoreKind},
};

/// A workstream root with an ECS: `begin`, then **ECS load**; `work`;
/// **ECS store**, then `end`. Query pins left unlinked in `work` are fed by
/// ECS load, store pins by ECS store (one port per type, design E6).
pub fn phased<B: Block, W: Block, E: Block>(ecs: &Ecs, begin: B, work: W, end: E) -> Phased<EcsBegin<B>, W, EcsEnd<E>> {
    Phased::new(EcsBegin::new(ecs, begin), work, EcsEnd::new(ecs, end))
}

/// One port per distinct type among the `unlinked` interfaces of mark kind
/// `K` going `direction`, each linked to every pin of its type. Returns
/// the ports made, with their mark's info.
fn per_type<K: 'static, I: Any>(
    r: &mut Registrar,
    unlinked: &[Unlinked],
    direction: InterfaceKind,
    mut make: impl FnMut(&mut Registrar, &Unlinked, &I) -> AnyPort,
) -> Vec<(AnyPort, std::sync::Arc<dyn Any + Send + Sync>)> {
    let mut made: Vec<(TypeId, AnyPort, std::sync::Arc<dyn Any + Send + Sync>)> = Vec::new();
    for pin in unlinked.iter().filter(|u| u.mark.kind == TypeId::of::<K>() && u.kind == direction) {
        let Some(info) = pin.mark.info.downcast_ref::<I>() else { continue };
        let port = match made.iter().find(|(t, _, _)| *t == pin.type_id) {
            Some(&(_, port, _)) => port,
            None => {
                let port = make(r, pin, info);
                made.push((pin.type_id, port, pin.mark.info.clone()));
                port
            }
        };
        // Same type, so these can't fail but for a bug: never panic in a build.
        let _ = if direction == InterfaceKind::In { r.connect_late(port, pin.port) } else { r.connect_late(pin.port, port) };
    }
    made.into_iter().map(|(_, port, info)| (port, info)).collect()
}

/// `enso_ecs::Query<(a::Position, b::Velocity)>` → `Query<(Position, Velocity)>`:
/// a port's label (its key is the full name, so it's stable).
fn short(type_name: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    for c in type_name.chars() {
        if c.is_alphanumeric() || c == '_' || c == ':' {
            word.push(c);
        } else {
            out.push_str(word.rsplit("::").next().unwrap_or(&word));
            word.clear();
            out.push(c);
        }
    }
    out.push_str(word.rsplit("::").next().unwrap_or(&word));
    out
}

fn spec(type_name: &str) -> enso_block::Spec {
    enso_block::Spec::new(enso_block::Key::named(type_name), short(type_name))
}

/// **ECS load** (end of Begin): one output per query type left unlinked in
/// the Work phase, refreshed from the world each step.
pub struct EcsLoad {
    ecs: Ecs,
    outputs: Vec<(AnyPort, RefreshFn)>,
}

impl EcsLoad {
    pub fn new(ecs: &Ecs) -> Self {
        Self { ecs: ecs.clone(), outputs: Vec::new() }
    }

    /// How many query types it feeds.
    pub fn queries(&self) -> usize {
        self.outputs.len()
    }
}

impl Ports for EcsLoad {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}
}

impl Block for EcsLoad {
    fn register_late(&mut self, r: &mut Registrar, unlinked: &[Unlinked]) {
        let made = per_type::<QueryKind, QueryInfo>(r, unlinked, InterfaceKind::In, |r, pin, info| {
            r.output_of(spec(pin.type_name), &info.port)
        });
        self.outputs = made
            .into_iter()
            .filter_map(|(port, info)| Some((port, info.downcast_ref::<QueryInfo>()?.refresh)))
            .collect();
    }

    fn process(&mut self, io: &Io) {
        let world = self.ecs.world();
        for &(port, refresh) in &self.outputs {
            refresh(&mut *io.write_any(port), &self.ecs, &world);
        }
    }
}

/// **ECS store** (start of End): one input per store type left unlinked in
/// the Work phase, draining every writer (in the order they ran), applied
/// to the world: spawns, then writes, then despawns.
pub struct EcsStore {
    ecs: Ecs,
    inputs: Vec<(AnyPort, Stage, ApplyFn)>,
    resolve: Resolve,
}

impl EcsStore {
    pub fn new(ecs: &Ecs) -> Self {
        Self { ecs: ecs.clone(), inputs: Vec::new(), resolve: Resolve::default() }
    }

    /// How many store types it applies.
    pub fn stores(&self) -> usize {
        self.inputs.len()
    }
}

impl Ports for EcsStore {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}
}

impl Block for EcsStore {
    fn register_late(&mut self, r: &mut Registrar, unlinked: &[Unlinked]) {
        let made = per_type::<StoreKind, StoreInfo>(r, unlinked, InterfaceKind::Out, |r, pin, info| {
            r.input_of(spec(pin.type_name), &info.port, MergeMode::Drain)
        });
        self.inputs = made
            .into_iter()
            .filter_map(|(port, info)| {
                let info = info.downcast_ref::<StoreInfo>()?;
                Some((port, info.stage, info.apply))
            })
            .collect();
        self.inputs.sort_by_key(|&(_, stage, _)| stage);
    }

    fn process(&mut self, io: &Io) {
        let mut world = self.ecs.world_mut();
        self.resolve.clear();
        for &(port, _, apply) in &self.inputs {
            apply(&mut *io.write_any(port), &mut world, &mut self.resolve);
        }
    }
}

/// A Begin phase with ECS load after it (see [`phased`]).
pub struct EcsBegin<B> {
    parts: Option<(B, Ecs)>,
    pub begin: Child<B>,
    pub load: Child<EcsLoad>,
}

impl<B: Block> EcsBegin<B> {
    pub fn new(ecs: &Ecs, begin: B) -> Self {
        Self { parts: Some((begin, ecs.clone())), begin: Child::default(), load: Child::default() }
    }
}

impl<B: Block> Ports for EcsBegin<B> {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}
}

impl<B: Block> Block for EcsBegin<B> {
    fn register(&mut self, r: &mut Registrar) {
        let Some((begin, ecs)) = self.parts.take() else { return };
        self.begin = r.child("main", begin);
        self.load = r.late_child("ecs load", EcsLoad::new(&ecs), LateScope::Work);
    }
}

/// An End phase with ECS store before it (see [`phased`]).
pub struct EcsEnd<E> {
    parts: Option<(E, Ecs)>,
    pub store: Child<EcsStore>,
    pub end: Child<E>,
}

impl<E: Block> EcsEnd<E> {
    pub fn new(ecs: &Ecs, end: E) -> Self {
        Self { parts: Some((end, ecs.clone())), store: Child::default(), end: Child::default() }
    }
}

impl<E: Block> Ports for EcsEnd<E> {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}
}

impl<E: Block> Block for EcsEnd<E> {
    fn register(&mut self, r: &mut Registrar) {
        let Some((end, ecs)) = self.parts.take() else { return };
        self.store = r.late_child("ecs store", EcsStore::new(&ecs), LateScope::Work);
        self.end = r.child("main", end);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_type_names() {
        assert_eq!(super::short("enso_ecs::Query<(a::b::Position, c::Velocity)>"), "Query<(Position, Velocity)>");
        assert_eq!(super::short("enso_ecs::store::Spawn"), "Spawn");
    }
}
