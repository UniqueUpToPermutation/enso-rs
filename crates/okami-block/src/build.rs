//! Building a block tree: registration, loading, interface dictionaries,
//! linking. Everything here runs before the workstream steps (off the
//! stepping thread when rebuilding).
//!
//! Identity is by IDs (design §0): every block has a [`BlockId`], every
//! interface a [`Key`] within its block. Labels only build display paths.
//!
//! **Indices are stable across rebuilds:** when a tree is rebuilt, a block
//! or interface that existed before gets the same internal index as before
//! (looked up by its ID in the previous [`Layout`]); new ones get fresh
//! indices, and indices are never reused. That's what lets a running block
//! keep its handles (and its state) when the graph around it is swapped.

use std::{
    any::{Any, TypeId},
    collections::HashMap,
    ops::Index,
};

use crate::{
    Block, BlockError, BlockId, Child, Delivery, In, Inbox, InterfaceId, Key, Merge, MergeMode, Message, Out,
    Outbox, Phase, PortHandle, PortValue, Spec, Tag,
    graph::Layout,
    ids::TagRef,
    late::{AnyPort, LateScope, Mark, Marked, PortType, Unlinked},
    mail::{MailFns, mail_fns},
    merge::{ClearFn, DrainFn, MergeFn, clear_erased, drain_erased, merge_erased},
};

/// What an interface is: a port (same-step data flow) or a mailbox end
/// (messages, across steps and workstreams).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InterfaceKind {
    In,
    Out,
    Inbox,
    Outbox,
}

impl InterfaceKind {
    pub fn is_mailbox(self) -> bool {
        matches!(self, InterfaceKind::Inbox | InterfaceKind::Outbox)
    }

    /// The kind at the other end of a link: `In` ↔ `Out`, `Inbox` ↔ `Outbox`.
    pub fn partner(self) -> Self {
        match self {
            InterfaceKind::In => InterfaceKind::Out,
            InterfaceKind::Out => InterfaceKind::In,
            InterfaceKind::Inbox => InterfaceKind::Outbox,
            InterfaceKind::Outbox => InterfaceKind::Inbox,
        }
    }
}

/// An interface requests a tag that nothing provides, so it stays
/// unlinked: an input keeps its default (a knob), a mailbox end connects
/// to nothing. A warning, not an error (decision 30).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedTag {
    pub interface: InterfaceId,
    /// For display: the interface's labels (in an engine, starting with
    /// the workstream's label).
    pub path: String,
    /// The requested tag's name.
    pub tag: &'static str,
}

impl std::fmt::Display for UnresolvedTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} requests tag {:?}, but nothing in reach provides it", self.path, self.tag)
    }
}

/// One entry of a block's public dictionary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    /// What identifies it, in data and across runs.
    pub id: InterfaceId,
    /// For display only: labels from this block down, e.g. `filter/cutoff`.
    pub path: String,
    pub kind: InterfaceKind,
    /// The Rust type carried, for display (`f32`, `okami_block::Events<..>`).
    pub type_name: &'static str,
    pub merge: MergeMode,
    pub(crate) port: u32,
    pub(crate) type_id: TypeId,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LinkError {
    #[error("{0:?} isn't exposed by any child (it may be private, or the parent's own interface)")]
    NotVisible(String),
    #[error("no child exposes {0:?}")]
    UnknownInterface(InterfaceId),
    #[error("{from:?} carries {from_type}, but {to:?} expects {to_type}")]
    TypeMismatch { from: String, from_type: &'static str, to: String, to_type: &'static str },
    #[error("{0:?} → {1:?}: connect an output to an input, or an outbox to an inbox")]
    WrongDirection(String, String),
    #[error("{0:?} accepts only one link (its merge mode is Single)")]
    AlreadyLinked(String),
    #[error("a handle wasn't registered (missing assignment in `register`?)")]
    Unregistered,
    #[error("a handle belongs to a different block tree")]
    ForeignHandle,
    #[error("connect_late is only for late blocks, in register_late")]
    NotLate,
}

/// Build failures. Paths in messages are display labels.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error("{path:?}: {message}")]
    Register { path: String, message: String },
    #[error("{path:?}: failed to load: {source}")]
    Load { path: String, source: BlockError },
    #[error("{path:?}: {source}")]
    Link { path: String, source: LinkError },
    #[error("cycle: {} depend on each other (feedback needs a delay block)", .0.join(", "))]
    Cycle(Vec<String>),
    #[error(
        "{path:?} sends {type_name} from a real-time workstream; dropping it may free memory \
         (use a message type that owns no memory)"
    )]
    NotRealtimeSafe { path: String, type_name: &'static str },
    #[error("{path:?} requests tag {tag:?}, provided by more than one interface at the same level: {}", .candidates.join(", "))]
    AmbiguousTag { path: String, tag: &'static str, candidates: Vec<String> },
    #[error("{from:?} → {to:?} points back: {from_phase:?} runs after {to_phase:?} (use mail, or block state, to carry a value to the next step)")]
    PhaseOrder { from: String, to: String, from_phase: crate::Phase, to_phase: crate::Phase },
    #[error(
        "{input:?} takes its value, so it must be the only input linked to {output:?}, but {} read it too",
        .others.join(", ")
    )]
    SharedTake { input: String, output: String, others: Vec<String> },
    #[error("this workstream is controlled by an engine; rebuild it through the engine")]
    Controlled,
    #[error("the workstream isn't keeping up with changes (is it being stepped?)")]
    Busy,
}

// ---- build state -------------------------------------------------------------------

