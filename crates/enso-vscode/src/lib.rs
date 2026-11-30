//! # enso-vscode
//!
//! Connects enso to an **inspection host**, the VS Code extension in
//! `tools/enso-vscode`, over a TCP socket, and sends it the block engine's
//! structure: every workstream, its block tree, and the compute graph
//! (port links, mailbox links, execution order).
//!
//! ```text
//!   enso (client)                                       VS Code (host, listens)
//!   ─────────────                                       ───────────────────────
//!   Engine::snapshot ─▶ RemoteClient::publish ─▶ thread ──TCP──▶ extension: tree + graph view
//!                                                  ◀── request_snapshot
//! ```
//!
//! enso is the client and the host listens, so starting enso while VS Code
//! is open just works, and restarting either side reconnects by itself.
//! The protocol is newline-delimited JSON ([`protocol`], crate
//! `enso-protocol`, shared with the extension's WASM graph view).
//!
//! ```no_run
//! # use enso_block::Engine;
//! # let engine = Engine::new();
//! let remote = enso_vscode::RemoteClient::connect(enso_vscode::DEFAULT_ADDRESS);
//! let mut sent = None;
//! // Each frame: cheap unless something changed.
//! if sent != Some(engine.revision()) {
//!     remote.publish(&engine.snapshot());
//!     sent = Some(engine.revision());
//! }
//! ```
//!
//! Nothing here may disturb a performance: the client never blocks the
//! caller, never panics, and only logs when the connection changes.

mod client;
mod convert;

pub use convert::{block_id, graph, interface_id, schema};
/// The wire protocol (a re-export, so users of the client needn't depend
/// on `enso-protocol` themselves).
pub use enso_protocol as protocol;

pub use client::{ClientOptions, RemoteClient, Status};

/// Where the VS Code extension listens unless configured otherwise
/// (setting `enso.port`). Loopback only: the engine's structure isn't
/// offered to the network.
pub const DEFAULT_ADDRESS: &str = "127.0.0.1:7878";

/// The environment variable that configures the host's address.
pub const ADDRESS_VAR: &str = "ENSO_VSCODE";

/// The host address from the `ENSO_VSCODE` environment variable:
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
