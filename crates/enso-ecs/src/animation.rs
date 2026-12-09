//! A scene's animations in a world (docs/design/timeline.md §3):
//! [`Animator`], the component an instance's animations live in, and
//! [`TrackControl`], how game blocks play them. The sim's `Animate` block
//! advances and applies them; the editor samples them at its playhead.

use std::{any::TypeId, sync::Arc};

use enso_animation::{Clip, Sample, Track};
use enso_block::{Block, InterfaceKind, Mark, Marked, Merge, MergeMode, Phase, PortType, Ports, Registrar, Unlinked};

use enso_asset::import::LoadContext;

use crate::{Component, DynamicValue, Entity, registry::MakeFn};

/// The animations of one instance of a scene, on an entity of their own (a
/// child of the instance's entity): their tracks, what those animate (the
/// instance's entities), each animated component's base (its table in the
/// file), and each animation's playback. Made by loading a scene that has
/// tracks.
#[derive(Clone)]
pub struct Animator {
    data: Arc<AnimatorData>,
    /// The entities the tracks animate (mapped to each instance's own).
    targets: Vec<Entity>,
    playback: Vec<Playback>,
}

/// What every instance of a scene shares.
pub(crate) struct AnimatorData {
    pub tracks: Vec<Track>,
    /// The animations, each with its tracks (indices into `tracks`).
    pub clips: Vec<Clip>,
    /// Each track's animation (an index into `clips`).
    pub clip_of: Vec<usize>,
    pub groups: Vec<Group>,
    /// Where the scene was loaded (its context, and its file): an animated
    /// component's table may name assets (`MeshDraw`'s `mesh`, a
    /// `#gen.out`), read as they were when the scene loaded.
    pub load: Option<(LoadContext, Option<String>)>,
}

impl AnimatorData {
    /// `group`'s component: its base with each `(field, value)` set, made
    /// where the scene was loaded.
    pub(crate) fn make<'a>(
        &self,
        group: &Group,
        samples: impl IntoIterator<Item = (Option<&'a str>, Sample)>,
    ) -> Result<Box<dyn DynamicValue>, String> {
        match &self.load {
            Some((cx, path)) => cx.reenter(path.as_deref(), || group.make_with(samples)),
            None => group.make_with(samples),
        }
    }
}

/// One animated component of one entity: its tracks, applied together.
pub(crate) struct Group {
    /// Index into `targets`.
    pub target: usize,
    /// Its registered name (`Transform`).
    pub component: String,
    /// The component as the file has it (empty if the entity has none).
    pub base: toml::Table,
    pub make: MakeFn,
    /// Indices into `tracks`, and the field each sets (`None`: a
    /// `Transform` track, the parts its keys have).
    pub tracks: Vec<(usize, Option<String>)>,
}

/// Where an animation is and whether it moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Playback {
    /// Seconds since it started (its tracks' values are theirs at this
    /// time, wrapped when it loops).
    pub time: f32,
    pub playing: bool,
    /// Seconds of animation per second (1: as keyed; negative: backwards).
    pub speed: f32,
}

impl Component for Animator {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        for target in &mut self.targets {
            *target = map(*target);
        }
    }
}

impl std::fmt::Debug for Animator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.data.clips.iter().map(|c| c.animation.name.as_str()).collect();
        f.debug_struct("Animator")
            .field("animations", &names)
            .field("tracks", &self.data.tracks.len())
            .field("targets", &self.targets)
            .finish()
    }
}

impl Animator {
    pub(crate) fn new(data: AnimatorData, targets: Vec<Entity>) -> Self {
        let playback =
            data.clips.iter().map(|c| Playback { time: 0.0, playing: c.animation.autoplay, speed: 1.0 }).collect();
        Self { data: Arc::new(data), targets, playback }
    }

    pub fn tracks(&self) -> &[Track] {
        &self.data.tracks
    }

    /// The animations, in the file's order (those only tracks name last).
    pub fn animations(&self) -> &[Clip] {
        &self.data.clips
    }

    /// Animation `i`'s playback.
    pub fn playback(&self, i: usize) -> Option<Playback> {
        self.playback.get(i).copied()
    }

    /// The entities the tracks animate.
    pub fn targets(&self) -> &[Entity] {
        &self.targets
    }

    /// Move every playing animation on by `dt` seconds (times its speed).
    pub fn advance(&mut self, dt: f32) {
        for p in &mut self.playback {
            if p.playing {
                p.time += dt * p.speed;
            }
        }
    }

