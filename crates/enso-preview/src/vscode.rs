//! The network workstream's **VS Code** side (owner, 2026-12-05: "What
//! about communication with vscode? That should also be handled in the
//! network workstream"; "the networking thread totally should block … I
//! don't want the thread to idle"): enso-vscode's `RemoteClient`, as a
//! block and a reader thread, with nothing polling.
//!
//! - **The link thread** ([`keep_connected`]) does what waits on VS Code:
//!   connects (1 s at most; again 2 s after failing or losing it), then
//!   reads the host's lines, blocked until one comes. It posts each
//!   ([`Host`]) into the network's inbox, as the stdin thread posts its
//!   lines: a step waiting on the socket couldn't also be woken for
//!   frames.
//! - **The [`VsCode`] block** does the rest when that mail (or a new
//!   snapshot) wakes the workstream: connected, it writes `hello` and the
//!   newest snapshot; a new snapshot, or `request_snapshot`, the newest
//!   again. Writes wait for the socket (2 s at most: a host that takes
//!   nothing that long is shut out, so the link thread notices, says
//!   [`Host::Lost`], and connects again).
//!
//! So the network thread sleeps in its Begin's wait until there's mail.

use std::{
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream, ToSocketAddrs},
    sync::Arc,
    time::Duration,
};

use enso_block::{Block, EngineSnapshot, In, Io, MailSender, Ports, Tag};
use enso_vscode::protocol::{ClientMessage, HostMessage, PROTOCOL_VERSION};

use crate::network::Traffic;

/// Wait this long before connecting again.
const RETRY: Duration = Duration::from_secs(2);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
/// A host that takes nothing for this long is stuck: disconnect.
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
/// A host line longer than this is nonsense: disconnect.
const MAX_LINE: u64 = 1 << 20;

pub(crate) const SNAPSHOT: Tag<Option<Arc<EngineSnapshot>>> = Tag::named("enso_preview::snapshot");
pub(crate) const HOST: Tag<Vec<Host>> = Tag::named("enso_preview::host");

/// What the link thread heard from VS Code.
#[derive(Debug, Clone)]
pub enum Host {
    /// Connected: write to this. (An `Arc`, because mail is cloned and a
    /// socket isn't; `&TcpStream` writes, so a shared one will do.)
    Connected(Arc<TcpStream>),
    /// A line from the host.
    Heard(HostMessage),
    /// The connection is gone (it connects again in a while).
    Lost,
}

/// The engine's structure to VS Code's Workstreams (see the
/// [module docs](self)).
#[derive(Ports)]
pub struct VsCode {
    /// The name shown in VS Code.
    app: String,
    stream: Option<Arc<TcpStream>>,
    /// The newest snapshot, as the host takes it (sent on connecting, and
    /// when asked again).
    newest: Option<Arc<str>>,
    #[input(take, requests = SNAPSHOT)]
    pub snapshot: In<Option<Arc<EngineSnapshot>>>,
    #[input(take, requests = HOST)]
    pub host: In<Vec<Host>>,
}

impl VsCode {
    pub fn new(app: String) -> Self {
        Self { app, stream: None, newest: None, snapshot: In::default(), host: In::default() }
    }

    /// Whether it's connected (for tests).
    pub fn is_connected(&self) -> bool {
        self.stream.is_some()
    }

    /// `line`, written whole (waiting for the socket); if it can't be, shut
    /// the connection, so the link thread says it's lost.
    fn send(&mut self, line: &str) {
        let Some(stream) = &self.stream else { return };
        if let Err(err) = (&**stream).write_all(line.as_bytes()) {
            log::debug!("vscode: writing: {err}");
            let _ = stream.shutdown(Shutdown::Both);
            self.stream = None;
        }
    }
}

impl Block for VsCode {
    fn process(&mut self, io: &Io) {
        let mut send_newest = false;
        if let Some(snapshot) = io.take(self.snapshot) {
            let line = line(&ClientMessage::Snapshot { engine: enso_vscode::graph(&snapshot) });
            self.newest = Some(line.into());
            send_newest = true;
        }
        for host in io.take(self.host) {
            match host {
                Host::Connected(stream) => {
                    self.stream = Some(stream);
                    let hello = ClientMessage::Hello {
                        protocol: PROTOCOL_VERSION,
                        app: self.app.clone(),
                        pid: std::process::id(),
                    };
                    self.send(&line(&hello));
                    send_newest = true;
                }
                Host::Heard(HostMessage::RequestSnapshot) => send_newest = true,
                // A newer host: ignore it, keep the connection.
                Host::Heard(HostMessage::Unknown) => {}
                Host::Lost => self.stream = None,
            }
        }
        if send_newest && let Some(newest) = self.newest.clone() {
            self.send(&newest);
        }
    }
}

