//! # enso-protocol
//!
//! The wire protocol between enso (the client) and an inspection host
//! (the VS Code extension). Plain serde types and nothing else, so it
//! builds everywhere, including WebAssembly: the app sends these and the
//! extension's graph view (`enso-inspector`, in a webview) reads them.
//! Specified in `docs/agents/enso-remote.md`;
//! keep that page and `tools/vscode-enso` in step with this file.
//!
//! One JSON object per line (UTF-8, `\n`-terminated), each with a `type`
//! field. Unknown types and unknown fields are ignored on both sides, so
//! either side can grow without breaking the other. A breaking change bumps
//! [`PROTOCOL_VERSION`].
//!
//! IDs travel as strings: block IDs as UUIDs, interface IDs as
//! `"<uuid>:<key as 16 hex digits>"`. (Keys are 64-bit; JavaScript numbers
//! would silently round them.)

use serde::{Deserialize, Serialize};

/// Sent in [`ClientMessage::Hello`]. Bump on incompatible changes.
pub const PROTOCOL_VERSION: u32 = 1;

/// enso → host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// First message on every connection.
    Hello {
        protocol: u32,
        /// Shown by the host, e.g. `"enso"`.
        app: String,
        /// Tells several running copies apart.
        pid: u32,
    },
    /// The engine's whole structure. Sent after `hello`, whenever it
    /// changes, and when the host asks.
    Snapshot { engine: EngineGraph },
}

/// host → enso.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    /// Send the current snapshot again.
    RequestSnapshot,
    /// Anything this version doesn't know (ignored).
    #[serde(other)]
    Unknown,
}

/// The block engine's structure (`enso_block::EngineSnapshot`) on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineGraph {
    pub revision: u64,
    pub workstreams: Vec<WorkstreamGraph>,
    /// Mailbox links the engine made, usually across workstreams. `to` is
    /// `null` for a listener outside any block.
    pub mail_links: Vec<EngineMailLink>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkstreamGraph {
    pub id: u32,
    pub label: String,
    pub realtime: bool,
    pub root: String,
    /// Root first, parents before children.
    pub blocks: Vec<BlockNode>,
    /// Port links: output → input, same step, order execution.
    pub links: Vec<Link>,
    /// Mailbox links inside this tree: outbox → inbox, next step.
    pub mail_links: Vec<Link>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockNode {
    pub id: String,
    pub label: String,
    pub path: String,
    pub type_name: String,
    pub parent: Option<String>,
    pub children: Vec<String>,
    /// Position in execution order (0 runs first).
    pub order: usize,
    pub interfaces: Vec<InterfaceNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InterfaceNode {
    pub id: String,
    pub label: String,
    pub path: String,
    /// `in`, `out`, `inbox` or `outbox`.
    pub kind: String,
    pub type_name: String,
    /// `single`, `append` or `sum`.
    pub merge: String,
    pub exposed: bool,
    pub knob: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineMailLink {
    pub from: String,
    pub to: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The JSON shape the extension relies on (docs/agents/enso-remote.md).
    #[test]
    fn wire_shape() {
        let hello = ClientMessage::Hello { protocol: 1, app: "enso".into(), pid: 7 };
        assert_eq!(serde_json::to_string(&hello).unwrap(), r#"{"type":"hello","protocol":1,"app":"enso","pid":7}"#);
        let request: HostMessage = serde_json::from_str(r#"{"type":"request_snapshot"}"#).unwrap();
        assert_eq!(request, HostMessage::RequestSnapshot);
        let future: HostMessage = serde_json::from_str(r#"{"type":"select_block","id":"x"}"#).unwrap();
        assert_eq!(future, HostMessage::Unknown);
    }
}
