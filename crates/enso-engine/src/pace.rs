//! Pacing a workstream from its Begin phase (blocks.md §3a): [`Every`]
//! waits for the next tick and provides it as a [`Tick`], tagged [`TICK`],
//! for any block of the workstream to request.

use std::time::{Duration, Instant};

use enso_block::{Block, Io, Out, Ports, Registrar, Tag, Waited};
use enso_core::{Clock, Timestamp};

/// One step of a paced workstream: what [`Every`] provides.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tick {
    /// 0, 1, 2, ...
    pub index: u64,
    /// The nominal time between steps (1 / rate).
    pub period: Duration,
    /// When this step began, on the shared clock.
    pub time: Timestamp,
}

/// The tag of the current [`Tick`], provided by [`Every`] in a Begin
/// phase. Request it with `#[input(requests = TICK)] tick: In<Tick>`.
pub const TICK: Tag<Tick> = Tag::named("enso_engine::tick");

/// A Begin block: waits until the next tick (`rate` a second), then
/// outputs it ([`TICK`]). If a step overran, the next starts at once; far
/// behind (a stall, a debugger), it skips ahead rather than racing to
/// catch up. It sleeps on the workstream's own thread, as Begin may, and
/// wakes at once when the workstream is interrupted (shutting down).
pub struct Every {
    period: Duration,
    clock: Clock,
    /// When the next step is due (`None`: the first step, at once).
    next: Option<Instant>,
    index: u64,
    tick: Out<Tick>,
}

impl Every {
    /// `rate` steps a second: a positive, finite number.
    pub fn new(rate: f64, clock: Clock) -> Result<Self, String> {
        if !(rate.is_finite() && rate > 0.0) {
            return Err(format!("rate must be a positive number of steps per second, not {rate}"));
        }
        Ok(Self { period: Duration::from_secs_f64(1.0 / rate), clock, next: None, index: 0, tick: Out::default() })
    }
}

impl Ports for Every {
    fn register_ports(&mut self, r: &mut Registrar<'_>) {
        self.tick = r.output("tick", Tick::default());
        r.provide(self.tick, TICK);
    }
}

impl Block for Every {
    fn process(&mut self, io: &Io) {
        let now = Instant::now();
        let due = self.next.unwrap_or(now);
        if due > now && io.sleep(due - now) == Waited::Interrupted {
            return;
        }
        let now = Instant::now();
        let mut next = due + self.period;
        if now > next + 4 * self.period {
            next = now + self.period;
        }
        self.next = Some(next);
        *io.write(self.tick) = Tick { index: self.index, period: self.period, time: self.clock.now() };
        self.index += 1;
    }

    /// Keep the beat across rebuilds.
    fn carry_over(&mut self, previous: &mut dyn std::any::Any) {
        if let Some(previous) = previous.downcast_mut::<Self>() {
            self.next = previous.next;
            self.index = previous.index;
        }
    }
}
