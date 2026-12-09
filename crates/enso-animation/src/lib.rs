//! Animation tracks (docs/design/timeline.md): a scene file's `[[track]]`
//! tables, each animating one field of one entity's component through
//! keyframes, and how a track's value at a time is found.
//!
//! ```toml
//! [[track]]
//! entity = "cube 0"
//! field = "Transform.rotation_degrees"
//! loop = true
//! keys = [
//!   { time = 0.0, value = [0, 0, 0] },
//!   { time = 2.0, value = [0, 180, 0], interpolation = "linear" },
//!   { time = 4.0, value = [0, 360, 0] },
//! ]
//! ```
//!
//! Plain serde types and arithmetic, so the runtime (enso-ecs, enso-sim),
//! the editor helper and the WebAssembly timeline share them. Sampling
//! never allocates: a [`Value`] is up to four numbers, inline.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// One animated field, by name: `entity`'s `field` (`Component.field`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Track {
    /// The entity's name in the scene file.
    pub entity: String,
    /// `Component.field`: `Transform.translation`, `Light.intensity`.
    pub field: String,
    /// What the game calls it (several tracks may share a name, and are
    /// played together). Unnamed: [`Track::label`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Start again after [`length`](Track::length); otherwise the last
    /// key's value holds.
    #[serde(default, rename = "loop", skip_serializing_if = "is_false")]
    pub looping: bool,
    /// Plays from when the scene starts; `false`: waits for the game.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub autoplay: bool,
    /// The loop's length, in seconds (default: the last key's time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f32>,
    /// In time order.
    pub keys: Vec<Key>,
}

fn yes() -> bool {
    true
}
fn is_true(b: &bool) -> bool {
    *b
}
fn is_false(b: &bool) -> bool {
    !*b
}

/// A keyframe: the field's value at a time.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    /// Seconds from the track's start.
    pub time: f32,
    pub value: Value,
    /// How the value goes from this key to the next.
    #[serde(default, skip_serializing_if = "Interpolation::is_default")]
    pub interpolation: Interpolation,
}

/// How a track's value goes from a key to the next (Blender's names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interpolation {
    /// Smoothly, with automatic clamped handles (Blender's *Auto Clamped*):
    /// flat at a local extreme and at the first and last key, never
    /// overshooting.
    #[default]
    Bezier,
    /// In a straight line.
    Linear,
    /// The key's value until the next key.
    Constant,
}

impl Interpolation {
    pub const ALL: [Interpolation; 3] = [Interpolation::Bezier, Interpolation::Linear, Interpolation::Constant];

    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// As the file writes it.
    pub fn word(self) -> &'static str {
        match self {
            Interpolation::Bezier => "bezier",
            Interpolation::Linear => "linear",
            Interpolation::Constant => "constant",
        }
    }
}

/// A field's value: a number, or a vector of 2–4 (a file writes `1.5` or
/// `[1, 2, 3]`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Value {
    len: u8,
    values: [f32; 4],
}

impl Value {
    pub fn number(x: f32) -> Self {
        Self { len: 1, values: [x, 0.0, 0.0, 0.0] }
    }

    /// A vector of 2–4 numbers (`None`: another length).
    pub fn vector(values: &[f32]) -> Option<Self> {
        if !(2..=4).contains(&values.len()) {
            return None;
        }
        let mut out = [0.0; 4];
        out[..values.len()].copy_from_slice(values);
        Some(Self { len: values.len() as u8, values: out })
    }

    /// Its numbers (one for a number).
    pub fn as_slice(&self) -> &[f32] {
        &self.values[..self.len as usize]
    }

    /// 1 for a number, else the vector's length.
    pub fn len(&self) -> usize {
        self.len as usize
    }

    /// Never: a value has at least one number.
    pub fn is_empty(&self) -> bool {
        false
    }

    /// A number (not a vector of one).
    pub fn is_number(&self) -> bool {
        self.len == 1
    }

