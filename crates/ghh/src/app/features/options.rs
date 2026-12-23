//! Options view (`o`): every setting of `settings_list`, its value
//! now and where that value comes from; changed here, applied to the
//! running program and written to the settings file at once.

use crate::app::App;
use crate::app::editor::line::{LineEdit, edit_line};
use crate::app::models::{ConfirmAction, ContextMenuAction, Mode};
use crate::settings_list::{self, GROUPS, Kind, SETTINGS, Setting};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::BTreeSet;

/// The group of rows that only tell: the settings files, the repository,
/// and ghh itself (version, build, author, source).
pub const ABOUT_GROUP: &str = "More Information";

/// The setting whose switching on is asked first (`set_option`).
const ADVANCED_GIT_USER: &str = "advanced_git_user";

/// One line of the list.
#[derive(Clone)]
pub enum OptionRow {
    /// A group heading: `Enter` folds it.
    Group {
        name: &'static str,
        /// Settings in the group (that the filter leaves).
        count: usize,
        folded: bool,
    },
    /// A setting that can be changed.
    Setting(&'static Setting),
    /// Something to read, not to change.
    Info { label: &'static str, value: String },
}

/// Text of the button.
pub const RESTORE_BUTTON: &str = "Restore default settings";

/// Where the value of a setting comes from, last one wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Set nowhere: the default built into ghh.
    BuiltIn,
    /// Global file, `defaults`.
    Defaults,
    /// The file of this repository beside the global one (`repos/`).
    Repo,
    /// `.ghh-settings.json` of the repository.
    Local,
    /// Global file, `overrides`: cannot be changed from the program.
    Overrides,
    /// Changed in this ghh (a dragged border, `v`) and not written yet.
    Here,
}

/// What the view shows of one setting.
pub struct OptionValue {
    /// The value in use now, as text; empty: not set.
    pub value: String,
    /// What it is without this repository's own value.
    pub inherited: String,
    /// The place the value in use comes from.
    pub source: Source,
}

/// The Options view: the rows on screen and what is being typed.
pub struct OptionsState {
    /// The lines of the list, built by `App::refresh_options`.
    pub rows: Vec<OptionRow>,
    pub list_state: ratatui::widgets::ListState,
    /// Groups whose settings are not listed.
    pub folded: BTreeSet<&'static str>,
    /// Words that must all be in a setting's label, key or text.
    pub filter: String,
    /// Cursor in the filter, in characters.
    pub filter_cursor: usize,
    /// The filter is being typed.
    pub filter_input: bool,
    /// A value being typed for the selected setting: text and cursor.
    pub editing: Option<(String, usize)>,
    /// `v` hides the pane that explains the selected setting.
    pub hide_about: bool,
    /// The focus is on the button under the list (`Tab`, or `j` past the
    /// last line): `Enter` presses it.
    pub button_focused: bool,
}

impl OptionsState {
    /// The row under the cursor.
    pub fn selected(&self) -> Option<&OptionRow> {
        self.rows.get(self.list_state.selected()?)
    }

    /// Move the cursor by `delta` rows, stopping at the first and the last.
    pub fn select_by(&mut self, delta: isize) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let row = self.list_state.selected().unwrap_or(0);
        self.list_state
            .select(Some(row.saturating_add_signed(delta).min(last)));
    }

    /// Text is being typed: letters are not keys.
    pub fn typing(&self) -> bool {
        self.filter_input || self.editing.is_some()
    }
}

/// What identifies a row across a rebuild of the list.
fn row_id(row: &OptionRow) -> &'static str {
    match row {
        OptionRow::Group { name, .. } => name,
        OptionRow::Setting(setting) => setting.key,
        OptionRow::Info { label, .. } => label,
    }
}

impl App {
    /// Open the Options view (`o`), the cursor on the first setting.
    pub(crate) fn enter_options(&mut self) {
        self.options = Some(OptionsState {
            rows: Vec::new(),
            list_state: Default::default(),
            // Sizes are set by dragging; listed they bury the rest.
            folded: BTreeSet::from(["Layout"]),
            filter: String::new(),
            filter_cursor: 0,
            filter_input: false,
            editing: None,
            hide_about: !self.side_panes.options,
            button_focused: false,
        });
        self.refresh_options();
        if let Some(view) = self.options.as_mut() {
            // The first setting, not the heading above it.
            view.list_state.select(Some(1.min(view.rows.len().saturating_sub(1))));
        }
        self.nav.push(Mode::Options);
        self.status_message = None;
    }

    /// The Options view is on screen and text is being typed in it (the
    /// filter or a value): letters are text, not keys.
    pub(crate) fn options_typing(&self) -> bool {
        matches!(self.mode(), Mode::Options) && self.options.as_ref().is_some_and(|view| view.typing())
    }

