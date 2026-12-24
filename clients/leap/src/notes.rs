//! What the user wrote about an app, for the planner: `~/.plexar-leap/apps/NAME.md`,
//! where NAME is the program's file name without `.exe`.

use std::path::{Path, PathBuf};

const MAX_CHARS: usize = 3_000;

const README: &str = "\
Notes about your apps, for Plexar Leap
======================================

Leap reads the note of the app in front and sends it to the planner with each step.
Name the file after the program: for Plexar-Studio.exe write Plexar-Studio.md here.
Task Manager, Details, shows the program's name. The first 3000 characters count.

Write what a new colleague would need: shortcuts, where things are, what to avoid.
For example, notepad.md:

  New tab: ctrl+n. Find: ctrl+f. Go to a line: ctrl+g.
  Never close a tab that shows a dot: it is not saved.

Do not write passwords or keys here.
";

/// Notes that come with Leap. The user's own note replaces one.
const BUILT_IN: &[(&str, &str)] = &[
    ("plexar-studio", include_str!("notes/plexar-studio.md")),
    ("plexar remote", include_str!("notes/plexar-remote.md")),
    ("plexar-desktop", include_str!("notes/plexar-harness.md")),
];

/// The note for a program: the user's, else Leap's own.
pub fn about(dir: Option<&Path>, app: &str) -> Option<String> {
    dir.and_then(|d| read(d, app)).or_else(|| {
        let known = BUILT_IN.iter().find(|(name, _)| name.eq_ignore_ascii_case(app))?;
        Some(known.1.trim().into())
    })
}

/// The folder, with an explanation in it.
pub fn folder() -> Result<PathBuf, String> {
    let dir = home().ok_or("no home folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("could not make the folder: {e}"))?;
    let readme = dir.join("README.txt");
    if !readme.exists() {
        std::fs::write(readme, README).map_err(|e| format!("could not write in the folder: {e}"))?;
    }
    Ok(dir)
}

pub fn home() -> Option<PathBuf> {
    Some(leap_core::consent::default_path()?.with_file_name("apps"))
}

fn read(dir: &Path, app: &str) -> Option<String> {
    // Program names come from the system; still, only a name in this folder.
    if app.is_empty() || app.contains(['/', '\\', ':']) || app.starts_with('.') {
        return None;
    }
    let text = std::fs::read(dir.join(format!("{app}.md"))).ok()?;
    let text: String = String::from_utf8_lossy(&text).trim().chars().take(MAX_CHARS).collect();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_belongs_to_one_program() {
        let dir = std::env::temp_dir().join(format!("leap-notes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("paint.md"), "Undo: ctrl+z\n").unwrap();
        std::fs::write(dir.join("long.md"), "x".repeat(9_000)).unwrap();
        assert_eq!(read(&dir, "paint").as_deref(), Some("Undo: ctrl+z"));
        assert_eq!(read(&dir, "long").unwrap().len(), MAX_CHARS);
        for no in ["other", "", "..", "../paint", "c:paint"] {
            assert_eq!(read(&dir, no), None, "{no}");
        }
        assert!(about(Some(&dir), "Plexar Remote").unwrap().contains("Send keys"));
        std::fs::write(dir.join("Plexar Remote.md"), "mine").unwrap();
        assert_eq!(about(Some(&dir), "Plexar Remote").as_deref(), Some("mine"));
        assert_eq!(about(None, "notepad"), None);
        assert!(BUILT_IN.iter().all(|(_, n)| n.chars().count() <= MAX_CHARS));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
