//! Staging view (5): the changed files with their state, the diff of the
//! selected one, a row saying what a commit would hold and the keys that
//! commit, and the status row.

use crate::app::App;
use crate::app::features::staging::{StagingFocus, lines_words};
use crate::git::StageState;
use crate::ui::helpers::fit_path;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

/// The whole Staging screen.
pub fn render_staging(frame: &mut Frame, app: &mut App) {
    let area = frame.area();

    // Geometry comes from app::layout so mouse hit-testing always agrees.
    let chunks = crate::app::layout::main_chunks(area, 1);
    let (files_rect, diff_rect, hint_rect) =
        crate::app::layout::staging_regions_in(area, app.splits);

    let title = Paragraph::new(crate::ui::helpers::view_title(
        &app.title_layout(chunks[0].width),
        5,
    ));
    frame.render_widget(title, chunks[0]);

    render_files_panel(frame, app, files_rect);
    render_staging_diff_panel(frame, app, diff_rect);
    render_commit_hint_row(frame, app, hint_rect);
    render_staging_status_row(frame, app, chunks[3]);
}

/// File list with stage-state markers and focus border.
fn render_files_panel(frame: &mut Frame, app: &mut App, rect: Rect) {
    // What a row has left for the path: borders, the "> " cursor column and
    // the "[M] " marker taken off; the state label comes off per file.
    let row_room = usize::from(rect.width).saturating_sub(2 + 2 + 4);
    // The search for a file: what it finds is marked in the paths; with
    // `z` only the files found are listed.
    let find = &app.diff_look.file_find;
    // The file a job stages or unstages right now: its row says so.
    let in_job = app.file_in_staging_job();
    let (items, file_count, found, picked) = {
        let staging = match app.staging.as_ref() {
            Some(s) => s,
            None => return,
        };
        let count = staging.files.len();
        // Inside a folder the rows are named from that folder on.
        let folder = staging.folder().unwrap_or("");
        let found = staging.files.iter().filter(|f| !find.text.is_empty() && find.finds(&f.path)).count();
        // The pick as a row of what is listed; none when `z` hides it.
        let listed = || staging.files.iter().enumerate().filter(|(_, f)| find.lists(&f.path));
        let picked = listed().position(|(index, _)| staging.list_state.selected() == Some(index));
        let items: Vec<ListItem<'static>> = listed()
            .map(|(_, f)| {
                // A conflict is an unstaged file with status `U`.
                let (ch_color, label): (Color, std::borrow::Cow<'static, str>) = match f.stage_state {
                    StageState::Staged if in_job == Some(f) => (Color::Yellow, " unstaging\u{2026}".into()),
                    _ if in_job == Some(f) => (Color::Yellow, " staging\u{2026}".into()),
                    StageState::Staged if staging.added_submodules.contains(&f.path) => {
                        (Color::Green, " submodule, staged".into())
                    }
                    StageState::Staged => (Color::Green, " staged".into()),
                    StageState::Unstaged if f.status_char == 'U' => (Color::Magenta, " conflict".into()),
                    StageState::Unstaged => (Color::Red, " unstaged".into()),
                    StageState::Untracked => (crate::ui::helpers::MUTED, " untracked".into()),
                    StageState::UntrackedDir => {
                        let files = staging.files_in.get(&f.path).copied().unwrap_or(0);
                        let label = match files {
                            1 => " untracked folder, 1 file".to_string(),
                            files => format!(" untracked folder, {files} files"),
                        };
                        (crate::ui::helpers::MUTED, label.into())
                    }
                    StageState::NestedRepo => (Color::Cyan, " git repository".into()),
                };
                let name = f.path.strip_prefix(folder).unwrap_or(&f.path);
                let mut spans = vec![
                    Span::styled(
                        format!("[{}] ", f.status_char),
                        Style::default().fg(ch_color).add_modifier(Modifier::BOLD),
                    ),
                ];
                spans.extend(super::files_column::found_path_spans(
                    fit_path(name, row_room.saturating_sub(label.chars().count())),
                    name,
                    Style::default(),
                    find,
                ));
                spans.push(Span::styled(label, Style::default().fg(ch_color)));
                ListItem::new(Line::from(spans))
            })
            .collect();
        (items, count, found, picked)
    };

    // Inside a folder the title says which: the rows are only its own.
    let folder = (app.staging.as_ref()).and_then(|staging| staging.folder());
    let files = match folder {
        // Its end stays when the pane is narrow: the folder itself.
        Some(folder) => format!("Files in {}", fit_path(folder, usize::from(rect.width).saturating_sub(24))),
        None => "Files".into(),
    };
    let title = match find.only {
        true => format!(" {files} ({found} / {file_count}) "),
        false => format!(" {files} ({file_count}) "),
    };
    let file_block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(
            if app
                .staging
                .as_ref()
                .map(|s| s.focus == StagingFocus::FileList)
                .unwrap_or(false)
            {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default().fg(crate::ui::helpers::MUTED)
            },
        );
    let file_block = super::files_column::file_find_bar(file_block, find, usize::from(rect.width), found);
    let file_list = List::new(items)
        .block(file_block)
        .highlight_style(
            Style::default()
                .add_modifier(Modifier::REVERSED)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");
    let state = &mut app.staging.as_mut().unwrap().list_state;
    if !find.only {
        return frame.render_stateful_widget(file_list, rect, state);
    }
    // `z`: the rows are those listed. The view keeps the pick as it
    // counts the files; only where the list starts is taken back.
    let mut listed_state = ratatui::widgets::ListState::default().with_offset(state.offset()).with_selected(picked);
    frame.render_stateful_widget(file_list, rect, &mut listed_state);
    *state.offset_mut() = listed_state.offset();
}

/// Keys and the wheel only add to the scroll of the diff: it stops here,
/// with the last line on the last row, and the marked hunk follows it.
pub(crate) fn settle_diff(
    staging: &mut crate::app::features::staging::StagingState,
    rect: Rect,
    look: &crate::app::models::DiffLook,
) {
    staging.diff_scroll = (staging.diff_scroll).min(super::diff::last_scroll(&staging.diff_lines, rect, look));
    // Folded to the matches of a search its lines are others.
    if look.find.folded(&staging.diff_lines).is_none() {
        let shown = super::diff::lines_shown(&staging.diff_lines, staging.diff_scroll, rect, look);
        staging.keep_mark_in_sight(staging.diff_scroll, shown);
    }
}

/// Diff pane for the selected file, scroll-labelled. While it has the
/// keys the hunk they act on is marked.
fn render_staging_diff_panel(frame: &mut Frame, app: &mut App, rect: Rect) {
    app.refresh_diff_look();
    let look = &mut app.diff_look;
    let staging = match app.staging.as_mut() {
        Some(s) => s,
        None => return,
    };
    // The column of the mark is there before anything is measured.
    if !staging.hunks.is_empty() && look.find.folded(&staging.diff_lines).is_none() {
        look.mark = Some((0, 0));
    }
    settle_diff(staging, rect, look);
    let marks = look.mark.is_some() && staging.focus == StagingFocus::Diff;
    let mut hunk = String::new();
    if let Some(range) = staging.hunks.get(staging.hunk).filter(|_| marks) {
        look.mark = Some(staging.picked().unwrap_or(*range));
        hunk = format!("hunk {} of {} ", staging.hunk + 1, staging.hunks.len());
        if staging.pick.is_some() {
            hunk.push_str(&format!("\u{b7} {} ", lines_words(staging.picked_count())));
        }
    }

    let selected_path = staging
        .selected_file()
        .map(|f| f.path.as_str())
        .unwrap_or("");
    let diff_meta = super::diff::diff_label(&staging.diff_lines, staging.diff_scroll, rect, look);
    let diff_block = Block::default()
        .title(format!(" Diff: {selected_path} [{diff_meta}] {hunk}"))
        .borders(Borders::ALL)
        .border_style(if staging.focus == StagingFocus::Diff {
            Style::default().fg(Color::Yellow)
        } else {
            Style::default().fg(crate::ui::helpers::MUTED)
        });

    super::diff::render_diff_pane(
        frame,
        rect,
        diff_block,
        &staging.diff_lines,
        staging.diff_scroll,
        look,
    );
}

/// `+1 ~2 -0 (3 files)   +120 -14 lines` — the wording and colours of the
/// `Changes:` line of a commit in the Details pane.
fn stats_spans(stats: &crate::git::CommitStats) -> Vec<Span<'static>> {
    let files = stats.files_added + stats.files_modified + stats.files_deleted;
    vec![
        Span::styled(
            format!("+{} ", stats.files_added),
            Style::default().fg(Color::Green),
        ),
        Span::styled(
            format!("~{} ", stats.files_modified),
            Style::default().fg(Color::Yellow),
        ),
        Span::styled(
            format!("-{} ", stats.files_deleted),
            Style::default().fg(Color::Red),
        ),
        Span::styled(
            format!("({files} file{})   ", if files == 1 { "" } else { "s" }),
            Style::default().fg(crate::ui::helpers::MUTED),
        ),
        Span::styled(
            format!("+{} ", stats.lines_inserted),
            Style::default().fg(Color::Green),
        ),
        Span::styled(
            format!("-{} ", stats.lines_deleted),
            Style::default().fg(Color::Red),
        ),
        Span::styled("lines", Style::default().fg(crate::ui::helpers::MUTED)),
    ]
}

