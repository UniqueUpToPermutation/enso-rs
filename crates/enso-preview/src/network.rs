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
//!  │   └── vscode    VsCode: the engine's structure → VS Code
//!  └── end       Repeat
//! ```
//!
//! Everything comes in through **one inbox** ([`Traffic`]), because a
//! block waits on one inbox at a time (`Io::wait`): lines read from stdin,
//! events to write (frames from the encoder, the preview's own), engine
//! snapshots to publish, and what VS Code said. Reading stdin or the VS
//! Code socket waits for the other end, and a step waiting there couldn't
//! be woken for anything else, so a thread of its own reads each and posts
//! here ([`read_stdin`], [`keep_connected`]), as enso-io's MIDI inputs post
//! from their threads. Begin waits for mail with no time limit: the
//! thread sleeps until there's something to do.

use std::{
    io::{BufRead, Write},
    sync::Arc,
};

use enso_block::{
    Block, Child, Engine, EngineSnapshot, In, Inbox, Io, LinkError, Linker, MailReceiver, MailSender, Out, Outbox,
    Phased, Ports, Repeat, Tag, Workstream, WorkstreamId,
};

use crate::{
    Command, Event,
    vscode::{HOST, Host, SNAPSHOT, VsCode, keep_connected},
};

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
    /// From the VS Code link thread.
    Host(Host),
}

const LINES: Tag<Vec<String>> = Tag::named("enso_preview::lines");
const CLOSED: Tag<bool> = Tag::named("enso_preview::stdin_closed");
const EVENTS: Tag<Vec<Event>> = Tag::named("enso_preview::events");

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
    #[output(provides = HOST)]
    pub host: Out<Vec<Host>>,
}

impl Block for AwaitTraffic {
    fn process(&mut self, io: &Io) {
        if io.wait(self.traffic, None) == enso_block::Waited::Interrupted {
            return;
        }
        // The readers take what they read: these start empty.
        let (mut lines, mut events, mut host) = (io.write(self.lines), io.write(self.events), io.write(self.host));
        for traffic in io.receive(self.traffic) {
            match traffic {
                Traffic::Line(line) => lines.push(line),
                Traffic::Closed => *io.write(self.closed) = true,
                Traffic::Send(event) => events.push(event),
                Traffic::Publish(snapshot) => *io.write(self.snapshot) = Some(snapshot),
                Traffic::Host(heard) => host.push(heard),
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

/// The Parallel phase: the three, side by side.
#[derive(Ports)]
pub struct Network {
    out: Option<Box<dyn Write + Send>>,
    /// The name shown in VS Code.
    app: String,
    #[child(init = ReadCommands::default())]
    pub commands: Child<ReadCommands>,
    #[child(init = WriteEvents::new(self.out.take().unwrap_or_else(|| Box::new(std::io::stdout()))))]
    pub events: Child<WriteEvents>,
    #[child(init = VsCode::new(std::mem::take(&mut self.app)))]
    pub vscode: Child<VsCode>,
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
/// engine published to VS Code at `to` (address, name shown), connected
/// to on a thread of its own.
pub fn add_network(
    engine: &mut Engine,
    out: Box<dyn Write + Send>,
    to: Option<(String, String)>,
) -> Result<NetworkHandles, String> {
    let (address, app) = to.map_or((None, String::new()), |(address, app)| (Some(address), app));
    let work =
        Network { out: Some(out), app, commands: Child::default(), events: Child::default(), vscode: Child::default() };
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
    if let Some(address) = address {
        keep_connected(address, traffic.clone()).map_err(|err| format!("no thread for VS Code: {err}"))?;
    }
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
