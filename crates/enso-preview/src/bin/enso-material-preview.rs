//! `enso-material-preview <content folder> <material>`: the material
//! preview for the VS Code material inspector (see the crate's docs).
//! JSON lines: commands on stdin, events on stdout (frames, errors). Runs
//! until stdin closes. Its engine shows under VS Code's Workstreams (at
//! `ENSO_VSCODE`, else the default address; `ENSO_VSCODE=off` doesn't
//! connect).

use std::{
    io::{BufRead, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use base64::Engine as _;
use enso_preview::{Command, Event, Image, Preview, domain_name};

/// Pixels on a side (the inspector scales the frame to fit).
const SIZE: u32 = 512;
/// At most this many frames a second (and only while fewer than
/// [`IN_FLIGHT`] are waiting to be shown).
const FPS: f64 = 60.0;
/// Frames sent and not yet shown, at most: two, so the next is drawn while
/// the last is on its way (one would wait out the round trip each frame).
const IN_FLIGHT: u32 = 2;
const JPEG_QUALITY: u8 = 85;
/// How often to look for changed files.
const WATCH: Duration = Duration::from_millis(250);

fn main() {
    // Render errors (a shader that doesn't build) are logged by the
    // renderer: they go to the inspector too.
    log::set_logger(&ERRORS).ok();
    log::set_max_level(log::LevelFilter::Warn);

    let mut args = std::env::args().skip(1);
    let (Some(content), Some(material)) = (args.next(), args.next()) else {
        eprintln!("usage: enso-material-preview <content folder> <material, content-relative>");
        std::process::exit(2);
    };

    let commands = read_commands();
    let mut preview = match Preview::new(&PathBuf::from(content), &material, (SIZE, SIZE)) {
        Ok(preview) => preview,
        Err(message) => {
            send(&Event::Error { message });
            // Keep the error on screen until the inspector closes us.
            while commands.recv().is_ok() {}
            return;
        }
    };
    send(&Event::Loaded { domain: domain_name(preview.domain()) });

    // Its engine under VS Code's Workstreams, as a running engine's: at
    // `ENSO_VSCODE` (the extension sets it to where it listens), named by
    // the material, so a restarted preview replaces its predecessor there.
    let remote = enso_vscode::address_from_env().map(|address| {
        let app = format!("material preview · {material}");
        enso_vscode::RemoteClient::with_options(address, enso_vscode::ClientOptions { app, ..Default::default() })
    });
    let mut published = None;

    let start = Instant::now();
    // When the next frame is due: on a fixed clock (a frame late doesn't
    // push the rest later; sleeping overshoots a little each time).
    let period = Duration::from_secs_f64(1.0 / FPS);
    let mut next_frame = Instant::now();
    let mut last_watch = Instant::now();
    // Frames drawn and not yet shown (the inspector says `frame` for each),
    // the encoder's included.
    let in_flight = Arc::new(AtomicU32::new(0));
    let encoder = encode_frames(in_flight.clone());
    loop {
        let waiting = in_flight.load(Ordering::Relaxed) >= IN_FLIGHT;
        let wait = if waiting { WATCH } else { next_frame.saturating_duration_since(Instant::now()) };
        let mut next = match commands.recv_timeout(wait) {
            Ok(command) => Some(command),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        while let Some(command) = next.take().or_else(|| commands.try_recv().ok()) {
            match command {
                Command::Frame => {
                    // At most down to 0 (a stray `frame`): `try_update`
                    // retries if the encoder changed it meanwhile.
                    let _ = in_flight.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
                }
                other => preview.command(other),
            }
        }
        if last_watch.elapsed() >= WATCH {
            last_watch = Instant::now();
            match preview.reload_if_changed() {
                Some(Ok(())) => send(&Event::Loaded { domain: domain_name(preview.domain()) }),
                Some(Err(message)) => send(&Event::Error { message }),
                None => {}
            }
        }
        let now = Instant::now();
        let due = now >= next_frame;
        if in_flight.load(Ordering::Relaxed) >= IN_FLIGHT || !due {
            continue;
        }
        // Only when the engine changed (it's built once; cheap to ask).
        if let Some(remote) = &remote
            && published != Some(preview.engine().revision())
        {
            remote.publish(&preview.engine().snapshot());
            published = Some(preview.engine().revision());
        }
        // A frame behind (waiting to be shown): from now, not a burst.
        next_frame = (next_frame + period).max(now);
        match preview.render(start.elapsed().as_secs_f64()) {
            Ok(image) => {
                in_flight.fetch_add(1, Ordering::Relaxed);
                // The encoder gone (it can't be, but): nothing to send.
                let _ = encoder.send(image);
            }
            Err(message) => send(&Event::Error { message }),
        }
    }
}

/// Frames sent to the returned channel are encoded (JPEG, base64) and sent
/// as [`Event::Frame`]s, on a thread of their own: encoding takes longer
/// than drawing, and so overlaps the next frame's. One that fails is an
/// [`Event::Error`], and no longer in flight.
fn encode_frames(in_flight: Arc<AtomicU32>) -> mpsc::Sender<Image> {
    let (sender, receiver) = mpsc::channel::<Image>();
    std::thread::spawn(move || {
        for image in receiver {
            match image.jpeg(JPEG_QUALITY) {
                Ok(jpeg) => {
                    let jpeg = base64::engine::general_purpose::STANDARD.encode(jpeg);
                    send(&Event::Frame { width: image.width, height: image.height, jpeg });
                }
                Err(message) => {
                    in_flight.fetch_sub(1, Ordering::Relaxed);
                    send(&Event::Error { message: format!("encoding a frame: {message}") });
                }
            }
        }
    });
    sender
}

/// Commands from stdin, read on a thread of their own; the channel closes
/// when stdin does (the inspector is gone).
fn read_commands() -> mpsc::Receiver<Command> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Command>(&line) {
                Ok(command) => {
                    if sender.send(command).is_err() {
                        break;
                    }
                }
                Err(err) => send(&Event::Error { message: format!("a command the preview can't read: {err}") }),
            }
        }
    });
    receiver
}

/// One event, as a line on stdout.
fn send(event: &Event) {
    let Ok(line) = serde_json::to_string(event) else { return };
    let mut out = std::io::stdout().lock();
    // The inspector gone: nothing to tell.
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

/// Errors logged (by the renderer), sent as [`Event::Error`]; warnings to
/// stderr (the extension's log).
struct Errors;

static ERRORS: Errors = Errors;

impl log::Log for Errors {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record) {
        match record.level() {
            log::Level::Error => send(&Event::Error { message: record.args().to_string() }),
            _ => eprintln!("{}: {}", record.level(), record.args()),
        }
    }

    fn flush(&self) {}
}