pub(crate) struct BlockEntry {
    pub block: Option<Box<dyn Block>>,
    pub id: BlockId,
    /// The block's Rust type (to decide whether a running instance can be
    /// kept across a rebuild).
    pub type_id: TypeId,
    /// The same, for display (inspection tools).
    pub type_name: &'static str,
    /// The type's doc comment ([`Ports::doc`](crate::Ports::doc)).
    pub doc: &'static str,
    pub label: String,
    /// Labels from the root, for display: "" for the root, "voice/osc" below.
    pub path: String,
    pub children: Vec<u32>,
    pub ports: Vec<u32>,
    /// Ports (own or descendants') this block keeps from floating up.
    pub hidden: Vec<u32>,
    /// (key, label, port)
    pub aliases: Vec<(Key, String, u32)>,
    pub dictionary: Vec<Interface>,
}

/// A registered interface: a port or a mailbox end. (Called a "port"
/// internally either way: they share handles, keys and visibility.)
pub(crate) struct PortEntry {
    pub owner: u32,
    pub key: Key,
    pub label: String,
    pub kind: InterfaceKind,
    pub type_id: TypeId,
    pub type_name: &'static str,
    /// What the type is made of, if it can say (`Describe`).
    pub schema: Option<okami_core::TypeDesc>,
    pub merge: MergeMode,
    /// For merging inputs.
    pub clear: Option<ClearFn>,
    pub merge_fn: Option<MergeFn>,
    pub drain_fn: Option<DrainFn>,
    /// What its value type says about itself to late blocks.
    pub mark: Option<Mark>,
    /// An output's initial value, or an input's default. Moved into the
    /// workstream's storage when compiled. `None` for mailboxes.
    pub value: Option<crate::graph::Value>,
    /// For mailbox ends.
    pub mail: Option<MailFns>,
    pub delivery: Delivery,
    /// The tag this interface answers to, and the one it asks for (§5a).
    pub provides: Option<TagRef>,
    pub requests: Option<TagRef>,
    /// An input its block moves the value out of (`Io::take`).
    pub takes: bool,
}

pub(crate) struct Build {
    /// Tags this tree's handles (the same across rebuilds).
    pub tree: u32,
    /// Sparse: indexed by block index; holes are blocks of earlier builds.
    pub blocks: Vec<Option<BlockEntry>>,
    /// Sparse: indexed by port index.
    pub ports: Vec<Option<PortEntry>>,
    /// Block indices in registration order (parents before children).
    pub order: Vec<u32>,
    /// (output port, input port)
    pub links: Vec<(u32, u32)>,
    /// (outbox, inbox) within this tree.
    pub mail_links: Vec<(u32, u32)>,
    /// The links (of either list) that tags made.
    pub tag_links: Vec<(u32, u32)>,
    /// Requests no provider in this tree answered (mailbox ends among them
    /// may still be answered across workstreams by an engine).
    pub unresolved: Vec<u32>,
    /// The Begin, Parallel and End blocks, if the root is `Phased`.
    pub phases: Option<[u32; 3]>,
    /// Ordering without data: (block, block that runs after it). Made by
    /// [`Registrar::order`] and [`Registrar::run_after_late`].
    pub order_edges: Vec<(u32, u32)>,
    /// Late blocks (registered last) and where they look, in registration order.
    late: Vec<(u32, LateScope)>,
    /// A late block is registering (it may `connect_late`).
    in_late: bool,
    pub errors: Vec<BuildError>,
    /// Indices from the previous build, by identity.
    previous_blocks: HashMap<BlockId, u32>,
    previous_ports: HashMap<InterfaceId, u32>,
}

impl Build {
    /// Run every stage up to linking. `root_id` identifies the root block;
    /// every other ID derives from it. With `previous`, existing blocks and
    /// interfaces keep their indices.
    pub fn new(
        root: Box<dyn Block>,
        root_type: &'static str,
        root_id: BlockId,
        tree: u32,
        previous: Option<&Layout>,
    ) -> Result<Self, BuildError> {
        let mut build = Build {
            tree,
            blocks: Vec::new(),
            ports: Vec::new(),
            order: Vec::new(),
            links: Vec::new(),
            mail_links: Vec::new(),
            tag_links: Vec::new(),
            unresolved: Vec::new(),
            phases: None,
            order_edges: Vec::new(),
            late: Vec::new(),
            in_late: false,
            errors: Vec::new(),
            previous_blocks: previous.map(|p| p.block_index.clone()).unwrap_or_default(),
            previous_ports: previous.map(|p| p.port_index.clone()).unwrap_or_default(),
        };
        // Never reuse an index of the previous build (a kept block may still
        // hold a handle to it).
        let (block_floor, port_floor) = previous.map_or((0, 0), |p| (p.blocks.len(), p.ports.len()));
        build.blocks.resize_with(block_floor, || None);
        build.ports.resize_with(port_floor, || None);

        let root_index = build.alloc_block(root_id);
        build.place_block(root_index, BlockEntry::new(root_id, String::new(), String::new()));
        let mut root = root;
        let mut r = Registrar { build: &mut build, block: root_index };
        root.register_ports(&mut r);
        root.register(&mut r);
        let type_id = (*root).type_id();
        let entry = build.block_mut(root_index);
        entry.type_id = type_id;
        entry.type_name = root_type;
        entry.doc = root.doc();
        entry.block = Some(root);
        build.check()?;

        // Load: children before parents.
        for i in (0..build.order.len()).rev() {
            let index = build.order[i];
            let entry = build.block_mut(index);
            let (path, block_id) = (entry.path.clone(), entry.id);
            let block = entry.block.as_mut().expect("present outside link");
            block
                .load(&mut LoadContext { path: &path, id: block_id })
                .map_err(|source| BuildError::Load { path, source })?;
        }

        // Dictionaries: children first, so parents can include them.
        for i in (0..build.order.len()).rev() {
            let index = build.order[i];
            build.make_dictionary(index);
        }
        build.check()?;

        for i in 0..build.order.len() {
            let index = build.order[i];
            let mut block = build.block_mut(index).block.take().expect("present");
            let result = block.link(&mut Linker { build: &mut build, block: index });
            build.block_mut(index).block = Some(block);
            if let Err(source) = result {
                return Err(BuildError::Link { path: build.block(index).path.clone(), source });
            }
        }
        build.resolve_tags()?;
        build.register_late()?;
        Ok(build)
    }