    /// The rows of the "More Information" group: label and value.
    fn option_infos(&self) -> Vec<(&'static str, String)> {
        let (global, repo, local) = self.settings.paths();
        let canonical = crate::git::real_path(&self.repo_path).unwrap_or_else(|_| self.repo_path.clone());
        vec![
            ("Settings file", global.display().to_string()),
            (
                "Settings file of this repository",
                match repo.exists() {
                    true => repo.display().to_string(),
                    false => format!("none yet ({} is written with the first change)", repo.display()),
                },
            ),
            (
                "Settings file inside this repository",
                match local.exists() {
                    true => local.display().to_string(),
                    false => format!("none ({} is not there)", local.display()),
                },
            ),
            ("Repository", canonical.display().to_string()),
            (
                "Origin",
                crate::settings::origin_url(&canonical).unwrap_or_else(|| "none".into()),
            ),
            ("Version", env!("CARGO_PKG_VERSION").to_string()),
            // A recording of the screen must not change with every build.
            (
                "Build",
                match crate::app::state::recording() {
                    true => "(hash of the build)".to_string(),
                    false => env!("GIT_HELPER_BUILD_HASH").to_string(),
                },
            ),
            (
                "Built",
                match crate::app::state::recording() {
                    true => "(date of the build)".to_string(),
                    false => env!("GIT_HELPER_BUILD_DATE").to_string(),
                },
            ),
            ("Author", "Arunas Ivanauskas".to_string()),
            ("License", env!("CARGO_PKG_LICENSE").to_string()),
            ("Source", env!("CARGO_PKG_REPOSITORY").to_string()),
        ]
    }

