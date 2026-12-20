//! The conflict editor: ours and theirs beside each other with the result
//! below, or all of it in one pane where the screen is too narrow. A row
//! of keys above, what was done or how many conflicts are left below.

use crate::app::App;
use crate::app::features::conflict::{ConflictView, Row, RowKind};
use crate::app::layout::conflict_regions_in;
use crate::git::Side;
use crate::ui::helpers::{MUTED, display_glyph, fit_path, truncate};
use crate::ui::screens::diff::{diff_label, last_scroll, render_diff_pane, scroll_label};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

/// From this width on the keys row has the menu and the help too.
const ALL_KEYS: u16 = 100;
/// The ground of the side the keys act on.
const CHOSEN: Color = Color::Indexed(236);

fn colour(side: Side) -> Color {
    match side {
        Side::Ours => Color::Cyan,
        Side::Theirs => Color::Magenta,
    }
}

pub fn render_conflict(frame: &mut Frame, app: &mut App) {
    app.conflict_follows_size();
    app.refresh_diff_look();
    let area = frame.area();
    if area.height < 4 {
        return;
    }
    let said = app.status_message.clone();
    let look = &mut app.diff_look;
    let Some(view) = app.conflict.as_mut() else {
        return;
    };
    let top = Rect { height: 1, ..area };
    let more = if area.width >= ALL_KEYS { "  .: menu  h: help" } else { "" };
    let keys = match view.explained {
        Some(_) => " CONFLICT  j/k: scroll  PgUp/PgDn: page  g/G: ends  Esc: to the conflict".to_string(),
        None => format!(" CONFLICT  \u{2190}\u{2192}: side  j/k: next  Space: take  Enter: edit  U: undo  Esc: back{more}"),
    };
    frame.render_widget(
        Paragraph::new(keys).style(Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD)),
        top,
    );
    let status = Rect { y: area.bottom() - 1, height: 1, ..area };
    frame.render_widget(Paragraph::new(status_line(view, said)), status);

    if let Some(explained) = view.explained.as_mut() {
        let pane = Rect { y: area.y + 1, height: area.height - 2, ..area };
        explained.scroll = explained.scroll.min(last_scroll(&explained.lines, pane, look));
        let place = diff_label(&explained.lines, explained.scroll, pane, look);
        let room = usize::from(pane.width).saturating_sub(place.chars().count() + 8);
        let block = Block::default()
            .title(format!(" {} ", truncate(&explained.title, room)))
            .title_top(Line::from(format!(" {place} ")).right_aligned())
            .borders(Borders::ALL)
            .border_style(super::refs::border(true));
        return render_diff_pane(frame, pane, block, &explained.lines, explained.scroll, look);
    }

    let (first, others) = conflict_regions_in(area);
    // Sideways no further than the longest line on screen goes.
    let gutter = usize::from(view.gutter());
    let height = usize::from(first.height.saturating_sub(2));
    let panes: [&[Row]; 3] = match others {
        Some(_) => [&view.rows.ours, &view.rows.theirs, &view.rows.result],
        None => [&view.rows.one, &[], &[]],
    };
    let longest = (panes.iter().flat_map(|rows| rows.iter().skip(view.scroll).take(height)))
        .map(|row| row.text.chars().count())
        .max()
        .unwrap_or(0);
    view.shift = view.shift.min(longest.saturating_sub(usize::from(first.width).saturating_sub(2 + gutter)));

    let path = |room: u16| fit_path(&view.path, usize::from(room).saturating_sub(40).max(12));
    let place = |pane: Rect, rows: &[Row]| scroll_label(view.scroll, rows.len(), pane.height);
    let Some((right, lower)) = others else {
        let title = format!(" {} ", path(first.width));
        return draw_pane(frame, first, view, &view.rows.one, title, &place(first, &view.rows.one), true);
    };
    for (side, pane, rows) in [(Side::Ours, first, &view.rows.ours), (Side::Theirs, right, &view.rows.theirs)] {
        let taken = if view.takes(side) { "[taken] " } else { "" };
        let room = usize::from(pane.width).saturating_sub(22);
        let title = format!(" {}: {} {taken}", side.word(), truncate(view.sides.name(side), room));
        draw_pane(frame, pane, view, rows, title, "", view.side == side);
    }
    let title = format!(" result: {}  conflict {}: {} ", path(lower.width), view.current + 1, view.answer_words());
    draw_pane(frame, lower, view, &view.rows.result, title, &place(lower, &view.rows.result), false);
}