    /// Late blocks, last (see [`crate::late`]): each gets the interfaces in
    /// its scope that are still unlinked and marked, declares its ports,
    /// links itself to them, and loads. Then dictionaries are rebuilt (late
    /// ports float up like any), and requests a late block answered are no
    /// longer unresolved.
    fn register_late(&mut self) -> Result<(), BuildError> {
        let late = std::mem::take(&mut self.late);
        if late.is_empty() {
            return Ok(());
        }
        let late_blocks: Vec<u32> = late.iter().map(|&(b, _)| b).collect();
        for (at, &(index, scope)) in late.iter().enumerate() {
            // Itself, and late blocks still to come, are not handed over;
            // those that came before are (what they left unlinked, e.g.
            // `PropagateTransforms`'s queries, for database load).
            let not_yet = &late_blocks[at..];
            let scope_root = match (scope, self.phases) {
                (LateScope::Parallel, Some([_, parallel, _])) => parallel,
                (LateScope::Parallel, None) => {
                    return Err(BuildError::Register {
                        path: self.block(index).path.clone(),
                        message: "a late block looking in the Parallel phase needs a phased root (Phased)".to_owned(),
                    });
                }
                (LateScope::Tree, _) => self.order[0],
            };
            // In registration order, so what a late block makes is the same
            // on every build.
            let scope = self.subtree(scope_root);
            let phase_of: HashMap<u32, Phase> = self
                .phases
                .into_iter()
                .flat_map(|roots| roots.into_iter().zip(Phase::ALL))
                .flat_map(|(root, phase)| self.subtree(root).into_iter().map(move |b| (b, phase)))
                .collect();
            let found: Vec<Unlinked> = self
                .order
                .iter()
                .copied()
                .filter(|b| scope.contains(b) && !not_yet.contains(b))
                .flat_map(|b| self.block(b).ports.clone())
                .filter(|&p| !self.is_linked(p))
                .filter_map(|p| {
                    let port = self.port(p);
                    Some(Unlinked {
                        port: AnyPort { index: p, tree: self.tree },
                        phase: phase_of.get(&port.owner).copied(),
                        kind: port.kind,
                        type_id: port.type_id,
                        type_name: port.type_name,
                        mark: port.mark.clone()?,
                        path: self.port_path(p),
                    })
                })
                .collect();

            let mut block = self.block_mut(index).block.take().expect("present");
            self.in_late = true;
            block.register_late(&mut Registrar { build: self, block: index }, &found);
            self.in_late = false;
            let (path, id) = (self.block(index).path.clone(), self.block(index).id);
            let loaded = block.load(&mut LoadContext { path: &path, id });
            self.block_mut(index).block = Some(block);
            loaded.map_err(|source| BuildError::Load { path, source })?;
            self.check()?;
        }
        for i in (0..self.order.len()).rev() {
            let index = self.order[i];
            self.make_dictionary(index);
        }
        self.check()?;
        let answered: Vec<u32> = self.unresolved.iter().copied().filter(|&p| self.is_linked(p)).collect();
        self.unresolved.retain(|p| !answered.contains(p));
        Ok(())
    }

    /// `block` and every block below it.
    fn subtree(&self, block: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut stack = vec![block];
        while let Some(b) = stack.pop() {
            out.push(b);
            stack.extend(self.block(b).children.iter().copied());
        }
        out
    }

    /// Link every interface that requests a tag and is still unlinked to
    /// the nearest enclosing provider (design §5a): walk up from its block;
    /// at each ancestor, the candidates are the providers that ancestor
    /// sees (in its children's dictionaries, as for explicit linking); the
    /// first ancestor with a candidate wins, and two there are an error.
    /// The walk stops where the request itself is no longer seen (`private`).
    fn resolve_tags(&mut self) -> Result<(), BuildError> {
        let parents: HashMap<u32, u32> =
            self.order.iter().flat_map(|&p| self.block(p).children.iter().map(move |&c| (c, p))).collect();
        // Registration order, so resolution (and any error) is deterministic.
        let requests: Vec<u32> = self
            .order
            .iter()
            .flat_map(|&b| self.block(b).ports.iter().copied())
            .filter(|&p| self.port(p).requests.is_some())
            .collect();
        for request in requests {
            if self.is_linked(request) {
                continue;
            }
            let (tag, wanted) = {
                let p = self.port(request);
                (p.requests.expect("filtered"), p.kind.partner())
            };
            let mut at = parents.get(&self.port(request).owner).copied();
            let mut resolved = false;
            while let Some(ancestor) = at {
                let seen = self.seen_by(ancestor);
                if !seen.contains(&request) {
                    break;
                }
                let candidates: Vec<u32> = seen
                    .into_iter()
                    .filter(|&c| c != request)
                    .filter(|&c| self.port(c).kind == wanted && self.port(c).provides.is_some_and(|t| t.id == tag.id))
                    .collect();
                match candidates.as_slice() {
                    [] => at = parents.get(&ancestor).copied(),
                    &[provider] => {
                        let (from, to) = match wanted {
                            InterfaceKind::Out | InterfaceKind::Outbox => (provider, request),
                            InterfaceKind::In | InterfaceKind::Inbox => (request, provider),
                        };
                        self.link(ancestor, from, to)
                            .map_err(|source| BuildError::Link { path: self.block(ancestor).path.clone(), source })?;
                        self.tag_links.push((from, to));
                        resolved = true;
                        break;
                    }
                    many => {
                        return Err(BuildError::AmbiguousTag {
                            path: self.port_path(request),
                            tag: tag.name,
                            candidates: many.iter().map(|&c| self.port_path(c)).collect(),
                        });
                    }
                }
            }
            if !resolved {
                self.unresolved.push(request);
            }
        }
        Ok(())
    }

