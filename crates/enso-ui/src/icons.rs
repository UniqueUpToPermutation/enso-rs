//! VS Code's icons (Codicons) in egui, so the graph view, which runs inside
//! VS Code, looks like the editor around it.
//!
//! Codicons is a font whose glyphs sit in Unicode's private use area, where
//! egui's own fonts have nothing. [`install`] adds it as the *lowest
//! priority fallback* of the normal text families, so any string containing
//! one of the characters below draws the icon, with no special font family
//! (and nothing breaks if it isn't installed: the character is just
//! missing). The font is vendored in `third_party/codicons` (CC BY 4.0).

use egui::{
    Context, FontFamily,
    epaint::text::{FontData, FontInsert, FontPriority, InsertFontFamily},
};

/// The font file (`third_party/codicons/codicon.ttf`).
pub const CODICON_TTF: &[u8] = include_bytes!("../../../third_party/codicons/codicon.ttf");

/// Make the icons below drawable. Cheap to call every frame: egui ignores a
/// font it already has.
pub fn install(ctx: &Context) {
    let fallback = |family| InsertFontFamily { family, priority: FontPriority::Lowest };
    ctx.add_font(FontInsert {
        name: "codicon".to_owned(),
        data: FontData::from_static(CODICON_TTF),
        families: vec![fallback(FontFamily::Proportional), fallback(FontFamily::Monospace)],
    });
}

// Codepoints from the package's `dist/codicon.csv`, named as VS Code names
// them (`ThemeIcon("server-process")` in the extension).

/// A workstream (`server-process`).
pub const SERVER_PROCESS: char = '\u{EBA2}';
/// A real-time workstream (`pulse`).
pub const PULSE: char = '\u{EB31}';
/// A composite block (`symbol-namespace`).
pub const SYMBOL_NAMESPACE: char = '\u{EA8B}';
/// A leaf block (`symbol-class`).
pub const SYMBOL_CLASS: char = '\u{EB5B}';
/// An input port (`sign-in`).
pub const SIGN_IN: char = '\u{EA6F}';
/// An output port (`sign-out`).
pub const SIGN_OUT: char = '\u{EA6E}';
/// An inbox (`mail`).
pub const MAIL: char = '\u{EB1C}';
/// An outbox (`send`).
pub const SEND: char = '\u{EC0F}';

#[cfg(test)]
mod tests {
    use super::*;

    /// The font really has these glyphs (a codepoint copied wrong, or a
    /// font update that renumbered them, would draw nothing).
    #[test]
    fn the_font_has_every_icon() {
        let ctx = Context::default();
        install(&ctx);
        // One frame, so the font is applied. Its texture updates are for a
        // GPU this test doesn't have.
        let mut output = ctx.run_ui(Default::default(), |_| {});
        output.textures_delta.clear();
        for icon in [SERVER_PROCESS, PULSE, SYMBOL_NAMESPACE, SYMBOL_CLASS, SIGN_IN, SIGN_OUT, MAIL, SEND] {
            let has = ctx.fonts_mut(|fonts| fonts.has_glyph(&egui::FontId::proportional(14.0), icon));
            assert!(has, "no glyph for U+{:04X}", icon as u32);
        }
    }
}