/// A message as one line of JSON.
fn line(message: &ClientMessage) -> String {
    let mut line = serde_json::to_string(message).unwrap_or_default();
    line.push('\n');
    line
}

/// Keep connected to VS Code at `address`, on a thread of its own, posting
/// what happens into the network workstream (`traffic`): see the
/// [module docs](self). Blocked (connecting, reading, or waiting to try
/// again) all the time; it ends with the process.
pub fn keep_connected(address: String, traffic: MailSender<Traffic>) -> std::io::Result<()> {
    std::thread::Builder::new().name("enso-preview:vscode".into()).spawn(move || {
        loop {
            match connect(&address) {
                Ok(stream) => {
                    let stream = Arc::new(stream);
                    traffic.send(Traffic::Host(Host::Connected(stream.clone())));
                    let err = listen(&stream, &traffic);
                    log::debug!("vscode: disconnected from {address}: {err}");
                    traffic.send(Traffic::Host(Host::Lost));
                }
                Err(err) => log::debug!("vscode: connecting to {address}: {err}"),
            }
            std::thread::sleep(RETRY);
        }
    })?;
    Ok(())
}

/// A connection to `address` (waiting [`CONNECT_TIMEOUT`] at most for
/// each of its addresses), or why not.
fn connect(address: &str) -> std::io::Result<TcpStream> {
    let mut last = std::io::Error::new(ErrorKind::NotFound, format!("{address:?} resolves to nothing"));
    for addr in address.to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(stream) => {
                stream.set_nodelay(true)?;
                stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
                return Ok(stream);
            }
            Err(err) => last = err,
        }
    }
    Err(last)
}

/// The host's lines, posted as they come, until it's gone: why.
fn listen(stream: &TcpStream, traffic: &MailSender<Traffic>) -> std::io::Error {
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        line.clear();
        // At most `MAX_LINE` (a host sending no newline can't fill memory).
        match (&mut reader).take(MAX_LINE).read_until(b'\n', &mut line) {
            Ok(0) => return std::io::Error::new(ErrorKind::ConnectionAborted, "closed by the host"),
            Ok(_) if line.last() != Some(&b'\n') => {
                return std::io::Error::new(ErrorKind::InvalidData, "a line from the host too long (or cut off)");
            }
            // A broken line: ignored, as `RemoteClient` does.
            Ok(_) => {
                if let Ok(message) = serde_json::from_slice::<HostMessage>(&line) {
                    traffic.send(Traffic::Host(Host::Heard(message)));
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(err) => return err,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use enso_block::{Engine, Phased, Repeat};

    use super::*;
    use crate::network::{AwaitTraffic, Network, add_network};

    #[test]
    fn says_hello_sends_snapshots_when_asked_and_notices_the_host_going() {
        let host = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = host.local_addr().unwrap().to_string();
        let mut engine = Engine::new();
        let to = Some((address, "material preview · test".to_owned()));
        let network = add_network(&mut engine, Box::new(std::io::sink()), to).unwrap();
        let root = engine.root::<Phased<AwaitTraffic, Network, Repeat>>(network.id).unwrap();
        let vscode = engine.get(root.parallel).unwrap().vscode;
        // Each step waits (without a time limit) for mail: only step when
        // some is coming.
        let step = |engine: &mut Engine| engine.workstream_mut(network.id).unwrap().step();

        network.traffic.send(Traffic::Publish(Arc::new(engine.snapshot())));
        step(&mut engine);
        let (stream, _) = host.accept().unwrap();
        // The link thread posts `Connected` (maybe already handled above).
        if !engine.get(vscode).unwrap().is_connected() {
            step(&mut engine);
        }
        assert!(engine.get(vscode).unwrap().is_connected());
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
        let mut next = move || serde_json::from_str::<serde_json::Value>(&lines.next().unwrap().unwrap()).unwrap();
        let hello = next();
        assert_eq!((hello["type"].as_str(), hello["app"].as_str()), (Some("hello"), Some("material preview · test")));
        let snapshot = next();
        assert_eq!(snapshot["type"], "snapshot");
        assert_eq!(snapshot["engine"]["workstreams"][0]["label"], "network");

        // Asked again: again.
        (&stream).write_all(b"{\"type\":\"request_snapshot\"}\n").unwrap();
        step(&mut engine);
        assert_eq!(next()["type"], "snapshot");

        // The host gone (both ends of its socket): noticed (and it
        // connects again later).
        drop(next);
        drop(stream);
        step(&mut engine);
        assert!(!engine.get(vscode).unwrap().is_connected());
        assert!(engine.workstream(network.id).unwrap().failures().is_empty());
    }
}
