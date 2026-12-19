//! Commit list screen (view 1): the list with its graph, the Info / Files /
//! Diff panes beside it when the diff is shown, and the mode titles of
//! squash and move.

use super::details::{render_details, render_status};
use super::diff::scroll_label;
use super::files_column::file_status_color;
use crate::app::{App, CommitListFocus, CommitListView, SquashState, VisibleRow};
use crate::git;
use crate::ui::helpers::{fit_path, truncate};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph},
};

/// Spans for one commit row — the hot path of the list, extracted pure-ish
/// (reads App, writes nothing) so colors/highlights are testable without a
/// TestBackend.
///
/// `row_idx` is the row in `app.visible`, `idx` the commit in `app.commits`.
/// `prefix_override` and `depth` come from the row (`VisibleRow::Commit`).
/// `message_width` is the room for ref labels and subject together.
/// `file_statuses` holds the A/M/D/R letter of the rows a file search
/// matched; `file_letters_active` reserves that column on every row.
#[allow(clippy::too_many_arguments)]
pub(crate) fn commit_row_spans(
    app: &App,
    row_idx: usize,
    idx: usize,
    prefix_override: Option<&(String, Vec<u8>)>,
    depth: usize,
    row_count_width: usize,
    message_width: usize,
    file_statuses: &std::collections::HashMap<usize, char>,
    file_letters_active: bool,
    squash_ref: Option<&SquashState>,
) -> Vec<Span<'static>> {
    // Graph, HEAD mark and ref labels belong to the row; the commit
    // text follows the move-mode preview (same commit when not moving).
    let row_commit = &app.commits[idx];
    let c = &app.commits[app.display_idx(idx)];
    let (prefix, prefix_lanes): (&str, &[u8]) = match prefix_override {
        Some((p, l)) => (p.as_str(), l.as_slice()),
        None => (
            row_commit.graph_prefix.as_str(),
            row_commit.graph_prefix_lanes.as_slice(),
        ),
    };
    let is_collapsed = app.collapsed_merges.contains(&row_commit.hash);
    // Search hit: gitk-style bold row, cyan index (matches are
    // sorted commit indices, so this is a binary search per row).
    let is_search_match =
        !app.search.matches.is_empty() && app.search.matches.binary_search(&idx).is_ok();
    let mut spans: Vec<Span<'static>> = Vec::new();

    // Squash mode: the commit dot of the kept commit becomes a `B`, the
    // dot of the ones folded into it an `S`, each on its colour. Nothing
    // is added to the row, so the list does not move when the mode starts.
    let squash_mark = squash_ref.and_then(|sq| {
        if idx == sq.base_idx {
            Some(('B', Color::Yellow))
        } else if sq.squash_set.contains(&idx) {
            Some(('S', Color::Magenta))
        } else {
            None
        }
    });
    // Marked to compare: in front of the number, in the blanks of its
    // column (`mark_room` sees to them).
    let marked = app.compare_mark.as_ref().is_some_and(|mark| mark.rev.as_deref() == Some(&row_commit.hash));
    let mut number = format!("{:>width$} ", app.row_number(row_idx), width = row_count_width);
    if marked && number.starts_with(' ') {
        let sign = crate::ui::helpers::display_glyph(crate::ui::helpers::MARKED);
        spans.push(crate::ui::helpers::sign_cell(sign, Color::Magenta));
        number.remove(0);
    }
    spans.push(Span::styled(
        number,
        if let Some((_, color)) = squash_mark {
            Style::default().fg(color).add_modifier(Modifier::BOLD)
        } else if is_search_match {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(crate::ui::helpers::MUTED)
        },
    ));

    // File-search status prefix (A/M/D/R) right after the row
    // number; unmatched rows get padding so columns stay aligned.
    if file_letters_active {
        match file_statuses.get(&idx) {
            Some(&status) => spans.push(Span::styled(
                format!("{status} "),
                Style::default()
                    .fg(file_status_color(status))
                    .add_modifier(Modifier::BOLD),
            )),
            None => spans.push(Span::raw("  ")),
        }
    }

    if app.commit_list_view != CommitListView::Simple {
        // Nested rows indent by their depth; the first row of a
        // deeper group gets a connector curving out of its parent.
        if depth > 0 {
            let prev_depth = row_idx
                .checked_sub(1)
                .and_then(|r| app.visible.get(r))
                .map(row_depth)
                .unwrap_or(0);
            let color = prefix_lanes
                .first()
                .map(|&lane| lane_color(lane))
                .unwrap_or(crate::ui::helpers::MUTED);
            let mut indent = "  ".repeat(depth);
            if depth > prev_depth {
                indent.truncate(indent.len() - 2);
                indent.push('\u{2570}');
                indent.push(' ');
            }
            spans.push(Span::styled(indent, Style::default().fg(color)));
        }
        let is_head = app.head_hash.as_deref() == Some(row_commit.hash.as_str());
        let mut graph_spans = build_graph_spans(prefix, prefix_lanes, is_collapsed, is_head);
        // The node is the one `*` / `M` of the prefix: its span, in place.
        if let Some((letter, color)) = squash_mark
            && let Some(node) = graph_node_span(prefix)
            && let Some(span) = graph_spans.get_mut(node)
        {
            *span = Span::styled(
                letter.to_string(),
                Style::default()
                    .fg(Color::Black)
                    .bg(color)
                    .add_modifier(Modifier::BOLD),
            );
        }
        if !graph_spans.is_empty() {
            spans.extend(graph_spans);
            spans.push(Span::raw(" "));
        }
    }

    // Matched rows keep their normal colors; only the parts the
    // search actually hit are marked (red on yellow hash, yellow
    // elsewhere).
    let terms = if is_search_match {
        app.search.executed_terms.as_ref()
    } else {
        None
    };
    let hash_text = c.short_hash().to_string();
    if let Some(t) = terms {
        spans.extend(crate::ui::helpers::highlight_spans(
            &hash_text,
            Style::default().fg(Color::Yellow),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            &crate::app::features::search::match_ranges(&hash_text, &t.for_hash()),
        ));
        spans.push(Span::raw(" "));
    } else {
        spans.push(Span::styled(
            format!("{hash_text} "),
            Style::default().fg(Color::Yellow),
        ));
    }
    spans.push(Span::styled(
        format!("{} ", c.date_display_text()),
        Style::default().fg(Color::Cyan),
    ));
    let author_text = format!("{:<16}", truncate(&c.author_name, 16));
    if let Some(t) = terms {
        spans.extend(crate::ui::helpers::highlight_spans(
            &author_text,
            Style::default().fg(Color::Green),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            &crate::app::features::search::match_ranges(&author_text, &t.for_author()),
        ));
        spans.push(Span::raw(" "));
    } else {
        spans.push(Span::styled(
            format!("{author_text} "),
            Style::default().fg(Color::Green),
        ));
    }

    // Branch and tag labels sit in front of the subject and take their
    // width from it.
    let mut label_width = 0usize;
    if let Some(labels) = app.ref_labels.get(&row_commit.hash) {
        for label in labels {
            let span = ref_label_span(label);
            label_width += span.content.chars().count() + 1;
            spans.push(span);
            spans.push(Span::raw(" "));
        }
    }
    let avail = message_width.saturating_sub(label_width);
    if let Some(t) = terms {
        // Cut the subject around the hit, so the match is never the part
        // that is truncated away; then mark it in what is left.
        let full_ranges = crate::app::features::search::match_ranges(&c.message, &t.for_message());
        let message_text =
            crate::ui::helpers::truncate_keeping_match(&c.message, avail, &full_ranges);
        spans.extend(crate::ui::helpers::highlight_spans(
            &message_text,
            Style::default(),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            &crate::app::features::search::match_ranges(&message_text, &t.for_message()),
        ));
    } else {
        spans.push(Span::raw(truncate(&c.message, avail)));
    }

    // Squash mode says it again in words after the subject.
    if let Some(sq) = squash_ref {
        if idx == sq.base_idx {
            spans.push(Span::styled(
                "  [BASE]",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ));
        } else if sq.squash_set.contains(&idx) {
            spans.push(Span::styled(
                "  [S]",
                Style::default()
                    .fg(Color::Magenta)
                    .add_modifier(Modifier::BOLD),
            ));
        }
    }

    // Move mode: the row the moved commit is at right now.
    if app
        .move_state
        .as_ref()
        .is_some_and(|m| m.chain[m.pos] == idx)
    {
        spans.push(Span::styled(
            "  [MOVE]",
            Style::default()
                .fg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
        ));
    }

    spans
}

