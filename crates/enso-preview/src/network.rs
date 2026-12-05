//! The **network** workstream (owner, 2026-12-05: "move everything related
//! to networking into a networking workstream with blocks"): everything
//! the preview says to and hears from the outside, as blocks, so it shows
//! under VS Code's Workstreams. And the two **reader** workstreams that
//! feed it (owner, 2026-12-05: "everything else should be" part of the
//! blocks system; reader workstreams chosen over one thread waiting on
//! everything, which stdin can't do portably).
//!
//! ```text
//!  network (Phased)
//!  ├── begin     AwaitTraffic: waits for traffic (one inbox), sorts it
//!  ├── parallel  Network
//!  │   ├── commands  ReadCommands: stdin's lines → commands, mailed to the preview
//!  │   ├── events    WriteEvents: events → JSON lines on stdout
//!  │   └── vscode writer  WriteVsCode (enso-vscode): the engine's structure → VS Code
//!  └── end       Repeat
//!  stdin            ReadStdin: one line per step ──mail──▶ network
//!  vscode-reader    ReadVsCode (enso-vscode): connects, reads ──mail──▶ network
//! ```
//!
//! Everything comes in through **one inbox** ([`Traffic`]), because a
//! block waits on one inbox at a time (`Io::wait`): lines read from stdin,
//! events to write (frames from the encoder, the preview's own), engine
//! snapshots to publish, and what VS Code said. Reading stdin or the VS
//! Code socket waits for the other end, and a step waiting there couldn't
//! be woken for anything else, so each is read by a workstream of its own
//! that mails here. Begin waits for mail with no time limit: the thread
//! sleeps until there's something to do.

use std::{
    io::{BufRead, Write},
    sync::Arc,
};

use enso_block::{
    Phase, Block, Child, Engine, EngineSnapshot, In, Inbox, Io, LinkError, Linker, MailReceiver, MailSender, Out, Outbox,
    Phased, Ports, Repeat, SHOULD_LOOP, Tag, Workstream, WorkstreamId,
};
use enso_vscode::{ClientOptions, HOST, Host, ReadVsCode, Published, SNAPSHOT, WriteVsCode, Watch};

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
    /// From the `vscode-reader` workstream.
    Host(Host),
}

impl From<Host> for Traffic {
    fn from(host: Host) -> Self {
        Self::Host(host)
    }
}

const LINES: Tag<Vec<String>> = Tag::named("enso_preview::lines");
const CLOSED: Tag<bool> = Tag::named("enso_preview::stdin_closed");
const EVENTS: Tag<Vec<Event>> = Tag::named("enso_preview::events");

/// The preview's mail room: sleeps until something comes in (a line from
/// the extension on stdin, an event to send back, a snapshot of the
/// preview's engine, news from the VS Code connection), then sorts it for
/// the blocks that handle each kind.
///
/// The `network` workstream's Begin phase. Everything reaches it through
/// its one `traffic` inbox, so a single wait covers them all.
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
    pub snapshot: Out<Option<Published>>,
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
                // Nobody waits for it to be out (generation 0).
                Traffic::Publish(snapshot) => *io.write(self.snapshot) = Some(Published { snapshot, generation: 0 }),
                Traffic::Host(heard) => host.push(heard),
            }
        }
    }
}

/// Understands what the material inspector asks the preview to do: show a
/// material, change a parameter, resize, quit, ….
///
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

/// Answers the material inspector: rendered frames, errors and status,
/// as JSON lines on stdout (or the writer it's given), which the extension
/// reads.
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

/// The preview's talk with the outside: commands in, frames and events
/// out, and its own graph to VS Code's Workstreams view.
///
/// The `network` workstream's Parallel phase: [`ReadCommands`],
/// [`WriteEvents`] and [`WriteVsCode`], side by side.
#[derive(Ports)]
pub struct Network {
    out: Option<Box<dyn Write + Send>>,
    /// The name shown in VS Code.
    app: String,
    #[child(init = ReadCommands::default())]
    pub commands: Child<ReadCommands>,
    #[child(init = WriteEvents::new(self.out.take().unwrap_or_else(|| Box::new(std::io::stdout()))))]
    pub events: Child<WriteEvents>,
    #[child(name = "vscode writer", init = WriteVsCode::new(std::mem::take(&mut self.app), Arc::default()))]
    pub vscode: Child<WriteVsCode>,
}

impl Block for Network {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.commands].errors, l[self.events].errors)
    }
}

/// Listens to the material inspector: the extension started this process
/// and writes its commands to the process's standard input, one per line.
///
/// The `stdin` workstream's root: reads one line per step (blocked until
/// it comes) and mails it to the network; once stdin closes, mails
/// [`Traffic::Closed`] and stops asking for steps.
///
/// Reading stdin can't be interrupted on every platform, so stopping the
/// preview doesn't wait for this one: it ends with the process (or
/// sooner, with stdin).
#[derive(Ports, Default)]
pub struct ReadStdin {
    #[outbox]
    pub lines: Outbox<Traffic>,
    #[output(provides = SHOULD_LOOP)]
    pub again: Out<bool>,
}

impl Block for ReadStdin {
    fn process(&mut self, io: &Io) {
        let mut line = String::new();
        match std::io::stdin().lock().read_line(&mut line) {
            Ok(0) | Err(_) => {
                io.send(self.lines, Traffic::Closed);
                *io.write(self.again) = false;
            }
            Ok(_) => {
                let line = line.trim_end_matches(['\n', '\r']).to_owned();
                io.send(self.lines, Traffic::Line(line));
                *io.write(self.again) = true;
            }
        }
    }
}

type Root = Phased<AwaitTraffic, Network, Repeat>;

