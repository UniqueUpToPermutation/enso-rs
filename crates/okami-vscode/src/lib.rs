//! # okami-vscode
//!
//! Connects okami to an **inspection host**, the VS Code extension in
//! `tools/okami-vscode`, over a TCP socket, and sends it the block engine's
//! structure: every workstream, its block tree, and the compute graph
//! (port links, mailbox links, execution order).
//!
//! ```text
//!   okami (client)                                         VS Code (host, listens)
//!   ─────────────                                         ───────────────────────
//!   Engine::snapshot ─▶ Inspection::publish ─▶ vscode ──TCP──▶ extension: tree + graph view
//!                                   vscode-reader ◀── request_snapshot
//! ```
//!
//! okami is the client and the host listens, so starting okami while VS Code
//! is open just works, and restarting either side reconnects by itself.
//! The protocol is newline-delimited JSON ([`protocol`], crate
//! `okami-protocol`, shared with the extension's WASM graph view). Both
//! ends of the connection are blocks, in the engine they publish (see
//! [`Inspection`]): the `vscode-writer` workstream writes, `vscode-reader` reads.
//!
//! ```no_run
//! # use okami_block::Engine;
//! let mut engine = Engine::new();
//! let options = okami_vscode::ClientOptions::default();
//! let mut vscode = okami_vscode::Inspection::add(&mut engine, okami_vscode::DEFAULT_ADDRESS, options).unwrap();
//! vscode.run(&mut engine);
//! let mut sent = None;
//! // Each frame: cheap unless something changed.
//! if sent != Some(engine.revision()) {
//!     vscode.publish(engine.snapshot());
//!     sent = Some(engine.revision());
//! }
//! ```
//!
//! Nothing here may disturb a performance: publishing never blocks the
//! caller, nothing panics, and it only logs when the connection changes.

mod client;
mod convert;
pub mod visualizers;

pub use convert::{block_id, graph, interface_id, schema};
/// The wire protocol (a re-export, so users of the client needn't depend
/// on `okami-protocol` themselves).
pub use okami_protocol as protocol;

pub use client::{
    AwaitVsCode, ClientOptions, HOST, Host, Inspection, ReadVsCode, Published, SNAPSHOT, Status, ToVsCode, WriteVsCode, Watch,
};

/// Where the VS Code extension listens unless configured otherwise
/// (setting `okami.port`). Loopback only: the engine's structure isn't
/// offered to the network.
pub const DEFAULT_ADDRESS: &str = "127.0.0.1:7878";

/// The environment variable that configures the host's address.
pub const ADDRESS_VAR: &str = "OKAMI_VSCODE";

/// The host address from the `OKAMI_VSCODE` environment variable:
/// unset → [`DEFAULT_ADDRESS`]; `off` (or `0`, `false`, empty) → `None`;
/// anything else is the address (`host:port`).
pub fn address_from_env() -> Option<String> {
    address_from(std::env::var(ADDRESS_VAR).ok().as_deref())
}

fn address_from(value: Option<&str>) -> Option<String> {
    match value.map(str::trim) {
        None => Some(DEFAULT_ADDRESS.to_owned()),
        Some("" | "off" | "0" | "false" | "no") => None,
        Some(address) => Some(address.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_from_the_environment() {
        assert_eq!(address_from(None).as_deref(), Some(DEFAULT_ADDRESS));
        assert_eq!(address_from(Some("off")), None);
        assert_eq!(address_from(Some(" ")), None);
        assert_eq!(address_from(Some("10.0.0.2:9000")).as_deref(), Some("10.0.0.2:9000"));
    }
}
