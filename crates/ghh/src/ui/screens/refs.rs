//! Refs screen: the list of local branches, remote branches or tags with
//! its columns, the last commits of the selected ref, and its details.

use crate::app::App;
use crate::app::models::DiffLook;
use crate::app::features::refs::{PREVIEW_COMMITS, RefsFocus, RefsState};
use crate::git::{MergeInfo, RefEntry, RefGroup};
use crate::ui::helpers::{display_glyph, fit_path, truncate};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

/// `YYYY-MM-DD HH:MM`.
const DATE_WIDTH: usize = 16;
const AUTHOR_WIDTH: usize = 14;
/// The "Merged" column is as wide as its longest cell, within these.
const MERGED_WIDTH: usize = 7;
const MERGED_WIDEST: usize = 10;

/// Which columns a list pane of a given width shows, and how wide the
/// flexible ones are. Columns drop from the right as the pane narrows;
/// name, date and "merged" always stay.
struct Columns {
    /// Width of the name column.
    name: usize,
    /// Whether the author column is shown.
    author: bool,
    /// Upstream state / tracking local branch / tag kind; 0 = hidden.
    extra: usize,
    /// Commit subject; 0 = hidden.
    subject: usize,
    /// "Merged": wide enough for the longest cell, so a count is never
    /// cut ("no +1234" must not read "no +...").
    merged: usize,
}

impl Columns {
    /// The columns for a list pane `width` wide (borders included), sized
    /// for the rows the list shows now.
    fn for_pane(state: &RefsState, width: u16) -> Self {
        // Borders, the "> " cursor column and the "* " marker.
        let room = usize::from(width).saturating_sub(2 + 2 + 2);
        let merged = (state.rows.iter())
            .map(|&index| merged_cell(state, &state.entries[index]).0.chars().count())
            .max()
            .unwrap_or(0)
            .clamp(MERGED_WIDTH, MERGED_WIDEST);
        let fixed = DATE_WIDTH + 1 + merged;
        let author = room >= 64;
        let extra = if room < 50 {
            0
        } else {
            match state.group {
                RefGroup::Local => 9,
                RefGroup::Remote => 14,
                RefGroup::Tag => 5,
            }
        };
        let taken =
            fixed + if author { AUTHOR_WIDTH + 1 } else { 0 } + extra + usize::from(extra > 0);
        let longest = state
            .rows
            .iter()
            .map(|&index| state.entries[index].name.chars().count())
            .max()
            .unwrap_or(0);
        let left = room.saturating_sub(taken + 1);
        // The name takes what it needs; a subject only shows when there is
        // real room left for it.
        let name = longest.clamp(12, 40).min(left).max(8.min(left));
        let subject = left.saturating_sub(name + 1);
        Self {
            name,
            author,
            extra,
            subject: if subject >= 16 { subject } else { 0 },
            merged,
        }
    }
}

/// The screen of views 2-4: the list, beside it the last commits of the
/// selected ref with the changes of one of them (unless hidden or the
/// terminal is too narrow), the Details pane, and the status row — which
/// is the filter line while a filter is typed.
pub fn render_refs(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    // Geometry comes from app::layout so mouse hit-testing always agrees.
    let chunks = crate::app::layout::main_chunks(area, app.splits.details_height);
    let show_side = app.refs.as_ref().is_some_and(|refs| !refs.side.hidden);
    let (list_rect, preview_rect, changes_rect, details_rect) =
        crate::app::layout::refs_regions_in(area, app.splits, show_side);

    let title = Paragraph::new(crate::ui::helpers::view_title(
        &app.title_layout(chunks[0].width),
        app.base_view(),
    ));
    frame.render_widget(title, chunks[0]);

    app.refresh_diff_look();
    let files_pct = app.splits.files_pct;
    let look = &mut app.diff_look;
    let Some(state) = app.refs.as_mut() else {
        return;
    };
    render_list(frame, state, list_rect);
    if preview_rect.width > 0 {
        render_preview(frame, state, preview_rect);
        render_changes(frame, state, changes_rect, files_pct, look);
    }
    render_details(frame, state, details_rect);

    // The filter line takes the status row while it is typed into.
    if let Some(state) = app.refs.as_ref().filter(|state| state.filter_input) {
        const LABEL: &str = "Filter: ";
        const HINT: &str = "   Enter: keep  Esc: clear";
        // What the row leaves for the text; a long filter scrolls in it.
        let room = usize::from(chunks[3].width).saturating_sub(LABEL.len() + HINT.len());
        let mut spans = vec![Span::styled(LABEL, Style::default().fg(Color::Yellow))];
        spans.extend(crate::ui::helpers::cursor_spans(
            &state.filter,
            state.filter_cursor,
            room,
            Style::default(),
        ));
        spans.push(Span::styled(HINT, Style::default().fg(crate::ui::helpers::MUTED)));
        frame.render_widget(Paragraph::new(Line::from(spans)), chunks[3]);
    } else {
        super::details::render_view_status(frame, app, chunks[3]);
    }
}