    /// Each number through `f`, with the other's same one.
    fn zip(self, other: Value, f: impl Fn(f32, f32) -> f32) -> Value {
        let mut out = self;
        for i in 0..self.len as usize {
            out.values[i] = f(self.values[i], other.values[i]);
        }
        out
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.is_number() { self.values[0].serialize(s) } else { self.as_slice().serialize(s) }
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum File {
            Number(f32),
            Vector(Vec<f32>),
        }
        match File::deserialize(d) {
            Ok(File::Number(x)) => Ok(Value::number(x)),
            Ok(File::Vector(v)) => Value::vector(&v)
                .ok_or_else(|| serde::de::Error::custom(format!("a vector has 2 to 4 numbers, not {}", v.len()))),
            Err(_) => Err(serde::de::Error::custom("a key's value is a number or a list of 2 to 4 numbers")),
        }
    }
}

impl Track {
    /// What the game calls it: its `name`, else `entity.Component.field`.
    pub fn label(&self) -> String {
        self.name.clone().unwrap_or_else(|| format!("{}.{}", self.entity, self.field))
    }

    /// The component and the field it animates (`None`: `field` isn't
    /// `Component.field`).
    pub fn target(&self) -> Option<(&str, &str)> {
        let (component, field) = self.field.split_once('.')?;
        (!component.is_empty() && !field.is_empty()).then_some((component, field))
    }

    /// Whether it's usable: a `Component.field`, keys in time order (none
    /// negative, no two at one time), values of one shape, a positive
    /// length. The message says what's wrong.
    pub fn check(&self) -> Result<(), String> {
        if self.target().is_none() {
            return Err(format!("`field` is `Component.field`, not `{}`", self.field));
        }
        let Some(first) = self.keys.first() else { return Err("it has no keys".into()) };
        let mut last = -1.0;
        for key in &self.keys {
            if !key.time.is_finite() || key.time < 0.0 {
                return Err(format!("a key's time is {}: times are seconds, from 0", key.time));
            }
            if key.time <= last {
                return Err(format!("the key at {}s: keys are in time order, no two at one time", key.time));
            }
            last = key.time;
            if key.value.len() != first.value.len() {
                return Err(format!("the key at {}s has {} numbers, the first key {}", key.time, key.value.len(), first.value.len()));
            }
            if key.value.as_slice().iter().any(|x| !x.is_finite()) {
                return Err(format!("the key at {}s: its value isn't a finite number", key.time));
            }
        }
        if let Some(length) = self.length
            && !(length.is_finite() && length > 0.0)
        {
            return Err(format!("`length` is {length}: a positive number of seconds"));
        }
        Ok(())
    }

    /// The last key's time (0 with no keys).
    pub fn end(&self) -> f32 {
        self.keys.last().map_or(0.0, |k| k.time)
    }

    /// The loop's length: `length`, else the last key's time.
    pub fn length(&self) -> f32 {
        self.length.unwrap_or_else(|| self.end())
    }

    /// Where in the track `time` (seconds since it started playing) is:
    /// wrapped into the loop when looping, else as is (before 0: 0).
    pub fn local_time(&self, time: f32) -> f32 {
        let length = self.length();
        if self.looping && length > 0.0 { time.rem_euclid(length) } else { time.max(0.0) }
    }

    /// The value `time` seconds after it started playing (looping: wrapped).
    pub fn value_at(&self, time: f32) -> Option<Value> {
        self.sample(self.local_time(time))
    }

