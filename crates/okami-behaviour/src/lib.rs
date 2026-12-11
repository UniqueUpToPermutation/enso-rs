//! Behaviours (docs/design/behaviours.md): graphs of nodes, written in a
//! scene file under `[behaviours.<name>]`, that an entity runs when a
//! signal reaches it: `on_tick` every step, `on_start` once, `on` a signal
//! another behaviour sent. Exec wires (`then`) run actions in order (set a
//! component, play an animation, fire a state machine's trigger, send a
//! signal, branch); pure nodes compute the values they need.
//!
//! Plain data and an interpreter, generic over the entity type: the ECS's
//! `Behaviour` component holds a [`Graph`], and the sim's `RunBehaviours`
//! block calls [`run`] for each signal, reading the world through
//! [`World`]. A run only returns what it did ([`Effect`]s), so any number
//! can run at once.

pub mod catalogue;
mod graph;
mod run;
mod value;

pub use graph::{Event, Graph, TRANSFORM_FIELDS};
pub use run::{Effect, MAX_ACTIONS, Signal, World, run};
pub use value::{BinOp, UnOp, Value};