/// Left panel: the commit list — viewport, rows (commit_row_spans),
/// breadcrumb title, focus border. Stores the first row shown in
/// `app.list_state`, where mouse hit-testing reads it.
fn render_commit_list_panel(frame: &mut Frame, app: &mut App, rect: Rect) {
    // The number column is never narrower than this, so the list does not
    // jump when the count of a history that is still loading comes in.
    const UNCOUNTED_INDEX_WIDTH: usize = 7;
    // `◆ ` goes in front of a number: a long one gives it room, which only
    // a history of 100 000 commits and more needs.
    let mark_room = if app.compare_mark.as_ref().is_some_and(|mark| !mark.is_ref) { 2 } else { 0 };
    let row_count_width = app
        .history_total_count
        .unwrap_or(app.visible.len())
        .to_string()
        .len()
        .saturating_add(mark_room)
        .max(UNCOUNTED_INDEX_WIDTH);
    let viewport_height = rect.height.saturating_sub(2) as usize;
    let (start, end, selected_local) = commit_viewport(
        app.list_state.selected(),
        app.list_state.offset(),
        app.visible.len(),
        viewport_height,
    );
    // Graph prefixes are computed on demand, before the rows are read.
    app.ensure_graph_prefixes_for_visible_range(start, end);
    *app.list_state.offset_mut() = start;
    let graph_width = graph_render_width(app, start, end);
    let message_width = commit_message_width(rect.width, row_count_width, graph_width);
    // A/M/D/R letters for matched rows of a file search: computed against
    // &mut app BEFORE the immutable row borrow below, viewport rows only,
    // cached by hash inside search_file_status.
    let file_statuses: std::collections::HashMap<usize, char> =
        if app.search.active_file_patterns.is_empty() {
            std::collections::HashMap::new()
        } else {
            let match_indices: Vec<usize> = (start..end.min(app.visible.len()))
                .filter_map(|row| match app.visible.get(row) {
                    Some(VisibleRow::Commit { idx, .. }) => Some(*idx),
                    _ => None,
                })
                .filter(|idx| app.search.matches.binary_search(idx).is_ok())
                .collect();
            match_indices
                .into_iter()
                .filter_map(|idx| app.search_file_status(idx).map(|status| (idx, status)))
                .collect()
        };
    let file_letters_active = !app.search.active_file_patterns.is_empty();
    let message_width = message_width.saturating_sub(if file_letters_active { 2 } else { 0 });
    let squash_ref: Option<&SquashState> = app.squash.as_ref();

    let items: Vec<ListItem<'static>> = app
        .visible
        .iter()
        .enumerate()
        .skip(start)
        .take(end.saturating_sub(start))
        .map(|(row_idx, row)| match row {
            VisibleRow::Commit { idx, prefix_override, depth } => {
                ListItem::new(Line::from(commit_row_spans(
                    app,
                    row_idx,
                    *idx,
                    prefix_override.as_ref(),
                    *depth,
                    row_count_width,
                    message_width,
                    &file_statuses,
                    file_letters_active,
                    squash_ref,
                )))
            }
            VisibleRow::CollapsedBranch { count, .. } => ListItem::new(Line::from(
                Span::styled(
                    format!(
                        "   \u{00B7}\u{00B7}\u{00B7}  [{count} commit{} hidden \u{2014} Space to expand]",
                        if *count == 1 { "" } else { "s" }
                    ),
                    Style::default()
                        .fg(crate::ui::helpers::MUTED)
                        .add_modifier(Modifier::ITALIC),
                ),
            )),
            VisibleRow::WorkingTree => ListItem::new(Line::from(vec![
                Span::styled(
                    format!("{:>width$} ", 0, width = row_count_width),
                    Style::default().fg(crate::ui::helpers::MUTED),
                ),
                Span::styled(
                    format!("\u{25CF} {}", app.working_tree.title()),
                    Style::default()
                        .fg(Color::LightMagenta)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "  Enter: staging",
                    Style::default().fg(crate::ui::helpers::MUTED),
                ),
            ])),
            VisibleRow::DrillHeader {
                idx,
                prefix_override,
            } => {
                let c = &app.commits[*idx];
                let (prefix, prefix_lanes): (&str, &[u8]) = match prefix_override {
                    Some((p, l)) => (p.as_str(), l.as_slice()),
                    None => (c.graph_prefix.as_str(), c.graph_prefix_lanes.as_slice()),
                };
                let mut spans: Vec<Span<'static>> = vec![Span::styled(
                    format!("{:>width$} ", app.row_number(row_idx), width = row_count_width),
                    Style::default().fg(crate::ui::helpers::MUTED),
                )];
                if app.commit_list_view != CommitListView::Simple {
                    let graph_spans = build_graph_spans(prefix, prefix_lanes, false, false);
                    if !graph_spans.is_empty() {
                        spans.extend(graph_spans);
                        spans.push(Span::raw(" "));
                    }
                }
                spans.extend([
                    Span::styled(
                        format!("{} ", c.short_hash()),
                        Style::default().fg(Color::Yellow),
                    ),
                    Span::styled(
                        format!("{} ", c.date_display_text()),
                        Style::default().fg(Color::Cyan),
                    ),
                    Span::styled(
                        format!("{:<16} ", truncate(&c.author_name, 16)),
                        Style::default().fg(Color::Green),
                    ),
                    Span::raw(truncate(&c.message, message_width)),
                ]);
                ListItem::new(Line::from(spans))
            }
        })
        .collect();

    // Breadcrumb while drilled into collapsed branches: Commits ▸ ab12cd34 (12) ▸ …
    // Geometry comes from app.breadcrumb() so the "…" pagers and hash
    // segments are clickable — mouse hit-testing reads the SAME layout.
    let list_title = if app.drill_stack.is_empty() {
        format!(" Commits {}", app.list_title_suffix())
    } else {
        format!(
            "{}{}",
            app.breadcrumb(rect.width).text,
            app.list_title_suffix()
        )
    };
    let list_block = Block::default()
        .title(list_title)
        .borders(Borders::ALL)
        .border_style(if app.commit_list_focus == CommitListFocus::List {
            Style::default().fg(Color::Yellow)
        } else {
            Style::default().fg(crate::ui::helpers::MUTED)
        });
    // The `:` bar of the list; the one of a diff pane is drawn there.
    let list_block = match app.diff_look.go.as_ref().filter(|bar| !bar.in_diff) {
        Some(bar) => crate::ui::helpers::go_bar(list_block, bar, usize::from(rect.width)),
        None => list_block,
    };
    let list = List::new(items)
        .block(list_block)
        .highlight_style(
            Style::default()
                .add_modifier(Modifier::REVERSED)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");

    // Only the rows of the viewport were built, so the widget gets a state
    // of its own: offset 0 and the selection counted from the first row shown.
    let mut render_state = ratatui::widgets::ListState::default().with_selected(selected_local);
    *render_state.offset_mut() = 0;
    frame.render_stateful_widget(list, rect, &mut render_state);
}

/// Right panels (only with the details view open): Commit Info + Diff,
/// borrowing the cached diff rather than cloning it — those vectors can hold
/// tens of thousands of lines and this runs on every frame.
fn render_diff_panels(
    frame: &mut Frame,
    app: &mut App,
    area: Rect,
    selected: Option<&crate::git::CommitInfo>,
    stats: Option<&crate::git::CommitStats>,
) {
    app.refresh_diff_look();
    // Before anything is measured: the column takes room.
    app.diff_look.mark = app.line_mark_column();
    // Geometry comes from app::layout so mouse hit-testing always agrees.
    if let Some((info_rect, patch_rect)) =
        crate::app::layout::commit_diff_regions_in(area, app.show_commit_diff, app.splits)
    {
        let diff_sections = [info_rect, patch_rect];
        let files_rect =
            crate::app::layout::commit_files_region_in(area, app.show_commit_diff, app.splits);
        // Borrow the cached diff rather than cloning it: these vectors can hold
        // tens of thousands of lines and this runs on every frame.
        // The working tree row has no commit; its patch sits in the same
        // caches under its own key.
        let on_working_tree = app.working_tree_selected();
        let diff_key = app.selected_diff_key().map(str::to_string);
        let placeholder = match diff_key {
            Some(_) => vec!["Loading commit data...".to_string()],
            None => vec!["No commit selected".to_string()],
        };
        // One file picked in the Files column: only its part of the diff.
        let only_file = app.diff_file_only();
        let scrolled_into = app.scrolled_into_diff_file();
        let files_row = app.files_row();
        let shown = app.shown_diff_range();
        let diff_lines: &[String] = diff_key
            .as_ref()
            .and_then(|key| app.commit_diff_cache.get(key))
            .zip(shown)
            .map(|(lines, range)| &lines[range])
            .unwrap_or(&placeholder);
        let no_files = Vec::new();
        let diff_files = diff_key
            .as_ref()
            .and_then(|key| app.commit_diff_file_cache.get(key))
            .unwrap_or(&no_files);
        // Search terms, only when the selected commit is one of the matches.
        let info_terms = app
            .selected_commit_index()
            .filter(|idx| app.search.matches.binary_search(idx).is_ok())
            .and(app.search.executed_terms.as_ref());
        let info_lines = if on_working_tree {
            working_tree_info_lines(&app.working_tree, diff_files)
        } else {
            render_commit_info_lines(selected, stats, info_terms)
        };
        // Every key and wheel step only adds to the scroll positions; the
        // end of each pane is known here, so this is where they stop: last
        // line on the last row.
        let last_scroll = |lines: usize, pane: Rect| {
            lines.saturating_sub(usize::from(pane.height.saturating_sub(2)).max(1))
        };
        app.commit_diff_info_scroll = app
            .commit_diff_info_scroll
            .min(last_scroll(info_lines.len(), diff_sections[0]));
        // Not while the diff is still loading: the placeholder is one line
        // and would throw away a position the loaded diff can hold.
        if diff_key
            .as_ref()
            .is_some_and(|key| app.commit_diff_cache.contains_key(key))
        {
            let mut last = super::diff::last_scroll(diff_lines, diff_sections[1], &app.diff_look);
            // Files column on "All files": the file whose lines are at the
            // top is the one highlighted, so the last file must be able to
            // get there, with empty rows under it when it is short.
            if files_rect.is_some() && only_file.is_none() && diff_files.len() > 1 {
                let last_file = diff_files.last().map_or(0, |file| file.diff_line);
                last = last.max(last_file.min(diff_lines.len().saturating_sub(1)));
            }
            app.commit_diff_scroll = app.commit_diff_scroll.min(last);
        }
        // ── Info pane ────────────────────────────────────────────────────
        let info_meta = scroll_label(
            app.commit_diff_info_scroll,
            info_lines.len(),
            diff_sections[0].height,
        );
        let info_para = Paragraph::new(info_lines)
            .block(
                Block::default()
                    .title(format!(
                        " {} [{info_meta}] ",
                        if on_working_tree {
                            "Uncommitted changes"
                        } else {
                            "Commit Info"
                        }
                    ))
                    .borders(Borders::ALL)
                    .border_style(if app.commit_list_focus == CommitListFocus::DiffInfo {
                        Style::default().fg(Color::Yellow)
                    } else {
                        Style::default().fg(crate::ui::helpers::MUTED)
                    }),
            )
            .scroll((app.commit_diff_info_scroll as u16, 0));
        frame.render_widget(Clear, diff_sections[0]);
        frame.render_widget(info_para, diff_sections[0]);

        // ── Patch pane ───────────────────────────────────────────────────
        let diff_title = match (selected.as_ref(), on_working_tree) {
            (Some(commit), _) => format!(" Diff: {} ", commit.short_hash()),
            (None, true) => " Diff: uncommitted changes ".to_string(),
            (None, false) => " Diff ".to_string(),
        };
        let diff_title = match only_file.and_then(|index| diff_files.get(index)) {
            Some(file) => format!("{diff_title}\u{b7} {} ", fit_path(&file.path, 30)),
            None => diff_title,
        };
        let diff_meta = super::diff::diff_label(
            diff_lines,
            app.commit_diff_scroll,
            diff_sections[1],
            &app.diff_look,
        );
        let diff_block = Block::default()
            .title(format!("{diff_title} [{diff_meta}] "))
            .borders(Borders::ALL)
            .border_style(if app.commit_list_focus == CommitListFocus::Diff {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default().fg(crate::ui::helpers::MUTED)
            });
        super::diff::render_diff_pane(
            frame,
            diff_sections[1],
            diff_block,
            diff_lines,
            app.commit_diff_scroll,
            &mut app.diff_look,
        );
        // ── Files column ─────────────────────────────────────────────────
        if let Some(files_rect) = files_rect {
            let loading = diff_key
                .as_ref()
                .is_some_and(|key| !app.commit_diff_cache.contains_key(key));
            super::files_column::render_files_column(
                frame,
                files_rect,
                super::files_column::FilesColumn {
                    files: diff_files,
                    row: files_row,
                    scrolled_into,
                    focused: app.commit_list_focus == CommitListFocus::Files,
                    loading,
                    working_tree: on_working_tree.then_some(&app.working_tree),
                    terms: info_terms,
                    found: &app.diff_look.find.per_file(diff_files, only_file),
                    file_find: &app.diff_look.file_find,
                },
                &mut app.diff_files_state,
            );
        }
    }
}