    /// The value at `t` in the track (not wrapped): before the first key,
    /// its value; after the last, the last's. `None`: no keys.
    pub fn sample(&self, t: f32) -> Option<Value> {
        let keys = &self.keys;
        let first = keys.first()?;
        // The first key after `t`.
        let next = keys.partition_point(|k| k.time <= t);
        if next == 0 {
            return Some(first.value);
        }
        if next == keys.len() {
            return Some(keys[next - 1].value);
        }
        let (i, a, b) = (next - 1, &keys[next - 1], &keys[next]);
        let h = b.time - a.time;
        let s = ((t - a.time) / h).clamp(0.0, 1.0);
        Some(match a.interpolation {
            Interpolation::Constant => a.value,
            Interpolation::Linear => a.value.zip(b.value, |x, y| x + (y - x) * s),
            Interpolation::Bezier => {
                // Cubic Hermite with each key's automatic slope.
                let (ma, mb) = (self.slope(i), self.slope(i + 1));
                let (s2, s3) = (s * s, s * s * s);
                let (h00, h10, h01, h11) = (2.0 * s3 - 3.0 * s2 + 1.0, s3 - 2.0 * s2 + s, -2.0 * s3 + 3.0 * s2, s3 - s2);
                let mut out = a.value;
                for c in 0..a.value.len() {
                    out.values[c] = h00 * a.value.values[c]
                        + h10 * h * ma.values[c]
                        + h01 * b.value.values[c]
                        + h11 * h * mb.values[c];
                }
                out
            }
        })
    }

    /// Whether the loop closes on itself: looping, a key at 0 and one at
    /// the loop's end with the same value. Then the curve runs on through
    /// the end into the start: the first and last keys' slopes see the keys
    /// on the loop's other side, so a cycle (a circle, a bob) has no hitch.
    pub fn seamless(&self) -> bool {
        let (Some(first), Some(last)) = (self.keys.first(), self.keys.last()) else { return false };
        self.looping && self.keys.len() >= 3 && first.time == 0.0 && last.time == self.length() && first.value == last.value
    }

    /// Key `k`'s automatic, clamped slope (value per second), per number:
    /// its neighbours' slope, flat at the first and last key (unless the
    /// loop is [`seamless`](Track::seamless)) and at a local extreme, and at
    /// most 3× either side's own slope, so the curve never overshoots its
    /// keys (monotone, as Fritsch–Carlson).
    fn slope(&self, k: usize) -> Value {
        let keys = &self.keys;
        let mut out = keys[k].value.zip(keys[k].value, |_, _| 0.0);
        let last = keys.len() - 1;
        // The neighbours: (time, value) before and after.
        let (p, n) = if k > 0 && k < last {
            ((keys[k - 1].time, keys[k - 1].value), (keys[k + 1].time, keys[k + 1].value))
        } else if self.seamless() {
            let length = self.length();
            let (before, after) = (&keys[last - 1], &keys[1]);
            if k == 0 {
                ((before.time - length, before.value), (after.time, after.value))
            } else {
                ((before.time, before.value), (after.time + length, after.value))
            }
        } else {
            return out;
        };
        let c = &keys[k];
        for i in 0..c.value.len() {
            let left = (c.value.values[i] - p.1.values[i]) / (c.time - p.0);
            let right = (n.1.values[i] - c.value.values[i]) / (n.0 - c.time);
            if left * right <= 0.0 {
                continue; // an extreme, or flat on a side
            }
            let m = (n.1.values[i] - p.1.values[i]) / (n.0 - p.0);
            let limit = 3.0 * left.abs().min(right.abs());
            out.values[i] = m.clamp(-limit, limit);
        }
        out
    }
}