/// The network workstream, added to an engine: how to reach it.
pub struct NetworkHandles {
    pub id: WorkstreamId,
    /// The `vscode-reader` workstream, if it connects to VS Code.
    pub reader: Option<WorkstreamId>,
    /// Its one inbox.
    pub inbox: Inbox<Traffic>,
    /// For the preview's main thread to post to it.
    pub traffic: MailSender<Traffic>,
    /// The commands it reads.
    pub commands: MailReceiver<Command>,
}

/// Add the network workstream to `engine`: events written to `out`, the
/// engine published to VS Code at `to` (address, name shown), through a
/// `vscode-reader` workstream mailing it what it hears.
pub fn add_network(
    engine: &mut Engine,
    out: Box<dyn Write + Send>,
    to: Option<(String, String)>,
) -> Result<NetworkHandles, String> {
    let (address, app) = to.map_or((None, String::new()), |(address, app)| (Some(address), app));
    let work =
        Network { out: Some(out), app, commands: Child::default(), events: Child::default(), vscode: Child::default() };
    let root = Phased::new(AwaitTraffic::default(), work, Repeat::default()).named(Phase::Parallel, "handle traffic");
    let id = engine.add("network", Workstream::build(root).map_err(|err| err.to_string())?);
    engine.set_icon(id, "globe").map_err(|err| err.to_string())?;
    let root = engine.root::<Root>(id).map_err(|err| err.to_string())?;
    let inbox = engine.get(root.begin).map_err(|err| err.to_string())?.traffic;
    let read = engine.get(root.parallel).map_err(|err| err.to_string())?.commands;
    let outbox = engine.get(read).map_err(|err| err.to_string())?.commands;
    let traffic = engine.sender(inbox).map_err(|err| err.to_string())?;
    let commands = engine.listen(outbox, enso_block::Delivery::default()).map_err(|err| err.to_string())?;
    let reader = match address {
        Some(address) => Some(add_link(engine, address, inbox)?),
        None => None,
    };
    Ok(NetworkHandles { id, reader, inbox, traffic, commands })
}

/// The `vscode-reader` workstream, mailing the network (`inbox`).
fn add_link(engine: &mut Engine, address: String, inbox: Inbox<Traffic>) -> Result<WorkstreamId, String> {
    // The status is the writer's business here: nobody reads it.
    let reader = ReadVsCode::<Traffic>::new(address, ClientOptions::default(), Arc::new(Watch::default()));
    let id = engine.add("vscode-reader", Workstream::build(reader).map_err(|err| err.to_string())?);
    engine.set_icon(id, "plug").map_err(|err| err.to_string())?;
    let heard = engine.root::<ReadVsCode<Traffic>>(id).map_err(|err| err.to_string())?.heard;
    engine.connect_mail(heard, inbox).map_err(|err| err.to_string())?;
    Ok(id)
}

/// Add the `stdin` workstream (see [`ReadStdin`]), mailing the network
/// (`inbox`). Only for the binary: stepping it reads the process's stdin.
pub fn add_stdin(engine: &mut Engine, inbox: Inbox<Traffic>) -> Result<WorkstreamId, String> {
    let id = engine.add("stdin", Workstream::build(ReadStdin::default()).map_err(|err| err.to_string())?);
    engine.set_icon(id, "terminal").map_err(|err| err.to_string())?;
    let lines = engine.root::<ReadStdin>(id).map_err(|err| err.to_string())?.lines;
    engine.connect_mail(lines, inbox).map_err(|err| err.to_string())?;
    Ok(id)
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
    use std::{
        io::BufReader,
        net::TcpListener,
        time::Duration,
    };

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

    #[test]
    fn says_hello_sends_snapshots_when_asked_and_notices_the_host_going() {
        let host = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = host.local_addr().unwrap().to_string();
        let mut engine = Engine::new();
        let to = Some((address, "material preview · test".to_owned()));
        let network = add_network(&mut engine, Box::new(std::io::sink()), to).unwrap();
        let reader = network.reader.expect("a reader workstream");
        let vscode = engine.get(engine.root::<Root>(network.id).unwrap().parallel).unwrap().vscode;
        // Each network step waits (without a time limit) for mail: only
        // step it when some is coming. A reader step connects, or reads one
        // line (blocked until it comes).
        let step = |engine: &mut Engine, id| engine.workstream_mut(id).unwrap().step();

        network.traffic.send(Traffic::Publish(Arc::new(engine.snapshot())));
        step(&mut engine, network.id);
        step(&mut engine, reader); // connects, mails `Connected`
        let (stream, _) = host.accept().unwrap();
        step(&mut engine, network.id);
        assert!(engine.get(vscode).unwrap().is_connected());
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
        let mut next = move || serde_json::from_str::<serde_json::Value>(&lines.next().unwrap().unwrap()).unwrap();
        let hello = next();
        assert_eq!((hello["type"].as_str(), hello["app"].as_str()), (Some("hello"), Some("material preview · test")));
        let snapshot = next();
        assert_eq!(snapshot["type"], "snapshot");
        let labels: Vec<&str> =
            snapshot["engine"]["workstreams"].as_array().unwrap().iter().map(|w| w["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["network", "vscode-reader"]);

        // Asked again: again.
        (&stream).write_all(b"{\"type\":\"request_snapshot\"}\n").unwrap();
        step(&mut engine, reader);
        step(&mut engine, network.id);
        assert_eq!(next()["type"], "snapshot");

        // The host gone (both ends of its socket): noticed (and it
        // connects again later).
        drop(next);
        drop(stream);
        step(&mut engine, reader);
        step(&mut engine, network.id);
        assert!(!engine.get(vscode).unwrap().is_connected());
        for id in [network.id, reader] {
            assert!(engine.workstream(id).unwrap().failures().is_empty());
        }
    }
}