/// The whole commit list screen: title row (or the mode title of move /
/// squash), the list, the diff panes when shown, Details and the status row.
pub fn render_normal(frame: &mut Frame, app: &mut App, area: Rect, squash_active: bool) {
    // Geometry comes from app::layout so mouse hit-testing always agrees.
    let chunks = crate::app::layout::main_chunks(area, app.splits.details_height);
    let (list_rect, _) =
        crate::app::layout::commit_list_regions_in(area, app.show_commit_diff, app.splits);

    if app.move_state.is_some() {
        render_mode_title(
            frame,
            chunks[0],
            "MOVE MODE  \u{2502}  j/k \u{2191}\u{2193}: move commit  \u{2502}  v: diff  \u{2502}  Enter: apply (rewrites history)  \u{2502}  Esc: cancel",
        );
    } else if squash_active {
        render_squash_title(frame, chunks[0]);
    } else {
        frame.render_widget(
            Paragraph::new(crate::ui::helpers::view_title(
                &app.title_layout(chunks[0].width),
                1,
            )),
            chunks[0],
        );
    }

    render_commit_list_panel(frame, app, list_rect);

    let selected = app.selected_commit().cloned();
    let stats = selected
        .as_ref()
        .and_then(|c| app.stats_cache.get(&c.hash))
        .cloned();
    render_diff_panels(frame, app, area, selected.as_ref(), stats.as_ref());

    // Row 0 is not a commit: its Details pane lists the changed files.
    if app.working_tree_selected() {
        crate::ui::screens::details::render_working_tree_details(
            frame,
            &app.working_tree,
            app.commit_list_focus == crate::app::CommitListFocus::Details,
            chunks[2],
        );
        render_status(frame, app, chunks[3]);
        return;
    }
    // "Merged:" line of the Details pane: the mainline merge that brought
    // the selected commit in, if any.
    let merged_via = app
        .selected_commit_index()
        .and_then(|idx| app.merge_point_of(idx))
        .map(|merge_idx| {
            let c = &app.commits[merge_idx];
            format!("{} {}", c.short_hash(), truncate(&c.message, 70))
        });
    let details_terms = app
        .selected_commit_index()
        .filter(|idx| app.search.matches.binary_search(idx).is_ok())
        .and(app.search.executed_terms.as_ref());
    render_details(
        frame,
        selected.as_ref(),
        stats.as_ref(),
        merged_via.as_deref(),
        details_terms,
        chunks[2],
    );
    render_status(frame, app, chunks[3]);
}

/// Info pane for the "Uncommitted changes" row; the Files column lists the
/// files.
fn working_tree_info_lines(
    working_tree: &crate::app::features::working_tree::WorkingTreeState,
    files: &[crate::app::CommitDiffFile],
) -> Vec<Line<'static>> {
    let label = |text: &'static str| Span::styled(text, Style::default().fg(Color::Yellow));
    let (staged, unstaged, untracked) = working_tree.counts();
    let additions: usize = files.iter().map(|f| f.additions).sum();
    let deletions: usize = files.iter().map(|f| f.deletions).sum();
    // The lines of the files in a folded folder are not in the patch
    // (they are not read): said, so the sum is not taken for all of it.
    let folded: usize = (working_tree.folded.as_ref()).map_or(0, |folded| folded.files_in.values().sum());
    let not_counted = match folded {
        0 => String::new(),
        1 => "   without 1 file in an untracked folder".into(),
        files => format!("   without {files} files in untracked folders"),
    };
    vec![
        Line::from(Span::styled(
            "Uncommitted changes (not a commit yet)",
            Style::default()
                .fg(Color::LightMagenta)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(vec![
            label("Files: "),
            Span::raw(format!(
                "{staged} staged, {unstaged} unstaged, {untracked} untracked"
            )),
        ]),
        Line::from(vec![
            label("Changes: "),
            Span::styled(format!("+{additions}"), Style::default().fg(Color::Green)),
            Span::raw(" "),
            Span::styled(format!("-{deletions}"), Style::default().fg(Color::Red)),
            Span::styled(not_counted, Style::default().fg(crate::ui::helpers::MUTED)),
        ]),
    ]
}

/// Info pane of a commit: hash, author, date, the counts and the whole
/// message, with the parts a search hit marked. Without `stats` the counts
/// are zeros; an author e-mail not read yet says "loading...".
fn render_commit_info_lines(
    commit: Option<&crate::git::CommitInfo>,
    stats: Option<&crate::git::CommitStats>,
    search_terms: Option<&crate::app::features::search::ExecutedTerms>,
) -> Vec<Line<'static>> {
    use crate::app::features::search::match_ranges;
    use crate::ui::helpers::highlight_spans;
    let Some(commit) = commit else {
        return vec![Line::from("No commit selected")];
    };
    // Search-hit marking, same convention as the Details pane.
    let hl = Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD);
    let marked = |text: &str, terms: &[&str]| -> Vec<Span<'static>> {
        match search_terms {
            Some(_) => highlight_spans(text, Style::default(), hl, &match_ranges(text, terms)),
            None => vec![Span::raw(text.to_string())],
        }
    };
    let empty_terms = crate::app::features::search::ExecutedTerms::default();
    let terms = search_terms.unwrap_or(&empty_terms);
    let email = if commit.author_email.is_empty() {
        "loading..."
    } else {
        commit.author_email.as_str()
    };
    // The subject stands in until the whole message is read.
    let full_message = commit.full_message.as_deref().unwrap_or(&commit.message);
    let message_lines: Vec<&str> = if full_message.is_empty() {
        vec!["(empty message)"]
    } else {
        full_message.lines().collect()
    };
    let mut hash_line = vec![Span::styled("Hash: ", Style::default().fg(Color::Yellow))];
    hash_line.extend(marked(&commit.hash, &terms.for_hash()));
    let mut author_line = vec![Span::styled("Author: ", Style::default().fg(Color::Yellow))];
    author_line.extend(marked(
        &format!("{} <{email}>", commit.author_name),
        &terms.for_author(),
    ));
    let mut lines = vec![
        Line::from(hash_line),
        Line::from(author_line),
        {
            let date_text = commit.date_display_text().into_owned();
            let mut date_line = vec![Span::styled("Date: ", Style::default().fg(Color::Yellow))];
            match search_terms {
                Some(t) => date_line.extend(highlight_spans(
                    &date_text,
                    Style::default(),
                    hl,
                    &t.date_ranges(&date_text),
                )),
                None => date_line.push(Span::raw(date_text)),
            }
            Line::from(date_line)
        },
    ];
    // Not read yet: said so, as in the Details pane. Zeros would read as
    // a commit that changes nothing.
    match stats {
        Some(stats) => {
            let file_count = stats.files_added + stats.files_modified + stats.files_deleted;
            lines.extend([
                Line::from(vec![
                    Span::styled("Changes: ", Style::default().fg(Color::Yellow)),
                    Span::styled(
                        format!("+{}", stats.lines_inserted),
                        Style::default().fg(Color::Green),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        format!("-{}", stats.lines_deleted),
                        Style::default().fg(Color::Red),
                    ),
                    Span::raw(format!(" ({file_count} files)")),
                ]),
                Line::from(vec![
                    Span::styled("Files: ", Style::default().fg(Color::Yellow)),
                    Span::styled(
                        format!("+{}", stats.files_added),
                        Style::default().fg(Color::Green),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        format!("~{}", stats.files_modified),
                        Style::default().fg(Color::Cyan),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        format!("-{}", stats.files_deleted),
                        Style::default().fg(Color::Red),
                    ),
                ]),
            ]);
        }
        None => lines.extend(["Changes: loading...", "Files: loading..."].map(|text| {
            Line::from(Span::styled(text, Style::default().fg(crate::ui::helpers::MUTED)))
        })),
    }
    lines.extend([
        Line::from(""),
        Line::from(Span::styled("Message:", Style::default().fg(Color::Yellow))),
    ]);
    lines.extend(
        message_lines
            .into_iter()
            .map(|line| Line::from(marked(line, &terms.for_message()))),
    );
    lines
}

/// Title row of squash mode: the marks and its keys, instead of the views.
pub fn render_squash_title(frame: &mut Frame, area: Rect) {
    render_mode_title(
        frame,
        area,
        "SQUASH  \u{2502}  B = kept  S = squash into B  \u{2502}  Space: mark S  \u{2502}  Enter: confirm  \u{2502}  v: diff  \u{2502}  Esc: cancel",
    );
}