    /// Whether `port` already takes part in a link on its own side.
    fn is_linked(&self, port: u32) -> bool {
        match self.port(port).kind {
            InterfaceKind::In => self.links.iter().any(|&(_, to)| to == port),
            InterfaceKind::Out => self.links.iter().any(|&(from, _)| from == port),
            InterfaceKind::Inbox => self.mail_links.iter().any(|&(_, to)| to == port),
            InterfaceKind::Outbox => self.mail_links.iter().any(|&(from, _)| from == port),
        }
    }

    /// The interfaces `block` sees: everything in its children's
    /// dictionaries, each once (aliases name a port twice).
    fn seen_by(&self, block: u32) -> Vec<u32> {
        let mut seen: Vec<u32> =
            self.block(block).children.iter().flat_map(|&c| self.block(c).dictionary.iter().map(|i| i.port)).collect();
        seen.sort_unstable();
        seen.dedup();
        seen
    }

    /// Whether `block` sees `port` in one of its children's dictionaries:
    /// what it may link.
    fn visible(&self, block: u32, port: u32) -> bool {
        self.block(block).children.iter().any(|&c| self.block(c).dictionary.iter().any(|i| i.port == port))
    }

    /// Link `from` → `to` on behalf of `block`, checking kinds, visibility,
    /// types and merge modes.
    fn link(&mut self, block: u32, from: u32, to: u32) -> Result<(), LinkError> {
        for port in [from, to] {
            if !self.visible(block, port) {
                return Err(LinkError::NotVisible(self.port_path(port)));
            }
        }
        self.link_anywhere(from, to)
    }

    /// Link `from` → `to`, checking kinds, types and merge modes but not
    /// visibility (late blocks reach into the whole tree).
    fn link_anywhere(&mut self, from: u32, to: u32) -> Result<(), LinkError> {
        let (f, t) = (self.port(from), self.port(to));
        let mail = match (f.kind, t.kind) {
            (InterfaceKind::Out, InterfaceKind::In) => false,
            (InterfaceKind::Outbox, InterfaceKind::Inbox) => true,
            _ => return Err(LinkError::WrongDirection(self.port_path(from), self.port_path(to))),
        };
        if f.type_id != t.type_id {
            return Err(LinkError::TypeMismatch {
                from: self.port_path(from),
                from_type: f.type_name,
                to: self.port_path(to),
                to_type: t.type_name,
            });
        }
        if mail {
            // Mailboxes fan in and out freely; linking the same pair twice
            // would only deliver every message twice.
            if !self.mail_links.contains(&(from, to)) {
                self.mail_links.push((from, to));
            }
            return Ok(());
        }
        if t.merge == MergeMode::Single && self.links.iter().any(|&(_, i)| i == to) {
            return Err(LinkError::AlreadyLinked(self.port_path(to)));
        }
        self.links.push((from, to));
        Ok(())
    }

    fn check(&mut self) -> Result<(), BuildError> {
        if self.errors.is_empty() { Ok(()) } else { Err(self.errors.remove(0)) }
    }

    pub fn block(&self, index: u32) -> &BlockEntry {
        self.blocks[index as usize].as_ref().expect("live block")
    }

    pub fn block_mut(&mut self, index: u32) -> &mut BlockEntry {
        self.blocks[index as usize].as_mut().expect("live block")
    }

    pub fn port(&self, index: u32) -> &PortEntry {
        self.ports[index as usize].as_ref().expect("live port")
    }

    /// Live ports with their indices.
    pub fn live_ports(&self) -> impl Iterator<Item = (u32, &PortEntry)> {
        self.ports.iter().enumerate().filter_map(|(i, p)| Some((i as u32, p.as_ref()?)))
    }

    /// The index for block `id`: its previous index, or a fresh one.
    fn alloc_block(&mut self, id: BlockId) -> u32 {
        let fresh = self.blocks.len() as u32;
        let index = match self.previous_blocks.get(&id) {
            Some(&index) if self.blocks.get(index as usize).is_some_and(Option::is_none) => index,
            _ => fresh,
        };
        if index == fresh {
            self.blocks.push(None);
        }
        index
    }

    fn place_block(&mut self, index: u32, entry: BlockEntry) {
        self.blocks[index as usize] = Some(entry);
        self.order.push(index);
    }

    /// The index for interface `id`: its previous index, or a fresh one.
    fn alloc_port(&mut self, id: InterfaceId) -> u32 {
        let fresh = self.ports.len() as u32;
        let index = match self.previous_ports.get(&id) {
            Some(&index) if self.ports.get(index as usize).is_some_and(Option::is_none) => index,
            _ => fresh,
        };
        if index == fresh {
            self.ports.push(None);
        }
        index
    }

    /// For display: the port's labels from the root.
    pub fn port_path(&self, port: u32) -> String {
        let p = self.port(port);
        join(&self.block(p.owner).path, &p.label)
    }

