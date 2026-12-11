//! `EngineSnapshot` (okami-block) → `EngineGraph` (okami-protocol).
//!
//! A function, not a `From` impl: Rust's orphan rule only allows `impl
//! From<A> for B` in the crate defining A or B, and this crate defines
//! neither.

use okami_block::{BlockId, EngineSnapshot, InterfaceId, InterfaceKind, MergeMode};
use okami_block::describe::{Field, Shape, TypeDesc};
use okami_protocol::{
    BlockNode, EngineGraph, EngineMailLink, FieldSchema, InterfaceNode, Link, TypeSchema, VariantSchema,
    WorkstreamGraph,
};

/// A block ID as it travels.
pub fn block_id(id: BlockId) -> String {
    id.to_string()
}

/// An interface ID as it travels: `"<uuid>:<key hex>"`.
pub fn interface_id(id: InterfaceId) -> String {
    format!("{}:{:016x}", id.block, id.key.get())
}

/// A type description as it travels.
pub fn schema(desc: &TypeDesc) -> TypeSchema {
    let fields = |fields: &[Field]| -> Vec<FieldSchema> {
        fields.iter().map(|f| FieldSchema { name: f.name.to_owned(), ty: schema(&f.ty) }).collect()
    };
    let mut out = TypeSchema {
        name: desc.name.to_owned(),
        kind: String::new(),
        fields: Vec::new(),
        variants: Vec::new(),
        item: None,
    };
    out.kind = match &desc.shape {
        Shape::Value => "value",
        Shape::Struct(f) => {
            out.fields = fields(f);
            "struct"
        }
        Shape::Enum(variants) => {
            out.variants =
                variants.iter().map(|v| VariantSchema { name: v.name.to_owned(), fields: fields(&v.fields) }).collect();
            "enum"
        }
        Shape::List(item) => {
            out.item = Some(Box::new(schema(item)));
            "list"
        }
        Shape::Unknown => "unknown",
    }
    .to_owned();
    out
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
        MergeMode::Drain => "drain",
        MergeMode::Sum => "sum",
    }
}

/// The wire form of `s`.
pub fn graph(s: &EngineSnapshot) -> EngineGraph {
    let link = |l: &okami_block::Link| Link { from: interface_id(l.from), to: interface_id(l.to), by_tag: l.by_tag };
    EngineGraph {
        revision: s.revision,
        workstreams: s
            .workstreams
            .iter()
            .map(|w| WorkstreamGraph {
                id: w.id.get(),
                label: w.label.clone(),
                icon: w.icon.clone(),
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
                        phase: b.phase.map(|p| p.name().to_owned()),
                        doc: b.doc.to_owned(),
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
                                schema: i.schema.as_ref().map(schema),
                                provides: i.provides.map(|t| t.name.to_owned()),
                                requests: i.requests.map(|t| t.name.to_owned()),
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
            .map(|l| EngineMailLink { from: interface_id(l.from), to: l.to.map(interface_id), by_tag: l.by_tag })
            .collect(),
        unresolved_tags: s.unresolved.iter().map(ToString::to_string).collect(),
    }
}