/// Title row of a mode (squash, move): one centred line in magenta.
fn render_mode_title(frame: &mut Frame, area: Rect, text: &'static str) {
    let title = Paragraph::new(text)
        .style(
            Style::default()
                .fg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
        )
        .alignment(ratatui::layout::Alignment::Center);
    frame.render_widget(title, area);
}

/// gitk colors: green box = local branch (bold for HEAD), orange = remote, yellow = tag.
fn ref_label_span(label: &git::RefLabel) -> Span<'static> {
    // Bright/indexed backgrounds: ANSI Green/Yellow are dark in many default
    // themes and Terminal.app (pre-macOS 26) drops truecolor, so black text
    // on those backgrounds was barely readable.
    let style = match label.kind {
        git::RefKind::Branch => Style::default().bg(Color::LightGreen).fg(Color::Black),
        git::RefKind::RemoteBranch => Style::default().bg(Color::Indexed(172)).fg(Color::Black),
        git::RefKind::Tag => Style::default().bg(Color::LightYellow).fg(Color::Black),
    };
    let style = if label.is_head {
        style.add_modifier(Modifier::BOLD)
    } else {
        style
    };
    Span::styled(format!("[{}]", label.name), style)
}

/// Colour of a graph lane; lanes share eight colours, in turn.
pub fn lane_color(lane: u8) -> Color {
    match lane % 8 {
        0 => Color::White,
        1 => Color::Cyan,
        2 => Color::LightGreen,
        3 => Color::LightYellow,
        4 => Color::LightMagenta,
        5 => Color::LightRed,
        6 => Color::LightBlue,
        _ => Color::LightCyan,
    }
}

/// Columns left for ref labels and subject once the fixed columns of a row
/// are taken off; never less than 12.
fn commit_message_width(list_width: u16, row_count_width: usize, graph_width: usize) -> usize {
    let reserved = 2usize  // list highlight symbol
        + 2  // list borders
        + row_count_width
        + 1  // row index trailing space
        + graph_width
        + 1  // space after graph prefix
        + 8  // short hash + space
        + 17 // date + space
        + 17; // author column + space

    usize::from(list_width).saturating_sub(reserved).max(12)
}

/// Indent level of a row: `Commit` rows carry it, headers are the top level.
fn row_depth(row: &VisibleRow) -> usize {
    match row {
        VisibleRow::Commit { depth, .. } => *depth,
        VisibleRow::DrillHeader { .. }
        | VisibleRow::CollapsedBranch { .. }
        | VisibleRow::WorkingTree => 0,
    }
}

/// Width of the widest graph (prefix plus indent) among rows `start..end`,
/// so the columns after it line up. 0 in the simple view.
fn graph_render_width(app: &App, start: usize, end: usize) -> usize {
    if app.commit_list_view == CommitListView::Simple {
        return 0;
    }
    let row_prefix = |idx: &usize, prefix_override: &Option<(String, Vec<u8>)>| -> usize {
        match prefix_override {
            Some((p, _)) => p.chars().count(),
            None => app.commits[*idx].graph_prefix.chars().count(),
        }
    };
    app.visible[start.min(app.visible.len())..end.min(app.visible.len())]
        .iter()
        .filter_map(|row| match row {
            VisibleRow::Commit {
                idx,
                prefix_override,
                depth,
            } => Some(row_prefix(idx, prefix_override) + 2 * depth),
            VisibleRow::DrillHeader {
                idx,
                prefix_override,
            } => Some(row_prefix(idx, prefix_override)),
            VisibleRow::CollapsedBranch { .. } | VisibleRow::WorkingTree => None,
        })
        .max()
        .unwrap_or(0)
}

/// Lanes in a graph prefix: a prefix is one glyph per lane with a blank
/// between two.
fn lane_count(prefix: &str) -> usize {
    prefix.chars().count().div_ceil(2)
}

/// Map a layout glyph to what gets drawn. gitk's node is a filled circle and
/// its merge joins are curves, so `*` becomes `●` and the box corners become
/// rounded ones. Merges keep `▼`/`►`: unlike gitk, ghh can collapse a merge's
/// branch, and that marker is the only affordance for it.
fn graph_glyph(ch: char, is_collapsed: bool, is_head: bool) -> char {
    match ch {
        'M' if is_collapsed => '\u{25BA}', // ►
        'M' => '\u{25BC}',                 // ▼
        // gitk draws the commit HEAD points at as a hollow circle.
        '*' if is_head => '\u{25CB}', // ○
        '*' => '\u{25CF}',            // ●
        '┌' => '\u{256D}',            // ╭
        '┐' => '\u{256E}',            // ╮
        other => other,
    }
}

/// Index, in what `build_graph_spans` returns, of the span that draws the
/// commit itself (`*`, or `M` for a merge): lane `n` is span `2 * n`, a
/// one-space span sits between two lanes.
fn graph_node_span(prefix: &str) -> Option<usize> {
    let chars: Vec<char> = prefix.chars().collect();
    (0..lane_count(prefix))
        .find_map(|lane| matches!(chars.get(lane * 2), Some('*' | 'M')).then_some(lane * 2))
}

/// Spans of a graph prefix: one per lane in the lane's colour, a blank
/// between two. Nodes and merge joins are bold; the node of HEAD is yellow.
/// `prefix_lanes` gives the colour index per character of `prefix`; 255 (or
/// a missing entry) means no colour.
fn build_graph_spans(
    prefix: &str,
    prefix_lanes: &[u8],
    is_collapsed: bool,
    is_head: bool,
) -> Vec<Span<'static>> {
    let chars: Vec<char> = prefix.chars().collect();
    let total_lanes = lane_count(prefix);
    let mut spans: Vec<Span<'static>> = Vec::new();

    for lane in 0..total_lanes {
        let char_idx = lane * 2;
        let ch = chars.get(char_idx).copied().unwrap_or(' ');
        let lane_idx = prefix_lanes.get(char_idx).copied().unwrap_or(255u8);
        let is_node = matches!(ch, '*' | 'M');
        let display =
            crate::ui::helpers::display_glyph(graph_glyph(ch, is_collapsed, is_head && is_node));
        let style = if lane_idx == 255u8 {
            Style::default()
        } else if is_head && is_node {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            let color = lane_color(lane_idx);
            if matches!(ch, '*' | 'M' | '┌' | '┐' | '─') {
                Style::default().fg(color).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(color)
            }
        };
        spans.push(Span::styled(display.to_string(), style));
        if lane + 1 < total_lanes {
            spans.push(Span::raw(" "));
        }
    }

    spans
}

/// Which rows of the list to draw: `(start, end, selected)` with `selected`
/// counted from `start`. The viewport stays where it was (`current_offset`)
/// and moves only as far as needed to keep the selection in it. An empty
/// list gives `(0, 0, None)`; a selection past the end means the last row.
fn commit_viewport(
    selected: Option<usize>,
    current_offset: usize,
    total_items: usize,
    viewport_height: usize,
) -> (usize, usize, Option<usize>) {
    if total_items == 0 {
        return (0, 0, None);
    }

    let height = viewport_height.max(1);
    let mut start = current_offset.min(total_items.saturating_sub(1));
    let selected = selected.unwrap_or(0).min(total_items.saturating_sub(1));

    if selected < start {
        start = selected;
    } else if selected >= start.saturating_add(height) {
        start = selected.saturating_add(1).saturating_sub(height);
    }

    let end = (start + height).min(total_items);
    (start, end, Some(selected.saturating_sub(start)))
}

// ── Tests: graph glyphs ──────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::graph_glyph;

    #[test]
    fn commit_nodes_use_gitk_circles() {
        assert_eq!(graph_glyph('*', false, false), '\u{25CF}'); // ●
        assert_eq!(graph_glyph('*', false, true), '\u{25CB}'); // ○ at HEAD
    }

    #[test]
    fn merges_keep_the_collapse_marker() {
        // gitk has no collapse; ghh does, and this marker is its only affordance.
        assert_eq!(graph_glyph('M', false, false), '\u{25BC}'); // ▼ expanded
        assert_eq!(graph_glyph('M', true, false), '\u{25BA}'); // ► collapsed
        assert_eq!(graph_glyph('M', true, true), '\u{25BA}'); // HEAD does not hide it
    }

    #[test]
    fn merge_joins_are_rounded() {
        assert_eq!(graph_glyph('┌', false, false), '╭');
        assert_eq!(graph_glyph('┐', false, false), '╮');
        for unchanged in ['│', '─', '↑', '↓', ' '] {
            assert_eq!(graph_glyph(unchanged, false, false), unchanged);
        }
    }
}

// ── Tests: pure helpers ──────────────────────────────────────────────────────

#[cfg(test)]
mod pure_tests {
    use super::*;

    #[test]
    fn viewport_keeps_its_place_while_the_selection_is_in_it() {
        // 100 rows, 10 shown from row 20: any selection in 20..30 stays put.
        assert_eq!(commit_viewport(Some(20), 20, 100, 10), (20, 30, Some(0)));
        assert_eq!(commit_viewport(Some(29), 20, 100, 10), (20, 30, Some(9)));
    }

    #[test]
    fn viewport_follows_a_selection_that_leaves_it() {
        // Above: the selection becomes the first row shown.
        assert_eq!(commit_viewport(Some(19), 20, 100, 10), (19, 29, Some(0)));
        assert_eq!(commit_viewport(Some(0), 20, 100, 10), (0, 10, Some(0)));
        // Below: it becomes the last row shown.
        assert_eq!(commit_viewport(Some(30), 20, 100, 10), (21, 31, Some(9)));
        assert_eq!(commit_viewport(Some(99), 20, 100, 10), (90, 100, Some(9)));
    }