    fn make_dictionary(&mut self, index: u32) {
        let entry = self.block(index);
        let hidden = |port: u32| entry.hidden.contains(&port);
        let mut dictionary: Vec<Interface> = Vec::new();
        for &port in entry.ports.iter().filter(|&&p| !hidden(p)) {
            let p = self.port(port);
            dictionary.push(self.interface(InterfaceId { block: entry.id, key: p.key }, p.label.clone(), port));
        }
        for &child in &entry.children {
            let child = self.block(child);
            for interface in child.dictionary.iter().filter(|i| !hidden(i.port)) {
                dictionary.push(Interface { path: join(&child.label, &interface.path), ..interface.clone() });
            }
        }
        let mut errors = Vec::new();
        for (key, label, port) in &entry.aliases {
            if dictionary.iter().any(|i| i.port == *port) {
                let id = InterfaceId { block: entry.id, key: *key };
                dictionary.push(self.interface(id, label.clone(), *port));
            } else {
                errors.push(format!("alias {label:?} points at an interface this block doesn't expose"));
            }
        }
        let path = entry.path.clone();
        self.errors.extend(errors.into_iter().map(|message| BuildError::Register { path: path.clone(), message }));
        self.block_mut(index).dictionary = dictionary;
    }

    fn interface(&self, id: InterfaceId, path: String, port: u32) -> Interface {
        let p = self.port(port);
        Interface { id, path, kind: p.kind, type_name: p.type_name, merge: p.merge, port, type_id: p.type_id }
    }
}

/// `a/b`, or just `b` when `a` is empty (the root).
pub(crate) fn join(a: &str, b: &str) -> String {
    if a.is_empty() { b.to_owned() } else { format!("{a}/{b}") }
}

impl BlockEntry {
    fn new(id: BlockId, label: String, path: String) -> Self {
        Self {
            block: None,
            id,
            type_id: TypeId::of::<()>(),
            type_name: "",
            doc: "",
            label,
            path,
            children: Vec::new(),
            ports: Vec::new(),
            hidden: Vec::new(),
            aliases: Vec::new(),
            dictionary: Vec::new(),
        }
    }
}

// ---- registration ------------------------------------------------------------------

/// Handed to [`Block::register`]: declares the block's interfaces and
/// children. Each takes a [`Spec`] (key + label); `"name".into()` keys by
/// the name's hash and labels with the name.
pub struct Registrar<'a> {
    build: &'a mut Build,
    block: u32,
}

