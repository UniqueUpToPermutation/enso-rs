//! The **network** workstream (owner, 2026-12-05: "move everything related
//! to networking into a networking workstream with blocks"): everything
//! the preview says to and hears from the outside, as blocks, so it shows
//! under VS Code's Workstreams.
//!
//! ```text
//!  network (Phased)
//!  ├── begin     AwaitTraffic: waits for traffic (one inbox), sorts it
//!  ├── parallel  Network
//!  │   ├── commands  ReadCommands: stdin's lines → commands, mailed to the preview
//!  │   ├── events    WriteEvents: events → JSON lines on stdout
//!  │   └── vscode    PublishEngine: the engine's structure → VS Code (RemoteClient)
//!  └── end       Repeat
//! ```
//!
//! Everything comes in through **one inbox** ([`Traffic`]), because a
//! block waits on one inbox at a time (`Io::wait`): lines read from stdin,
//! events to write (frames from the encoder, the preview's own), and
//! engine snapshots to publish. The read itself blocks, which a block
//! mustn't (it would hold up the writing), so a thread of its own reads
//! stdin and posts each line here ([`read_stdin`]), as enso-io's MIDI
//! inputs post from their threads.

use std::{
    io::{BufRead, Write},
    sync::Arc,
};

use enso_block::{
    Block, Child, Engine, EngineSnapshot, In, Inbox, Io, LinkError, Linker, MailReceiver, MailSender, Out, Outbox,
    Phased, Ports, Repeat, Tag, Workstream, WorkstreamId,
};

use crate::{Command, Event};

/// What goes through the network workstream.
#[derive(Debug, Clone)]
pub enum Traffic {
    /// A line read from stdin (a command, as JSON).
    Line(String),
    /// Stdin closed: the inspector is gone.
    Closed,
    /// An event to write to stdout.
    Send(Event),
    /// The engine's structure, to publish to VS Code.
    Publish(Arc<EngineSnapshot>),
}

const LINES: Tag<Vec<String>> = Tag::named("enso_preview::lines");
const CLOSED: Tag<bool> = Tag::named("enso_preview::stdin_closed");
const EVENTS: Tag<Vec<Event>> = Tag::named("enso_preview::events");
const SNAPSHOT: Tag<Option<Arc<EngineSnapshot>>> = Tag::named("enso_preview::snapshot");

/// Begin: waits until traffic comes, then sorts it for the Parallel
/// blocks.
#[derive(Ports, Default)]
pub struct AwaitTraffic {
    #[inbox]
    pub traffic: Inbox<Traffic>,
    #[output(provides = LINES)]
    pub lines: Out<Vec<String>>,
    /// Once stdin has closed (and from then on).
    #[output(provides = CLOSED)]
    pub closed: Out<bool>,
    #[output(provides = EVENTS)]
    pub events: Out<Vec<Event>>,
    /// The newest snapshot this step, if one came.
    #[output(provides = SNAPSHOT)]
    pub snapshot: Out<Option<Arc<EngineSnapshot>>>,
}

impl Block for AwaitTraffic {
    fn process(&mut self, io: &Io) {
        if io.wait(self.traffic, None) == enso_block::Waited::Interrupted {
            return;
        }
        // The readers take what they read: these start empty.
        let (mut lines, mut events) = (io.write(self.lines), io.write(self.events));
        for traffic in io.receive(self.traffic) {
            match traffic {
                Traffic::Line(line) => lines.push(line),
                Traffic::Closed => *io.write(self.closed) = true,
                Traffic::Send(event) => events.push(event),
                Traffic::Publish(snapshot) => *io.write(self.snapshot) = Some(snapshot),
            }
        }
    }
}

/// Stdin's lines, read as [`Command`]s and mailed to the preview; a line
/// it can't read is said as an error. Stdin closed: [`Command::Quit`].
#[derive(Ports, Default)]
pub struct ReadCommands {
    #[input(take, requests = LINES)]
    pub lines: In<Vec<String>>,
    #[input(requests = CLOSED)]
    pub closed: In<bool>,
    #[outbox]
    pub commands: Outbox<Command>,
    /// Lines it couldn't read, said (by [`WriteEvents`]).
    #[output]
    pub errors: Out<Vec<Event>>,
    /// Whether `Quit` was sent.
    quit: bool,
}

impl Block for ReadCommands {
    fn process(&mut self, io: &Io) {
        let mut errors = io.write(self.errors);
        errors.clear();
        for line in io.take(self.lines) {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Command>(&line) {
                Ok(command) => io.send(self.commands, command),
                Err(err) => errors.push(Event::Error { message: format!("a command the preview can't read: {err}") }),
            }
        }
        if *io.read(self.closed) && !self.quit {
            self.quit = true;
            io.send(self.commands, Command::Quit);
        }
    }
}

/// Events, as JSON lines on stdout (or the writer it's given).
#[derive(Ports)]
pub struct WriteEvents {
    out: Box<dyn Write + Send>,
    #[input(take, requests = EVENTS)]
    pub events: In<Vec<Event>>,
    /// [`ReadCommands`]' errors (linked by [`Network`]).
    #[input(take)]
    pub errors: In<Vec<Event>>,
}

impl WriteEvents {
    pub fn new(out: Box<dyn Write + Send>) -> Self {
        Self { out, events: In::default(), errors: In::default() }
    }
}

impl Block for WriteEvents {
    fn process(&mut self, io: &Io) {
        let (events, errors) = (io.take(self.events), io.take(self.errors));
        if events.is_empty() && errors.is_empty() {
            return;
        }
        for event in errors.iter().chain(&events) {
            let Ok(line) = serde_json::to_string(event) else { continue };
            // The inspector gone: nothing to tell.
            let _ = writeln!(self.out, "{line}");
        }
        let _ = self.out.flush();
    }
}