    /// No rows, no selection, a list shorter than the pane, an offset and a
    /// selection left over from a longer list, a pane of no height.
    #[test]
    fn viewport_copes_with_short_lists_and_stale_positions() {
        assert_eq!(commit_viewport(Some(3), 0, 0, 10), (0, 0, None), "no rows");
        assert_eq!(commit_viewport(None, 0, 5, 10), (0, 5, Some(0)), "nothing selected");
        assert_eq!(commit_viewport(Some(2), 0, 5, 10), (0, 5, Some(2)), "all rows fit");
        // The list got shorter under an old offset and an old selection.
        assert_eq!(commit_viewport(Some(50), 40, 5, 10), (4, 5, Some(0)));
        // A pane without a row inside still shows the selected row.
        assert_eq!(commit_viewport(Some(7), 0, 20, 0), (7, 8, Some(0)));
    }

    /// The subject gets what the fixed columns leave, and twelve columns
    /// at least.
    #[test]
    fn subject_width_is_what_the_other_columns_leave() {
        // 2 cursor + 2 borders + 7 number + 1 + 0 graph + 1 + 8 hash + 17 date + 17 author.
        assert_eq!(commit_message_width(100, 7, 0), 45);
        assert_eq!(commit_message_width(100, 7, 4), 41, "a wider graph takes from it");
        assert_eq!(commit_message_width(100, 9, 0), 43, "so do longer row numbers");
        assert_eq!(commit_message_width(40, 7, 0), 12);
        assert_eq!(commit_message_width(0, 7, 0), 12);
    }

    /// Two characters a lane: the lane's glyph and a blank.
    #[test]
    fn graph_prefix_has_two_columns_a_lane() {
        assert_eq!(lane_count(""), 0);
        assert_eq!(lane_count("*"), 1);
        assert_eq!(lane_count("│ *"), 2);
        assert_eq!(lane_count("│ │ M ┐"), 4);
    }

    /// The commit's own node is found in its lane, wherever that is.
    #[test]
    fn node_of_the_commit_is_found_in_the_graph_prefix() {
        assert_eq!(graph_node_span("*"), Some(0));
        assert_eq!(graph_node_span("│ *"), Some(2));
        assert_eq!(graph_node_span("│ │ M ┐"), Some(4));
        assert_eq!(graph_node_span("│ │"), None, "a row with lanes only");
        assert_eq!(graph_node_span(""), None);
    }

    /// Glyphs are mapped for display; nodes and joins are bold, plain lanes
    /// and the gaps between lanes are not.
    #[test]
    fn graph_spans_draw_each_lane_in_its_colour() {
        let spans = build_graph_spans("│ * ┐", &[1, 255, 2, 255, 3], false, false);
        let text: Vec<&str> = spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(text, ["│", " ", "●", " ", "╮"]);
        assert_eq!(spans[0].style.fg, Some(lane_color(1)));
        assert!(!spans[0].style.add_modifier.contains(Modifier::BOLD), "a plain lane");
        assert_eq!(spans[2].style.fg, Some(lane_color(2)));
        assert!(spans[2].style.add_modifier.contains(Modifier::BOLD), "the node");
        assert!(spans[4].style.add_modifier.contains(Modifier::BOLD), "a join");
        assert_eq!(spans[1].style, Style::default(), "the gap between two lanes");
        assert!(build_graph_spans("", &[], false, false).is_empty());
    }

    /// The commit HEAD is on: a hollow node, yellow, whatever its lane.
    #[test]
    fn head_node_is_hollow_and_yellow() {
        let spans = build_graph_spans("│ *", &[1, 255, 2], false, true);
        assert_eq!(spans[2].content, "○");
        assert_eq!(spans[2].style.fg, Some(Color::Yellow));
        assert_eq!(spans[0].content, "│");
        assert_eq!(spans[0].style.fg, Some(lane_color(1)), "the other lanes as ever");
        // A collapsed merge keeps its marker also at HEAD.
        let spans = build_graph_spans("M", &[0], true, true);
        assert_eq!(spans[0].content, "►");
        assert_eq!(spans[0].style.fg, Some(Color::Yellow));
    }

    /// A lane without a colour index (255) is drawn plain.
    #[test]
    fn lane_without_a_colour_is_plain() {
        let spans = build_graph_spans("*", &[], false, false);
        assert_eq!(spans[0].content, "●");
        assert_eq!(spans[0].style, Style::default());
    }

    #[test]
    fn lane_colours_repeat_after_eight() {
        let colours: Vec<Color> = (0..8).map(lane_color).collect();
        let unique: std::collections::HashSet<String> =
            colours.iter().map(|colour| format!("{colour:?}")).collect();
        assert_eq!(unique.len(), 8, "eight lanes, eight colours");
        for lane in 0..8u8 {
            assert_eq!(lane_color(lane + 8), lane_color(lane));
            assert_eq!(lane_color(lane + 16), lane_color(lane));
        }
    }

    /// Branch green, remote branch orange, tag yellow; the checked-out
    /// branch bold.
    #[test]
    fn ref_labels_are_coloured_by_kind() {
        let label = |kind, is_head| {
            ref_label_span(&git::RefLabel {
                name: "name".into(),
                kind,
                is_head,
            })
        };
        let branch = label(git::RefKind::Branch, false);
        assert_eq!(branch.content, "[name]");
        assert_eq!(branch.style.bg, Some(Color::LightGreen));
        assert_eq!(branch.style.fg, Some(Color::Black));
        assert!(!branch.style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(
            label(git::RefKind::RemoteBranch, false).style.bg,
            Some(Color::Indexed(172))
        );
        assert_eq!(
            label(git::RefKind::Tag, false).style.bg,
            Some(Color::LightYellow)
        );
        let head = label(git::RefKind::Branch, true);
        assert_eq!(head.style.bg, Some(Color::LightGreen));
        assert!(head.style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn file_status_letters_have_their_colours() {
        assert_eq!(file_status_color('A'), Color::Green);
        assert_eq!(file_status_color('D'), Color::Red);
        assert_eq!(file_status_color('R'), Color::Magenta);
        assert_eq!(file_status_color('M'), Color::Yellow);
        assert_eq!(file_status_color('?'), Color::Yellow, "anything else");
    }

    #[test]
    fn only_commit_rows_have_a_depth() {
        let commit = |depth| VisibleRow::Commit {
            idx: 0,
            prefix_override: None,
            depth,
        };
        assert_eq!(row_depth(&commit(0)), 0);
        assert_eq!(row_depth(&commit(3)), 3);
        assert_eq!(
            row_depth(&VisibleRow::DrillHeader {
                idx: 0,
                prefix_override: None
            }),
            0
        );
        assert_eq!(row_depth(&VisibleRow::WorkingTree), 0);
        assert_eq!(
            row_depth(&VisibleRow::CollapsedBranch {
                count: 2,
                merge_hash: String::new()
            }),
            0
        );
    }

    /// Info pane of a commit: one fact a line, then the whole message.
    #[test]
    fn info_lines_list_the_facts_and_the_whole_message() {
        use crate::app::features::commit_list::testing::commit;
        let text = |lines: Vec<Line<'static>>| -> Vec<String> {
            lines
                .iter()
                .map(|line| line.spans.iter().map(|span| span.content.as_ref()).collect())
                .collect()
        };
        let mut c = commit(3, vec![]);
        let stats = git::CommitStats {
            files_added: 1,
            files_modified: 2,
            files_deleted: 3,
            lines_inserted: 40,
            lines_deleted: 5,
        };
        assert_eq!(
            text(render_commit_info_lines(Some(&c), Some(&stats), None)),
            [
                "Hash: hash3",
                "Author: Author 3 <a3@example.com>",
                "Date: 2023-11-14 19:13",
                "Changes: +40 -5 (6 files)",
                "Files: +1 ~2 -3",
                "",
                "Message:",
                "subject-3",
                "",
                "body of 3",
            ]
        );
        // Not read yet: the changes and the e-mail say so, the subject
        // stands in for the message.
        c.author_email.clear();
        c.full_message = None;
        let lines = text(render_commit_info_lines(Some(&c), None, None));
        assert_eq!(lines[1], "Author: Author 3 <loading...>");
        assert_eq!(lines[3..5], ["Changes: loading...", "Files: loading..."]);
        assert_eq!(lines[7..], ["subject-3"]);
        c.message.clear();
        let lines = text(render_commit_info_lines(Some(&c), None, None));
        assert_eq!(lines[7..], ["(empty message)"]);
        assert_eq!(
            text(render_commit_info_lines(None, None, None)),
            ["No commit selected"]
        );
    }

    /// Info pane of row 0: file counts by state, lines summed over the files.
    #[test]
    fn info_lines_of_the_uncommitted_changes_sum_the_files() {
        use crate::app::features::commit_list::testing::dirty_files;
        let working_tree = crate::app::features::working_tree::WorkingTreeState {
            files: dirty_files(),
            ..Default::default()
        };
        let file = |additions, deletions| crate::app::CommitDiffFile {
            path: "f".into(),
            diff_line: 0,
            additions,
            deletions,
            status: 'M',
        };
        let lines: Vec<String> = working_tree_info_lines(&working_tree, &[file(3, 1), file(4, 0)])
            .iter()
            .map(|line| line.spans.iter().map(|span| span.content.as_ref()).collect())
            .collect();
        assert_eq!(
            lines,
            [
                "Uncommitted changes (not a commit yet)",
                "Files: 1 staged, 1 unstaged, 1 untracked",
                "Changes: +7 -1",
            ]
        );

        // Folded: the files of a folder are not read, so not in the
        // sum, and the line says so.
        let mut working_tree = working_tree;
        for path in ["new/a", "new/b"] {
            working_tree.files.push(crate::git::FileStatus {
                path: path.into(),
                stage_state: crate::git::StageState::Untracked,
                status_char: '?',
            });
        }
        working_tree.untracked_folders = ["new/".to_string()].into();
        working_tree.fold(true);
        let lines = working_tree_info_lines(&working_tree, &[file(3, 1)]);
        let last: String = lines[2].spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(last, "Changes: +3 -1   without 2 files in untracked folders");
    }
}

// ── Tests: the drawn screen ──────────────────────────────────────────────────

#[cfg(test)]
mod screen_tests {
    use crate::app::App;
    use crate::app::features::commit_list::testing::{
        app_with, commit, dirty_files, draw, linear, merge_chain, press, rows_of, screen,
    };
    use crate::app::models::{CommitListFocus, CommitListView, parse_diff_files};
    use crate::git::{RefKind, RefLabel};
    use crossterm::event::KeyCode;
    use ratatui::buffer::Buffer;
    use ratatui::style::{Color, Modifier};

    const MUTED: Color = crate::ui::helpers::MUTED;

    /// The merge chain with commit 2 selected and labels on three commits.
    fn labeled(name: &str) -> App {
        let mut app = app_with(merge_chain(), name);
        app.select_commit_idx(2);
        let label = |name: &str, kind, is_head| RefLabel {
            name: name.into(),
            kind,
            is_head,
        };
        app.ref_labels.insert(
            "hash0".into(),
            vec![
                label("main", RefKind::Branch, true),
                label("origin/main", RefKind::RemoteBranch, false),
            ],
        );
        app.ref_labels
            .insert("hash4".into(), vec![label("v1", RefKind::Tag, false)]);
        app
    }

    /// The row that contains `needle`.
    fn row_with<'a>(rows: &'a [String], needle: &str) -> &'a str {
        rows.iter()
            .find(|row| row.contains(needle))
            .unwrap_or_else(|| panic!("{needle:?} is not drawn:\n{}", rows.join("\n")))
    }