/// Border of a pane: yellow with the focus, muted without.
fn border(focused: bool) -> Style {
    Style::default().fg(if focused {
        Color::Yellow
    } else {
        crate::ui::helpers::MUTED
    })
}

/// Name of the group in the title of the list.
fn group_label(group: RefGroup) -> &'static str {
    match group {
        RefGroup::Local => "Local branches",
        RefGroup::Remote => "Remote branches",
        RefGroup::Tag => "Tags",
    }
}

/// A count that always fits the column: whole up to 99 999, then in
/// thousands ("123k") or millions ("12M").
fn compact_count(count: usize) -> String {
    match count {
        0..100_000 => count.to_string(),
        100_000..10_000_000 => format!("{}k", count / 1_000),
        _ => format!("{}M", count / 1_000_000),
    }
}

/// "main" / "yes" / "no +7" / "no"; empty while it is being counted.
/// "no +7": not merged into the main branch, 7 of its commits are not
/// there. The Details pane says the same in a sentence.
fn merged_cell(state: &RefsState, entry: &RefEntry) -> (String, Color) {
    if state.main.as_deref() == Some(entry.full_name.as_str()) {
        return ("main".into(), Color::Cyan);
    }
    match state.merge.get(&entry.full_name) {
        Some(MergeInfo { merged: true, .. }) => ("yes".into(), Color::Green),
        Some(MergeInfo {
            ahead: Some(ahead), ..
        }) => (format!("no +{}", compact_count(*ahead)), Color::Yellow),
        Some(_) => ("no".into(), Color::Yellow),
        None if state.merge_loading() => ("\u{2026}".into(), crate::ui::helpers::MUTED),
        None => (String::new(), crate::ui::helpers::MUTED),
    }
}

/// Local: against the upstream. Remote: the local branch tracking it.
/// Tag: annotated or lightweight.
fn extra_cell(state: &RefsState, entry: &RefEntry) -> String {
    match entry.group {
        RefGroup::Local => match (entry.upstream_gone, entry.upstream_ahead_behind) {
            (true, _) => "gone".into(),
            (_, Some((0, 0))) => "=".into(),
            (_, Some((ahead, behind))) => format!(
                "{}{ahead} {}{behind}",
                display_glyph('\u{2191}'),
                display_glyph('\u{2193}')
            ),
            (false, None) => "-".into(),
        },
        RefGroup::Remote => state
            .tracking_local(&entry.name)
            .map_or("-".to_string(), |local| local.name.clone()),
        RefGroup::Tag => if entry.annotated { "annot" } else { "light" }.into(),
    }
}

/// `text` in a column exactly `width` wide: cut when longer, padded when
/// shorter.
fn pad(text: &str, width: usize) -> String {
    format!("{:<width$}", truncate(text, width))
}