/// The engine's structure, published to VS Code's Workstreams by an
/// enso-vscode `RemoteClient` (made on the first step; its own threads
/// keep the connection, never blocking this one).
#[derive(Ports)]
pub struct PublishEngine {
    /// Where VS Code listens, and the name shown there; `None`: nowhere.
    to: Option<(String, String)>,
    client: Option<enso_vscode::RemoteClient>,
    #[input(take, requests = SNAPSHOT)]
    pub snapshot: In<Option<Arc<EngineSnapshot>>>,
}

impl PublishEngine {
    pub fn new(to: Option<(String, String)>) -> Self {
        Self { to, client: None, snapshot: In::default() }
    }
}

impl Block for PublishEngine {
    fn process(&mut self, io: &Io) {
        let Some(snapshot) = io.take(self.snapshot) else { return };
        if self.client.is_none()
            && let Some((address, app)) = self.to.take()
        {
            let options = enso_vscode::ClientOptions { app, ..Default::default() };
            self.client = Some(enso_vscode::RemoteClient::with_options(address, options));
        }
        if let Some(client) = &self.client {
            client.publish(&snapshot);
        }
    }
}

/// The Parallel phase: the three, side by side.
#[derive(Ports)]
pub struct Network {
    out: Option<Box<dyn Write + Send>>,
    to: Option<(String, String)>,
    #[child(init = ReadCommands::default())]
    pub commands: Child<ReadCommands>,
    #[child(init = WriteEvents::new(self.out.take().unwrap_or_else(|| Box::new(std::io::stdout()))))]
    pub events: Child<WriteEvents>,
    #[child(init = PublishEngine::new(self.to.take()))]
    pub vscode: Child<PublishEngine>,
}

impl Block for Network {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.commands].errors, l[self.events].errors)
    }
}

/// The network workstream, added to an engine: how to reach it.
pub struct NetworkHandles {
    pub id: WorkstreamId,
    /// Its one inbox.
    pub inbox: Inbox<Traffic>,
    /// For posting to it from outside the engine.
    pub traffic: MailSender<Traffic>,
    /// The commands it reads.
    pub commands: MailReceiver<Command>,
}

/// Add the network workstream to `engine`: events written to `out`, the
/// engine published to VS Code at `to` (address, name shown).
pub fn add_network(
    engine: &mut Engine,
    out: Box<dyn Write + Send>,
    to: Option<(String, String)>,
) -> Result<NetworkHandles, String> {
    let work =
        Network { out: Some(out), to, commands: Child::default(), events: Child::default(), vscode: Child::default() };
    let root = Phased::new(AwaitTraffic::default(), work, Repeat::default());
    let id = engine.add("network", Workstream::build(root).map_err(|err| err.to_string())?);
    engine.set_icon(id, "globe").map_err(|err| err.to_string())?;
    type Root = Phased<AwaitTraffic, Network, Repeat>;
    let root = engine.root::<Root>(id).map_err(|err| err.to_string())?;
    let inbox = engine.get(root.begin).map_err(|err| err.to_string())?.traffic;
    let read = engine.get(root.parallel).map_err(|err| err.to_string())?.commands;
    let outbox = engine.get(read).map_err(|err| err.to_string())?.commands;
    let traffic = engine.sender(inbox).map_err(|err| err.to_string())?;
    let commands = engine.listen(outbox, enso_block::Delivery::default()).map_err(|err| err.to_string())?;
    Ok(NetworkHandles { id, inbox, traffic, commands })
}

/// Read stdin's lines into the network workstream (`traffic`), on a thread
/// of its own, then [`Traffic::Closed`] once it closes.
pub fn read_stdin(traffic: MailSender<Traffic>) {
    std::thread::Builder::new()
        .name("enso-preview:stdin".into())
        .spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                traffic.send(Traffic::Line(line));
            }
            traffic.send(Traffic::Closed);
        })
        .expect("a thread to read stdin");
}

/// A writer tests can read afterwards (what the network wrote).
#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct Written(Arc<std::sync::Mutex<Vec<u8>>>);

#[cfg(test)]
impl Written {
    pub(crate) fn lines(&self) -> Vec<String> {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap().lines().map(str::to_owned).collect()
    }
}

#[cfg(test)]
impl Write for Written {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_become_commands_and_events_lines() {
        let out = Written::default();
        let mut engine = Engine::new();
        let network = add_network(&mut engine, Box::new(out.clone()), None).unwrap();
        network.traffic.send(Traffic::Line(r#"{"type":"orbit","yaw":0.5,"pitch":0.0}"#.into()));
        network.traffic.send(Traffic::Line("nonsense".into()));
        network.traffic.send(Traffic::Send(Event::Loaded { domain: "mesh".into() }));
        engine.step_all();
        assert_eq!(network.commands.drain().collect::<Vec<_>>(), [Command::Orbit { yaw: 0.5, pitch: 0.0 }]);
        let lines = out.lines();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with(r#"{"type":"error","message":"a command the preview can't read"#), "{lines:?}");
        assert_eq!(lines[1], r#"{"type":"loaded","domain":"mesh"}"#);

        // Stdin closed: `quit`, once.
        network.traffic.send(Traffic::Closed);
        engine.step_all();
        network.traffic.send(Traffic::Line(r#"{"type":"home"}"#.into()));
        engine.step_all();
        assert_eq!(network.commands.drain().collect::<Vec<_>>(), [Command::Quit, Command::Home]);
        assert!(engine.workstream(network.id).unwrap().failures().is_empty());
    }
}