impl Registrar<'_> {
    /// This block's identity.
    pub fn id(&self) -> BlockId {
        self.build.block(self.block).id
    }

    /// For display: this block's labels from the root (`""` for the root).
    pub fn path(&self) -> &str {
        &self.build.block(self.block).path
    }

    /// An input that accepts one link. `default` is its value while
    /// unconnected: an unconnected input is a knob.
    pub fn input<T: Send + Sync + 'static>(&mut self, spec: impl Into<Spec>, default: T) -> In<T> {
        let entry = PortEntry { value: Some(Box::new(default)), ..PortEntry::new::<T>(InterfaceKind::In) };
        In::new(self.add(spec.into(), entry), self.build.tree)
    }

    /// An input that merges several links with `mode` (`Sum`, `Append`).
    /// `default` is its value while nothing is linked; with links, it is
    /// cleared and the sources are merged in every step.
    pub fn input_merged<T: Merge>(&mut self, spec: impl Into<Spec>, default: T, mode: MergeMode) -> In<T> {
        let spec = spec.into();
        if !T::supports(mode) {
            self.error(format!("input {:?}: {} doesn't support {mode:?}", spec.label, std::any::type_name::<T>()));
        }
        let entry = PortEntry {
            value: Some(Box::new(default)),
            merge: mode,
            clear: Some(clear_erased::<T> as ClearFn),
            merge_fn: Some(merge_erased::<T> as MergeFn),
            drain_fn: Some(drain_erased::<T> as DrainFn),
            ..PortEntry::new::<T>(InterfaceKind::In)
        };
        In::new(self.add(spec, entry), self.build.tree)
    }

    /// An output, holding `initial` until the block first writes it.
    pub fn output<T: Send + Sync + 'static>(&mut self, spec: impl Into<Spec>, initial: T) -> Out<T> {
        let entry = PortEntry { value: Some(Box::new(initial)), ..PortEntry::new::<T>(InterfaceKind::Out) };
        Out::new(self.add(spec.into(), entry), self.build.tree)
    }

    /// An inbox: receives messages from any number of outboxes, in this
    /// workstream or others. `delivery`: keep every message (never
    /// dropped; a real-time workstream's inboxes are fixed at the capacity
    /// and drop the oldest when full) or only the latest.
    pub fn inbox<M: Message>(&mut self, spec: impl Into<Spec>, delivery: Delivery) -> Inbox<M> {
        let entry = PortEntry { mail: Some(mail_fns::<M>()), delivery, ..PortEntry::new::<M>(InterfaceKind::Inbox) };
        Inbox::new(self.add(spec.into(), entry), self.build.tree)
    }

    /// An outbox: sends messages to every inbox linked to it (none: they're
    /// dropped). Never blocks.
    pub fn outbox<M: Message>(&mut self, spec: impl Into<Spec>) -> Outbox<M> {
        let entry = PortEntry { mail: Some(mail_fns::<M>()), ..PortEntry::new::<M>(InterfaceKind::Outbox) };
        Outbox::new(self.add(spec.into(), entry), self.build.tree)
    }

    /// Add `block` as a child. Its ID is derived from this block's ID and
    /// `spec.key`, so it's the same on every build. It registers right
    /// away; its non-private interfaces float up into this block's
    /// dictionary.
    pub fn child<B: Block>(&mut self, spec: impl Into<Spec>, block: B) -> Child<B> {
        let spec = spec.into();
        let id = self.id().child(spec.key);
        self.child_with_id(id, spec.label, block)
    }

    /// Add `block` as a child with an explicit ID: for children created
    /// from data (a patch file), whose IDs are stored with them.
    pub fn child_with_id<B: Block>(
        &mut self,
        id: BlockId,
        label: impl Into<std::borrow::Cow<'static, str>>,
        block: B,
    ) -> Child<B> {
        let index = self.add_child(id, label.into().into_owned(), Box::new(block), std::any::type_name::<B>());
        Child::new(index, self.build.tree)
    }

    /// Add a child whose type isn't known here (e.g. blocks collected from
    /// several modules). `type_name` is for display. There's no typed
    /// handle: link it by tag, or by ID.
    pub fn child_boxed(&mut self, spec: impl Into<Spec>, block: Box<dyn Block>, type_name: &'static str) -> BlockId {
        let spec = spec.into();
        let id = self.id().child(spec.key);
        self.add_child(id, spec.label.into_owned(), block, type_name);
        id
    }

    fn add_child(&mut self, id: BlockId, label: String, mut block: Box<dyn Block>, type_name: &'static str) -> u32 {
        let taken = self.build.blocks.iter().flatten().any(|b| b.id == id);
        if taken {
            self.error(format!("two blocks have the same ID {id} (the second is labelled {label:?})"));
        }
        let path = join(self.path(), &label);
        // A duplicate gets a fresh index so it can't overwrite the first.
        let index = if taken {
            self.build.blocks.push(None);
            self.build.blocks.len() as u32 - 1
        } else {
            self.build.alloc_block(id)
        };
        self.build.place_block(index, BlockEntry::new(id, label, path));
        self.build.block_mut(self.block).children.push(index);
        let mut r = Registrar { build: self.build, block: index };
        block.register_ports(&mut r);
        block.register(&mut r);
        let type_id = (*block).type_id();
        let entry = self.build.block_mut(index);
        entry.type_id = type_id;
        entry.type_name = type_name;
        entry.doc = block.doc();
        entry.block = Some(block);
        index
    }

    /// A child registered earlier, as its own type, to read its handles
    /// (e.g. to mark one private or alias it). Panics if the handle isn't
    /// a child of this type, a mistake in the block's code.
    pub fn get<B: Block>(&self, child: Child<B>) -> &B {
        child_of(self.build, child)
    }

    /// Record what `port` carries, for inspection tools. `#[derive(Ports)]`
    /// calls this for every port whose type implements
    /// [`Describe`](crate::Describe).
    #[doc(hidden)]
    pub fn describe(&mut self, port: impl PortHandle, desc: Option<okami_core::TypeDesc>) {
        if let Some(Some(entry)) = self.build.ports.get_mut(port.port_index() as usize) {
            entry.schema = desc;
        }
    }

    /// Keep `port` (this block's own, or one a child exposes) out of this
    /// block's dictionary. This block can still link it; its parent can't
    /// see it.
    pub fn private(&mut self, port: impl PortHandle) {
        let port = port.port_index();
        self.build.block_mut(self.block).hidden.push(port);
    }

    /// Let `port` (this block's own) answer requests for `tag` (§5a). An
    /// output or outbox provides to inputs or inboxes that request the
    /// tag; an input or inbox provides to outputs or outboxes. The tag's
    /// type must be what the port carries.
    pub fn provide<H: PortHandle + PortValue>(&mut self, port: H, tag: Tag<H::Value>) {
        if let Some(entry) = self.own_port(port.port_index()) {
            entry.provides = Some(tag.untyped());
        }
    }

    /// If `port` (this block's own) is still unlinked after every block's
    /// `link`, link it to the nearest provider of `tag` (§5a). With no
    /// provider it stays unlinked (an input keeps its default) and the
    /// build reports an [`UnresolvedTag`] warning.
    pub fn request<H: PortHandle + PortValue>(&mut self, port: H, tag: Tag<H::Value>) {
        if let Some(entry) = self.own_port(port.port_index()) {
            entry.requests = Some(tag.untyped());
        }
    }

    /// Let this block move `input`'s value out with
    /// [`Io::take`](crate::Io::take) instead of reading it, leaving the
    /// type's default behind: for handing on something that owns memory
    /// (a world to fill) without copying it. The output it's linked to must
    /// feed no other input (a build error otherwise), so nobody else finds
    /// the value gone. Unlinked, it takes the knob's value.
    pub fn takes<T>(&mut self, input: In<T>) {
        let index = input.port_index();
        let block = self.block;
        match self.build.ports.get_mut(index as usize) {
            Some(Some(p)) if p.owner == block && p.kind == InterfaceKind::In => p.takes = true,
            _ => self.error("`takes` goes on the block's own inputs".to_owned()),
        }
    }

    /// Add `block` as a **late** child (see [`crate::late`]): it registers
    /// like any child now, and again, with
    /// [`Block::register_late`](crate::Block::register_late), once the rest
    /// of the tree has linked and resolved its tags, to declare ports for
    /// the unlinked, marked interfaces in `scope`.
    pub fn late_child<B: Block>(&mut self, spec: impl Into<Spec>, block: B, scope: LateScope) -> Child<B> {
        let child = self.child(spec, block);
        self.build.late.push((child.index, scope));
        child
    }

    /// Run `then` after `first` (two of this block's children), though no
    /// link says so: for blocks that share something links don't show
    /// (database load and store share a world). Within one phase only.
    pub fn order<A, B>(&mut self, first: Child<A>, then: Child<B>) {
        let own = |c: u32| self.build.blocks.get(c as usize).is_some_and(Option::is_some);
        if !own(first.index) || !own(then.index) {
            self.error("`order` takes two registered children".to_owned());
            return;
        }
        self.build.order_edges.push((first.index, then.index));
    }

    /// Run this (late) block after the block that owns `port`, though no
    /// link says so: only in [`Block::register_late`](crate::Block::register_late),
    /// for a port it was handed (database store runs after every block that
    /// reads the world). A port in a later phase is a build error, as a
    /// link pointing back would be.
    pub fn run_after_late(&mut self, port: impl PortHandle) -> Result<(), LinkError> {
        if !self.build.in_late {
            return Err(LinkError::NotLate);
        }
        let Some(Some(entry)) = self.build.ports.get(port.port_index() as usize) else {
            return Err(LinkError::Unregistered);
        };
        let edge = (entry.owner, self.block);
        if edge.0 != edge.1 && !self.build.order_edges.contains(&edge) {
            self.build.order_edges.push(edge);
        }
        Ok(())
    }

    /// An output whose type is only known at run time (a late block's):
    /// starts as the type's default.
    pub fn output_of(&mut self, spec: impl Into<Spec>, ty: &PortType) -> AnyPort {
        let entry = PortEntry {
            value: Some((ty.make)()),
            type_id: ty.type_id,
            type_name: ty.type_name,
            ..PortEntry::new::<()>(InterfaceKind::Out)
        };
        AnyPort { index: self.add(spec.into(), entry), tree: self.build.tree }
    }

    /// An input whose type is only known at run time, merging its links
    /// with `mode` (`Single`, or a mode the type supports: see
    /// [`PortType::merging`]).
    pub fn input_of(&mut self, spec: impl Into<Spec>, ty: &PortType, mode: MergeMode) -> AnyPort {
        let spec = spec.into();
        let mut entry = PortEntry {
            value: Some((ty.make)()),
            type_id: ty.type_id,
            type_name: ty.type_name,
            ..PortEntry::new::<()>(InterfaceKind::In)
        };
        if mode != MergeMode::Single {
            match ty.merging {
                Some((supports, clear, merge, drain)) if supports(mode) => {
                    entry = PortEntry {
                        merge: mode,
                        clear: Some(clear),
                        merge_fn: Some(merge),
                        drain_fn: Some(drain),
                        ..entry
                    };
                }
                _ => self.error(format!("input {:?}: {} doesn't support {mode:?}", spec.label, ty.type_name)),
            }
        }
        AnyPort { index: self.add(spec, entry), tree: self.build.tree }
    }

    /// Link `from` → `to` (output → input, outbox → inbox) anywhere in the
    /// tree, ignoring who sees what: only for a late block, in
    /// [`Block::register_late`](crate::Block::register_late). Shown as
    /// hidden wiring, like links made by tags.
    pub fn connect_late(&mut self, from: impl PortHandle, to: impl PortHandle) -> Result<(), LinkError> {
        if !self.build.in_late {
            return Err(LinkError::NotLate);
        }
        let (from, to) = (from.port_index(), to.port_index());
        for port in [from, to] {
            if self.build.ports.get(port as usize).is_none_or(Option::is_none) {
                return Err(LinkError::Unregistered);
            }
        }
        self.build.link_anywhere(from, to)?;
        self.build.tag_links.push((from, to));
        Ok(())
    }

    /// Say what `port`'s value type tells late blocks ([`Marked`]).
    /// `#[derive(Ports)]` does this for every port and mailbox.
    pub fn mark<H: PortHandle + PortValue>(&mut self, port: H)
    where
        H::Value: Marked,
    {
        self.set_mark(port, Some(<H::Value as Marked>::mark()));
    }

    #[doc(hidden)]
    pub fn set_mark(&mut self, port: impl PortHandle, mark: Option<Mark>) {
        if let Some(Some(entry)) = self.build.ports.get_mut(port.port_index() as usize) {
            entry.mark = mark;
        }
    }

    /// Mark `blocks` (this root's children) as the workstream's Begin, Parallel
    /// and End phases. Only `Phased` does this.
    pub(crate) fn mark_phases(&mut self, blocks: [u32; 3]) {
        if self.build.order.first() == Some(&self.block) {
            self.build.phases = Some(blocks);
        } else {
            self.error("only a workstream's root can have phases (a Phased block must be the root)".to_owned());
        }
    }

    /// This block's own port `index`, or an error recorded.
    fn own_port(&mut self, index: u32) -> Option<&mut PortEntry> {
        let block = self.block;
        let own = matches!(self.build.ports.get(index as usize), Some(Some(p)) if p.owner == block);
        if !own {
            self.error("tags go on the block's own ports and mailboxes".to_owned());
            return None;
        }
        self.build.ports[index as usize].as_mut()
    }

    /// Also expose `port` (own, or exposed by a child) as an interface of
    /// this block, under its own key and label: a second identity for the
    /// same interface, not a link.
    pub fn alias(&mut self, spec: impl Into<Spec>, port: impl PortHandle) {
        let spec = spec.into();
        self.check_key(spec.key, &spec.label);
        let port = port.port_index();
        self.build.block_mut(self.block).aliases.push((spec.key, spec.label.into_owned(), port));
    }

    fn add(&mut self, spec: Spec, entry: PortEntry) -> u32 {
        let clash = self.check_key(spec.key, &spec.label);
        let index = if clash {
            self.build.ports.push(None);
            self.build.ports.len() as u32 - 1
        } else {
            self.build.alloc_port(InterfaceId { block: self.id(), key: spec.key })
        };
        self.build.ports[index as usize] =
            Some(PortEntry { owner: self.block, key: spec.key, label: spec.label.into_owned(), ..entry });
        self.build.block_mut(self.block).ports.push(index);
        index
    }

    /// Keys identify interfaces within a block, so they must be unique
    /// (across ports, mailboxes and aliases). Labels may repeat. Returns
    /// whether `key` clashes.
    fn check_key(&mut self, key: Key, label: &str) -> bool {
        let entry = self.build.block(self.block);
        let clash = entry
            .ports
            .iter()
            .map(|&p| (self.build.port(p).key, self.build.port(p).label.clone()))
            .chain(entry.aliases.iter().map(|(k, l, _)| (*k, l.clone())))
            .find(|(k, _)| *k == key);
        if let Some((_, other)) = &clash {
            self.error(format!("{label:?} and {other:?} have the same key {key:?} (give one an explicit id)"));
        }
        clash.is_some()
    }

    fn error(&mut self, message: String) {
        let path = self.path().to_owned();
        self.build.errors.push(BuildError::Register { path, message });
    }
}

