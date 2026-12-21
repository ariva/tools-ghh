//! Pinned branches and tags: refs that stay on top of their list in the
//! Refs screen, whatever the sort order. `Space` pins and unpins. The
//! main branch is always on top and is not kept here
//! (`RefsState::always_pinned`).
//!
//! Kept by full ref name in `.git/ghh/pins.json`: state of this clone. Not
//! in the session file, which `--fresh` and `restore_session: false` skip.
//! A deleted ref keeps its pin, so one brought back by undo is pinned again.

use crate::app::App;
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

/// Full ref names.
pub type Pins = BTreeSet<String>;

/// `.git/ghh/pins.json`; `None` outside a repository.
fn file(repo: &Path) -> Option<PathBuf> {
    let repository = git2::Repository::discover(repo).ok()?;
    Some(repository.path().join("ghh").join("pins.json"))
}

/// The pins in `file`; none when there is no file yet.
fn read(file: &Path) -> io::Result<Pins> {
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Pins::new()),
        Err(e) => Err(e),
    }
}

/// The pins of the repository. A file that cannot be read is logged and
/// counts as no pins: the lists open all the same.
pub(crate) fn load(repo: &Path) -> Pins {
    file(repo).map_or_else(Pins::new, |file| {
        read(&file).unwrap_or_else(|e| {
            tracing::warn!("pins not read from {}: {e}", file.display());
            Pins::new()
        })
    })
}

/// Change the pins with `edit` and write them; the pins as they are now.
/// The file is read first: another ghh may have changed it. One that
/// cannot be read is left as it is.
fn change(repo: &Path, edit: impl FnOnce(&mut Pins)) -> io::Result<Pins> {
    if !crate::settings::saving() {
        return Err(io::Error::other("ghh runs with --no-save"));
    }
    let file = file(repo).ok_or_else(|| io::Error::other("no repository"))?;
    let before = read(&file)?;
    let mut pins = before.clone();
    edit(&mut pins);
    if pins != before {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Written beside the file and moved over it: a reader never sees
        // half of it.
        let part = file.with_extension(format!("json.{}.part", std::process::id()));
        std::fs::write(&part, serde_json::to_string_pretty(&pins)?)?;
        std::fs::rename(&part, &file)?;
    }
    Ok(pins)
}

/// A ref got another name (full names): its pin goes along. A failure is
/// only logged, the rename itself is done.
pub(crate) fn renamed(repo: &Path, old: &str, new: &str) {
    if !load(repo).contains(old) {
        return;
    }
    let moved = change(repo, |pins| {
        pins.remove(old);
        pins.insert(new.to_string());
    });
    if let Err(e) = moved {
        tracing::warn!("the pin of {old} did not follow to {new}: {e}");
    }
}