    /// Do `action` to the animation called `animation`. Whether there is one.
    pub fn control(&mut self, animation: &str, action: TrackAction) -> bool {
        let Some(at) = self.data.clips.iter().position(|c| c.animation.name == animation) else { return false };
        let p = &mut self.playback[at];
        match action {
            TrackAction::Play => p.playing = true,
            TrackAction::Stop => p.playing = false,
            TrackAction::Seek(time) => p.time = time,
            TrackAction::Speed(speed) => p.speed = speed,
        }
        true
    }

    /// Each animated component as its tracks make it now: the target, and
    /// the value (or why it couldn't be made: a key the component refuses).
    pub fn values(&self) -> impl Iterator<Item = (Entity, Result<Box<dyn DynamicValue>, String>)> + '_ {
        self.values_with(|clip| Some(self.playback[clip].time))
    }

    /// The same, as the editor's playhead shows it: animation `animation`
    /// (`None`: every one) at `time` seconds, whatever its playback; the
    /// other animations' fields at the file's values.
    pub fn values_at<'a>(
        &'a self,
        time: f32,
        animation: Option<&'a str>,
    ) -> impl Iterator<Item = (Entity, Result<Box<dyn DynamicValue>, String>)> + 'a {
        self.values_with(move |clip| {
            animation.is_none_or(|name| self.data.clips[clip].animation.name == name).then_some(time)
        })
    }

    /// `time_of(clip)`: the time animation `clip` is shown at (`None`: not
    /// shown, its fields as the file has them).
    fn values_with<'a>(
        &'a self,
        time_of: impl Fn(usize) -> Option<f32> + Copy + 'a,
    ) -> impl Iterator<Item = (Entity, Result<Box<dyn DynamicValue>, String>)> + 'a {
        self.data.groups.iter().filter_map(move |group| {
            let entity = *self.targets.get(group.target)?;
            let samples = group.tracks.iter().filter_map(move |(i, field)| {
                let clip = &self.data.clips[self.data.clip_of[*i]];
                let time = time_of(self.data.clip_of[*i])?;
                Some((field.as_deref(), clip.value_at(&self.data.tracks[*i], time)?))
            });
            Some((entity, self.data.make(group, samples)))
        })
    }
}

impl Group {
    /// The component: its base with each `(field, sample)` set (a
    /// `Transform`'s parts, with no field).
    pub(crate) fn make_with<'a>(
        &self,
        samples: impl IntoIterator<Item = (Option<&'a str>, Sample)>,
    ) -> Result<Box<dyn DynamicValue>, String> {
        let mut table = self.base.clone();
        for (field, sample) in samples {
            match (field, sample) {
                (Some(field), Sample::Value(value)) => set_field(&mut table, field, numbers(value.as_slice())),
                (_, Sample::Pose(pose)) => {
                    if let Some(t) = pose.translation {
                        set_field(&mut table, "translation", numbers(&t.to_array()));
                    }
                    // As a quaternion: the slerped rotation, exactly.
                    if let Some(q) = pose.rotation {
                        set_field(&mut table, "rotation", numbers(&q.to_array()));
                    }
                    if let Some(s) = pose.scale {
                        set_field(&mut table, "scale", numbers(s.as_slice()));
                    }
                }
                (None, Sample::Value(_)) => {}
            }
        }
        (self.make)(toml::Value::Table(table))
    }
}

/// Numbers as a file writes them: one alone, more as a list.
fn numbers(values: &[f32]) -> toml::Value {
    match values {
        [x] => toml::Value::Float(*x as f64),
        _ => toml::Value::Array(values.iter().map(|&x| toml::Value::Float(x as f64)).collect()),
    }
}

/// Set `field` of a component's table to `value`, as a file writes it. A
/// rotation written one way replaces the other (`rotation_degrees`, a
/// `Transform`'s Euler angles, and `rotation`, its quaternion).
pub(crate) fn set_field(table: &mut toml::Table, field: &str, value: toml::Value) {
    match field {
        "rotation_degrees" => {
            table.remove("rotation");
        }
        "rotation" => {
            table.remove("rotation_degrees");
        }
        _ => {}
    }
    table.insert(field.to_owned(), value);
}

// ---- the game's control ------------------------------------------------------------------

/// Game blocks play a scene's animations through this output: any number
/// of blocks, each with an unlinked `Out<TrackControl>`, which
/// [`TrackControlLinks`] links to the sim's `Animate` block (as database
/// store gathers stores). Animations by name (an `[[animation]]`'s
/// `name`), in every instance, or in one ([`on`](Self::on)). Applied the
/// step they're written.
///
/// ```ignore
/// #[output]
/// pub tracks: Out<TrackControl>,
/// // in process:
/// io.write(&self.tracks).play("intro");
/// ```
#[derive(Debug, Clone, Default)]
pub struct TrackControl {
    commands: Vec<TrackCommand>,
}

