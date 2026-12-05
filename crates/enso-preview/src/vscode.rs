//! The network workstream's **VS Code** block (owner, 2026-12-05: "What
//! about communication with vscode? That should also be handled in the
//! network workstream"): the connection to the extension's inspection
//! server, done by the block itself, step by step, on a non-blocking
//! socket. It's enso-vscode's `RemoteClient` without its threads:
//!
//! - **Connect** to the address (100 ms at most: a local address answers
//!   at once either way), again 2 s after failing or losing it. Then
//!   `hello`, and the newest snapshot if there is one.
//! - **Write** what's queued (`hello`, snapshots), as much as the socket
//!   takes now; the rest next step.
//! - **Read** what the host sent, if anything: `request_snapshot` queues
//!   the newest again. The host closing it, or an error: disconnected.
//!
//! The network's Begin waits at most [`TURN`] for traffic, so this gets a
//! step at least that often (to read, write the rest, or retry).

use std::{
    io::{ErrorKind, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::Arc,
    time::{Duration, Instant},
};

use enso_block::{Block, EngineSnapshot, In, Io, Ports, Tag};
use enso_vscode::protocol::{ClientMessage, HostMessage, PROTOCOL_VERSION};

/// The network's Begin waits at most this long, so this block gets a step
/// at least this often.
pub const TURN: Duration = Duration::from_millis(50);
/// Wait this long before connecting again.
const RETRY: Duration = Duration::from_secs(2);
const CONNECT_TIMEOUT: Duration = Duration::from_millis(100);
/// A host line longer than this is nonsense: disconnect.
const MAX_LINE: usize = 1 << 20;

pub(crate) const SNAPSHOT: Tag<Option<Arc<EngineSnapshot>>> = Tag::named("enso_preview::snapshot");

/// What the connection to VS Code is doing.
enum Link {
    /// Not connected; try again at this time.
    Waiting(Instant),
    Connected(Connection),
}

struct Connection {
    stream: TcpStream,
    /// Queued to write.
    out: Vec<u8>,
    /// Read, not yet a whole line.
    partial: Vec<u8>,
}

/// The engine's structure to VS Code's Workstreams, over a connection this
/// block keeps itself (see the [module docs](self)).
#[derive(Ports)]
pub struct VsCode {
    /// Where VS Code listens, and the name shown there; `None`: nowhere.
    to: Option<(String, String)>,
    link: Link,
    /// The newest snapshot, as the host takes it (sent on connecting, and
    /// when asked again).
    newest: Option<Arc<str>>,
    #[input(take, requests = SNAPSHOT)]
    pub snapshot: In<Option<Arc<EngineSnapshot>>>,
}

impl VsCode {
    pub fn new(to: Option<(String, String)>) -> Self {
        Self { to, link: Link::Waiting(Instant::now()), newest: None, snapshot: In::default() }
    }

    /// Whether it's connected (for tests).
    pub fn is_connected(&self) -> bool {
        matches!(self.link, Link::Connected(_))
    }
}

impl Block for VsCode {
    fn process(&mut self, io: &Io) {
        let Some((address, app)) = &self.to else { return };
        if let Some(snapshot) = io.take(self.snapshot) {
            let line = line(&ClientMessage::Snapshot { engine: enso_vscode::graph(&snapshot) });
            self.newest = Some(line.into());
            if let (Link::Connected(connection), Some(newest)) = (&mut self.link, &self.newest) {
                connection.out.extend_from_slice(newest.as_bytes());
            }
        }
        if let Link::Waiting(at) = self.link
            && Instant::now() >= at
        {
            self.link = match connect(address) {
                Ok(stream) => {
                    let hello =
                        ClientMessage::Hello { protocol: PROTOCOL_VERSION, app: app.clone(), pid: std::process::id() };
                    let mut out = line(&hello).into_bytes();
                    if let Some(newest) = &self.newest {
                        out.extend_from_slice(newest.as_bytes());
                    }
                    Link::Connected(Connection { stream, out, partial: Vec::new() })
                }
                Err(_) => Link::Waiting(Instant::now() + RETRY),
            };
        }
        if let Link::Connected(connection) = &mut self.link {
            let served = connection.read(self.newest.as_deref()).and_then(|()| connection.write());
            if let Err(err) = served {
                log::debug!("vscode: disconnected from {address}: {err}");
                self.link = Link::Waiting(Instant::now() + RETRY);
            }
        }
    }
}

/// A message as one line of JSON.
fn line(message: &ClientMessage) -> String {
    let mut line = serde_json::to_string(message).unwrap_or_default();
    line.push('\n');
    line
}

/// A non-blocking connection to `address`, or why not.
fn connect(address: &str) -> std::io::Result<TcpStream> {
    let mut last = std::io::Error::new(ErrorKind::NotFound, format!("{address:?} resolves to nothing"));
    for addr in address.to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(stream) => {
                stream.set_nodelay(true)?;
                stream.set_nonblocking(true)?;
                return Ok(stream);
            }
            Err(err) => last = err,
        }
    }
    Err(last)
}