    /// Where `needle` starts on the screen.
    fn at(buffer: &Buffer, needle: &str) -> (u16, u16) {
        rows_of(buffer)
            .iter()
            .enumerate()
            .find_map(|(y, row)| {
                row.find(needle)
                    .map(|byte| (row[..byte].chars().count() as u16, y as u16))
            })
            .unwrap_or_else(|| panic!("{needle:?} is not drawn"))
    }

    /// The columns of a row in their order, and the cursor mark on the
    /// selected row only.
    #[test]
    fn rows_show_number_graph_hash_date_author_labels_and_subject() {
        let mut app = labeled("draw-rows");
        let rows = screen(&mut app, 110, 22);
        assert!(rows[1].starts_with("┌ Commits ─"), "{:?}", rows[1]);
        assert!(
            rows[2].contains(
                "       1 ○ hash0 2023-11-14 22:13 Author 0         [main] [origin/main] subject-0"
            ),
            "{:?}",
            rows[2]
        );
        assert!(rows[3].contains("2 ▼ ╮ hash1 2023-11-14 21:13 Author 1         subject-1"));
        assert!(rows[4].contains("3 │ ● hash2"), "{:?}", rows[4]);
        assert!(rows[6].contains("5 ● hash4") && rows[6].contains("[v1] subject-4"));
        assert!(rows[7].contains("6 ● hash5"), "the root: {:?}", rows[7]);
        // The cursor mark is on the selected row only.
        assert!(rows[4].starts_with("│> "), "{:?}", rows[4]);
        assert_eq!(rows.iter().filter(|row| row.starts_with("│> ")).count(), 1);
    }

    #[test]
    fn row_parts_have_their_colours() {
        let mut app = labeled("draw-colours");
        let buffer = draw(&mut app, 110, 22);
        let style = |needle: &str| {
            let (x, y) = at(&buffer, needle);
            buffer[(x, y)].style()
        };
        assert_eq!(style("hash0").fg, Some(Color::Yellow));
        assert_eq!(style("2023-11-14 22:13").fg, Some(Color::Cyan));
        assert_eq!(style("Author 0").fg, Some(Color::Green));
        assert_eq!(style("[main]").bg, Some(Color::LightGreen));
        assert!(style("[main]").add_modifier.contains(Modifier::BOLD), "checked out");
        assert_eq!(style("[origin/main]").bg, Some(Color::Indexed(172)));
        assert_eq!(style("[v1]").bg, Some(Color::LightYellow));
        assert_eq!(style("○").fg, Some(Color::Yellow), "the node of HEAD");
        let (x, y) = at(&buffer, "hash0");
        // The row number, right-aligned in front of the graph.
        let number = (0..x).rev().find(|&x| buffer[(x, y)].symbol() == "1").unwrap();
        assert_eq!(buffer[(number, y)].fg, MUTED);
        // The selected row is reversed over its whole width.
        let (x, y) = at(&buffer, "subject-2");
        assert!(buffer[(x, y)].modifier.contains(Modifier::REVERSED));
        let (x, y) = at(&buffer, "subject-3");
        assert!(!buffer[(x, y)].modifier.contains(Modifier::REVERSED));
    }

    /// `l`: focused and graph draw the lanes, simple draws none; the
    /// columns after the graph are the same in each.
    #[test]
    fn each_list_view_draws_its_graph() {
        let mut app = labeled("draw-views");
        assert_eq!(app.commit_list_view, CommitListView::Focused);
        let focused = screen(&mut app, 110, 22);
        press(&mut app, KeyCode::Char('l'));
        let graph = screen(&mut app, 110, 22);
        press(&mut app, KeyCode::Char('l'));
        let simple = screen(&mut app, 110, 22);
        for rows in [&focused, &graph] {
            assert!(row_with(rows, "hash1").contains("▼"), "the merge node");
            assert!(row_with(rows, "hash3").contains("●"));
            assert!(row_with(rows, "hash0").contains("○"), "HEAD");
        }
        assert!(row_with(&simple, "hash0").contains("       1 hash0 2023-11-14"));
        for glyph in ['●', '○', '▼', '│', '╮'] {
            let inside: String = row_with(&simple, "hash3")
                .trim_matches('│')
                .to_string();
            assert!(!inside.contains(glyph), "{glyph} in the simple view: {inside:?}");
        }
        for rows in [&focused, &graph, &simple] {
            assert!(
                row_with(rows, "hash4").contains("hash4 2023-11-14 18:13 Author 4         [v1] subject-4")
            );
        }
    }

    /// A collapsed merge: its node turns into ►, and a row under it says
    /// how many commits are hidden and how to get them back.
    #[test]
    fn collapsed_branch_is_one_row_that_says_what_it_hides() {
        let mut app = labeled("draw-collapsed");
        app.select_commit_idx(1);
        press(&mut app, KeyCode::Char(' '));
        let buffer = draw(&mut app, 110, 22);
        let rows = rows_of(&buffer);
        assert!(row_with(&rows, "hash1").contains("►"));
        assert!(rows[4].contains("···  [2 commits hidden — Space to expand]"), "{:?}", rows[4]);
        assert!(!rows.join("\n").contains("hash2"));
        let (x, y) = at(&buffer, "[2 commits hidden");
        assert_eq!(buffer[(x, y)].fg, MUTED);
        assert!(buffer[(x, y)].modifier.contains(Modifier::ITALIC));
        // The row takes a number: the commit under it is row 4.
        assert!(rows[5].contains("       4 "), "{:?}", rows[5]);

        // With the cursor on that row the status line says the same, and
        // the panes have no commit to show.
        press(&mut app, KeyCode::Down);
        let rows = screen(&mut app, 110, 22);
        assert!(rows[21].starts_with(&crate::ui::screens::details::named(&app, "► 2 commits hidden  —  Space to expand")), "{:?}", rows[21]);
        assert!(row_with(&rows, "No commit selected").starts_with("│No commit selected"));
    }

    /// Singular wording in the row, the status line and the message when a
    /// collapsed merge hides one commit.
    #[test]
    fn one_hidden_commit_is_not_commits() {
        let commits = [vec![1], vec![3, 2], vec![3], vec![]]
            .into_iter()
            .enumerate()
            .map(|(i, parents)| commit(i, parents))
            .collect();
        let mut app = app_with(commits, "draw-collapsed-one");
        app.select_commit_idx(1);
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(
            app.status_message.as_deref(),
            Some("Collapsed 1 commit. Space to expand.")
        );
        press(&mut app, KeyCode::Down);
        let rows = screen(&mut app, 110, 22);
        assert!(rows.join("\n").contains("[1 commit hidden — Space to expand]"));
        assert!(rows[21].starts_with(&crate::ui::screens::details::named(&app, "► 1 commit hidden")), "{:?}", rows[21]);
    }

    /// The repository's name is the first item of the status row, cut
    /// when long; the message follows it. Alone when nothing is said.
    #[test]
    fn the_status_row_starts_with_the_name_of_the_repository() {
        let mut app = app_with(linear(3), "draw-repo-name");
        app.repo_name = "a-repository-with-a-very-long-name".into();
        app.status_message = Some("A message.".into());
        let buffer = draw(&mut app, 110, 22);
        let row = &rows_of(&buffer)[21];
        assert!(row.starts_with(" a-repository-with-a-v...  |  A message. "), "{row:?}");
        assert_eq!(buffer[(1, 21)].fg, crate::ui::helpers::MUTED);

        app.repo_name = "two".into();
        app.status_message = None;
        assert_eq!(rows_of(&draw(&mut app, 110, 22))[21].trim(), "two");
        // Narrow: the name is still there, the message is what is cut.
        app.status_message = Some("A message.".into());
        assert_eq!(rows_of(&draw(&mut app, 12, 22))[21], " two  |  A m");
    }

    /// Row 0: numbered 0, in its own colour, with the key that opens it;
    /// the commits under it keep their numbers.
    #[test]
    fn uncommitted_changes_are_row_0() {
        let mut app = labeled("draw-row0");
        app.set_working_tree(dirty_files());
        let buffer = draw(&mut app, 110, 22);
        let rows = rows_of(&buffer);
        assert!(
            rows[2].contains(
                "       0 ● Uncommitted changes: 1 staged, 1 unstaged, 1 untracked  Enter: staging"
            ),
            "{:?}",
            rows[2]
        );
        assert!(rows[3].contains("       1 ○ hash0"), "{:?}", rows[3]);
        let (x, y) = at(&buffer, "Uncommitted changes:");
        assert_eq!(buffer[(x, y)].fg, Color::LightMagenta);
        assert!(buffer[(x, y)].modifier.contains(Modifier::BOLD));
        let (x, y) = at(&buffer, "Enter: staging");
        assert_eq!(buffer[(x, y)].fg, MUTED);
        // Clean again: the row is gone.
        app.set_working_tree(Vec::new());
        let rows = screen(&mut app, 110, 22);
        assert!(!rows.join("\n").contains("Uncommitted changes"));
        assert!(rows[2].contains("       1 ○ hash0"));
    }

