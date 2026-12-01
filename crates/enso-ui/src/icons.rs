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
/// Undo a change: reset to the inherited value (`discard`).
pub const DISCARD: char = '\u{EAE2}';
/// Modify (`edit`, a pencil).
pub const EDIT: char = '\u{EA73}';
/// Make a folder (`new-folder`).
pub const NEW_FOLDER: char = '\u{EA80}';
/// Redo (`redo`; undo is [`DISCARD`], VS Code's own undo arrow).
pub const REDO: char = '\u{EBB0}';
/// Delete (`trash`).
pub const TRASH: char = '\u{EA81}';
/// Rename (`rename`).
pub const RENAME: char = '\u{EC61}';
/// Bring files in (`desktop-download`).
pub const IMPORT: char = '\u{EA78}';
/// A folder (`folder`).
pub const FOLDER: char = '\u{EA83}';
/// An open folder (`folder-opened`).
pub const FOLDER_OPENED: char = '\u{EAF7}';
/// An image (`file-media`).
pub const FILE_MEDIA: char = '\u{EAEA}';
/// A file of no known kind (`file-binary`).
pub const FILE_BINARY: char = '\u{EAE8}';
/// A font (`text-size`).
pub const TEXT_SIZE: char = '\u{EB69}';
/// Reload (`refresh`).
pub const REFRESH: char = '\u{EB37}';
/// Build (`package`).
pub const PACKAGE: char = '\u{EB29}';
/// Up a folder (`arrow-up`).
pub const ARROW_UP: char = '\u{EAA1}';
/// The top folder (`home`).
pub const HOME: char = '\u{EB06}';
/// A warning (`warning`).
pub const WARNING: char = '\u{EA6C}';
/// Set here (`circle-filled`).
pub const CIRCLE_FILLED: char = '\u{EA71}';
/// Open: click to close (`chevron-down`).
pub const CHEVRON_DOWN: char = '\u{EAB4}';
/// Closed: click to open (`chevron-right`).
pub const CHEVRON_RIGHT: char = '\u{EAB6}';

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
        for icon in [
            SERVER_PROCESS,
            PULSE,
            SYMBOL_NAMESPACE,
            SYMBOL_CLASS,
            SIGN_IN,
            SIGN_OUT,
            MAIL,
            SEND,
            DISCARD,
            EDIT,
            NEW_FOLDER,
            REDO,
            TRASH,
            RENAME,
            IMPORT,
            FOLDER,
            FOLDER_OPENED,
            FILE_MEDIA,
            FILE_BINARY,
            TEXT_SIZE,
            REFRESH,
            PACKAGE,
            ARROW_UP,
            HOME,
            WARNING,
            CIRCLE_FILLED,
            CHEVRON_DOWN,
            CHEVRON_RIGHT,
        ] {
            let has = ctx.fonts_mut(|fonts| fonts.has_glyph(&egui::FontId::proportional(14.0), icon));
            assert!(has, "no glyph for U+{:04X}", icon as u32);
        }
    }
}
