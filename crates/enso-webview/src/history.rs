//! The content browser's undo history: what each change did, as plain
//! data, and what undoing or redoing it asks of the extension.
//!
//! Files live on the extension's side, so undo/redo are requests too:
//!
//! - **Settings** edits keep the TOML text before and after (a slider drag
//!   is one step: the edit is recorded when it's written, after the pause).
//! - **Created** things (a new folder, dropped files) are undone by moving
//!   them into the panel's *stash* (a temporary folder the extension keeps
//!   until the panel closes) and redone by copying them back.
//! - **Deleted** things went to the OS trash, and a copy into the stash
//!   first, so undo can copy them back (VS Code can't restore from the
//!   trash); redo trashes them again.
//! - **Renamed** pairs are renamed back.

use serde::Serialize;

/// One undoable change.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// A settings file's text, before and after (`None`: no file).
    Settings { path: String, before: Option<String>, after: Option<String> },
    /// Folders or files that were made (by New Folder, or dropped in).
    Created { paths: Vec<String>, stash: String },
    /// Folders or files moved to the trash (copied to `stash` first).
    Deleted { paths: Vec<String>, stash: String },
    /// `(from, to)`, in the order they were done.
    Renamed { pairs: Vec<(String, String)> },
}

/// What the extension is asked to do to files (the history's part of
/// `ContentRequest`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FileRequest {
    Write { path: String, text: String },
    Delete { path: String },
    /// Copy `paths` into the stash `stash`, then move them to the OS trash.
    Trash { paths: Vec<String>, stash: String },
    /// Move `paths` into the stash `stash` (no trash: undoing a creation).
    Stash { paths: Vec<String>, stash: String },
    /// Copy `paths` back from the stash `stash`.
    Restore { paths: Vec<String>, stash: String },
    /// Rename each `from` to `to`, in order.
    Rename { pairs: Vec<(String, String)> },
}

impl Action {
    /// For the Undo/Redo buttons' tooltips: "rename logo.png".
    pub fn label(&self) -> String {
        let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_owned();
        let names = |paths: &[String]| match paths {
            [one] => name(one),
            many => format!("{} items", many.len()),
        };
        match self {
            Action::Settings { path, .. } => format!("settings change in {}", name(path)),
            Action::Created { paths, .. } => format!("adding {}", names(paths)),
            Action::Deleted { paths, .. } => format!("deleting {}", names(paths)),
            Action::Renamed { pairs } => match pairs.first() {
                Some((from, _)) => format!("renaming {}", name(from)),
                None => "rename".into(),
            },
        }
    }

    /// The requests that undo it.
    pub fn undo(&self) -> Vec<FileRequest> {
        match self {
            Action::Settings { path, before, .. } => vec![set(path, before)],
            Action::Created { paths, stash } => vec![FileRequest::Stash { paths: paths.clone(), stash: stash.clone() }],
            Action::Deleted { paths, stash } => vec![FileRequest::Restore { paths: paths.clone(), stash: stash.clone() }],
            Action::Renamed { pairs } => {
                vec![FileRequest::Rename { pairs: pairs.iter().rev().map(|(f, t)| (t.clone(), f.clone())).collect() }]
            }
        }
    }

    /// The requests that redo it.
    pub fn redo(&self) -> Vec<FileRequest> {
        match self {
            Action::Settings { path, after, .. } => vec![set(path, after)],
            Action::Created { paths, stash } => vec![FileRequest::Restore { paths: paths.clone(), stash: stash.clone() }],
            Action::Deleted { paths, stash } => vec![FileRequest::Trash { paths: paths.clone(), stash: stash.clone() }],
            Action::Renamed { pairs } => vec![FileRequest::Rename { pairs: pairs.clone() }],
        }
    }
}

fn set(path: &str, text: &Option<String>) -> FileRequest {
    match text {
        Some(text) => FileRequest::Write { path: path.to_owned(), text: text.clone() },
        None => FileRequest::Delete { path: path.to_owned() },
    }
}

/// Undo and redo stacks.
#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Action>,
    redo: Vec<Action>,
}

/// Steps kept; older ones are forgotten.
const LIMIT: usize = 200;

impl History {
    /// Record a new change (which makes the redo stack meaningless).
    pub fn push(&mut self, action: Action) {
        self.redo.clear();
        self.undo.push(action);
        if self.undo.len() > LIMIT {
            self.undo.remove(0);
        }
    }

    /// The change to undo, moved to the redo stack.
    pub fn undo(&mut self) -> Option<Action> {
        let action = self.undo.pop()?;
        self.redo.push(action.clone());
        Some(action)
    }

    /// The change to redo, moved back to the undo stack.
    pub fn redo(&mut self) -> Option<Action> {
        let action = self.redo.pop()?;
        self.undo.push(action.clone());
        Some(action)
    }

    pub fn next_undo(&self) -> Option<&Action> {
        self.undo.last()
    }

    pub fn next_redo(&self) -> Option<&Action> {
        self.redo.last()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_and_redo_mirror_each_other() {
        let renamed = Action::Renamed { pairs: vec![("a.png".into(), "b.png".into()), ("a.png.toml".into(), "b.png.toml".into())] };
        assert_eq!(
            renamed.undo(),
            [FileRequest::Rename { pairs: vec![("b.png.toml".into(), "a.png.toml".into()), ("b.png".into(), "a.png".into())] }]
        );
        let settings = Action::Settings { path: "a.png.toml".into(), before: None, after: Some("mips = false\n".into()) };
        assert_eq!(settings.undo(), [FileRequest::Delete { path: "a.png.toml".into() }]);
        assert_eq!(settings.redo(), [FileRequest::Write { path: "a.png.toml".into(), text: "mips = false\n".into() }]);
        let deleted = Action::Deleted { paths: vec!["x".into()], stash: "s1".into() };
        assert!(matches!(deleted.undo()[0], FileRequest::Restore { .. }));
        assert!(matches!(deleted.redo()[0], FileRequest::Trash { .. }));
        assert_eq!(deleted.label(), "deleting x");
    }

    #[test]
    fn a_new_change_clears_redo() {
        let mut h = History::default();
        let a = |p: &str| Action::Renamed { pairs: vec![(p.into(), "z".into())] };
        h.push(a("1"));
        h.push(a("2"));
        assert_eq!(h.undo(), Some(a("2")));
        assert_eq!(h.next_redo(), Some(&a("2")));
        h.push(a("3"));
        assert_eq!(h.next_redo(), None);
        assert_eq!(h.undo(), Some(a("3")));
        assert_eq!(h.undo(), Some(a("1")));
        assert_eq!(h.undo(), None);
        assert_eq!(h.redo(), Some(a("1")));
    }
}