    /// With row 0 selected the details pane lists the files and the keys.
    #[test]
    fn details_of_row_0_list_its_files() {
        let mut app = labeled("draw-row0-details");
        app.set_working_tree(dirty_files());
        app.list_state.select(Some(0));
        let rows = screen(&mut app, 110, 22);
        let details = rows.iter().position(|row| row.starts_with("┌ Details [")).unwrap();
        assert!(rows[details + 1].contains("Uncommitted: 1 staged, 1 unstaged, 1 untracked"));
        assert!(rows[details + 1].contains("Enter / s: staging   v: changes   Tab: scroll this list"));
        assert!(rows[details + 2].starts_with("│M staged    a.rs"), "{:?}", rows[details + 2]);
        assert!(rows[details + 3].starts_with("│M unstaged  b.rs"));
        assert!(rows[details + 4].starts_with("│? untracked c.rs"));
    }

    /// Inside a merge: the title is the way back, the merge is the first
    /// row, the commits of merges inside it are indented under them.
    #[test]
    fn merge_view_has_a_breadcrumb_a_header_and_nested_rows() {
        //   0 head -> [1]; 1 M -> [4, 2]; 2 M -> [3, 5]; 3 -> [4]; 4 -> []; 5 -> [3]
        let commits = [vec![1], vec![4, 2], vec![3, 5], vec![4], vec![], vec![3]]
            .into_iter()
            .enumerate()
            .map(|(i, parents)| commit(i, parents))
            .collect();
        let mut app = app_with(commits, "draw-merge-view");
        app.select_commit_idx(1);
        press(&mut app, KeyCode::Enter);
        let rows = screen(&mut app, 130, 22);
        assert!(rows[1].starts_with("┌ Commits ▸ hash1 (3) ─"), "{:?}", rows[1]);
        assert!(rows[0].contains("Esc/Backspace: back to"), "{:?}", rows[0]);
        assert!(rows[2].starts_with("│>       1 ▼ hash1"), "the merge: {:?}", rows[2]);
        assert!(rows[3].contains("2 ╰ ▼ ╮ hash2"), "{:?}", rows[3]);
        assert!(rows[4].contains("3   ● │ hash3"), "{:?}", rows[4]);
        assert!(rows[5].contains("4   ● hash5"), "{:?}", rows[5]);
        assert!(!rows.join("\n").contains("hash0"), "nothing from outside");
        assert!(rows[21].starts_with(&crate::ui::screens::details::named(&app, "Showing 3 commits of hash1. Esc / Backspace: back.")));

        // One level deeper: one more step in the breadcrumb.
        app.select_commit_idx(2);
        press(&mut app, KeyCode::Enter);
        let rows = screen(&mut app, 110, 22);
        assert!(rows[1].starts_with("┌ Commits ▸ hash1 (3) ▸ hash2 ("), "{:?}", rows[1]);
        assert!(rows[2].starts_with("│>       1 ▼ hash2"), "{:?}", rows[2]);
    }

    /// A list filtered to the matches says so in its title and in the
    /// status line; the numbers of the matched rows stand out.
    #[test]
    fn filtered_list_says_so_in_title_and_status() {
        let mut app = app_with(linear(6), "draw-filtered");
        app.list_state.select(Some(0));
        app.search.matches = vec![1, 4];
        let buffer = draw(&mut app, 110, 22);
        let rows = rows_of(&buffer);
        assert!(rows[1].starts_with("┌ Commits ─"), "not filtered yet");
        assert!(rows[21].starts_with(&crate::ui::screens::details::named(&app, "Search 1/2  n/N: next/prev match  z: only matches  Z/Esc: clear search")));
        // A match in the full list: its number is cyan and bold.
        let (x, y) = at(&buffer, "hash1");
        let number = (0..x).rev().find(|&x| buffer[(x, y)].symbol() == "2").unwrap();
        assert_eq!(buffer[(number, y)].fg, Color::Cyan);
        assert!(buffer[(number, y)].modifier.contains(Modifier::BOLD));

        press(&mut app, KeyCode::Char('z'));
        // 200 columns: room for the repository's name and both messages.
        let rows = screen(&mut app, 200, 22);
        assert!(rows[1].starts_with("┌ Commits ▸ filtered 2 (z: remove) ─"), "{:?}", rows[1]);
        assert!(rows[2].contains("1 ● hash1") && rows[3].contains("2 ● hash4"));
        assert!(rows[4].trim_matches(|c| c == '│' || c == ' ').is_empty());
        assert!(rows[21].starts_with(&crate::ui::screens::details::named(&app, "Search 1/2 [filtered]  n/N: next/prev match")));
        assert!(rows[21].contains("  |  Filter: showing 2 matched commits. z: remove filter."));
    }

    /// The border of the pane that has the focus is yellow, the others muted.
    #[test]
    fn focused_pane_has_the_yellow_border() {
        let mut app = labeled("draw-focus");
        app.show_commit_diff = true;
        let panes = |app: &App| {
            let (list, _) = app.commit_list_regions().unwrap();
            let (info, patch) = app.commit_diff_regions().unwrap();
            [
                (CommitListFocus::List, list),
                (CommitListFocus::DiffInfo, info),
                (CommitListFocus::Files, app.commit_files_region().unwrap()),
                (CommitListFocus::Diff, patch),
            ]
        };
        for focus in [
            CommitListFocus::List,
            CommitListFocus::DiffInfo,
            CommitListFocus::Files,
            CommitListFocus::Diff,
        ] {
            app.commit_list_focus = focus;
            let buffer = draw(&mut app, 140, 30);
            for (pane, rect) in panes(&app) {
                let border = buffer[(rect.x, rect.y)].fg;
                let expected = if pane == focus { Color::Yellow } else { MUTED };
                assert_eq!(border, expected, "{pane:?} while {focus:?} has the focus");
            }
        }
        // The details pane of row 0, when it has the focus.
        app.set_working_tree(dirty_files());
        app.list_state.select(Some(0));
        app.commit_list_focus = CommitListFocus::Details;
        let buffer = draw(&mut app, 140, 30);
        let details = app.commit_details_region().unwrap();
        assert_eq!(buffer[(details.x, details.y)].fg, Color::Yellow);
        let (list, _) = app.commit_list_regions().unwrap();
        assert_eq!(buffer[(list.x, list.y)].fg, MUTED);
    }

    /// `v`: the list gets narrower and three panes appear beside it.
    #[test]
    fn diff_pane_adds_info_files_and_patch_beside_the_list() {
        let mut app = labeled("draw-diff-panes");
        let text = screen(&mut app, 140, 26).join("\n");
        for title in ["Commit Info", "Files [", "Diff"] {
            assert!(!text.contains(title), "{title:?} without the diff pane");
        }
        app.show_commit_diff = true;
        let rows = screen(&mut app, 140, 26);
        let text = rows.join("\n");
        assert!(text.contains("┌ Commit Info ["), "{}", rows[1]);
        // The patch is not read yet: no pane says "0 files".
        assert!(text.contains("┌ Files [...] ") && text.contains("│ Loading..."));
        assert!(text.contains("┌ Diff: hash2  ["));
        assert!(text.contains("Loading commit data..."), "the patch is not read yet");
        assert!(row_with(&rows, "Hash: hash2").contains("│Hash: hash2"));
        assert!(text.contains("Author: Author 2 <a2@example.com>"));
        // The list is on the left 40 % and still shows its rows.
        let (list, _) = app.commit_list_regions().unwrap();
        assert_eq!(list.width, 56);
        assert!(rows[2].contains("1 ○ hash0"));
        assert!(text.contains("┌ Details "), "the details stay below");
    }

    /// The Files column lists the files of the patch under "All files";
    /// a picked file narrows the patch to its lines and is named in the
    /// title of the patch.
    #[test]
    fn files_column_and_patch_show_the_diff_of_the_commit() {
        let mut app = labeled("draw-diff-files");
        app.show_commit_diff = true;
        let lines: Vec<String> = [
            "diff --git a/src/one.rs b/src/one.rs",
            "new file mode 100644",
            "+++ b/src/one.rs",
            "+first line of one",
            "diff --git a/two.rs b/two.rs",
            "--- a/two.rs",
            "+++ b/two.rs",
            "-old line of two",
            "+new line of two",
        ]
        .map(String::from)
        .to_vec();
        app.commit_diff_file_cache
            .insert("hash2".into(), parse_diff_files(&lines));
        app.commit_diff_cache.insert("hash2".into(), lines);
        let buffer = draw(&mut app, 140, 26);
        let rows = rows_of(&buffer);
        let text = rows.join("\n");
        assert!(text.contains("┌ Files [2] "));
        assert!(text.contains(">All files"), "the row picked at first");
        assert!(row_with(&rows, "A src/one.rs").contains("A src/one.rs +1 -0"));
        assert!(row_with(&rows, "M two.rs").contains("M two.rs +1 -1"));
        assert!(text.contains("+first line of one") && text.contains("-old line of two"));
        assert!(!text.contains("Loading commit data..."));
        let (x, y) = at(&buffer, "A src/one.rs");
        assert_eq!(buffer[(x, y)].fg, Color::Green, "added");
        let (x, y) = at(&buffer, "M two.rs");
        assert_eq!(buffer[(x, y)].fg, Color::Yellow, "modified");
        // All files shown: the file at the top of the patch is the yellow one.
        let (x, y) = at(&buffer, "src/one.rs +1");
        assert_eq!(buffer[(x, y)].fg, Color::Yellow);

        app.select_files_row(2);
        let rows = screen(&mut app, 140, 26);
        let text = rows.join("\n");
        assert!(text.contains("┌ Diff: hash2 · two.rs  ["), "{}", row_with(&rows, "Diff: hash2"));
        assert!(text.contains(">M two.rs"));
        assert!(text.contains("+new line of two"));
        assert!(!text.contains("+first line of one"), "only the picked file");
    }

