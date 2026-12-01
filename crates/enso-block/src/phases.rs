//! Workstream phases: **Begin, Work, End** (design §3a, decisions 28–29).
//!
//! ```text
//!  Phased (root)
//!  ├── begin   on the workstream's thread: waits / paces, drains inputs,
//!  │           provides per-step values by tag
//!  ├── work    the computation (later: run by a thread pool)
//!  └── end     publishes results; may provide SHOULD_LOOP
//! ```
//!
//! Every block of `begin`'s subtree runs before every block of `work`'s,
//! and those before `end`'s, whatever the links say; a port link pointing
//! back (from a later phase to an earlier one) is a build error. After a
//! step, the workstream steps again only if `end` exposes a `bool` output
//! tagged [`SHOULD_LOOP`] and it's `true` ([`Workstream::should_loop`]).
//!
//! [`Workstream::should_loop`]: crate::Workstream::should_loop

use crate::{Block, Child, Ports, Registrar, Tag};

/// The tag of the `bool` output, exposed by a workstream's End phase, that
/// asks for another step. Absent or `false`: the workstream has finished.
pub const SHOULD_LOOP: Tag<bool> = Tag::named("enso_block::should_loop");

/// Which phase of a workstream a block belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Phase {
    Begin,
    Work,
    End,
}

impl Phase {
    pub const ALL: [Phase; 3] = [Phase::Begin, Phase::Work, Phase::End];

    /// `begin`, `work` or `end`: the phase's child label, and its name on
    /// the wire.
    pub fn name(self) -> &'static str {
        match self {
            Phase::Begin => "begin",
            Phase::Work => "work",
            Phase::End => "end",
        }
    }
}

/// A workstream's root with the three phases as children, labelled
/// `begin`, `work` and `end`:
///
/// ```ignore
/// let ws = Workstream::build(Phased::new(Every::new(60.0), Scene::default(), Repeat))?;
/// let scene = ws.work::<Scene>().unwrap();   // the Work block, as its own type
/// ```
///
/// The root links nothing itself: phases reach each other by tag (or
/// their own children's links), as any siblings do.
pub struct Phased<B, W, E> {
    parts: Option<(B, W, E)>,
    pub begin: Child<B>,
    pub work: Child<W>,
    pub end: Child<E>,
}

impl<B: Block, W: Block, E: Block> Phased<B, W, E> {
    pub fn new(begin: B, work: W, end: E) -> Self {
        Self { parts: Some((begin, work, end)), begin: Child::default(), work: Child::default(), end: Child::default() }
    }
}

impl<B: Block, W: Block, E: Block> Ports for Phased<B, W, E> {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}
}

impl<B: Block, W: Block, E: Block> Block for Phased<B, W, E> {
    fn register(&mut self, r: &mut Registrar) {
        // Registered once per build; a rebuild brings a fresh `Phased`.
        let Some((begin, work, end)) = self.parts.take() else { return };
        self.begin = r.child(Phase::Begin.name(), begin);
        self.work = r.child(Phase::Work.name(), work);
        self.end = r.child(Phase::End.name(), end);
        r.mark_phases([self.begin.index, self.work.index, self.end.index]);
    }
}

/// An End block that always asks for another step: a workstream that
/// runs until it's halted (or rebuilt).
#[derive(Default)]
pub struct Repeat {
    should_loop: crate::Out<bool>,
}

impl Ports for Repeat {
    fn register_ports(&mut self, r: &mut Registrar<'_>) {
        self.should_loop = r.output("should_loop", true);
        r.provide(self.should_loop, SHOULD_LOOP);
    }
}

impl Block for Repeat {}

/// An empty phase (a Begin or End with nothing to do).
#[derive(Default)]
pub struct Nothing;

impl Ports for Nothing {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}
}

impl Block for Nothing {}