impl PortEntry {
    /// An entry of `kind` carrying `T`, everything else empty; owner, key
    /// and label are filled in by `Registrar::add`.
    fn new<T: 'static>(kind: InterfaceKind) -> Self {
        Self {
            owner: u32::MAX,
            key: Key::new(0),
            label: String::new(),
            kind,
            type_id: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
            schema: None,
            merge: MergeMode::Single,
            clear: None,
            merge_fn: None,
            drain_fn: None,
            mark: None,
            value: None,
            mail: None,
            delivery: Delivery::default(),
            provides: None,
            requests: None,
            takes: false,
        }
    }
}

// ---- loading -----------------------------------------------------------------------

/// Handed to [`Block::load`].
pub struct LoadContext<'a> {
    path: &'a str,
    id: BlockId,
}

impl LoadContext<'_> {
    /// The loading block's identity.
    pub fn id(&self) -> BlockId {
        self.id
    }

    /// For display: the loading block's labels from the root.
    pub fn path(&self) -> &str {
        self.path
    }
}

// ---- linking -----------------------------------------------------------------------

/// Handed to [`Block::link`]: connects the block's children to each other.
///
/// `&l[self.child]` gives a child back as its own type, to read its handles:
/// `l.connect(l[self.osc].out, l[self.filter].input)`.
pub struct Linker<'a> {
    build: &'a mut Build,
    block: u32,
}