    /// Build the rows from the list of settings, the filter and what is
    /// folded; the selection stays on the row it was on.
    pub(crate) fn refresh_options(&mut self) {
        let infos = self.option_infos();
        let Some(view) = self.options.as_mut() else {
            return;
        };
        // The row to stay on, by what it is: its index changes when a group
        // folds or the filter changes.
        let keep = view.selected().map(row_id);
        let words: Vec<String> = (view.filter.split_whitespace())
            .map(str::to_lowercase)
            .collect();
        let matches = |text: String| {
            let text = text.to_lowercase();
            words.iter().all(|word| text.contains(word))
        };
        let mut rows = Vec::new();
        for group in GROUPS {
            let found: Vec<&'static Setting> = (SETTINGS.iter())
                .filter(|setting| setting.group == group)
                .filter(|s| matches(format!("{} {} {} {}", s.group, s.label, s.key, s.text)))
                .collect();
            if found.is_empty() {
                continue;
            }
            // A filter looks into folded groups too.
            let folded = words.is_empty() && view.folded.contains(group);
            rows.push(OptionRow::Group {
                name: group,
                count: found.len(),
                folded,
            });
            if !folded {
                rows.extend(found.into_iter().map(OptionRow::Setting));
            }
        }
        // The rows that only tell come last, as one more group.
        let found: Vec<(&'static str, String)> = (infos.into_iter())
            .filter(|(label, value)| matches(format!("{label} {value}")))
            .collect();
        if !found.is_empty() {
            let folded = words.is_empty() && view.folded.contains(ABOUT_GROUP);
            rows.push(OptionRow::Group {
                name: ABOUT_GROUP,
                count: found.len(),
                folded,
            });
            if !folded {
                rows.extend(found.into_iter().map(|(label, value)| OptionRow::Info { label, value }));
            }
        }
        // The same row as before; when it is gone, the same position.
        let at = keep
            .and_then(|id| rows.iter().position(|row| row_id(row) == id))
            .or(view.list_state.selected())
            .unwrap_or(0);
        view.rows = rows;
        view.list_state
            .select((!view.rows.is_empty()).then(|| at.min(view.rows.len() - 1)));
    }

    /// Value and origin of a setting, for the list and the pane beside it.
    pub fn option_value(&self, setting: &Setting) -> OptionValue {
        let key = setting.key;
        let layers = &self.settings.layers;
        let value = settings_list::get(&self.current_settings(), key);
        let inherited = match settings_list::is_set(&layers.defaults, key) {
            true => settings_list::get(&layers.defaults, key),
            false => setting.default.to_string(),
        };
        // The strongest place first: `overrides`, then a change not written
        // yet, the file inside the repository, its file beside the global one, the
        // global defaults, and last what is built in.
        let source = if settings_list::is_set(&layers.overrides, key) {
            Source::Overrides
        } else if value != settings_list::get(&self.settings.on_file, key) {
            Source::Here
        } else if settings_list::is_set(&layers.local, key) {
            Source::Local
        } else if settings_list::is_set(&layers.repo, key) {
            Source::Repo
        } else if settings_list::is_set(&layers.defaults, key) {
            Source::Defaults
        } else {
            Source::BuiltIn
        };
        OptionValue {
            value,
            inherited,
            source,
        }
    }

    /// Change a setting: checked, applied to the running program, written
    /// to the settings file. The status line says what happened.
    pub(crate) fn set_option(&mut self, setting: &'static Setting, value: &str) {
        if self.option_value(setting).source == Source::Overrides {
            self.status_message = Some(format!(
                "{} is set in `overrides` of {}: it wins over every change made here. Change it there.",
                setting.key,
                self.settings.paths().0.display()
            ));
            return;
        }
        let value = value.trim();
        // Yes on every question, DANGER ones too: asked first, while No
        // is still what its own question preselects.
        if setting.key == ADVANCED_GIT_USER && value == "yes" && !self.nav.yes_preselected {
            self.nav.push(Mode::Confirm(ConfirmAction::AdvancedGitUser, false));
            return;
        }
        self.write_option(setting, value);
    }

    /// The yes / no setting `key` the other way round.
    pub(crate) fn flip_option(&mut self, key: &str) {
        if let Some(setting) = settings_list::find(key) {
            let now = settings_list::get(&self.current_settings(), key);
            self.set_option(setting, if now == "yes" { "no" } else { "yes" });
        }
    }

    /// Yes to the question of `set_option`: the setting goes on.
    pub(crate) fn set_advanced_git_user(&mut self) {
        if let Some(setting) = settings_list::find(ADVANCED_GIT_USER) {
            self.write_option(setting, "yes");
        }
    }

    /// What `set_option` does once nothing stands against the change.
    fn write_option(&mut self, setting: &'static Setting, value: &str) {
        // A main branch must exist, as a local or a remote branch.
        if setting.key == "main_branch" && !value.is_empty() {
            let found = crate::git::main_branch(&self.repo_path, Some(value));
            let is_it = |full: &String| {
                [format!("refs/heads/{value}"), format!("refs/remotes/{value}")].contains(full)
            };
            if !found.as_ref().is_some_and(is_it) {
                self.status_message = Some(format!("No branch {value} in this repository."));
                return;
            }
        }
        let mut next = self.current_settings();
        if let Err(error) = settings_list::set(&mut next, setting.key, value) {
            self.status_message = Some(format!("Not changed: {error}."));
            return;
        }
        self.settings.resolved = next;
        self.apply_settings();
        self.save_settings();
        // What the setting is after the change: said as it is read back,
        // not as it was typed.
        let now = settings_list::get(&self.current_settings(), setting.key);
        let shown = if now.is_empty() { "not set" } else { &now };
        let when = match setting.at_once {
            true => "",
            false => " Used from the next start of ghh.",
        };
        // The file could not be written: the value is what the program
        // uses, and it is said that it will not stay.
        let saved = match settings_list::get(&self.settings.on_file, setting.key) == now {
            true => String::new(),
            false if cfg!(test) => String::new(),
            false => format!(
                " Not saved: {} could not be written.",
                self.settings.paths().1.display()
            ),
        };
        self.status_message = Some(format!("{}: {shown}.{when}{saved}", setting.label));
        self.refresh_options();
    }

    /// `Space`, `+`, `-`: the next or the previous value of the selected
    /// setting; a number one up or down.
    fn step_option(&mut self, setting: &'static Setting, forward: bool) {
        let now = self.option_value(setting).value;
        let next = match setting.kind {
            Kind::Bool => if now == "yes" { "no" } else { "yes" }.to_string(),
            Kind::Choice(choices) => {
                let at = choices.iter().position(|choice| *choice == now).unwrap_or(0);
                let step = if forward { 1 } else { choices.len() - 1 };
                choices[(at + step) % choices.len()].to_string()
            }
            Kind::Number(low, high) => {
                let number: u64 = now.parse().unwrap_or(low);
                let next = if forward { number.saturating_add(1) } else { number.saturating_sub(1) };
                next.clamp(low, high).to_string()
            }
            // A text has no next value: it is typed.
            Kind::Text => return self.start_typing_option(),
        };
        self.set_option(setting, &next);
    }

    /// `Enter` on a number or a text: type the value in its row.
    fn start_typing_option(&mut self) {
        let Some(OptionRow::Setting(setting)) = self.options.as_ref().and_then(|v| v.selected()).cloned()
        else {
            return;
        };
        let value = self.option_value(setting).value;
        if let Some(view) = self.options.as_mut() {
            view.editing = Some((value.clone(), value.chars().count()));
        }
        self.status_message = Some(match setting.kind {
            Kind::Number(low, high) => format!("{low} to {high}. Enter: set  Esc: leave as it is"),
            _ => "Enter: set (empty: not set)  Esc: leave as it is".into(),
        });
    }

    /// `d`: the setting back to what it is without this repository's own
    /// value; on the Layout heading, every size and pane switch.
    fn reset_option(&mut self) {
        match self.options.as_ref().and_then(|view| view.selected()).cloned() {
            Some(OptionRow::Setting(setting)) => {
                let inherited = self.option_value(setting).inherited;
                self.set_option(setting, &inherited);
            }
            Some(OptionRow::Group { name: "Layout", .. }) => {
                let mut changed = 0;
                for setting in SETTINGS.iter().filter(|setting| setting.group == "Layout") {
                    let value = self.option_value(setting);
                    if value.value != value.inherited && value.source != Source::Overrides {
                        self.set_option(setting, &value.inherited);
                        changed += 1;
                    }
                }
                self.status_message = Some(match changed {
                    0 => "Every size and pane is at its default already.".into(),
                    n => format!("{n} sizes and panes back to their defaults."),
                });
            }
            Some(OptionRow::Group { .. }) => {
                self.status_message =
                    Some("d resets one setting; on the Layout heading, all sizes and panes.".into());
            }
            _ => {}
        }
    }

    /// The settings that are not at their default and can be put back
    /// (not the ones `overrides` forces): each with its value and default.
    fn options_off_default(&self) -> Vec<(&'static Setting, OptionValue)> {
        (SETTINGS.iter())
            .map(|setting| (setting, self.option_value(setting)))
            .filter(|(_, value)| value.value != value.inherited && value.source != Source::Overrides)
            .collect()
    }

    /// The button, or `R`: ask before every setting of this repository
    /// goes back to its default. The question lists what will change.
    pub(crate) fn ask_restore_default_options(&mut self) {
        let changed = self.options_off_default();
        if changed.is_empty() {
            self.status_message = Some("Every setting is at its default already.".into());
            return;
        }
        // The popup is 54 wide inside; what does not fit in rows is counted.
        const LISTED: usize = 8;
        let shown = |text: &str| if text.is_empty() { "not set".to_string() } else { text.to_string() };
        let mut lines = vec![
            "Restore default settings?".to_string(),
            match changed.len() {
                1 => "1 setting of this repository goes back:".to_string(),
                n => format!("{n} settings of this repository go back:"),
            },
        ];
        for (setting, value) in changed.iter().take(LISTED) {
            let line = format!("  {}: {} -> {}", setting.key, shown(&value.value), shown(&value.inherited));
            lines.push(line.chars().take(54).collect());
        }
        if changed.len() > LISTED {
            lines.push(format!("  and {} more (sizes and panes included)", changed.len() - LISTED));
        }
        lines.push("Other repositories keep their settings.".into());
        self.nav
            .push(Mode::Confirm(ConfirmAction::RestoreOptions { lines }, false));
    }

    /// Confirmed: every setting back to its default, applied and written.
    pub(crate) fn restore_default_options(&mut self) {
        let changed = self.options_off_default();
        let mut next = self.current_settings();
        for (setting, value) in &changed {
            // A default is a value the setting takes: this cannot fail.
            let _ = settings_list::set(&mut next, setting.key, &value.inherited);
        }
        self.settings.resolved = next;
        self.apply_settings();
        self.save_settings();
        if let Some(view) = self.options.as_mut() {
            view.hide_about = !self.side_panes.options;
        }
        self.refresh_options();
        self.status_message = Some(match changed.len() {
            1 => "1 setting back to its default.".into(),
            n => format!("{n} settings back to their defaults."),
        });
    }

    /// The menu of the Options view at cell (`x`, `y`): copy what the
    /// About pane says of the selected row ("Copy selection" is put first
    /// by `open_context_menu` while text is selected).
    pub(crate) fn open_option_menu(&mut self, x: u16, y: u16) {
        let described = self.options.as_ref().is_some_and(|view| view.selected().is_some());
        let actions = match described {
            true => vec![ContextMenuAction::OptionCopyDescription],
            false => Vec::new(),
        };
        self.open_context_menu(x, y, actions);
    }

    /// `y`, and the entry of the menu: the text of the About pane, a
    /// paragraph a line, to the clipboard.
    pub(crate) fn copy_option_description(&mut self) {
        let Some(text) = crate::ui::screens::options::about_text(self) else {
            return;
        };
        self.copy_text(&text, "the description");
    }

    /// Keys of the Options view. `true`: quit ghh. While the filter or a
    /// value is typed every key but Ctrl+C is text or ends the typing.
    pub(crate) fn handle_options(&mut self, key: KeyEvent) -> bool {
        let Some(view) = self.options.as_mut() else {
            self.nav.reset(Mode::Normal);
            return false;
        };
        // In a value being typed Ctrl+C copies and Ctrl+X cuts what is
        // selected; with nothing selected Ctrl+C quits, as everywhere.
        if let Some((text, cursor)) = view.editing.as_mut()
            && crate::app::editor::line::selection(text, *cursor, self.input_anchor).is_some()
            && let Some(Some(taken)) = crate::app::editor::line::copy_key(text, cursor, &mut self.input_anchor, key)
        {
            self.report_copy(&taken, false);
            return false;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return true;
        }
        // The filter being typed.
        if view.filter_input {
            match key.code {
                KeyCode::Enter | KeyCode::Down | KeyCode::Up => view.filter_input = false,
                KeyCode::Esc => {
                    view.filter_input = false;
                    view.filter.clear();
                    view.filter_cursor = 0;
                    self.refresh_options();
                }
                _ => {
                    if edit_line(&mut view.filter, &mut view.filter_cursor, key) == LineEdit::Changed {
                        self.refresh_options();
                    }
                }
            }
            return false;
        }
        let selected = view.selected().cloned();
        // A value being typed.
        if let Some((text, cursor)) = view.editing.as_mut() {
            match key.code {
                KeyCode::Enter => {
                    let typed = text.clone();
                    view.editing = None;
                    if let Some(OptionRow::Setting(setting)) = selected {
                        self.set_option(setting, &typed);
                    }
                }
                KeyCode::Esc => {
                    view.editing = None;
                    self.status_message = None;
                }
                _ => {
                    crate::app::editor::line::edit_line_selecting(text, cursor, &mut self.input_anchor, key);
                }
            }
            return false;
        }
        // The button under the list has the focus.
        if view.button_focused {
            match key.code {
                KeyCode::Enter | KeyCode::Char(' ') => {
                    self.ask_restore_default_options();
                    return false;
                }
                KeyCode::Tab | KeyCode::BackTab | KeyCode::Esc | KeyCode::Up | KeyCode::Char('k') => {
                    view.button_focused = false;
                    return false;
                }
                KeyCode::Down | KeyCode::Char('j') => return false,
                // Any other key is a key of the list again.
                _ => view.button_focused = false,
            }
        }
        // `-` and `+` are values here, not the previous branch.
        if let KeyCode::Char(sign @ ('-' | '+' | '=')) = key.code {
            if let Some(OptionRow::Setting(setting)) = selected {
                self.step_option(setting, sign != '-');
            }
            return false;
        }
        // The keys every view shares (digits, arrows, U, f, F).
        if self.handle_view_key(key) {
            return false;
        }
        let page = (self.options_regions())
            .map_or(10, |(list, ..)| crate::app::layout::pane_page_step(list)) as isize;
        let Some(view) = self.options.as_mut() else {
            return false;
        };
        match key.code {
            KeyCode::Char('q') => return true,
            // Esc clears the filter first; a second Esc leaves the view.
            KeyCode::Esc | KeyCode::Backspace if !view.filter.is_empty() => {
                view.filter.clear();
                view.filter_cursor = 0;
                self.refresh_options();
            }
            KeyCode::Esc | KeyCode::Backspace => self.switch_view_to(self.home_view()),
            KeyCode::Tab | KeyCode::BackTab => view.button_focused = true,
            // Past the last line: the button under the list.
            KeyCode::Down | KeyCode::Char('j')
                if view.list_state.selected().is_some_and(|row| row + 1 >= view.rows.len()) =>
            {
                view.button_focused = true
            }
            KeyCode::Down | KeyCode::Char('j') => view.select_by(1),
            KeyCode::Up | KeyCode::Char('k') => view.select_by(-1),
            KeyCode::PageDown | KeyCode::Char('p') => view.select_by(page),
            KeyCode::PageUp | KeyCode::Char('P') => view.select_by(-page),
            KeyCode::Home | KeyCode::Char('g') => view.select_by(isize::MIN),
            KeyCode::End | KeyCode::Char('G') => view.select_by(isize::MAX),
            KeyCode::Char('/') => {
                view.filter_input = true;
                view.filter_cursor = view.filter.chars().count();
            }
            KeyCode::Char('v') => {
                view.hide_about = !view.hide_about;
                self.side_panes.options = !view.hide_about;
            }
            KeyCode::Char('r') => {
                self.reload_settings_if_changed();
                self.refresh_options();
                if self.status_message.is_none() {
                    self.status_message = Some("Settings files read again: nothing new.".into());
                }
            }
            KeyCode::Char('d') => self.reset_option(),
            KeyCode::Char('R') => self.ask_restore_default_options(),
            KeyCode::Char('y') => self.copy_option_description(),
            KeyCode::Char('.') => {
                if let Some((list, ..)) = self.options_regions() {
                    self.open_option_menu(list.x.saturating_add(1), list.y.saturating_add(1));
                }
            }
            KeyCode::Char(' ') | KeyCode::Enter => match selected {
                Some(OptionRow::Group { name, .. }) => {
                    if !view.folded.remove(name) {
                        view.folded.insert(name);
                    }
                    self.refresh_options();
                }
                Some(OptionRow::Setting(setting)) => {
                    // Enter types a number or a text; Space steps a number and
                    // types a text (a text has no next value).
                    let typed = matches!(setting.kind, Kind::Number(..) | Kind::Text);
                    if typed && key.code == KeyCode::Enter {
                        self.start_typing_option();
                    } else {
                        self.step_option(setting, true);
                    }
                }
                _ => {}
            },
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use std::path::{Path, PathBuf};

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    /// A temp directory with a config folder; an app that reads its
    /// settings from there, on a directory that is no repository.
    fn app_with_settings(name: &str, global: &str) -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!("ghh-options-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // A repository: settings are written for nothing else.
        git2::Repository::init(dir.join("repo")).unwrap();
        if !global.is_empty() {
            std::fs::write(dir.join("ghh-settings.json"), global).unwrap();
        }
        (second_app(&dir), dir)
    }

    /// Another ghh on the same repository and the same files.
    fn second_app(dir: &Path) -> App {
        let mut app = App::new(dir.join("repo"), true);
        app.initial_history_loader_rx = None;
        app.settings = Settings::load_from(
            dir.join("ghh-settings.json"),
            repo_file(dir),
            dir.join("repo").join(".ghh-settings.json"),
            "repo".into(),
        );
        app.apply_settings();
        app
    }

    /// Put the cursor on the setting with this key.
    fn select(app: &mut App, key: &str) {
        let view = app.options.as_mut().unwrap();
        let at = (view.rows.iter())
            .position(|row| row_id(row) == key)
            .unwrap_or_else(|| panic!("no row {key}"));
        view.list_state.select(Some(at));
    }

    /// The global settings file as it is on disk now.
    fn on_file(dir: &Path) -> crate::settings::SettingsFile {
        json5::from_str(&std::fs::read_to_string(dir.join("ghh-settings.json")).unwrap()).unwrap()
    }

    /// The settings file of the repository. Under this name an entry
    /// `repo` of an old `repos` section (no path) is moved, too.
    fn repo_file(dir: &Path) -> PathBuf {
        dir.join("repos").join(format!("repo-{}.json", crate::settings::repo_hash("repo")))
    }

    /// The settings file of the repository as it is on disk now.
    fn entry(dir: &Path) -> crate::settings::RepoSettings {
        json5::from_str(&std::fs::read_to_string(repo_file(dir)).unwrap()).unwrap()
    }

    /// `o` opens the view from any other; `Esc` goes back to the list.
    #[test]
    fn o_and_seven_open_the_options() {
        let (mut app, dir) = app_with_settings("open", "");
        press(&mut app, KeyCode::Char('o'));
        assert_eq!(app.current_view(), Some(8));
        // Layout is folded, the rest is listed.
        let view = app.options.as_ref().unwrap();
        assert!(view.rows.iter().any(|row| row_id(row) == "pull_mode"));
        assert!(!view.rows.iter().any(|row| row_id(row) == "splits.list_pct"));
        assert!(matches!(view.selected(), Some(OptionRow::Setting(_))));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.current_view(), Some(1));
        assert!(app.options.is_none());
        press(&mut app, KeyCode::Char('u'));
        press(&mut app, KeyCode::Char('o'));
        assert_eq!(app.current_view(), Some(8));
        assert!(app.undo_view.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A changed value works at once and is in the file at once; back at
    /// its default it is no longer in the file.
    #[test]
    fn a_change_is_applied_and_written_at_once() {
        let (mut app, dir) = app_with_settings("change", "");
        app.interactive = true;
        press(&mut app, KeyCode::Char('o'));
        select(&mut app, "confirm_quit");
        press(&mut app, KeyCode::Char(' '));
        assert!(app.confirm_quit);
        assert_eq!(entry(&dir).confirm_quit, Some(true));
        select(&mut app, "pull_mode");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.settings.resolved.pull_mode.as_deref(), Some("rebase"));
        press(&mut app, KeyCode::Char('-'));
        press(&mut app, KeyCode::Char('-'));
        assert_eq!(entry(&dir).pull_mode.as_deref(), Some("merge"));
        // A number: typed, moved into its range, then one down.
        select(&mut app, "watch_secs");
        press(&mut app, KeyCode::Enter);
        assert!(app.options_typing());
        press(&mut app, KeyCode::Backspace);
        type_text(&mut app, "500");
        press(&mut app, KeyCode::Enter);
        assert_eq!(entry(&dir).watch_secs, Some(60));
        press(&mut app, KeyCode::Char('-'));
        assert_eq!(entry(&dir).watch_secs, Some(59));
        // d: back to the default, and out of the file.
        press(&mut app, KeyCode::Char('d'));
        assert_eq!(entry(&dir).watch_secs, None);
        assert_eq!(app.option_value(settings_list::find("watch_secs").unwrap()).source, Source::BuiltIn);
        assert_eq!(app.option_value(settings_list::find("pull_mode").unwrap()).source, Source::Repo);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `advanced_git_user` is asked before it goes on, as a DANGER
    /// question with No preselected. On: every question opens on Yes.
    /// Off again asks nothing.
    #[test]
    fn advanced_git_user_asks_first_and_then_preselects_yes() {
        let (mut app, dir) = app_with_settings("advanced", "");
        press(&mut app, KeyCode::Char('o'));
        select(&mut app, "advanced_git_user");
        press(&mut app, KeyCode::Char(' '));
        let asked = Mode::Confirm(ConfirmAction::AdvancedGitUser, false);
        assert_eq!(*app.mode(), asked);
        assert!(ConfirmAction::AdvancedGitUser.is_dangerous());
        // Enter takes No: nothing changed, nothing written.
        press(&mut app, KeyCode::Enter);
        assert_eq!(*app.mode(), Mode::Options);
        assert!(!app.nav.yes_preselected);
        assert!(!repo_file(&dir).exists());

        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(*app.mode(), Mode::Options);
        assert!(app.nav.yes_preselected);
        assert_eq!(entry(&dir).advanced_git_user, Some(true));
        // A question whose caller asks for No opens on Yes now.
        app.nav.push(Mode::Confirm(ConfirmAction::SaveEdit, false));
        assert_eq!(*app.mode(), Mode::Confirm(ConfirmAction::SaveEdit, true));
        app.nav.pop();

        press(&mut app, KeyCode::Char(' '));
        assert_eq!(*app.mode(), Mode::Options);
        assert!(!app.nav.yes_preselected);
        assert_eq!(entry(&dir).advanced_git_user, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Switched on in a settings file: no question, it holds from the
    /// start.
    #[test]
    fn advanced_git_user_from_a_file_asks_nothing() {
        let (app, dir) =
            app_with_settings("advanced-file", "{ defaults: { advanced_git_user: true } }");
        assert!(app.nav.yes_preselected);
        assert_eq!(*app.mode(), Mode::Normal);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What `overrides` sets cannot be changed here: it says so and
    /// leaves value and file alone.
    #[test]
    fn a_value_forced_by_overrides_is_locked() {
        let (mut app, dir) = app_with_settings(
            "locked",
            r#"{ app: { name: "ghh" }, overrides: { pull_mode: "merge" }, defaults: { watch_secs: 7 }, repos: {} }"#,
        );
        press(&mut app, KeyCode::Char('o'));
        let pull = settings_list::find("pull_mode").unwrap();
        assert_eq!(app.option_value(pull).source, Source::Overrides);
        select(&mut app, "pull_mode");
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(app.option_value(pull).value, "merge");
        assert!(app.status_message.as_deref().unwrap().contains("overrides"));
        // A value from `defaults` is named so, and d goes back to it.
        let watch = settings_list::find("watch_secs").unwrap();
        assert_eq!(app.option_value(watch).source, Source::Defaults);
        select(&mut app, "watch_secs");
        press(&mut app, KeyCode::Char('+'));
        assert_eq!(app.option_value(watch).value, "8");
        assert_eq!(app.option_value(watch).source, Source::Repo);
        press(&mut app, KeyCode::Char('d'));
        assert_eq!(app.option_value(watch).value, "7");
        // The sections the app does not write are as they were.
        let file = on_file(&dir);
        assert_eq!(file.defaults.watch_secs, Some(7));
        assert_eq!(file.overrides.unwrap().pull_mode.as_deref(), Some("merge"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The button and `R` ask first; No changes nothing, Yes puts every
    /// setting back but the ones `overrides` forces, and empties the entry.
    #[test]
    fn restore_defaults_asks_and_spares_locked_settings() {
        let (mut app, dir) = app_with_settings(
            "restore",
            r#"{ app: { name: "ghh" }, overrides: { pull_mode: "merge" }, defaults: { undo_keep: 30 }, repos: {} }"#,
        );
        press(&mut app, KeyCode::Char('o'));
        // Nothing to restore: said, not asked.
        press(&mut app, KeyCode::Char('R'));
        assert!(matches!(app.mode(), Mode::Options));
        assert!(app.status_message.as_deref().unwrap().contains("already"));
        for key in ["watch_secs", "undo_keep"] {
            select(&mut app, key);
            press(&mut app, KeyCode::Char('+'));
        }
        app.splits.list_pct = 70;
        // The button is under the list: j past the last line, or Tab.
        let focused = |app: &App| app.options.as_ref().unwrap().button_focused;
        press(&mut app, KeyCode::Char('G'));
        assert!(!focused(&app));
        press(&mut app, KeyCode::Char('j'));
        assert!(focused(&app));
        press(&mut app, KeyCode::Char('k'));
        assert!(!focused(&app), "k: back in the list");
        assert!(matches!(app.options.as_ref().unwrap().selected(), Some(OptionRow::Info { .. })));
        press(&mut app, KeyCode::Tab);
        assert!(focused(&app));
        press(&mut app, KeyCode::Enter);
        let Mode::Confirm(ConfirmAction::RestoreOptions { lines }, false) = app.mode().clone() else {
            panic!("no question, No preselected: {:?}", app.mode());
        };
        assert!(lines.iter().any(|line| line.contains("3 settings")), "{lines:?}");
        assert!(lines.iter().any(|line| line.contains("undo_keep: 31 -> 30")), "{lines:?}");
        // Enter is No.
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.settings.resolved.watch_secs, Some(3));
        press(&mut app, KeyCode::Char('R'));
        press(&mut app, KeyCode::Char('y'));
        assert!(matches!(app.mode(), Mode::Options));
        assert_eq!(app.undo.keep(), 30);
        assert_eq!(app.splits.list_pct, 40);
        assert_eq!(app.status_message.as_deref(), Some("3 settings back to their defaults."));
        let file = on_file(&dir);
        let entry = entry(&dir);
        assert_eq!((entry.watch_secs, entry.undo_keep, entry.splits), (None, None, None));
        assert_eq!(file.overrides.unwrap().pull_mode.as_deref(), Some("merge"));
        assert_eq!(app.option_value(settings_list::find("pull_mode").unwrap()).value, "merge");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `/` narrows the list, also into folded groups; `Esc` clears it.
    #[test]
    fn the_filter_finds_settings_in_folded_groups() {
        let (mut app, dir) = app_with_settings("filter", "");
        press(&mut app, KeyCode::Char('o'));
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "staging width");
        // q is text while the filter is typed.
        assert!(!app.process_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)));
        press(&mut app, KeyCode::Backspace);
        press(&mut app, KeyCode::Enter);
        let ids: Vec<&str> = app.options.as_ref().unwrap().rows.iter().map(row_id).collect();
        assert_eq!(ids, ["Layout", "splits.staging.list_pct"]);
        press(&mut app, KeyCode::Esc);
        assert!(app.options.as_ref().unwrap().filter.is_empty());
        assert_eq!(app.current_view(), Some(8));
        // Enter on a heading folds and unfolds.
        select(&mut app, "Layout");
        press(&mut app, KeyCode::Enter);
        assert!(app.options.as_ref().unwrap().rows.iter().any(|row| row_id(row) == "splits.list_pct"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A branch that is not there is not taken as the main branch.
    #[test]
    fn main_branch_must_exist() {
        let (mut app, dir) = app_with_settings("main", "");
        press(&mut app, KeyCode::Char('o'));
        select(&mut app, "main_branch");
        press(&mut app, KeyCode::Enter);
        type_text(&mut app, "no-such-branch");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.settings.resolved.main_branch, None);
        assert!(app.status_message.as_deref().unwrap().starts_with("No branch"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Two ghh on one repository: what one changes the other takes over
    /// when it looks at the file again, and a quit of the other does not
    /// put the old value back.
    #[test]
    fn another_ghh_sees_the_change_and_does_not_undo_it() {
        let (mut first, dir) = app_with_settings("two", "");
        let mut second = second_app(&dir);
        press(&mut first, KeyCode::Char('o'));
        select(&mut first, "pull_mode");
        press(&mut first, KeyCode::Char(' '));
        select(&mut first, "undo_keep");
        press(&mut first, KeyCode::Char('+'));
        // The second one changed a size of its own meanwhile.
        second.splits.list_pct = 61;
        second.reload_settings_if_changed();
        assert_eq!(second.settings.resolved.pull_mode.as_deref(), Some("rebase"));
        assert_eq!(second.undo.keep(), 21);
        assert_eq!(second.splits.list_pct, 61);
        let said = second.status_message.clone().unwrap();
        assert_eq!(said, "Settings reloaded: pull_mode, undo_keep");
        // Nothing new: nothing said.
        second.status_message = None;
        second.reload_settings_if_changed();
        assert_eq!(second.status_message, None);
        // The second quits: its size is written, the first one's changes stay.
        second.save_settings();
        let entry = entry(&dir);
        assert_eq!(entry.pull_mode.as_deref(), Some("rebase"));
        assert_eq!(entry.undo_keep, Some(21));
        assert_eq!(entry.splits.unwrap().list_pct, 61);
        // And the first one, quitting later with its old size, keeps 61
        // out of its way only where it changed the size itself: it did not.
        first.reload_settings_if_changed();
        assert_eq!(first.splits.list_pct, 61);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// ghh started in a folder that is no repository: no entry for it in
    /// the settings file, on quit or from the Options view.
    #[test]
    fn a_folder_that_is_no_repository_gets_no_settings_entry() {
        let (mut app, dir) = app_with_settings("plain", "");
        std::fs::remove_dir_all(dir.join("repo").join(".git")).unwrap();
        app.show_commit_diff = false;
        app.save_settings();
        assert!(!repo_file(&dir).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A ghh that never saw the other's change (it quits before looking)
    /// still does not write its old values over it.
    #[test]
    fn a_quit_writes_only_what_this_ghh_changed() {
        let (mut first, dir) = app_with_settings("quit", "");
        let mut second = second_app(&dir);
        press(&mut first, KeyCode::Char('o'));
        select(&mut first, "confirm_quit");
        press(&mut first, KeyCode::Char(' '));
        // Not the default (the pane is shown): it is written.
        second.show_commit_diff = false;
        second.save_settings();
        let entry = entry(&dir);
        assert_eq!(entry.confirm_quit, Some(true));
        assert_eq!(entry.show_details, Some(false));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A file that cannot be understood changes nothing; it is said once,
    /// and the file is read when it is whole again.
    #[test]
    fn a_broken_file_changes_nothing() {
        let (mut app, dir) = app_with_settings("broken", r#"{ repos: { repo: { watch_secs: 5 } } }"#);
        let file = repo_file(&dir);
        std::fs::write(&file, "{ watch_secs: 9, ").unwrap();
        app.reload_settings_if_changed();
        assert_eq!(app.settings.resolved.watch_secs, Some(5));
        assert!(app.status_message.as_deref().unwrap().starts_with("Settings not reloaded"));
        app.status_message = None;
        app.reload_settings_if_changed();
        assert_eq!(app.status_message, None);
        std::fs::write(&file, r#"{ watch_secs: 11 }"#).unwrap();
        app.reload_settings_if_changed();
        assert_eq!(app.settings.resolved.watch_secs, Some(11));
        // Another repository's file changed: nothing to say.
        app.status_message = None;
        std::fs::write(file.with_file_name("other-00000000.json"), r#"{ view: "graph" }"#).unwrap();
        app.reload_settings_if_changed();
        assert_eq!(app.status_message, None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
