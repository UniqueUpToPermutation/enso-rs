//! `enso-material-preview <content folder> <material>`: the material
//! preview for the VS Code material inspector (see the crate's docs).
//! JSON lines: commands on stdin, events on stdout (frames, errors). Runs
//! until stdin closes.

use std::{
    io::{BufRead, Write},
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

use base64::Engine as _;
use enso_preview::{Command, Event, Preview, domain_name};

/// Pixels on a side (the inspector scales the frame to fit).
const SIZE: u32 = 512;
/// At most this many frames a second (and only once the last was shown).
const FPS: f64 = 30.0;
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

    let start = Instant::now();
    let mut last_frame: Option<Instant> = None;
    let mut last_watch = Instant::now();
    // A frame sent and not yet shown: wait (the inspector says `frame`).
    let mut waiting = false;
    loop {
        let wait = match (waiting, last_frame) {
            (false, Some(at)) => Duration::from_secs_f64(1.0 / FPS).saturating_sub(at.elapsed()),
            (false, None) => Duration::ZERO,
            (true, _) => WATCH,
        };
        let mut next = match commands.recv_timeout(wait) {
            Ok(command) => Some(command),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        while let Some(command) = next.take().or_else(|| commands.try_recv().ok()) {
            match command {
                Command::Frame => waiting = false,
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
        let due = last_frame.is_none_or(|at| at.elapsed().as_secs_f64() >= 1.0 / FPS);
        if waiting || !due {
            continue;
        }
        last_frame = Some(Instant::now());
        let frame = preview.render(start.elapsed().as_secs_f64()).and_then(|image| {
            let jpeg = image.jpeg(JPEG_QUALITY)?;
            let jpeg = base64::engine::general_purpose::STANDARD.encode(jpeg);
            Ok(Event::Frame { width: image.width, height: image.height, jpeg })
        });
        match frame {
            Ok(frame) => {
                send(&frame);
                waiting = true;
            }
            Err(message) => send(&Event::Error { message }),
        }
    }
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