/// What the last key did, else which conflict this is and what is left.
fn status_line(view: &ConflictView, said: Option<String>) -> Line<'static> {
    if let Some(said) = said {
        return Line::styled(format!(" {said}"), Style::default().fg(Color::Yellow));
    }
    let count = view.answers.len();
    match view.left() {
        0 => Line::styled(
            " No conflict is left. Esc: done with this file",
            Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
        ),
        left => Line::styled(
            format!(" Conflict {} of {count}: {}. {left} left", view.current + 1, view.answer_words()),
            Style::default().fg(MUTED),
        ),
    }
}

fn draw_pane(frame: &mut Frame, area: Rect, view: &ConflictView, rows: &[Row], title: String, place: &str, focused: bool) {
    let height = usize::from(area.height.saturating_sub(2));
    let width = usize::from(area.width.saturating_sub(2));
    let lines: Vec<Line> = rows.iter().skip(view.scroll).take(height).map(|row| draw_row(view, row, width)).collect();
    let mut block =
        Block::default().title(title).borders(Borders::ALL).border_style(super::refs::border(focused));
    if !place.is_empty() {
        block = block.title_top(Line::from(format!(" {place} ")).right_aligned());
    }
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// `  12 │+text`: the number, a bar beside the conflict the keys act on, a
/// plus for a line that was taken.
fn draw_row(view: &ConflictView, row: &Row, width: usize) -> Line<'static> {
    let digits = usize::from(view.gutter()) - 3;
    let current = row.conflict == Some(view.current);
    let answer = row.conflict.and_then(|conflict| view.answers.get(conflict));
    let taken = |side: Side| answer.is_some_and(|answer| answer.edited.is_none() && answer.taken.contains(&side));
    let (sign, style) = match row.kind {
        RowKind::Shared => (' ', Style::default()),
        RowKind::Side(side) => (if taken(side) { '+' } else { ' ' }, Style::default().fg(colour(side))),
        RowKind::Result => ('+', Style::default().fg(Color::Green)),
        RowKind::Open => ('?', Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
        RowKind::Head(Some(side)) => (' ', Style::default().fg(colour(side)).add_modifier(Modifier::BOLD)),
        RowKind::Head(None) => (' ', Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
        RowKind::Foot | RowKind::Empty => (' ', Style::default().fg(MUTED)),
    };
    let bar = if current { display_glyph('\u{2502}') } else { ' ' };
    let number = row.number.map(|number| number.to_string()).unwrap_or_default();
    let mut spans = vec![
        Span::styled(format!("{number:>digits$} "), Style::default().fg(MUTED)),
        Span::styled(bar.to_string(), Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
        Span::styled(sign.to_string(), style),
    ];
    let room = width.saturating_sub(digits + 3);
    let line = display_glyph('\u{2500}');
    match row.kind {
        // Dividers: they do not go sideways with the text.
        RowKind::Head(_) => {
            let text = truncate(&row.text, room.saturating_sub(4));
            let rest = room.saturating_sub(text.chars().count() + 4);
            spans.push(Span::styled(format!("{line} {text} {}", line.to_string().repeat(rest)), style));
        }
        RowKind::Foot => spans.push(Span::styled(line.to_string().repeat(room), style)),
        _ => {
            let text: String = row.text.chars().skip(view.shift).collect();
            spans.push(Span::styled(text, style));
        }
    }
    // The side the keys act on.
    let chosen = matches!(row.kind, RowKind::Side(side) | RowKind::Head(Some(side)) if side == view.side);
    let line = Line::from(spans);
    if current && chosen { line.style(Style::default().bg(CHOSEN)) } else { line }
}
