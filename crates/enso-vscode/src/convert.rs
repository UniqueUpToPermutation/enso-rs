//! `EngineSnapshot` (enso-block) → `EngineGraph` (enso-protocol).
//!
//! A function, not a `From` impl: Rust's orphan rule only allows `impl
//! From<A> for B` in the crate defining A or B, and this crate defines
//! neither.

use enso_block::{BlockId, EngineSnapshot, InterfaceId, InterfaceKind, MergeMode};
use enso_protocol::{BlockNode, EngineGraph, EngineMailLink, InterfaceNode, Link, WorkstreamGraph};

/// A block ID as it travels.
pub fn block_id(id: BlockId) -> String {
    id.to_string()
}

/// An interface ID as it travels: `"<uuid>:<key hex>"`.
pub fn interface_id(id: InterfaceId) -> String {
    format!("{}:{:016x}", id.block, id.key.get())
}

fn kind(kind: InterfaceKind) -> &'static str {
    match kind {
        InterfaceKind::In => "in",
        InterfaceKind::Out => "out",
        InterfaceKind::Inbox => "inbox",
        InterfaceKind::Outbox => "outbox",
    }
}

fn merge(mode: MergeMode) -> &'static str {
    match mode {
        MergeMode::Single => "single",
        MergeMode::Append => "append",
        MergeMode::Sum => "sum",
    }
}

/// The wire form of `s`.
pub fn graph(s: &EngineSnapshot) -> EngineGraph {
    let link = |l: &enso_block::Link| Link { from: interface_id(l.from), to: interface_id(l.to) };
    EngineGraph {
        revision: s.revision,
        workstreams: s
            .workstreams
            .iter()
            .map(|w| WorkstreamGraph {
                id: w.id.get(),
                label: w.label.clone(),
                realtime: w.realtime,
                root: block_id(w.root),
                blocks: w
                    .blocks
                    .iter()
                    .map(|b| BlockNode {
                        id: block_id(b.id),
                        label: b.label.clone(),
                        path: b.path.clone(),
                        type_name: b.type_name.to_owned(),
                        parent: b.parent.map(block_id),
                        children: b.children.iter().copied().map(block_id).collect(),
                        order: b.order,
                        interfaces: b
                            .interfaces
                            .iter()
                            .map(|i| InterfaceNode {
                                id: interface_id(i.id),
                                label: i.label.clone(),
                                path: i.path.clone(),
                                kind: kind(i.kind).to_owned(),
                                type_name: i.type_name.to_owned(),
                                merge: merge(i.merge).to_owned(),
                                exposed: i.exposed,
                                knob: i.knob,
                            })
                            .collect(),
                    })
                    .collect(),
                links: w.links.iter().map(link).collect(),
                mail_links: w.mail_links.iter().map(link).collect(),
            })
            .collect(),
        mail_links: s
            .mail_links
            .iter()
            .map(|l| EngineMailLink { from: interface_id(l.from), to: l.to.map(interface_id) })
            .collect(),
    }
}
