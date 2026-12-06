//! `enso-material-preview <content folder> <material>`: the material
//! preview for the VS Code material inspector (see the crate's docs).
//! JSON lines: commands on stdin, events on stdout (frames, errors). Runs
//! until stdin closes.
//!
//! One block engine, all shown under VS Code's Workstreams (its structure
//! sent on stdout too, once the extension asks on stdin):
//! - **render**, stepped here, on the main thread, once per frame;
//! - **network** (its own thread): commands in, events out, the engine's
//!   structure to VS Code;
//! - **stdin** (its own thread): reads stdin and mails each line to the
//!   network;
//! - **encode** (its own thread): the frames as JPEG, mailed to the
//!   network.
//!
//! Every thread but this one (and the GPU driver's) is a workstream's.

use std::{
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use enso_block::{Engine, MailReceiver, MailSender, WorkstreamId};
use enso_preview::{
    Command, Event, Image, Preview, domain_name,
    encode::add_encoder,
    network::{ErrorLog, NetworkHandles, Threads, NetworkMail, add_network, add_stdin},
};

/// Pixels on a side (the inspector scales the frame to fit).
const SIZE: u32 = 512;
/// At most this many frames a second (and only while fewer than
/// [`IN_FLIGHT`] are waiting to be shown).
const FPS: f64 = 60.0;
/// Frames drawn and not yet shown, at most: two, so the next is drawn while
/// the last is on its way (one would wait out the round trip each frame).
const IN_FLIGHT: u32 = 2;
const JPEG_QUALITY: u8 = 85;
/// How often to look for changed files.
const WATCH: Duration = Duration::from_millis(250);
/// Waiting for a frame to be shown: look again this soon.
const POLL: Duration = Duration::from_millis(1);

fn main() {
    // Render errors (a shader that doesn't build) are logged by the
    // renderer: they go to the inspector too (once the network's up).
    log::set_logger(&ERRORS).ok();
    log::set_max_level(log::LevelFilter::Warn);

    let mut args = std::env::args().skip(1);
    let (Some(content), Some(material)) = (args.next(), args.next()) else {
        eprintln!("usage: enso-material-preview <content folder> <material, content-relative>");
        std::process::exit(2);
    };

    let mut engine = Engine::new();
    // Named by the material, so a restarted preview replaces its
    // predecessor in VS Code's list.
    let app = format!("material preview · {material}");
    let io = match add_workstreams(&mut engine, app) {
        Ok(io) => io,
        Err(message) => {
            // Nothing to say it with but stderr (the extension's log).
            eprintln!("error: the preview's workstreams: {message}");
            std::process::exit(1);
        }
    };
    let network = &io.network;
    ERRORS.connect(network.mail.clone());
    let mut running = Threads::default();
    for id in [network.id, io.encoder] {
        running.start(&mut engine, "enso-preview", id, true);
    }
    // Reading stdin can't be interrupted everywhere: not waited for.
    running.start(&mut engine, "enso-preview", io.stdin, false);
    let say = |event: Event| network.mail.send(NetworkMail::event(&event));
    // The engine as it is, to VS Code (again whenever it changes).
    let mut published = None;
    let mut publish = |engine: &Engine| {
        if published != Some(engine.revision()) {
            published = Some(engine.revision());
            network.mail.send(NetworkMail::Publish(Arc::new(engine.snapshot())));
        }
    };

    let mut preview = match Preview::new(&mut engine, &PathBuf::from(content), &material, (SIZE, SIZE)) {
        Ok(preview) => preview,
        Err(message) => {
            say(Event::Error { message });
            publish(&engine);
            // Keep the error on screen until the inspector closes us.
            while !io.commands.drain().any(|c| c == Command::Quit) {
                thread::sleep(WATCH);
            }
            running.stop();
            return;
        }
    };
    say(Event::Loaded { domain: domain_name(preview.domain()) });

    let start = Instant::now();
    // When the next frame is due: on a fixed clock (a frame late doesn't
    // push the rest later; sleeping overshoots a little each time).
    let period = Duration::from_secs_f64(1.0 / FPS);
    let mut next_frame = Instant::now();
    let mut last_watch = Instant::now();
    // Frames drawn and not yet shown (the inspector says `frame` for each).
    let mut in_flight = 0u32;
    loop {
        for command in io.commands.drain() {
            match command {
                Command::Frame => in_flight = in_flight.saturating_sub(1),
                Command::Quit => {
                    running.stop();
                    return;
                }
                other => preview.command(other),
            }
        }
        // A frame that failed to encode won't be shown: as good as shown.
        in_flight = in_flight.saturating_sub(io.unsent.drain().count() as u32);
        if last_watch.elapsed() >= WATCH {
            last_watch = Instant::now();
            match preview.reload_if_changed() {
                Some(Ok(())) => say(Event::Loaded { domain: domain_name(preview.domain()) }),
                Some(Err(message)) => say(Event::Error { message }),
                None => {}
            }
        }
        publish(&engine);
        let now = Instant::now();
        if in_flight >= IN_FLIGHT {
            thread::sleep(POLL);
            continue;
        }
        if now < next_frame {
            // Commands meanwhile are for the next frame anyway.
            thread::sleep(next_frame - now);
            continue;
        }
        // A frame behind (waiting to be shown): from now, not a burst.
        next_frame = (next_frame + period).max(now);
        match preview.render(&mut engine, start.elapsed().as_secs_f64()) {
            Ok(image) => {
                in_flight += 1;
                io.frames.send(image);
            }
            Err(message) => say(Event::Error { message }),
        }
    }
}

/// The network, encode and stdin workstreams, and what this thread takes
/// from them and gives them.
struct Io {
    network: NetworkHandles<Command>,
    encoder: WorkstreamId,
    stdin: WorkstreamId,
    commands: MailReceiver<Command>,
    frames: MailSender<Image>,
    unsent: MailReceiver<()>,
}

/// The network, encode and stdin workstreams, added to `engine` and
/// linked (`app`: the name VS Code shows).
fn add_workstreams(engine: &mut Engine, app: String) -> Result<Io, String> {
    let network = add_network(engine, Box::new(std::io::stdout()), app)?;
    let encoder = add_encoder(engine, JPEG_QUALITY, network.inbox)?;
    let stdin = add_stdin(engine, network.inbox)?;
    let commands = network.listen(engine)?;
    let (frames, unsent) = (encoder.sender(engine)?, encoder.listen_unsent(engine)?);
    Ok(Io { network, encoder: encoder.id, stdin, commands, frames, unsent })
}

/// Errors logged (by the renderer) go to the inspector.
static ERRORS: ErrorLog = ErrorLog::new();
