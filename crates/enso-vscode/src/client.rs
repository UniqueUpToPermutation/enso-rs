//! [`RemoteClient`]: keeps a connection to an inspection host and sends it
//! the latest snapshot.
//!
//! Two threads per client:
//! - the **writer** connects (retrying forever), sends `hello`, then sends
//!   a snapshot whenever a new one is published or the host asks;
//! - a **reader** per connection reads the host's requests and notices
//!   when the host goes away.
//!
//! The application thread only ever swaps the latest snapshot in under a
//! mutex (held for a pointer swap) and wakes the writer. It never waits on
//! the network, and a missing or stuck host costs it nothing.

use std::{
    io::{BufRead, BufReader, BufWriter, Write},
    net::{Shutdown, TcpStream, ToSocketAddrs},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread,
    time::Duration,
};

use enso_block::EngineSnapshot;

use enso_protocol::{ClientMessage, EngineGraph, HostMessage, PROTOCOL_VERSION};

/// How a [`RemoteClient`] behaves.
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// Shown by the host.
    pub app: String,
    /// Wait between connection attempts.
    pub retry: Duration,
    /// Give up on one connection attempt after this long.
    pub connect_timeout: Duration,
    /// Drop the connection if the host stops reading for this long.
    pub write_timeout: Duration,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            app: "enso".to_owned(),
            retry: Duration::from_secs(2),
            connect_timeout: Duration::from_secs(1),
            write_timeout: Duration::from_secs(2),
        }
    }
}

/// Where the client is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Trying to connect; the last attempt's error, if there was one.
    Connecting(Option<String>),
    Connected,
}

#[derive(Default)]
struct State {
    snapshot: Option<Arc<EngineGraph>>,
    /// Bumped by every publish.
    generation: u64,
    /// The generation last written to a host.
    sent: u64,
    /// The host asked for the snapshot again.
    resend: bool,
    /// Counts connections, so a late reader of an old one can't close the
    /// current one.
    connection: u64,
    /// The current connection's peer is gone (set by its reader).
    closed: bool,
    shutdown: bool,
    /// The live connection, so dropping the client can close it.
    stream: Option<TcpStream>,
    status: Option<Status>,
}

struct Shared {
    address: String,
    options: ClientOptions,
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    /// Never panics: a thread that panicked while holding the lock leaves
    /// plain data behind, still usable.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set_status(&self, status: Status) {
        self.lock().status = Some(status);
        // `flush` waits on status changes too.
        self.wake.notify_all();
    }
}

/// A connection to an inspection host at `address` (`host:port`), kept up
/// in the background. Publish snapshots with [`publish`](Self::publish);
/// they're sent when (and whenever) the host is there. Dropping it closes
/// the connection.
pub struct RemoteClient {
    shared: Arc<Shared>,
}

impl RemoteClient {
    /// Start connecting to `address` with default options.
    pub fn connect(address: impl Into<String>) -> Self {
        Self::with_options(address, ClientOptions::default())
    }

    pub fn with_options(address: impl Into<String>, options: ClientOptions) -> Self {
        let shared = Arc::new(Shared {
            address: address.into(),
            options,
            state: Mutex::new(State { status: Some(Status::Connecting(None)), ..Default::default() }),
            wake: Condvar::new(),
        });
        let writer = shared.clone();
        let spawned = thread::Builder::new().name("enso-vscode".into()).spawn(move || run(&writer));
        if let Err(err) = spawned {
            // Not fatal: the app runs on without inspection.
            log::error!("enso-vscode: can't start its thread: {err}");
            shared.set_status(Status::Connecting(Some(err.to_string())));
        }
        Self { shared }
    }

    /// Make `snapshot` the one the host sees (sent now if connected,
    /// otherwise on connecting). Cheap enough to call on every change; to
    /// avoid building snapshots needlessly, check `Engine::revision` first.
    pub fn publish(&self, snapshot: &EngineSnapshot) {
        self.publish_graph(crate::graph(snapshot));
    }

    /// Like [`publish`](Self::publish), with the wire form already built.
    pub fn publish_graph(&self, graph: EngineGraph) {
        let mut state = self.shared.lock();
        state.snapshot = Some(Arc::new(graph));
        state.generation += 1;
        drop(state);
        self.shared.wake.notify_all();
    }

    pub fn status(&self) -> Status {
        self.shared.lock().status.clone().unwrap_or(Status::Connecting(None))
    }

    /// Wait (at most `timeout`) until the latest snapshot has reached the
    /// host, for a program that's about to exit (a build tool); an app never
    /// needs this. Returns at once, false, if the host isn't there (the last
    /// attempt to connect failed), so a missing VS Code costs nothing.
    pub fn flush(&self, timeout: Duration) -> bool {
        let state = self.shared.lock();
        let (state, _) = self
            .shared
            .wake
            .wait_timeout_while(state, timeout, |s| {
                let unreachable = matches!(s.status, Some(Status::Connecting(Some(_))));
                s.sent < s.generation && !unreachable && !s.shutdown
            })
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.sent >= state.generation
    }