impl App {
    /// `Space` in the Refs screen: pin the selected ref, or unpin it. Nothing
    /// is asked: the same key takes it back.
    pub(crate) fn toggle_pin(&mut self) {
        let Some(refs) = self.refs.as_mut() else {
            return;
        };
        let Some(entry) = refs.selected() else {
            self.status_message = Some("Nothing selected.".into());
            return;
        };
        let (name, full_name) = (entry.name.clone(), entry.full_name.clone());
        if refs.always_pinned(entry).is_some() {
            self.say_about_row(format!("{name} is always pinned: a main branch stays on top."));
            return;
        }
        // What the screen shows decides, not the file: the key does what
        // the user sees it will do.
        let pin = !refs.pins.contains(&full_name);
        let changed = change(&self.repo_path, |pins| {
            if pin {
                pins.insert(full_name);
            } else {
                pins.remove(&full_name);
            }
        });
        match changed {
            Ok(pins) => {
                refs.pins = pins;
                refs.rebuild_rows();
                self.say_about_row(if pin { format!("Pinned {name}. Space: unpin") } else { format!("Unpinned {name}.") });
            }
            Err(e) => self.status_message = Some(format!("The pins cannot be written: {e}.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::repo;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn app(name: &str) -> (App, PathBuf) {
        let dir = repo(name);
        (App::new(dir.clone(), true), dir)
    }

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// Short names of the list, in the order shown.
    fn names(app: &App) -> Vec<String> {
        let refs = app.refs.as_ref().unwrap();
        refs.rows.iter().map(|&index| refs.entries[index].name.clone()).collect()
    }

    fn select(app: &mut App, full_name: &str) {
        app.refs.as_mut().unwrap().select_named(Some(full_name));
        assert_eq!(app.refs.as_ref().unwrap().selected().unwrap().full_name, full_name);
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn space_pins_and_unpins_and_the_pin_is_there_the_next_time() {
        // Wide enough for the panes beside the list.
        let screen = ratatui::layout::Rect::new(0, 0, 140, 30);
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(screen)));
        let (mut app, dir) = app("pins-toggle");
        press(&mut app, KeyCode::Char('b'));
        press(&mut app, KeyCode::Char('O')); // by name: done, topic
        assert_eq!(names(&app), ["main", "done", "topic"]);
        select(&mut app, "refs/heads/topic");
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(names(&app), ["main", "topic", "done"]);
        assert_eq!(status(&app), "Pinned topic. Space: unpin");
        assert_eq!(app.refs.as_ref().unwrap().selected().unwrap().name, "topic", "the cursor goes along");

        // Only with the keys on the list: not while a diff is read.
        use crate::app::features::refs::RefsFocus;
        for focus in [RefsFocus::Commits, RefsFocus::Files, RefsFocus::Changes] {
            app.refs.as_mut().unwrap().side.focus = focus;
            press(&mut app, KeyCode::Char(' '));
            assert_eq!(app.refs.as_ref().unwrap().side.focus, focus, "the pane is on screen");
            assert_eq!(names(&app), ["main", "topic", "done"], "{focus:?}");
        }
        app.refs.as_mut().unwrap().side.focus = RefsFocus::List;

        press(&mut app, KeyCode::Char('r'));
        assert_eq!(names(&app), ["main", "topic", "done"], "after a reload");
        assert_eq!(load(&dir), Pins::from(["refs/heads/topic".to_string()]));

        press(&mut app, KeyCode::Char(' '));
        assert_eq!(names(&app), ["main", "done", "topic"]);
        assert_eq!(status(&app), "Unpinned topic.");
        assert!(load(&dir).is_empty());
        crate::app::layout::TEST_SCREEN.with(|area| area.set(None));
        cleanup(&dir);
    }

    #[test]
    fn a_main_branch_is_not_unpinned_and_a_tag_can_be_pinned() {
        let (mut app, dir) = app("pins-main");
        press(&mut app, KeyCode::Char('b'));
        select(&mut app, "refs/heads/main");
        press(&mut app, KeyCode::Char(' '));
        assert!(status(&app).starts_with("main is always pinned"), "{}", status(&app));
        assert_eq!(names(&app)[0], "main");
        assert!(load(&dir).is_empty(), "nothing to write down");

        press(&mut app, KeyCode::Char('3'));
        let last = names(&app).last().unwrap().clone();
        select(&mut app, &format!("refs/tags/{last}"));
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(names(&app)[0], last);
        cleanup(&dir);
    }

    #[test]
    fn a_pin_follows_a_rename_and_its_undo() {
        let (mut app, dir) = app("pins-rename");
        change(&dir, |pins| pins.extend(["refs/heads/topic".to_string(), "refs/tags/v1".to_string()])).unwrap();
        for (view, old, new, prefix) in [('b', "topic", "subject", "refs/heads/"), ('3', "v1", "v9", "refs/tags/")] {
            press(&mut app, KeyCode::Char(view));
            select(&mut app, &format!("{prefix}{old}"));
            press(&mut app, KeyCode::Char('R'));
            for _ in old.chars() {
                press(&mut app, KeyCode::Backspace);
            }
            for c in new.chars() {
                press(&mut app, KeyCode::Char(c));
            }
            press(&mut app, KeyCode::Enter);
            let pins = load(&dir);
            assert!(pins.contains(&format!("{prefix}{new}")), "{pins:?} {}", status(&app));
            assert!(!pins.contains(&format!("{prefix}{old}")), "{pins:?}");

            app.undo.last().unwrap().action.apply(&dir).unwrap();
            let pins = load(&dir);
            assert!(pins.contains(&format!("{prefix}{old}")), "{pins:?}");
            assert!(!pins.contains(&format!("{prefix}{new}")), "{pins:?}");
            press(&mut app, KeyCode::Char('r'));
        }
        cleanup(&dir);
    }

    #[test]
    fn a_pin_of_another_ghh_stays_and_a_broken_file_is_not_replaced() {
        let (mut app, dir) = app("pins-file");
        press(&mut app, KeyCode::Char('b'));
        change(&dir, |pins| {
            pins.insert("refs/heads/done".into());
        })
        .unwrap();
        select(&mut app, "refs/heads/topic");
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(load(&dir).len(), 2, "both are pinned");

        let path = file(&dir).unwrap();
        std::fs::write(&path, "{ half").unwrap();
        press(&mut app, KeyCode::Char(' '));
        assert!(status(&app).starts_with("The pins cannot be written"), "{}", status(&app));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ half");
        press(&mut app, KeyCode::Char('r'));
        assert_eq!(names(&app).len(), 3, "the list opens without pins");
        cleanup(&dir);
    }
}
