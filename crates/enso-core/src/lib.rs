//! Plain data types shared by every enso crate.
//!
//! Nothing here touches a device, a thread or the GPU: these are the values
//! that flow *between* the crates (`enso-io` produces MIDI events, enso-ui's
//! `winit` module keyboard and mouse events, `enso-content` font atlases;
//! `enso-audio`, `enso-visual` and the simulation consume them). Keeping them in one small
//! dependency-free crate means the producers and consumers agree on the types
//! without depending on each other.

pub mod describe;
pub mod font;
pub mod input;
pub mod midi;
pub mod time;

pub use describe::{Describe, Shape, TypeDesc, describe};
pub use font::{FontAtlas, Glyph};
pub use input::{
    InputEvent, Key, KeyEvent, Modifiers, MouseButton, PointerEvent, PointerEventKind, ScrollDelta, TextEvent, WindowEvent,
    WindowEventKind,
};
pub use midi::{Channel, MidiEvent, MidiMessage, PortId};
pub use time::{Clock, Timestamp};
