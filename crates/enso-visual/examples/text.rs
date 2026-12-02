//! MSDF text in the scene: a waving title, a subtitle, and a ring of note
//! names that light up in turn.
//!
//! Run with:   cargo run -p enso-visual --example text
//!
//! The font (Noto Sans, SIL Open Font License) is turned into a multi-channel
//! signed distance field atlas at startup, by enso-content's font builder (a
//! project would compile it ahead of time, from its content/ folder). `examples/shaders/text_glow.wgsl`
//! draws outlines and the per-letter wave; it reloads when saved.

mod common;

use common::{Example, Setup, Sim, hue};
use enso_ecs::Entity;
use enso_visual::{
    BlendMode, Camera, InstanceValues, MaterialDesc, Param, Renderer, TextString, Transform,
    glam::{Quat, Vec3, Vec4},
    text::{FontDesc, TextAlign, TextDraw},
};

fn main() {
    common::run::<TextExample>();
}

const FONT: &[u8] = include_bytes!("fonts/NotoSans-Regular.ttf");
// Noto Sans has no ♯ (U+266F), so '#' it is; characters a font lacks show as '?'.
const NOTES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

struct TextExample {
    /// The `struct Instance` field that lights a note name.
    energy: Param<f32>,
    /// The note names' entities. Made after the subtitle: they share its
    /// (blended) material, and blended text draws in the order it was made.
    notes: Vec<Entity>,
}

impl Example for TextExample {
    const TITLE: &'static str = "text";

    fn init(setup: &mut Setup<'_>) -> Self {
        let text_shader = setup.text_shader("text_glow.wgsl", BlendMode::Alpha);
        let sky_shader = setup.sky_shader("sky.wgsl");
        let renderer = &mut *setup.renderer;

        let atlas = enso_content::font::build_atlas(FONT, &Default::default()).unwrap();
        let font = renderer.create_font(&FontDesc::new("Noto Sans", &atlas)).unwrap();
        // Big text: thick outline, waving letters.
        let title = renderer
            .create_material(
                &MaterialDesc::new(text_shader)
                    .with_param("outline_color", Vec3::new(0.05, 0.02, 0.10))
                    .with_param("outline_px", 3.0f32)
                    .with_param("wave", 0.12f32),
            )
            .unwrap();
        // Small text: thin outline, no wave.
        let small = renderer
            .create_material(
                &MaterialDesc::new(text_shader)
                    .with_param("outline_color", Vec3::new(0.02, 0.02, 0.06))
                    .with_param("outline_px", 1.5f32),
            )
            .unwrap();
        let sky = renderer
            .create_material(
                &MaterialDesc::new(sky_shader)
                    .with_param("sun_dir", Vec3::new(-0.4, 0.15, -1.0).normalize())
                    .with_param("horizon", Vec3::new(0.55, 0.30, 0.45))
                    .with_param("zenith", Vec3::new(0.05, 0.05, 0.18)),
            )
            .unwrap();

        // Everything but the ring's motion and light never changes: the
        // sky, both lines of text, and the note names' strings and colours.
        let sim = &mut setup.sim;
        sim.globals().sky = Some(sky);
        let title_text = sim.spawn();
        sim.set(
            title_text,
            TextDraw::new(font, title)
                .with_size(1.6)
                .with_align(TextAlign::Center)
                .with_color(Vec4::new(1.0, 0.85, 0.6, 1.0)),
        );
        sim.set(title_text, TextString::new("enso"));
        sim.set(title_text, Transform::from_translation(Vec3::new(0.0, 1.0, 0.0)));
        let subtitle = sim.spawn();
        sim.set(
            subtitle,
            TextDraw::new(font, small)
                .with_size(0.32)
                .with_align(TextAlign::Center)
                .with_color(Vec4::new(0.85, 0.85, 1.0, 1.0)),
        );
        sim.set(subtitle, TextString::new("improvise · listen · play"));
        sim.set(subtitle, Transform::from_translation(Vec3::new(0.0, 0.5, 0.0)));
        let mut notes = Vec::new();
        for (k, name) in NOTES.iter().enumerate() {
            let note = sim.spawn();
            let f = k as f32 / NOTES.len() as f32;
            let draw = TextDraw::new(font, small)
                .with_size(0.5)
                .with_align(TextAlign::Center)
                .with_color(hue(f) * 0.6 + Vec4::splat(0.4));
            sim.set(note, draw);
            sim.set(note, TextString::new(*name));
            notes.push(note);
        }

        Self { energy: renderer.instance_param(small, "energy").unwrap(), notes }
    }

    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>) {
        let t = time as f32;
        sim.globals().camera = Camera {
            eye: Vec3::new((t * 0.15).sin() * 1.5, 1.0, 6.5),
            target: Vec3::new(0.0, 0.1, 0.0),
            ..Default::default()
        };

        // A ring of note names turning slowly; a "playhead" lights them in turn.
        for (k, &note) in self.notes.iter().enumerate() {
            let f = k as f32 / NOTES.len() as f32;
            let angle = f * std::f32::consts::TAU + t * 0.2;
            let position = Vec3::new(angle.sin() * 3.2, -1.1, angle.cos() * 3.2);
            let playhead = (t * 2.0 - k as f32 * 0.5).cos().max(0.0).powi(6);
            sim.set(note, Transform::from_translation(position).with_rotation(Quat::from_rotation_y(angle)));
            sim.set(note, InstanceValues::new().with(self.energy, playhead));
        }
    }
}

/// `cargo test` renders this example headless and compares it with
/// `examples/golden/text.png` (see `common::assert_golden`).
#[cfg(test)]
mod tests {
    #[test]
    fn matches_golden_image() {
        crate::common::assert_golden::<crate::TextExample>();
    }
}