/// The list pane: title (count, filter, sort, age of the last fetch for
/// remote branches), a header row, then a ref a row. An empty list says
/// why it is empty.
fn render_list(frame: &mut Frame, state: &mut RefsState, rect: Rect) {
    let columns = Columns::for_pane(state, rect.width);
    let (shown, total) = (state.rows.len(), state.group_total());
    let count = if state.filter.is_empty() {
        format!("{total}")
    } else {
        format!("{shown} of {total}")
    };
    let mut title = format!(" {} ({count})", group_label(state.group));
    if !state.filter.is_empty() {
        title.push_str(&format!(" \u{b7} filter: {}", state.filter));
    }
    title.push_str(&format!(" \u{b7} sort: {} ", state.sort.label()));
    if state.group == RefGroup::Remote {
        // The list is only as fresh as the last fetch: say when that was.
        let fetched = match state.last_fetch.and_then(|at| at.elapsed().ok()) {
            Some(ago) => format!(
                "fetched {}",
                crate::app::features::undo::age_text(ago.as_secs())
            ),
            None => "never fetched here".to_string(),
        };
        title.push_str(&format!("\u{b7} {fetched} (f) "));
    }
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(border(state.side.focus == RefsFocus::List));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.height == 0 {
        return;
    }

    // ── Header row ──
    let extra_title = match state.group {
        RefGroup::Local => "Upstream",
        RefGroup::Remote => "Local",
        RefGroup::Tag => "Kind",
    };
    let author_title = if state.group == RefGroup::Tag {
        "Tagger/Author"
    } else {
        "Author"
    };
    let mut header = format!(
        "    {} {} ",
        pad("Name", columns.name),
        pad("Updated", DATE_WIDTH)
    );
    if columns.author {
        header.push_str(&format!("{} ", pad(author_title, AUTHOR_WIDTH)));
    }
    if columns.extra > 0 {
        header.push_str(&format!("{} ", pad(extra_title, columns.extra)));
    }
    header.push_str(&pad("Merged", columns.merged));
    if columns.subject > 0 {
        header.push_str(" Last commit");
    }
    frame.render_widget(
        Paragraph::new(Span::styled(
            header,
            Style::default()
                .fg(crate::ui::helpers::MUTED)
                .add_modifier(Modifier::BOLD),
        )),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );

    // ── Rows ──
    // Marker: `*` the checked-out branch, `w` checked out in another
    // worktree, `-` the branch `git switch -` would go to.
    let previous = state.previous_branch().map(String::from);
    let items: Vec<ListItem<'static>> = state
        .rows
        .iter()
        .map(|&index| {
            let entry = &state.entries[index];
            let (marker, marker_color) = if entry.is_head {
                ("* ", Color::Green)
            } else if entry.worktree.is_some() {
                ("w ", Color::Magenta)
            } else if entry.group == RefGroup::Local && previous.as_deref() == Some(&entry.name) {
                ("- ", Color::Yellow)
            } else {
                ("  ", Color::Reset)
            };
            let name_style = if entry.is_head {
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let mut spans = vec![
                Span::styled(marker, Style::default().fg(marker_color)),
                Span::styled(
                    format!(
                        "{:<width$} ",
                        fit_path(&entry.name, columns.name),
                        width = columns.name
                    ),
                    name_style,
                ),
                Span::styled(
                    format!("{} ", pad(&entry.updated_text, DATE_WIDTH)),
                    Style::default().fg(Color::Cyan),
                ),
            ];
            if columns.author {
                spans.push(Span::styled(
                    format!("{} ", pad(&entry.author, AUTHOR_WIDTH)),
                    Style::default().fg(Color::Green),
                ));
            }
            if columns.extra > 0 {
                spans.push(Span::raw(format!(
                    "{} ",
                    pad(&extra_cell(state, entry), columns.extra)
                )));
            }
            let (merged, merged_color) = merged_cell(state, entry);
            spans.push(Span::styled(
                pad(&merged, columns.merged),
                Style::default().fg(merged_color),
            ));
            if columns.subject > 0 {
                spans.push(Span::styled(
                    format!(" {}", truncate(&entry.subject, columns.subject)),
                    Style::default().fg(crate::ui::helpers::MUTED),
                ));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();
    // The rows start under the header row.
    let list_rect = Rect::new(
        inner.x,
        inner.y + 1,
        inner.width,
        inner.height.saturating_sub(1),
    );
    if items.is_empty() {
        let text = if state.filter.is_empty() {
            match state.group {
                RefGroup::Local => "No local branches.",
                RefGroup::Remote => "No remote branches: no remote, or nothing fetched yet.",
                RefGroup::Tag => "No tags.",
            }
        } else {
            "Nothing matches the filter. Esc clears it."
        };
        frame.render_widget(
            Paragraph::new(Span::styled(text, Style::default().fg(crate::ui::helpers::MUTED))),
            list_rect,
        );
        return;
    }
    let list = List::new(items)
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD))
        .highlight_symbol("> ")
        // The cursor column is always there, so the rows stay under the
        // header also when nothing is selected.
        .highlight_spacing(ratatui::widgets::HighlightSpacing::Always);
    frame.render_stateful_widget(list, list_rect, &mut state.list_state);
}

/// Beside the list: the last commits of the selected ref, with a cursor.
/// `+` marks a commit that is not in the main branch. Keeps
/// `state.preview_scroll` where the cursor is on screen.
fn render_preview(frame: &mut Frame, state: &mut RefsState, rect: Rect) {
    let rows = usize::from(rect.height.saturating_sub(2)).max(1);
    // The window follows the cursor.
    let selected = state.side.selected.min(state.preview.len().saturating_sub(1));
    state.preview_scroll = state
        .preview_scroll
        .clamp(selected.saturating_sub(rows - 1), selected);
    // The title names the ref the commits were read for, which can still
    // be the previous one while the new selection loads.
    let shown_for = state
        .preview_for
        .as_deref()
        .and_then(|full| state.entries.iter().find(|entry| entry.full_name == full))
        .map(|entry| entry.name.clone());
    let title = match &shown_for {
        Some(name) => format!(
            " {} \u{b7} last {} commits ",
            fit_path(name, 30),
            state.preview.len().min(PREVIEW_COMMITS)
        ),
        None => " Commits ".to_string(),
    };
    let width = usize::from(rect.width).saturating_sub(2);
    // As wide as the longest hash, and a blank: git makes its short hash
    // longer in a bigger repository (8 and more characters, not 7).
    let hash_width = (state.preview.iter())
        .map(|commit| commit.short_hash.chars().count())
        .max()
        .unwrap_or(7)
        + 1;
    let lines: Vec<Line<'static>> = state
        .preview
        .iter()
        .enumerate()
        .skip(state.preview_scroll)
        .take(rows)
        .map(|(row, commit)| {
            // Mark, hash, date and author columns come off the width.
            let subject_room = width.saturating_sub(2 + hash_width + DATE_WIDTH + 1 + 11);
            let cursor = if row == selected {
                Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else {
                Style::default()
            };
            Line::from(vec![
                Span::styled(
                    if commit.only_here { "+ " } else { "  " },
                    Style::default().fg(Color::Yellow),
                ),
                Span::styled(
                    format!("{:<hash_width$}", commit.short_hash),
                    Style::default().fg(Color::Yellow),
                ),
                Span::styled(
                    format!("{} ", commit.date),
                    Style::default().fg(Color::Cyan),
                ),
                Span::styled(
                    format!("{} ", pad(&commit.author, 10)),
                    Style::default().fg(Color::Green),
                ),
                Span::raw(truncate(&commit.subject, subject_room)),
            ])
            .style(cursor)
        })
        .collect();
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(border(state.side.focus == RefsFocus::Commits)),
        ),
        rect,
    );
}

/// Under the commits: the files of the commit under the cursor and its
/// header, stat and patch.
fn render_changes(
    frame: &mut Frame,
    state: &mut RefsState,
    rect: Rect,
    files_pct: u16,
    look: &mut DiffLook,
) {
    let wanted = state.preview.get(state.side.selected).is_some();
    let shown = state.changes_shown();
    let side = &mut state.side;
    let reading = [String::from("Reading…")];
    // The text read is shown only while it belongs to the commit under the
    // cursor; until then "Reading…", never the changes of another commit.
    let (text, scroll) = match (wanted, shown) {
        (true, true) => (side.changes.as_slice(), side.changes_scroll),
        (true, false) => (&reading[..], 0),
        (false, _) => (&[][..], 0),
    };
    super::files_column::render_side_changes(
        frame,
        rect,
        files_pct,
        super::files_column::SideChanges {
            lines: text,
            scroll,
            loading: wanted && !shown,
            files_focused: side.focus == RefsFocus::Files,
            patch_focused: side.focus == RefsFocus::Changes,
        },
        &mut side.files,
        look,
    );
}

/// Bottom pane for the selected ref: full name and hash with what it is
/// tied to (upstream, tracking local branch, kind of tag), a worktree
/// notice, the "Merged" cell in a sentence ("Is Merged: …", coloured
/// as the cell), and its last commit.
fn render_details(frame: &mut Frame, state: &RefsState, rect: Rect) {
    let label = |text: &'static str| Span::styled(text, Style::default().fg(crate::ui::helpers::MUTED));
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(entry) = state.selected() {
        let mut first = vec![
            Span::styled(
                entry.full_name.clone(),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {}", &entry.hash[..7.min(entry.hash.len())]),
                Style::default().fg(Color::Yellow),
            ),
        ];
        match entry.group {
            RefGroup::Tag => first.push(label(if entry.annotated {
                "   annotated tag"
            } else {
                "   lightweight tag"
            })),
            RefGroup::Local => {
                first.push(label("   upstream: "));
                first.push(Span::raw(match (&entry.upstream, entry.upstream_gone) {
                    (None, _) => "none".to_string(),
                    (Some(upstream), true) => format!("{upstream} (gone from the remote)"),
                    (Some(upstream), false) => match entry.upstream_ahead_behind {
                        Some((0, 0)) | None => format!("{upstream} (in step)"),
                        Some((ahead, behind)) => {
                            format!("{upstream} ({ahead} to push, {behind} to pull)")
                        }
                    },
                }));
            }
            RefGroup::Remote => {
                first.push(label("   local branch: "));
                first.push(Span::raw(
                    state
                        .tracking_local(&entry.name)
                        .map_or("none".to_string(), |local| local.name.clone()),
                ));
            }
        }
        lines.push(Line::from(first));
        if let Some(path) = &entry.worktree {
            lines.push(Line::styled(
                format!("Checked out in the worktree at {path}: no switch or delete from here."),
                Style::default().fg(Color::Magenta),
            ));
        }

        let main_name = state
            .main
            .as_deref()
            .and_then(|full| state.entries.iter().find(|e| e.full_name == full))
            .map_or("the main branch".to_string(), |main| main.name.clone());
        // The "Merged" column in a sentence: what its cell means for this
        // ref, and what follows from it.
        let name = &entry.name;
        let commits = |n: usize| format!("{n} commit{}", if n == 1 { "" } else { "s" });
        // (value, its colour as in the column, the sentence, a second line).
        // Not merged: the sentence is yellow too, it says what is missing.
        let muted = crate::ui::helpers::MUTED;
        let merged: Option<(String, Color, String, Option<String>)> =
            if state.main.as_deref() == Some(entry.full_name.as_str()) {
                Some((
                    "main".into(),
                    Color::Cyan,
                    "this is the main branch; the others are measured against it.".into(),
                    None,
                ))
            } else {
                match state.merge.get(&entry.full_name) {
                    Some(MergeInfo { merged: true, .. }) => Some((
                        "yes".into(),
                        Color::Green,
                        format!("every commit of {name} is in {main_name}; deleting {name} loses none."),
                        None,
                    )),
                    Some(MergeInfo {
                        ahead: Some(ahead),
                        behind,
                        ..
                    // Read in one go: "no +2 commits of x are not in main".
                    }) => Some((
                        "no".into(),
                        Color::Yellow,
                        format!(
                            "+{} of {name} {} not in {main_name} (marked + in the commits pane).",
                            commits(*ahead),
                            if *ahead == 1 { "is" } else { "are" }
                        ),
                        Some(match behind.unwrap_or(0) {
                            0 => format!("{name} has everything {main_name} has."),
                            behind => format!(
                                "{main_name} has {} that {name} does not have.",
                                commits(behind)
                            ),
                        }),
                    )),
                    Some(_) => Some((
                        "no".into(),
                        Color::Yellow,
                        format!("not every commit of {name} is in {main_name} (this git cannot count them)."),
                        None,
                    )),
                    None if state.main.is_none() => Some((
                        "unknown".into(),
                        muted,
                        "no main branch found (setting: main_branch).".into(),
                        None,
                    )),
                    None if state.merge_loading() => Some((
                        "\u{2026}".into(),
                        muted,
                        format!("checking against {main_name}."),
                        None,
                    )),
                    None => None,
                }
            };
        if let Some((value, color, sentence, second)) = merged {
            let sentence_style = if color == Color::Yellow {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default()
            };
            lines.push(Line::from(vec![
                label("Is Merged: "),
                Span::styled(value, Style::default().fg(color)),
                // The count of missing commits follows its "no" directly.
                Span::styled(
                    if sentence.starts_with('+') {
                        format!(" {sentence}")
                    } else {
                        format!(" \u{2014} {sentence}")
                    },
                    sentence_style,
                ),
            ]));
            lines.extend(second.map(Line::raw));
        }
        lines.push(Line::from(vec![
            label("Last: "),
            Span::styled(
                format!("{}  ", entry.updated_text),
                Style::default().fg(Color::Cyan),
            ),
            Span::styled(
                format!("{}  ", entry.author),
                Style::default().fg(Color::Green),
            ),
            Span::raw(entry.subject.clone()),
        ]));
    } else {
        lines.push(Line::styled(
            "Nothing selected.",
            Style::default().fg(crate::ui::helpers::MUTED),
        ));
    }
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .title(" Details ")
                .borders(Borders::ALL)
                .border_style(border(false)),
        ),
        rect,
    );
}