    /// Row 0 with the diff pane: the info pane is about the changes, not
    /// about a commit.
    #[test]
    fn diff_pane_of_row_0_is_about_the_uncommitted_changes() {
        let mut app = labeled("draw-diff-row0");
        app.set_working_tree(dirty_files());
        app.list_state.select(Some(0));
        app.show_commit_diff = true;
        app.commit_diff_cache.insert(
            crate::app::features::working_tree::WORKING_TREE_KEY.into(),
            vec!["the patch of the changes".into()],
        );
        let text = screen(&mut app, 140, 26).join("\n");
        assert!(text.contains("┌ Uncommitted changes ["));
        assert!(text.contains("Uncommitted changes (not a commit yet)"));
        assert!(text.contains("Files: 1 staged, 1 unstaged, 1 untracked"));
        assert!(text.contains("┌ Diff: uncommitted changes  ["));
        assert!(text.contains("the patch of the changes"));
        assert!(!text.contains("Hash:"));
    }

    /// The mark has a blank on both sides, also where the numbers are long.
    #[test]
    fn the_mark_stands_in_front_of_the_number_with_room_around_it() {
        for (total, row) in [(100, "> \u{25C6}     4 \u{25CF} hash3"), (1_400_000, "> \u{25C6}       4 \u{25CF} hash3")] {
            let mut app = app_with(linear(100), "draw-mark");
            app.history_total_count = Some(total);
            app.list_state.select(Some(3));
            app.compare_mark = Some(crate::app::features::compare::CompareSide {
                label: "hash3".into(),
                rev: Some(app.commits[3].hash.clone()),
                is_ref: false,
            });
            let rows = screen(&mut app, 110, 22);
            assert!(rows.iter().any(|it| it.contains(row)), "{row}\n{}", rows.join("\n"));
        }
    }

    /// A list longer than the pane: the selected row is always drawn, and
    /// the place of the list is remembered for the mouse.
    #[test]
    fn list_scrolls_to_keep_the_selected_row_on_the_screen() {
        let mut app = app_with(linear(100), "draw-scroll");
        app.list_state.select(Some(0));
        // 22 rows: 12 of the list, 10 inside its border.
        let rows = screen(&mut app, 110, 22);
        assert!(rows[2].contains("hash0 ") && rows[11].contains("hash9 "));
        assert_eq!(app.list_state.offset(), 0);

        app.list_state.select(Some(57));
        let rows = screen(&mut app, 110, 22);
        assert!(rows[11].starts_with("│>      58 ● hash57"), "{:?}", rows[11]);
        assert!(rows[2].contains("hash48 "), "{:?}", rows[2]);
        assert_eq!(app.list_state.offset(), 48);
        assert_eq!(app.commit_list_row_at(5, 11), Some(57), "the mouse reads the same rows");

        app.list_state.select(Some(50));
        let rows = screen(&mut app, 110, 22);
        assert!(rows[2].contains("hash48 "), "inside the window: nothing moves");
        assert!(rows[4].starts_with("│>      51 ● hash50"));

        app.list_state.select(Some(3));
        let rows = screen(&mut app, 110, 22);
        assert!(rows[2].starts_with("│>       4 ● hash3"), "{:?}", rows[2]);
        assert_eq!(app.list_state.offset(), 3);
    }

    /// The `:` bar is on the lower border of the list: what can be
    /// typed while it is empty, the text, and why `Enter` went nowhere.
    #[test]
    fn the_go_bar_is_on_the_lower_border_of_the_list() {
        use crate::app::features::go::GoBar;
        let mut app = app_with(linear(3), "draw-go-bar");
        // The lower border of the list: the first one from the top.
        let border = |app: &mut App| {
            let rows = screen(app, 110, 22);
            rows.into_iter().find(|row| row.starts_with('\u{2514}')).unwrap()
        };
        assert!(!border(&mut app).contains("go:"));
        app.diff_look.go = Some(GoBar::default());
        let row = border(&mut app);
        assert!(row.contains(" go:   row, hash, author X, file X, msg X  Enter: go  Esc: back "), "{row}");
        app.diff_look.go = Some(GoBar { text: "a bob".into(), cursor: 5, notice: Some("no match".into()), ..Default::default() });
        let row = border(&mut app);
        assert!(row.contains(" go: a bob  \u{b7} no match  Enter: go  Esc: back "), "{row}");
        // An earlier text brought back with `↑`: which one it is.
        let mut walk = crate::app::editor::history::Walk::new(String::new(), vec!["a bob".into(), "hash3".into()]);
        walk.step(true);
        app.diff_look.go = Some(GoBar { text: "a bob".into(), cursor: 5, walk: Some(walk), ..Default::default() });
        let row = border(&mut app);
        assert!(row.contains(" go: a bob  \u{b7} history 1 / 2  Enter: go  Esc: back "), "{row}");
        // A narrow list: the keys are left out, not cut.
        app.diff_look.go = Some(GoBar::default());
        app.show_commit_diff = true;
        let row = border(&mut app);
        assert!(row.contains(" go:   row, hash, author X, file X, msg X ") && !row.contains("Enter"), "{row}");
        app.show_commit_diff = false;
        // The bar of a diff pane is not the list's.
        app.diff_look.go = Some(GoBar { in_diff: true, ..Default::default() });
        assert!(!border(&mut app).contains("go:"));
    }

    /// The number column is as wide as the count of commits needs, seven
    /// columns at least, so the list does not jump while it loads.
    #[test]
    fn row_numbers_are_right_aligned_in_a_column_of_fixed_width() {
        let mut app = app_with(linear(3), "draw-number-width");
        app.list_state.select(Some(0));
        assert!(screen(&mut app, 110, 22)[2].starts_with("│>       1 "));
        app.history_total_count = Some(123_456_789);
        assert!(screen(&mut app, 110, 22)[2].starts_with("│>         1 "));
    }

    /// A subject too long for its column is cut at the border, not wrapped;
    /// the details pane shows more of it.
    #[test]
    fn long_subject_is_cut_at_the_edge_of_the_list() {
        let mut app = app_with(linear(3), "draw-long-subject");
        app.list_state.select(Some(0));
        app.commits[0].message = format!("start {} end-of-subject", "word ".repeat(40));
        let rows = screen(&mut app, 110, 22);
        assert!(rows[2].contains("start word word"));
        assert!(!rows[2].contains("end-of-subject"));
        assert!(rows[2].ends_with('│'), "the border is intact: {:?}", rows[2]);
        assert!(rows[3].contains("hash1"), "the next row is the next commit");
    }

    /// An empty repository: an empty list, and no commit to show.
    #[test]
    fn empty_list_draws_its_panes_empty() {
        let mut app = app_with(Vec::new(), "draw-empty");
        app.show_commit_diff = true;
        let rows = screen(&mut app, 140, 26);
        let text = rows.join("\n");
        assert!(rows[1].starts_with("┌ Commits ─"));
        assert!(text.contains("┌ Diff  ["), "no hash in the title");
        assert_eq!(text.matches("No commit selected").count(), 3, "info, patch, details");
        assert!(text.contains("┌ Files [0] "));
    }

    /// Terminals too small for the panes are drawn without a panic, with
    /// every kind of row, with and without the diff pane.
    #[test]
    fn list_is_drawn_on_tiny_terminals() {
        for (width, height) in [(30, 10), (20, 8), (10, 5), (5, 3), (1, 1)] {
            for diff in [false, true] {
                let mut app = labeled("draw-tiny");
                app.set_working_tree(dirty_files());
                app.show_commit_diff = diff;
                app.select_commit_idx(1);
                press(&mut app, KeyCode::Char(' '));
                for row in 0..app.visible.len() {
                    app.list_state.select(Some(row));
                    screen(&mut app, width, height);
                }
                press(&mut app, KeyCode::Char('.'));
                screen(&mut app, width, height);
            }
        }
    }

    /// A repository read by git: the commits of the checked-out branch,
    /// with the branches and tags that point at them, HEAD's node hollow.
    #[test]
    fn repository_is_drawn_with_its_branches_and_tags() {
        use crate::git::refs::testing::repo;
        let dir = repo("draw-repo");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        // The list alone, without the diff pane beside it.
        app.show_commit_diff = false;
        let commits = crate::git::load_commits(&dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        app.list_state.select(Some(0));
        app.load_selected_stats();
        let rows = screen(&mut app, 160, 22);
        let newest = row_with(&rows, "main two");
        assert!(newest.starts_with("│>       1 ○ "), "{newest:?}");
        for label in ["[main]", "[origin/main]", "[v2]"] {
            assert!(newest.contains(label), "{label} not on {newest:?}");
        }
        assert!(newest.contains("Tester"), "the author");
        let root = rows
            .iter()
            .find(|row| row.contains("       2 ● "))
            .expect("the second commit");
        for label in ["[done]", "[v1]"] {
            assert!(root.contains(label), "{label} not on {root:?}");
        }
        assert!(!rows.join("\n").contains("topic"), "not merged: not in the list");
        // The details of the selected commit, read from the repository.
        assert!(row_with(&rows, "Author:").contains("Tester <t@t>"));
        assert!(row_with(&rows, "Changes:").contains("+1 ~0 -0  (1 file)   +1 -0 lines"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The first line: the views, then the keys of the list as far as they
    /// fit, with a mark when there are more.
    #[test]
    fn first_line_names_the_views_and_the_keys() {
        let mut app = labeled("draw-title");
        let rows = screen(&mut app, 200, 22);
        for part in ["ghh", "1 List", "2 Branches", "h/?: help", "/: search", "v: diff", "e: edit", "C: squash", "E: move"] {
            assert!(rows[0].contains(part), "{part:?} not in {:?}", rows[0]);
        }
        let narrow = screen(&mut app, 80, 22);
        assert!(narrow[0].contains("h/?: help"), "help comes first: {:?}", narrow[0]);
        assert!(narrow[0].contains("…›"), "more keys than fit: {:?}", narrow[0]);
    }
}