impl Linker<'_> {
    /// Link an output to an input. Both must be exposed by children of this
    /// block (at any depth, unless something marked them private).
    pub fn connect<T: 'static>(&mut self, from: Out<T>, to: In<T>) -> Result<(), LinkError> {
        let (from, to) = (self.local(&from)?, self.local(&to)?);
        self.link(from, to)
    }

    /// Link an outbox to an inbox (both exposed by children). Several
    /// outboxes may feed one inbox, and one outbox may feed several inboxes.
    pub fn connect_mail<M: 'static>(&mut self, from: Outbox<M>, to: Inbox<M>) -> Result<(), LinkError> {
        let (from, to) = (self.local(&from)?, self.local(&to)?);
        self.link(from, to)
    }

    /// Link by ID, for wiring that comes from data (a patch file, the
    /// editor): output → input or outbox → inbox. Types are checked when
    /// linking.
    pub fn connect_ids(&mut self, from: InterfaceId, to: InterfaceId) -> Result<(), LinkError> {
        let from = self.lookup(from)?;
        let to = self.lookup(to)?;
        self.link(from, to)
    }

    /// The linking block's identity.
    pub fn id(&self) -> BlockId {
        self.build.block(self.block).id
    }

    /// A child's identity (to build [`InterfaceId`]s for `connect_ids`).
    pub fn id_of<B: Block>(&self, child: Child<B>) -> BlockId {
        child_of(self.build, child);
        self.build.block(child.index).id
    }

    /// The interfaces this block's children expose (what `connect_ids`
    /// accepts), with display paths relative to this block.
    pub fn available(&self) -> Vec<Interface> {
        let entry = self.build.block(self.block);
        entry
            .children
            .iter()
            .flat_map(|&c| {
                let child = self.build.block(c);
                child.dictionary.iter().map(|i| Interface { path: join(&child.label, &i.path), ..i.clone() })
            })
            .collect()
    }

    fn local(&self, handle: &impl PortHandle) -> Result<u32, LinkError> {
        if handle.port_tree() == u32::MAX {
            Err(LinkError::Unregistered)
        } else if handle.port_tree() != self.build.tree {
            Err(LinkError::ForeignHandle)
        } else if self.build.ports.get(handle.port_index() as usize).is_none_or(Option::is_none) {
            // A handle of an earlier build whose interface no longer exists.
            Err(LinkError::Unregistered)
        } else {
            Ok(handle.port_index())
        }
    }

    fn lookup(&self, id: InterfaceId) -> Result<u32, LinkError> {
        let entry = self.build.block(self.block);
        entry
            .children
            .iter()
            .flat_map(|&c| &self.build.block(c).dictionary)
            .find(|i| i.id == id)
            .map(|i| i.port)
            .ok_or(LinkError::UnknownInterface(id))
    }

    fn link(&mut self, from: u32, to: u32) -> Result<(), LinkError> {
        self.build.link(self.block, from, to)
    }
}

impl<B: Block> Index<Child<B>> for Linker<'_> {
    type Output = B;

    /// The child as its own type. Panics if the handle isn't a child of
    /// this type, a mistake in the block's code caught while building.
    fn index(&self, child: Child<B>) -> &B {
        child_of(self.build, child)
    }
}

fn child_of<B: Block>(build: &Build, child: Child<B>) -> &B {
    let block = (child.tree == build.tree)
        .then(|| build.blocks.get(child.index as usize)?.as_ref()?.block.as_deref())
        .flatten();
    block
        .and_then(|b| (b as &dyn Any).downcast_ref::<B>())
        .unwrap_or_else(|| panic!("{child:?} isn't a registered child of this type in this tree"))
}