#[cfg(test)]
mod tests {
    use crate::app::features::refs::{RefSort, RefsState};
    use crate::app::models::Mode;
    use crate::git::{MergeInfo, RefEntry, RefGroup, RefLogLine};
    use ratatui::{Terminal, backend::TestBackend};

    /// A ref of `group`. By name: "feature/search" has an upstream (2 to
    /// push, 1 to pull), "main" is checked out, "v2" is an annotated tag.
    fn entry(group: RefGroup, name: &str, updated: i64) -> RefEntry {
        let prefix = match group {
            RefGroup::Local => "refs/heads/",
            RefGroup::Remote => "refs/remotes/",
            RefGroup::Tag => "refs/tags/",
        };
        RefEntry {
            group,
            name: name.into(),
            full_name: format!("{prefix}{name}"),
            hash: "7c1d2aa0".repeat(5),
            updated,
            updated_text: "2026-11-25 23:29".into(),
            author: "Ned Flanders".into(),
            subject: format!("last commit of {name}"),
            upstream: (name == "feature/search").then(|| "origin/feature/search".into()),
            upstream_ahead_behind: (name == "feature/search").then_some((2, 1)),
            upstream_gone: false,
            is_head: name == "main",
            annotated: name == "v2",
            worktree: None,
        }
    }