impl Connection {
    /// What the host sent, if anything: `request_snapshot` queues `newest`
    /// again. An error if it's gone.
    fn read(&mut self, newest: Option<&str>) -> std::io::Result<()> {
        let mut buffer = [0u8; 4096];
        loop {
            match self.stream.read(&mut buffer) {
                Ok(0) => return Err(std::io::Error::new(ErrorKind::ConnectionAborted, "closed by the host")),
                Ok(n) => self.partial.extend_from_slice(&buffer[..n]),
                Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        while let Some(end) = self.partial.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.partial.drain(..=end).collect();
            match serde_json::from_slice::<HostMessage>(&line) {
                Ok(HostMessage::RequestSnapshot) => {
                    if let Some(newest) = newest {
                        self.out.extend_from_slice(newest.as_bytes());
                    }
                }
                // A newer or broken host: ignore the line, keep the connection.
                Ok(HostMessage::Unknown) | Err(_) => {}
            }
        }
        if self.partial.len() > MAX_LINE {
            return Err(std::io::Error::new(ErrorKind::InvalidData, "a line from the host too long"));
        }
        Ok(())
    }

    /// As much of what's queued as the socket takes now.
    fn write(&mut self) -> std::io::Result<()> {
        while !self.out.is_empty() {
            match self.stream.write(&self.out) {
                Ok(0) => return Err(std::io::Error::new(ErrorKind::WriteZero, "the host stopped reading")),
                Ok(n) => {
                    self.out.drain(..n);
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
    };

    use enso_block::{Engine, Phased, Repeat};

    use super::*;
    use crate::network::{AwaitTraffic, Network, Traffic, add_network};

    #[test]
    fn says_hello_sends_snapshots_when_asked_and_notices_the_host_going() {
        let host = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = host.local_addr().unwrap().to_string();
        let mut engine = Engine::new();
        let to = Some((address, "material preview · test".to_owned()));
        let network = add_network(&mut engine, Box::new(std::io::sink()), to).unwrap();
        let root = engine.root::<Phased<AwaitTraffic, Network, Repeat>>(network.id).unwrap();
        let vscode = engine.get(root.parallel).unwrap().vscode;
        let step = |engine: &mut Engine| engine.workstream_mut(network.id).unwrap().step();

        network.traffic.send(Traffic::Publish(Arc::new(engine.snapshot())));
        step(&mut engine);
        assert!(engine.get(vscode).unwrap().is_connected());
        let (stream, _) = host.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
        let mut next = move || serde_json::from_str::<serde_json::Value>(&lines.next().unwrap().unwrap()).unwrap();
        let hello = next();
        assert_eq!((hello["type"].as_str(), hello["app"].as_str()), (Some("hello"), Some("material preview · test")));
        let snapshot = next();
        assert_eq!(snapshot["type"], "snapshot");
        assert_eq!(snapshot["engine"]["workstreams"][0]["label"], "network");

        // Asked again: again (read in a step, within `TURN`).
        (&stream).write_all(b"{\"type\":\"request_snapshot\"}\n").unwrap();
        for _ in 0..4 {
            step(&mut engine);
        }
        assert_eq!(next()["type"], "snapshot");

        // The host gone (both ends of its socket): noticed, and tried
        // again later.
        drop(next);
        drop(stream);
        for _ in 0..4 {
            step(&mut engine);
        }
        assert!(!engine.get(vscode).unwrap().is_connected());
        assert!(engine.workstream(network.id).unwrap().failures().is_empty());
    }
}