/// The tracks of a scene file: its `[[track]]` tables (none: empty).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tracks {
    #[serde(default, rename = "track")]
    pub tracks: Vec<Track>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(keys: &[(f32, &[f32], Interpolation)]) -> Track {
        Track {
            entity: "e".into(),
            field: "Transform.translation".into(),
            name: None,
            looping: false,
            autoplay: true,
            length: None,
            keys: keys
                .iter()
                .map(|&(time, v, interpolation)| Key {
                    time,
                    value: if v.len() == 1 { Value::number(v[0]) } else { Value::vector(v).unwrap() },
                    interpolation,
                })
                .collect(),
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn reads_the_file() {
        let text = r#"
[[track]]
entity = "cube"
field = "Transform.rotation_degrees"
loop = true
keys = [
  { time = 0.0, value = [0, 0, 0] },
  { time = 2.0, value = [0, 180, 0], interpolation = "linear" },
  { time = 4, value = [0, 360, 0] },
]

[[track]]
entity = "lamp"
field = "Light.intensity"
name = "flash"
autoplay = false
keys = [{ time = 0.5, value = 2 }]
"#;
        let tracks: Tracks = toml::from_str(text).unwrap();
        let [spin, flash] = &tracks.tracks[..] else { panic!() };
        assert!(spin.looping && spin.autoplay && spin.check().is_ok());
        assert_eq!(spin.keys[1].interpolation, Interpolation::Linear);
        assert_eq!(spin.keys[2].value.as_slice(), [0.0, 360.0, 0.0]);
        assert_eq!(spin.target(), Some(("Transform", "rotation_degrees")));
        assert_eq!(spin.label(), "cube.Transform.rotation_degrees");
        assert!(!flash.autoplay && flash.keys[0].value.is_number());
        assert_eq!(flash.label(), "flash");
        // Written back as it was read (defaults left out).
        let again: Tracks = toml::from_str(&toml::to_string(&tracks).unwrap()).unwrap();
        assert_eq!(again, tracks);
        assert!(!toml::to_string(&tracks).unwrap().contains("autoplay = true"));

        let bad = |s: &str| toml::from_str::<Tracks>(s).err().map(|e| e.message().to_owned());
        assert!(bad("[[track]]\nentity='a'\nfield='T.x'\nkeys=[{time=0, value=[1,2,3,4,5]}]").unwrap().contains("2 to 4"));
        assert!(bad("[[track]]\nentity='a'\nfield='T.x'\nkeys=[{time=0, value='x'}]").is_some());
        assert!(bad("[[track]]\nentity='a'\nfield='T.x'\nkeys=[]\nspeed=2").is_some(), "unknown keys refused");
    }

    #[test]
    fn checks() {
        use Interpolation::Linear as L;
        assert!(track(&[(0.0, &[0.0], L), (1.0, &[1.0], L)]).check().is_ok());
        assert!(track(&[]).check().unwrap_err().contains("no keys"));
        assert!(track(&[(1.0, &[0.0], L), (1.0, &[1.0], L)]).check().unwrap_err().contains("time order"));
        assert!(track(&[(-1.0, &[0.0], L)]).check().unwrap_err().contains("from 0"));
        assert!(track(&[(0.0, &[0.0], L), (1.0, &[1.0, 2.0], L)]).check().unwrap_err().contains("numbers"));
        let mut t = track(&[(0.0, &[0.0], L)]);
        t.field = "translation".into();
        assert!(t.check().unwrap_err().contains("Component.field"));
        t.field = "T.x".into();
        t.length = Some(0.0);
        assert!(t.check().unwrap_err().contains("length"));
    }

    #[test]
    fn samples_each_interpolation() {
        use Interpolation::*;
        let t = track(&[(1.0, &[0.0, 10.0], Linear), (3.0, &[2.0, 20.0], Constant), (4.0, &[5.0, 0.0], Bezier)]);
        // Before the first key and after the last: held.
        assert_eq!(t.sample(0.0).unwrap().as_slice(), [0.0, 10.0]);
        assert_eq!(t.sample(9.0).unwrap().as_slice(), [5.0, 0.0]);
        // Linear, then constant up to the next key.
        assert_eq!(t.sample(2.0).unwrap().as_slice(), [1.0, 15.0]);
        assert_eq!(t.sample(3.9).unwrap().as_slice(), [2.0, 20.0]);
        assert_eq!(t.sample(4.0).unwrap().as_slice(), [5.0, 0.0]);
    }

    #[test]
    fn bezier_is_smooth_and_never_overshoots() {
        use Interpolation::Bezier as B;
        // Ends are flat: halfway between two keys, the middle.
        let two = track(&[(0.0, &[0.0], B), (2.0, &[10.0], B)]);
        assert!(close(two.sample(1.0).unwrap().as_slice()[0], 5.0));
        // Eased: slower near the keys than linear.
        assert!(two.sample(0.2).unwrap().as_slice()[0] < 1.0);
        // Rising through a middle key: the curve keeps rising (never dips
        // back), and stays within the keys' range.
        let rise = track(&[(0.0, &[0.0], B), (1.0, &[1.0], B), (1.1, &[10.0], B)]);
        let mut last = -1.0;
        for i in 0..=110 {
            let v = rise.sample(i as f32 / 100.0).unwrap().as_slice()[0];
            assert!(v >= last - 1e-5 && (-1e-5..=10.0 + 1e-5).contains(&v), "at {i}: {v}");
            last = v;
        }
        // A peak is flat: no overshoot above it.
        let peak = track(&[(0.0, &[0.0], B), (1.0, &[1.0], B), (2.0, &[0.0], B)]);
        for i in 0..=200 {
            assert!(peak.sample(i as f32 / 100.0).unwrap().as_slice()[0] <= 1.0 + 1e-5);
        }
    }

    #[test]
    fn loops() {
        use Interpolation::Linear as L;
        let mut t = track(&[(0.0, &[0.0], L), (2.0, &[360.0], L)]);
        assert!(close(t.value_at(3.0).unwrap().as_slice()[0], 360.0), "not looping: held");
        t.looping = true;
        assert!(close(t.value_at(3.0).unwrap().as_slice()[0], 180.0));
        assert!(close(t.value_at(-0.5).unwrap().as_slice()[0], 270.0), "before 0 wraps too");
        // A longer loop holds the last key until it starts again.
        t.length = Some(4.0);
        assert!(close(t.value_at(3.0).unwrap().as_slice()[0], 360.0));
        assert!(close(t.value_at(5.0).unwrap().as_slice()[0], 180.0));
    }

    /// A closed loop (a key at 0 and at its end, the same value) runs
    /// smoothly through its end: a circle keyed every 30° stays round, with
    /// no hitch where it starts again.
    #[test]
    fn a_closed_loop_has_no_hitch() {
        use Interpolation::Bezier as B;
        let keys: Vec<(f32, [f32; 2])> = (0..=12)
            .map(|k| {
                let a = (k % 12) as f32 * std::f32::consts::TAU / 12.0;
                (k as f32, [a.cos(), a.sin()])
            })
            .collect();
        let keys: Vec<(f32, &[f32], Interpolation)> = keys.iter().map(|(t, v)| (*t, &v[..], B)).collect();
        let mut circle = track(&keys);
        circle.looping = true;
        assert!(circle.seamless());
        for i in 0..=240 {
            let v = circle.value_at(i as f32 / 20.0).unwrap();
            let [x, y] = [v.as_slice()[0], v.as_slice()[1]];
            assert!(((x * x + y * y).sqrt() - 1.0).abs() < 0.01, "at {}: radius {}", i as f32 / 20.0, (x * x + y * y).sqrt());
        }
        // Moving at the start as at the end (not held flat there).
        let speed = |c: &Track, t: f32| (c.value_at(t + 0.01).unwrap().as_slice()[1] - c.value_at(t).unwrap().as_slice()[1]) / 0.01;
        let (start, end) = (speed(&circle, 0.0), speed(&circle, 11.99));
        assert!(start > 0.4 && (start - end).abs() < 0.05, "{start} {end}");
        // Not looping: the ends stay flat.
        circle.looping = false;
        assert!(!circle.seamless() && speed(&circle, 0.0) < 0.05);
    }
}