/// The key that stashes, last in the row under the panes.
const STASH_KEY: &str = "W: stash";

/// Under the panes, full width: what is staged (what the commit would
/// hold), what is not, the keys that commit (a new commit, or into the
/// last one) and the key that stashes.
fn render_commit_hint_row(frame: &mut Frame, app: &App, rect: Rect) {
    // A list of nested repositories only holds nothing to commit.
    let Some(staging) = app.staging.as_ref().filter(|s| s.changes().next().is_some()) else {
        return;
    };
    let bold = |color| Style::default().fg(color).add_modifier(Modifier::BOLD);
    let divider = || Span::styled("   \u{2502}   ", Style::default().fg(crate::ui::helpers::MUTED));
    let nothing = || Span::styled("nothing", Style::default().fg(crate::ui::helpers::MUTED));
    let has_unstaged = staging
        .changes()
        .any(|file| file.stage_state != StageState::Staged);

    let mut spans = vec![Span::styled(" Staged: ", bold(Color::Green))];
    let unknown = || Span::styled("\u{2026}", Style::default().fg(crate::ui::helpers::MUTED));
    if !staging.has_staged() {
        spans.push(nothing());
    } else if staging.stats_known {
        spans.extend(stats_spans(&staging.staged_stats));
    } else {
        spans.push(unknown());
    }
    spans.push(divider());
    spans.push(Span::styled("Not staged: ", bold(Color::Yellow)));
    if !has_unstaged {
        spans.push(nothing());
    } else if staging.stats_known {
        spans.extend(stats_spans(&staging.unstaged_stats));
    } else {
        spans.push(unknown());
    }
    if staging.has_staged() {
        spans.push(divider());
        // What Enter does follows the setting (`commit_mode`); the other
        // way to commit is named beside it.
        let fixup = app.settings.resolved.commit_mode.as_deref() == Some("fixup");
        // Whole when the row has the room, shorter when the counters
        // leave less: the keys are never the part that is cut off.
        let width_of = |spans: &[Span]| -> usize {
            spans.iter().map(|span| span.content.chars().count()).sum()
        };
        let mut room = usize::from(rect.width).saturating_sub(width_of(&spans));
        // The two keys are set apart like the counters are; 7 columns
        // wide, 3 when the dividers gave up their margins.
        let mut between = 7;
        // The stash key after them takes its share of the row.
        let stash = |between: usize| between + STASH_KEY.len();
        // Not even the short form: the dividers give up their margins.
        if room < "Enter: commit".len() + between + "m: fixup".len() + stash(between) {
            between = 3;
            for span in spans.iter_mut().filter(|span| span.content.contains('\u{2502}')) {
                span.content = " \u{2502} ".into();
            }
            room = usize::from(rect.width).saturating_sub(width_of(&spans));
        }
        // Still not: the counters give up their gaps and the row its margin.
        if room < "Enter: commit".len() + between + "m: fixup".len() + stash(between) {
            for span in spans.iter_mut().filter(|span| span.content.ends_with(")   ")) {
                span.content = format!("{} ", span.content.trim_end()).into();
            }
            if let Some(first) = spans.first_mut() {
                first.content = first.content.trim_start().to_string().into();
            }
            room = usize::from(rect.width).saturating_sub(width_of(&spans));
        }
        // Still not: the word "lines" goes, and the space before it.
        if room < "Enter: commit".len() + between + "m: fixup".len() + stash(between) {
            while let Some(word) = spans.iter().position(|span| span.content == "lines") {
                spans.remove(word);
                if let Some(count) = word.checked_sub(1).and_then(|before| spans.get_mut(before)) {
                    count.content = count.content.trim_end().to_string().into();
                }
            }
            room = usize::from(rect.width).saturating_sub(width_of(&spans));
        }
        // On the row of a folder Enter goes into it.
        let on_folder = staging.focus == StagingFocus::FileList
            && staging.selected_file().is_some_and(|file| file.stage_state == StageState::UntrackedDir);
        let in_conflict = staging.focus == StagingFocus::FileList
            && staging.selected_file().is_some_and(|file| file.in_conflict());
        let forms: [(&str, &str); 3] = match fixup {
            _ if in_conflict => [("Enter: resolve the conflict", ""), ("Enter: resolve", ""), ("Enter: resolve", "")],
            _ if on_folder => [
                ("Enter: open folder", "c: new commit"),
                ("Enter: open folder", "c: commit"),
                ("Enter: open", "c: commit"),
            ],
            // No commit yet: there is no last one to put anything into.
            _ if app.head_hash.is_none() => [("Enter: commit", ""); 3],
            true => [
                ("Enter: into the last commit", "c: new commit"),
                ("Enter: into last commit", "c: new commit"),
                ("Enter: fixup", "c: new"),
            ],
            false => [
                ("Enter: commit", "m: into the last commit"),
                ("Enter: commit", "m: into last commit"),
                ("Enter: commit", "m: fixup"),
            ],
        };
        let (enter, other) = (forms.into_iter())
            .find(|(enter, other)| enter.len() + between + other.len() + stash(between) <= room)
            .unwrap_or(forms[2]);
        let narrow = || Span::styled(" \u{2502} ", Style::default().fg(crate::ui::helpers::MUTED));
        let between = || if between == 3 { narrow() } else { divider() };
        spans.push(Span::styled(enter, bold(Color::Green)));
        spans.push(between());
        if !other.is_empty() {
            spans.push(Span::styled(other, bold(Color::Yellow)));
            spans.push(between());
        }
    } else {
        spans.push(divider());
    }
    spans.push(Span::styled(STASH_KEY, bold(Color::Cyan)));
    frame.render_widget(Paragraph::new(Line::from(spans)), rect);
}