    /// An app on the local branches view: three branches (main is the main
    /// branch, feature/search not merged, release/0.4 merged), one remote
    /// branch, two tags, and one preview commit of feature/search.
    fn app_with_refs(name: &str) -> crate::app::App {
        let dir = std::env::temp_dir().join(format!("ghh-refs-ui-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = crate::app::App::new(dir.clone(), true);
        // Nothing is left behind in the temp folder: the app needs it
        // only to start.
        let _ = std::fs::remove_dir(&dir);
        let mut state = RefsState::load(&dir, None, RefGroup::Local)
            .unwrap_or_else(|_| RefsState::empty(RefGroup::Local));
        state.entries = vec![
            entry(RefGroup::Local, "feature/search", 20),
            entry(RefGroup::Local, "main", 30),
            entry(RefGroup::Local, "release/0.4", 10),
            entry(RefGroup::Remote, "origin/feature/search", 20),
            entry(RefGroup::Tag, "v1", 1),
            entry(RefGroup::Tag, "v2", 2),
        ];
        state.main = Some("refs/heads/main".into());
        state.history = vec!["main".into(), "release/0.4".into()];
        state.merge.insert(
            "refs/heads/feature/search".into(),
            MergeInfo {
                ahead: Some(7),
                behind: Some(3),
                merged: false,
            },
        );
        state.merge.insert(
            "refs/heads/release/0.4".into(),
            MergeInfo {
                ahead: Some(0),
                behind: Some(9),
                merged: true,
            },
        );
        state.preview = vec![RefLogLine {
            short_hash: "7c1d2aa".into(),
            date: "2026-11-25 23:29".into(),
            author: "Ned".into(),
            subject: "search: tabs".into(),
            only_here: true,
        }];
        state.preview_for = Some("refs/heads/feature/search".into());
        state.sort = RefSort::Updated;
        state.rebuild_rows();
        app.refs = Some(state);
        app.nav.push(Mode::Refs);
        app
    }

    /// The refs screen drawn `width` x 20, a row a line.
    fn draw(app: &mut crate::app::App, width: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();
        terminal
            .draw(|frame| super::render_refs(frame, app))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..20)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    /// Landmarks of the three panes for local branches: markers, upstream
    /// state, merged column, preview mark, details sentences.
    #[test]
    fn local_branches_show_their_columns_and_details() {
        let mut app = app_with_refs("local");
        // Cursor on feature/search (row 1 by update: main, feature, release).
        app.refs.as_mut().unwrap().select_by(1);
        let screen = draw(&mut app, 160);
        for part in [
            "Local branches (3)",
            "sort: updated",
            "* main",
            "- release/0.4",
            "no +7",
            "yes",
            "+ 7c1d2aa",
            "refs/heads/feature/search",
            "origin/feature/search (2 to push, 1 to pull)",
            "Is Merged: no +7 commits of feature/search are not in main (marked + in the commits pane).",
            "main has 3 commits that feature/search does not have.",
            "Last: 2026-11-25 23:29",
        ] {
            assert!(screen.contains(part), "{part:?} missing in\n{screen}");
        }
        assert!(
            screen.contains(&format!("{}2 {}1", '\u{2191}', '\u{2193}')),
            "ahead/behind the upstream\n{screen}"
        );
    }

    /// The Merged column never cuts its count, whatever its size, and the
    /// Details pane says in a sentence what each of its cells means.
    #[test]
    fn merged_column_shows_whole_counts_and_details_explain_them() {
        let mut app = app_with_refs("merged");
        let set = |app: &mut crate::app::App, name: &str, ahead: Option<usize>, behind, merged| {
            app.refs.as_mut().unwrap().merge.insert(
                format!("refs/heads/{name}"),
                MergeInfo {
                    ahead,
                    behind,
                    merged,
                },
            );
        };
        for (count, cell) in [
            (27, "no +27"),
            (1234, "no +1234"),
            (99_999, "no +99999"),
            (123_456, "no +123k"),
            (45_000_000, "no +45M"),
        ] {
            set(&mut app, "feature/search", Some(count), Some(0), false);
            let screen = draw(&mut app, 160);
            let row = screen
                .lines()
                .find(|line| line.contains("feature/search ") && line.contains("Ned Flanders"))
                .unwrap();
            assert!(row.contains(&format!(" {cell} ")), "{cell:?} whole in: {row}");
            assert!(!row.contains("no +..."), "{row}");
        }
        // The cell of the selected ref, in words.
        let details = |app: &mut crate::app::App| -> String {
            let screen = draw(app, 160);
            screen
                .lines()
                .skip_while(|line| !line.contains(" Details "))
                .collect::<Vec<_>>()
                .join("\n")
        };
        app.refs.as_mut().unwrap().select_by(isize::MIN);
        assert!(details(&mut app).contains("Is Merged: main \u{2014} this is the main branch"));
        app.refs.as_mut().unwrap().select_by(1);
        set(&mut app, "feature/search", Some(1), Some(0), false);
        let text = details(&mut app);
        assert!(text.contains("Is Merged: no +1 commit of feature/search is not in main"), "{text}");
        assert!(text.contains("feature/search has everything main has."), "{text}");
        set(&mut app, "feature/search", None, None, false);
        assert!(details(&mut app).contains("Is Merged: no \u{2014} not every commit of feature/search is in main"));
        app.refs.as_mut().unwrap().select_by(1);
        let text = details(&mut app);
        assert!(
            text.contains("Is Merged: yes \u{2014} every commit of release/0.4 is in main; deleting release/0.4 loses none."),
            "{text}"
        );
    }

    /// The "Is Merged" line of the details: a muted label, the value in
    /// the colour of its cell in the list, and for a ref that is not
    /// merged the sentence in yellow too.
    #[test]
    fn is_merged_line_is_coloured_like_the_column() {
        use ratatui::style::Color;
        let mut app = app_with_refs("merged-colours");
        // (label, value, sentence) colours of the line, for the selected ref.
        let colours = |app: &mut crate::app::App, value: &str, word: &str| {
            let mut terminal = Terminal::new(TestBackend::new(160, 20)).unwrap();
            terminal
                .draw(|frame| super::render_refs(frame, app))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            let (y, row) = (0..20u16)
                .map(|y| {
                    let row: Vec<String> =
                        (0..160u16).map(|x| buffer[(x, y)].symbol().to_string()).collect();
                    (y, row)
                })
                .find(|(_, row)| row.concat().contains("Is Merged: "))
                .unwrap();
            let at = |needle: &str| {
                let text = row.concat();
                let column = text[..text.find(needle).unwrap()].chars().count() as u16;
                buffer[(column, y)].fg
            };
            assert!(row.concat().contains(&format!("Is Merged: {value} ")));
            let text = row.concat();
            let value_at = text[..text.find("Is Merged: ").unwrap()].chars().count() as u16 + 11;
            (at("Is Merged: "), buffer[(value_at, y)].fg, at(word))
        };
        let muted = crate::ui::helpers::MUTED;
        app.refs.as_mut().unwrap().select_by(isize::MIN);
        let (label, value, sentence) = colours(&mut app, "main", "this is");
        assert_eq!((label, value), (muted, Color::Cyan));
        assert_ne!(sentence, Color::Yellow);
        app.refs.as_mut().unwrap().select_by(1);
        let (label, value, sentence) = colours(&mut app, "no", "+7 commits");
        assert_eq!(
            (label, value, sentence),
            (muted, Color::Yellow, Color::Yellow),
            "not merged: yellow, the explanation too"
        );
        app.refs.as_mut().unwrap().select_by(1);
        let (_, value, sentence) = colours(&mut app, "yes", "every commit");
        assert_eq!(value, Color::Green);
        assert_ne!(sentence, Color::Yellow, "merged: plain");
    }

    /// A short hash of any length keeps a blank before the date: git
    /// gives 8 and more characters in a bigger repository.
    #[test]
    fn commits_pane_keeps_a_blank_between_hash_and_date() {
        for hash in ["7c1d2aa", "7c1d2aa9", "7c1d2aa9f04"] {
            let mut app = app_with_refs("hash-width");
            app.refs.as_mut().unwrap().preview[0].short_hash = hash.into();
            let screen = draw(&mut app, 160);
            assert!(
                screen.contains(&format!("+ {hash} 2026-11-25 23:29 ")),
                "{hash}:\n{screen}"
            );
        }
    }

    /// Narrow panes drop columns from the right; name, date and merged stay.
    #[test]
    fn columns_drop_as_the_pane_narrows() {
        let mut app = app_with_refs("narrow");
        let wide = draw(&mut app, 200);
        assert!(
            wide.contains("Author") && wide.contains("Upstream") && wide.contains("Last commit")
        );
        let medium = draw(&mut app, 120);
        assert!(medium.contains("Author") && !medium.contains("Last commit"));
        // Below 100 columns the list has the whole width.
        let narrow = draw(&mut app, 50);
        assert!(!narrow.contains("Author"), "{narrow}");
        for part in ["Name", "Updated", "Merged", "main", "2026-11-25 23:29"] {
            assert!(narrow.contains(part), "{part:?} missing in\n{narrow}");
        }
    }

    /// The side column: commits with a cursor and, under them, the changes
    /// of the commit under it; gone with v and on a narrow terminal.
    #[test]
    fn commits_and_changes_beside_the_list() {
        let mut app = app_with_refs("side");
        let refs = app.refs.as_mut().unwrap();
        refs.select_by(1);
        refs.side.changes = [
            "commit 7c1d2aa  Ned",
            "diff --git a/src/x.rs b/src/x.rs",
            "+added line",
            "diff --git a/y.rs b/y.rs",
            "-gone line",
        ]
        .map(String::from)
        .to_vec();
        refs.side.files.set(&refs.side.changes);
        refs.side.changes_for = Some("7c1d2aa".into());
        let wide = draw(&mut app, 160);
        for part in ["+ 7c1d2aa", " Changes [", "+added line", " Files [2] ", "All files", "M y.rs +0 -1"] {
            assert!(wide.contains(part), "{part:?} missing in\n{wide}");
        }
        // A file picked: only its part, and the title names it.
        let refs = app.refs.as_mut().unwrap();
        refs.side.focus = super::RefsFocus::Files;
        refs.move_file_by(2);
        let one = draw(&mut app, 160);
        assert!(one.contains("Changes \u{b7} y.rs [") && one.contains("-gone line"), "{one}");
        assert!(!one.contains("+added line"), "{one}");
        // Another commit under the cursor than the one read: not its text,
        // and not "0 files".
        app.refs.as_mut().unwrap().side.changes_for = Some("0000000".into());
        let reading = draw(&mut app, 160);
        assert!(reading.contains("Reading") && !reading.contains("-gone line"));
        assert!(reading.contains(" Files [...] ") && reading.contains("Loading..."), "{reading}");
        // Too narrow for both: the list keeps the width.
        let narrow = draw(&mut app, 99);
        assert!(!narrow.contains(" Changes ["), "{narrow}");
        // v hides both panes.
        app.refs.as_mut().unwrap().show_side(false);
        let hidden = draw(&mut app, 160);
        assert!(!hidden.contains(" Changes [") && !hidden.contains("+ 7c1d2aa"));
    }

    /// Tags and remote branches have their own title, columns and details;
    /// a filter narrows the list and says so, also when nothing matches.
    #[test]
    fn tags_remote_and_filter_views() {
        let mut app = app_with_refs("groups");
        app.refs.as_mut().unwrap().set_group(RefGroup::Tag);
        let tags = draw(&mut app, 160);
        for part in [
            "Tags (2)",
            "annot",
            "light",
            "Tagger/Author",
            "annotated tag",
        ] {
            assert!(tags.contains(part), "{part:?} missing in\n{tags}");
        }
        app.refs.as_mut().unwrap().set_group(RefGroup::Remote);
        let remote = draw(&mut app, 160);
        assert!(remote.contains("Remote branches (1)"), "{remote}");
        assert!(
            remote.contains("local branch: feature/search"),
            "the local branch tracking it\n{remote}"
        );

        let refs = app.refs.as_mut().unwrap();
        refs.set_group(RefGroup::Local);
        refs.filter = "rel".into();
        refs.filter_input = true;
        refs.rebuild_rows();
        let filtered = draw(&mut app, 160);
        assert!(filtered.contains("Local branches (1 of 3)"), "{filtered}");
        assert!(filtered.contains("filter: rel") && filtered.contains("Filter: rel"));
        assert!(
            !filtered.contains("feature/search   "),
            "filtered out\n{filtered}"
        );

        let refs = app.refs.as_mut().unwrap();
        refs.filter = "zzz".into();
        refs.rebuild_rows();
        assert!(draw(&mut app, 160).contains("Nothing matches the filter"));
    }

    /// A click lands on the row it is on: border and header are not rows.
    #[test]
    fn click_rows_skip_border_and_header() {
        use crate::app::layout::refs_row_at;
        let rect = ratatui::layout::Rect::new(0, 1, 60, 10);
        assert_eq!(refs_row_at(rect, 1), None, "border");
        assert_eq!(refs_row_at(rect, 2), None, "header");
        assert_eq!(refs_row_at(rect, 3), Some(0));
        assert_eq!(refs_row_at(rect, 9), Some(6));
        assert_eq!(refs_row_at(rect, 10), None, "bottom border");
    }
}