    pub fn is_connected(&self) -> bool {
        self.status() == Status::Connected
    }

    pub fn address(&self) -> &str {
        &self.shared.address
    }
}

impl Drop for RemoteClient {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.shutdown = true;
        if let Some(stream) = state.stream.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        drop(state);
        self.shared.wake.notify_all();
    }
}

/// The writer thread: connect, serve, repeat until shut down.
fn run(shared: &Arc<Shared>) {
    let mut was_connected = false;
    loop {
        if shared.lock().shutdown {
            return;
        }
        match open(&shared.address, shared.options.connect_timeout) {
            Ok(stream) => {
                log::info!("enso-vscode: connected to {}", shared.address);
                was_connected = true;
                let reason = serve(shared, stream);
                if shared.lock().shutdown {
                    return;
                }
                log::info!("enso-vscode: disconnected from {} ({reason})", shared.address);
                shared.set_status(Status::Connecting(Some(reason)));
            }
            Err(err) => {
                if was_connected {
                    log::debug!("enso-vscode: {} not reachable: {err}", shared.address);
                }
                shared.set_status(Status::Connecting(Some(err)));
            }
        }
        // Wait before retrying, unless shut down meanwhile.
        let state = shared.lock();
        let (state, _) = shared
            .wake
            .wait_timeout_while(state, shared.options.retry, |s| !s.shutdown)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.shutdown {
            return;
        }
    }
}

fn open(address: &str, timeout: Duration) -> Result<TcpStream, String> {
    let addresses = address.to_socket_addrs().map_err(|e| format!("bad address {address:?}: {e}"))?;
    let mut last = format!("{address:?} resolves to nothing");
    for addr in addresses {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => return Ok(stream),
            Err(err) => last = err.to_string(),
        }
    }
    Err(last)
}

/// One connection, until it fails or the client shuts down. Returns why it
/// ended.
fn serve(shared: &Arc<Shared>, stream: TcpStream) -> String {
    let setup = (|| {
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(shared.options.write_timeout))?;
        Ok::<_, std::io::Error>((stream.try_clone()?, stream.try_clone()?))
    })();
    let (reader, keep) = match setup {
        Ok(pair) => pair,
        Err(err) => return err.to_string(),
    };
    {
        let mut state = shared.lock();
        if state.shutdown {
            return "shut down".into();
        }
        state.stream = Some(keep);
        state.connection += 1;
        state.closed = false;
        state.resend = false;
        state.status = Some(Status::Connected);
    }
    let reader_shared = shared.clone();
    let connection = shared.lock().connection;
    let spawned =
        thread::Builder::new().name("enso-vscode-read".into()).spawn(move || read(&reader_shared, reader, connection));
    if let Err(err) = spawned {
        return err.to_string();
    }

    let mut out = BufWriter::new(&stream);
    let reason = (|| {
        let hello = ClientMessage::Hello {
            protocol: PROTOCOL_VERSION,
            app: shared.options.app.clone(),
            pid: std::process::id(),
        };
        send(&mut out, &hello)?;
        let mut sent: Option<u64> = None;
        loop {
            let state = shared.lock();
            let mut state = shared
                .wake
                .wait_while(state, |s| {
                    !s.shutdown && !s.closed && !s.resend && (s.snapshot.is_none() || sent == Some(s.generation))
                })
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.shutdown {
                return Ok("shut down".to_owned());
            }
            if state.closed {
                return Ok("closed by the host".to_owned());
            }
            state.resend = false;
            let (snapshot, generation) = (state.snapshot.clone(), state.generation);
            drop(state);
            if let Some(snapshot) = snapshot {
                send(&mut out, &ClientMessage::Snapshot { engine: (*snapshot).clone() })?;
                sent = Some(generation);
                shared.lock().sent = generation;
                shared.wake.notify_all();
            }
        }
    })()
    .unwrap_or_else(|err: std::io::Error| err.to_string());

    // Stops the reader too.
    let _ = stream.shutdown(Shutdown::Both);
    shared.lock().stream = None;
    reason
}

fn send(out: &mut impl Write, message: &ClientMessage) -> std::io::Result<()> {
    serde_json::to_writer(&mut *out, message)?;
    out.write_all(b"\n")?;
    out.flush()
}

/// The reader thread of one connection.
fn read(shared: &Shared, stream: TcpStream, connection: u64) {
    let mut lines = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        match lines.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => match serde_json::from_str::<HostMessage>(line.trim()) {
                Ok(HostMessage::RequestSnapshot) => {
                    shared.lock().resend = true;
                    shared.wake.notify_all();
                }
                Ok(HostMessage::Unknown) => {}
                // A newer or broken host: ignore the line, keep the connection.
                Err(err) => log::debug!("enso-vscode: ignoring a message from the host: {err}"),
            },
        }
    }
    let mut state = shared.lock();
    if state.connection == connection {
        state.closed = true;
    }
    drop(state);
    shared.wake.notify_all();
}