/// Status line while the working tree is read again in the background.
const REFRESHING: &str = "Refreshing\u{2026}  (the list is the last known one)";

/// Status row: the message of this screen, else the note of a background
/// refresh, else an unfinished pull, else the message of the last action.
fn render_staging_status_row(frame: &mut Frame, app: &App, rect: Rect) {
    let staging = match app.staging.as_ref() {
        Some(s) => s,
        None => return,
    };
    // A pull stopped on a conflict: this is where its files are resolved.
    let pull_notice = app.unfinished_notice();
    // A stage that runs beside the UI: what it does and for how long.
    let job_note = app.staging_job_note();
    let status_text = (staging.refusal.as_deref())
        .or(job_note.as_deref())
        .or(staging.status_msg.as_deref())
        // What the screen itself says (an error) comes first; the reading
        // is short, and a general message shows again when it is in.
        .or(staging.refreshing.then_some(REFRESHING))
        .or(pull_notice.as_deref())
        .or(app.status_message.as_deref())
        .unwrap_or("");
    let status_style =
        if staging.refusal.is_some() {
            // Nothing failed and nothing was done: a warning.
            Style::default().fg(Color::Yellow)
        } else if status_text.starts_with("Error") || status_text.starts_with("Commit error") {
            Style::default().fg(Color::Red)
        } else if status_text == REFRESHING || job_note.is_some() {
            Style::default().fg(crate::ui::helpers::MUTED)
        } else {
            Style::default().fg(Color::Green)
        };
    let rect = super::details::render_repo_name(frame, app, rect, status_text.is_empty());
    frame.render_widget(
        Paragraph::new(status_text.to_string()).style(status_style),
        rect,
    );
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    /// Staging screen smoke + landmarks: title, file with stage marker, diff
    /// pane, commit hint, status line (guards the sectioning refactor).
    #[test]
    fn staging_screen_draws_all_blocks() {
        let dir = std::env::temp_dir().join(format!("ghh-staging-render-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = crate::app::App::new(dir.clone(), true);
        // There is a commit, so the fixup is offered.
        app.head_hash = Some("c0".into());
        // Nothing is left behind in the temp folder: the app needs it
        // only to start.
        let _ = std::fs::remove_dir(&dir);
        app.nav.push(crate::app::models::Mode::Staging);
        let mut list_state = ratatui::widgets::ListState::default();
        list_state.select(Some(0));
        app.staging = Some(crate::app::features::staging::StagingState {
            all_files: Vec::new(),
            untracked_folders: Default::default(),
            fold: false,
            inside: Vec::new(),
            files_in: Default::default(),
            files: vec![
                crate::git::FileStatus {
                    path: "src/lib.rs".into(),
                    stage_state: crate::git::StageState::Staged,
                    status_char: 'M',
                },
                crate::git::FileStatus {
                    path: "notes.txt".into(),
                    stage_state: crate::git::StageState::Untracked,
                    status_char: '?',
                },
                crate::git::FileStatus {
                    path: "vendor/tool/".into(),
                    stage_state: crate::git::StageState::NestedRepo,
                    status_char: 'R',
                },
            ],
            list_state,
            diff_lines: vec!["+added line".into(), "-removed line".into()],
            diff_scroll: 0,
            hunks: Vec::new(),
            hunk: 0,
            pick: None,
            commit_msg: String::new(),
            focus: crate::app::features::staging::StagingFocus::FileList,
            status_msg: Some("2 files".into()),
            staged_stats: crate::git::CommitStats {
                files_added: 0,
                files_modified: 1,
                files_deleted: 0,
                lines_inserted: 12,
                lines_deleted: 3,
            },
            unstaged_stats: crate::git::CommitStats {
                files_added: 1,
                files_modified: 0,
                files_deleted: 0,
                lines_inserted: 7,
                lines_deleted: 0,
            },
            stats_known: true,
            refreshing: false,
            added_submodules: Vec::new(),
            refusal: None,
        });
        // The whole tree is what the list shows.
        if let Some(staging) = app.staging.as_mut() {
            staging.all_files = staging.files.clone();
        }
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| super::render_staging(frame, &mut app))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let all: String = (0..30)
            .map(|y| {
                (0..120)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        for needle in [
            "4 Staging",
            "src/lib.rs",
            "notes.txt",
            // A repository inside the working tree: a row with its tag.
            "[R] vendor/tool/ git repository",
            "+added line",
            // 120 columns hold the three keys only with the gaps given up.
            "Staged: +0 ~1 -0 (1 file) +12 -3 lines",
            "Not staged: +1 ~0 -0 (1 file) +7 -0 lines",
            "Enter: commit \u{2502} m: fixup \u{2502} W: stash",
            "2 files",
        ] {
            assert!(all.contains(needle), "{needle:?} missing:\n{all}");
        }

        // Nothing staged: no commit hint.
        app.staging.as_mut().unwrap().files.remove(0);
        app.staging.as_mut().unwrap().all_files.remove(0);
        terminal
            .draw(|frame| super::render_staging(frame, &mut app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let all: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        // (The first line of the screen always lists Enter: commit.)
        assert!(all.contains("notes.txt") && !all.contains("\u{2502}   Enter: commit"));
        assert!(
            all.contains("Staged: nothing"),
            "says so instead of numbers"
        );
        assert!(all.contains("Not staged: +1 ~0 -0 (1 file)"));
        assert!(all.contains("lines   \u{2502}   W: stash"), "the stash key stays");

        // A background reading under way: the status line says so, and
        // counters that were never read are not shown as numbers. A
        // message of the screen comes before it.
        let staging = app.staging.as_mut().unwrap();
        staging.refreshing = true;
        staging.stats_known = false;
        terminal
            .draw(|frame| super::render_staging(frame, &mut app))
            .unwrap();
        let all: String = (terminal.backend().buffer().content().iter())
            .map(|cell| cell.symbol())
            .collect();
        assert!(all.contains("2 files") && !all.contains("Refreshing"));
        app.staging.as_mut().unwrap().status_msg = None;
        terminal
            .draw(|frame| super::render_staging(frame, &mut app))
            .unwrap();
        let all: String = (terminal.backend().buffer().content().iter())
            .map(|cell| cell.symbol())
            .collect();
        assert!(all.contains("Refreshing\u{2026}"), "{all}");
        assert!(all.contains("Not staged: \u{2026}") && !all.contains("+1 ~0 -0"));

        // A refusal (Space on a row that cannot be a submodule) takes the
        // line, in the warning colour.
        app.staging.as_mut().unwrap().refusal = Some("wt/ cannot be added".into());
        terminal
            .draw(|frame| super::render_staging(frame, &mut app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let refusal: Vec<_> = (buffer.content().iter())
            .filter(|cell| cell.fg == ratatui::style::Color::Yellow && !cell.symbol().trim().is_empty())
            .map(|cell| cell.symbol())
            .collect();
        assert!(refusal.concat().contains("wt/cannotbeadded"), "{refusal:?}");
    }

    /// A path longer than the pane keeps its file name: directories are
    /// cut from the left, at a `/`.
    #[test]
    fn long_paths_keep_the_file_name() {
        let dir = std::env::temp_dir().join(format!("ghh-staging-paths-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = crate::app::App::new(dir.clone(), true);
        // Nothing is left behind in the temp folder: the app needs it
        // only to start.
        let _ = std::fs::remove_dir(&dir);
        app.nav.push(crate::app::models::Mode::Staging);
        app.staging = Some(crate::app::features::staging::StagingState {
            all_files: Vec::new(),
            untracked_folders: Default::default(),
            fold: false,
            inside: Vec::new(),
            files_in: Default::default(),
            files: vec![crate::git::FileStatus {
                path: "crates/ghh/src/app/features/some/deeper/place/staging.rs".into(),
                stage_state: crate::git::StageState::Unstaged,
                status_char: 'M',
            }],
            list_state: Default::default(),
            diff_lines: Vec::new(),
            diff_scroll: 0,
            hunks: Vec::new(),
            hunk: 0,
            pick: None,
            commit_msg: String::new(),
            focus: crate::app::features::staging::StagingFocus::FileList,
            status_msg: None,
            staged_stats: Default::default(),
            unstaged_stats: Default::default(),
            stats_known: true,
            refreshing: false,
            added_submodules: Vec::new(),
            refusal: None,
        });
        // The whole tree is what the list shows.
        if let Some(staging) = app.staging.as_mut() {
            staging.all_files = staging.files.clone();
        }
        let draw = |app: &mut crate::app::App, width: u16| -> String {
            let mut terminal = Terminal::new(TestBackend::new(width, 12)).unwrap();
            terminal
                .draw(|frame| super::render_staging(frame, app))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..12)
                .map(|y| {
                    (0..width)
                        .map(|x| buffer[(x, y)].symbol().to_string())
                        .collect::<String>()
                        + "\n"
                })
                .collect()
        };
        let narrow = draw(&mut app, 100);
        assert!(
            narrow.contains("/staging.rs unstaged") && narrow.contains("[M] .../"),
            "{narrow}"
        );
        // A wide pane shows the whole path.
        let wide = draw(&mut app, 220);
        assert!(
            wide.contains("[M] crates/ghh/src/app/features/some/deeper/place/staging.rs unstaged"),
            "{wide}"
        );
    }

    /// A row too narrow for counters and keys in full: the counters lose
    /// their gaps, then the word "lines". The three keys are never cut.
    #[test]
    fn the_keys_under_the_panes_are_whole_on_a_narrow_screen() {
        use crate::git::{CommitStats, FileStatus, StageState};
        let dir = std::env::temp_dir().join(format!("ghh-staging-narrow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = crate::app::App::new(dir.clone(), true);
        // There is a commit, so the fixup is offered.
        app.head_hash = Some("c0".into());
        app.nav.push(crate::app::models::Mode::Staging);
        let file = |path: &str, stage_state| FileStatus {
            path: path.into(),
            stage_state,
            status_char: 'M',
        };
        let mut staging = crate::app::features::staging::StagingState::from_files(
            &dir,
            vec![
                file("shop/cart.py", StageState::Staged),
                file("shop/routes.py", StageState::Unstaged),
                file("notes.txt", StageState::Untracked),
            ],
        );
        staging.staged_stats = CommitStats {
            files_modified: 1,
            lines_inserted: 3,
            ..CommitStats::default()
        };
        staging.unstaged_stats = CommitStats {
            files_added: 1,
            files_modified: 1,
            lines_inserted: 2,
            lines_deleted: 1,
            ..CommitStats::default()
        };
        staging.stats_known = true;
        staging.refreshing = false;
        app.staging = Some(staging);
        let row = |app: &mut crate::app::App, width: u16| -> String {
            let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();
            terminal.draw(|frame| super::render_staging(frame, app)).unwrap();
            let buffer = terminal.backend().buffer().clone();
            let line = |y: u16| -> String { (0..width).map(|x| buffer[(x, y)].symbol()).collect() };
            (0..20).map(line).find(|line| line.contains("Staged:")).unwrap()
        };
        // 116 columns: the width of the pictures in docs/assets/features.
        let narrow = row(&mut app, 116);
        assert!(narrow.contains("Enter: commit \u{2502} m: fixup \u{2502} W: stash"), "{narrow}");
        assert!(narrow.contains("(1 file) +3 -0 \u{2502}") && !narrow.contains("lines"), "{narrow}");
        // Room for everything: nothing is shortened.
        let wide = row(&mut app, 160);
        assert!(wide.contains("(2 files)   +2 -1 lines") && wide.contains("W: stash"), "{wide}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