/// One thing done to an animation.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackCommand {
    /// The instance's entity (the one with the `Prefab`); `None`: every
    /// instance.
    pub instance: Option<Entity>,
    /// The animation's name.
    pub animation: String,
    pub action: TrackAction,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrackAction {
    /// Move from where it is.
    Play,
    /// Stay where it is (its value holds).
    Stop,
    /// Go to this many seconds.
    Seek(f32),
    /// Seconds of animation per second.
    Speed(f32),
}

impl TrackControl {
    fn push(&mut self, instance: Option<Entity>, animation: &str, action: TrackAction) -> &mut Self {
        self.commands.push(TrackCommand { instance, animation: animation.to_owned(), action });
        self
    }

    pub fn play(&mut self, animation: &str) -> &mut Self {
        self.push(None, animation, TrackAction::Play)
    }

    pub fn stop(&mut self, animation: &str) -> &mut Self {
        self.push(None, animation, TrackAction::Stop)
    }

    pub fn seek(&mut self, animation: &str, seconds: f32) -> &mut Self {
        self.push(None, animation, TrackAction::Seek(seconds))
    }

    pub fn set_speed(&mut self, animation: &str, speed: f32) -> &mut Self {
        self.push(None, animation, TrackAction::Speed(speed))
    }

    /// The same, for one instance's animations only.
    pub fn on(&mut self, instance: Entity) -> InstanceTracks<'_> {
        InstanceTracks { control: self, instance }
    }

    /// The commands, in order.
    pub fn commands(&self) -> &[TrackCommand] {
        &self.commands
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Take the commands out, leaving it empty.
    pub fn take(&mut self) -> Vec<TrackCommand> {
        std::mem::take(&mut self.commands)
    }
}

/// [`TrackControl::on`]: one instance's animations.
pub struct InstanceTracks<'a> {
    control: &'a mut TrackControl,
    instance: Entity,
}

impl InstanceTracks<'_> {
    pub fn play(&mut self, animation: &str) -> &mut Self {
        self.control.push(Some(self.instance), animation, TrackAction::Play);
        self
    }

    pub fn stop(&mut self, animation: &str) -> &mut Self {
        self.control.push(Some(self.instance), animation, TrackAction::Stop);
        self
    }

    pub fn seek(&mut self, animation: &str, seconds: f32) -> &mut Self {
        self.control.push(Some(self.instance), animation, TrackAction::Seek(seconds));
        self
    }

    pub fn set_speed(&mut self, animation: &str, speed: f32) -> &mut Self {
        self.control.push(Some(self.instance), animation, TrackAction::Speed(speed));
        self
    }
}

/// Marked, so [`TrackControlLinks`] finds every block's.
impl Marked for TrackControl {
    fn mark() -> Mark {
        Mark { kind: TypeId::of::<TrackControl>(), info: Arc::new(PortType::merging::<TrackControl>()) }
    }
}

/// Links every block's unlinked `Out<TrackControl>` in a workstream's
/// Parallel phase to every unlinked `In<TrackControl>` there (the sim's
/// `Animate`, which drains them): game blocks write [`TrackControl`]
/// without a tag, as many as like. A late block; it does nothing when it
/// runs.
#[derive(Default)]
pub struct TrackControlLinks;

impl Ports for TrackControlLinks {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        "Links every game block's track control (play, stop, seek, speed) to the block that plays the tracks."
    }
}

impl Block for TrackControlLinks {
    fn register_late(&mut self, r: &mut Registrar<'_>, unlinked: &[Unlinked]) {
        let of = |kind: InterfaceKind| {
            unlinked
                .iter()
                .filter(move |u| u.kind == kind && u.phase == Some(Phase::Parallel))
                .filter(|u| u.type_id == TypeId::of::<TrackControl>())
        };
        for to in of(InterfaceKind::In) {
            for from in of(InterfaceKind::Out) {
                // Same type, so this can't fail but for a bug: never panic in a build.
                let _ = r.connect_late(from.port, to.port);
            }
        }
    }
}

/// Several game blocks may write it: `Animate` drains them all.
impl Merge for TrackControl {
    fn supports(mode: MergeMode) -> bool {
        matches!(mode, MergeMode::Single | MergeMode::Drain)
    }
    fn clear(&mut self) {
        self.commands.clear();
    }
    /// Never called: copying isn't supported (see `supports`).
    fn merge(&mut self, _other: &Self, _mode: MergeMode) {}
    fn drain(&mut self, other: &mut Self) {
        self.commands.append(&mut other.commands);
    }
}
