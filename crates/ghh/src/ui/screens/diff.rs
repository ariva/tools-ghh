//! Drawing of a diff, shared by every pane that shows one: the scroll
//! label of the title, the coloured lines of the viewport, and pictures
//! (as half blocks, or handed to the terminal).

use crate::app::models::DiffLook;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph},
};

/// Where a pane is in its text, for the title: `55% - 46:55 / 100` — per
/// cent reached by the last line shown, the lines shown, the lines there
/// are. `viewport_height` is the pane with its borders. A pane with no row
/// inside names the one line it is at; no text at all gives `0% - 0/0`.
pub fn scroll_label(scroll: usize, total_lines: usize, viewport_height: u16) -> String {
    if total_lines == 0 {
        return "0% - 0/0".to_string();
    }

    let visible = viewport_height.saturating_sub(2) as usize;
    if visible == 0 {
        let pos = scroll.min(total_lines.saturating_sub(1)) + 1;
        let pct = (pos * 100) / total_lines;
        return format!("{pct}% - {pos}:{pos} / {total_lines}");
    }

    let start = scroll.min(total_lines.saturating_sub(1)) + 1;
    let end = (scroll + visible).min(total_lines);
    let pct = (end * 100) / total_lines;
    format!("{pct}% - {start}:{end} / {total_lines}")
}

/// The lines of a diff that fit a pane, laid out as rows: cut at the
/// left (`DiffLook::shift`) or wrapped, with line numbers before them
/// when asked for. Built for the visible rows only, so a frame costs the
/// same whatever the length of the diff.
struct Window {
    rows: Vec<Line<'static>>,
    /// The row each line of the window starts on, from the line at
    /// `scroll` on: pictures are laid over their rows with it.
    first_row_of: Vec<u16>,
    /// The longest text line of the window, in characters.
    longest: usize,
    /// Columns of the line numbers; 0 without them.
    gutter: u16,
}

/// Lays out the lines from `scroll` on into a pane of `width` x `height`
/// cells (borders already taken off).
fn window(lines: &[String], scroll: usize, width: u16, height: u16, look: &DiffLook) -> Window {
    let start = scroll.min(lines.len());
    // A line takes one row at least: no more lines than rows are needed.
    let end = start.saturating_add(usize::from(height)).min(lines.len());
    let numbers = match look.numbers {
        true => line_numbers(lines, start, end),
        false => Vec::new(),
    };
    // As wide as the largest number of the window, twice, and a blank
    // after each.
    let digits = numbers
        .iter()
        .flat_map(|(old, new)| [*old, *new])
        .flatten()
        .max()
        .map_or(0, |largest| largest.to_string().len());
    let gutter = if look.numbers { (2 * digits.max(3) + 2).min(usize::from(width) / 2) } else { 0 };
    let room = usize::from(width).saturating_sub(gutter).max(1);
    let muted = Style::default().fg(crate::ui::helpers::MUTED);
    let number = |n: Option<usize>| match n {
        Some(n) => format!("{n:>width$} ", width = gutter / 2 - 1),
        None => " ".repeat(gutter / 2),
    };

    let mut out = Window { rows: Vec::new(), first_row_of: Vec::new(), longest: 0, gutter: gutter as u16 };
    for (index, line) in lines[start..end].iter().enumerate() {
        if out.rows.len() >= usize::from(height) {
            break;
        }
        out.first_row_of.push(out.rows.len() as u16);
        // A picture is made for the whole width of the pane: no numbers
        // before it, never cut, never wrapped.
        if let Some(cells) = line.strip_prefix(crate::git::binary::PICTURE_ROW) {
            out.rows.push(picture_row(cells, true_colour()));
            continue;
        }
        let style = line_style(line);
        let text: Vec<char> = sanitize_diff_line(line).chars().collect();
        out.longest = out.longest.max(text.len());
        let mut spans = Vec::new();
        if gutter > 0 {
            let (old, new) = numbers.get(index).copied().unwrap_or((None, None));
            spans.push(Span::styled(format!("{}{}", number(old), number(new)), muted));
        }
        if !look.wrap {
            let shown: String = text.iter().skip(look.shift).take(room).collect();
            spans.push(Span::styled(shown, style));
            out.rows.push(Line::from(spans));
            continue;
        }
        // Wrapped: the first row takes what fits; each further row starts
        // with a mark in the column of the + / - sign, so that it is not
        // taken for a line of its own.
        // ponytail: counted in characters, as everywhere here; a line of
        // double-width characters is cut by the pane. unicode-width if
        // that is ever seen.
        let first: String = text.iter().take(room).collect();
        spans.push(Span::styled(first, style));
        out.rows.push(Line::from(spans));
        let rest_room = room.saturating_sub(1).max(1);
        for chunk in text.get(room..).unwrap_or(&[]).chunks(rest_room) {
            let mut spans = Vec::new();
            if gutter > 0 {
                spans.push(Span::raw(" ".repeat(gutter)));
            }
            spans.push(Span::styled("\u{21aa}", muted));
            spans.push(Span::styled(chunk.iter().collect::<String>(), style));
            out.rows.push(Line::from(spans));
        }
    }
    out.rows.truncate(usize::from(height));
    out
}

/// The old and the new line number of each of `lines[start..end]`, as
/// the hunk headers (`@@ -12,7 +12,9 @@`) give them. `None` where a line
/// is not a line of a file: headers, binary notes, the text before the
/// first file; a removed line has no new number, an added one no old.
fn line_numbers(lines: &[String], start: usize, end: usize) -> Vec<(Option<usize>, Option<usize>)> {
    // `@@ -12,7 +12,9 @@` -> (12, 7, 12, 9); a count left out is 1. The
    // `@@@` of a merge has more than two sides: no numbers there.
    fn hunk(line: &str) -> Option<(usize, usize, usize, usize)> {
        let mut parts = line.strip_prefix("@@ -")?.split(' ');
        let side = |text: &str| -> Option<(usize, usize)> {
            let mut numbers = text.split(',');
            let from = numbers.next()?.parse().ok()?;
            Some((from, numbers.next().map_or(Some(1), |count| count.parse().ok())?))
        };
        let (old, old_count) = side(parts.next()?)?;
        let (new, new_count) = side(parts.next()?.strip_prefix('+')?)?;
        Some((old, old_count, new, new_count))
    }
    // No text (an empty stash list, nothing read yet): no numbers.
    if start >= end {
        return Vec::new();
    }
    // The hunk the window starts in: the nearest header above it. One
    // hunk is walked, never the whole diff.
    // ponytail: a single hunk of very many lines (a new file of 100,000
    // lines) is walked on every frame while it is on screen; remember
    // the header's numbers per pane if that shows in a profile.
    let from = (0..=start.min(lines.len().saturating_sub(1)))
        .rev()
        .find(|&index| lines[index].starts_with("@@ ") || lines[index].starts_with("diff --git "))
        .unwrap_or(start);
    // What is left of the hunk: (next old number, old lines left, next
    // new number, new lines left).
    let mut state: Option<(usize, usize, usize, usize)> = None;
    let mut numbers = Vec::with_capacity(end.saturating_sub(start));
    for (index, line) in lines.iter().enumerate().take(end).skip(from) {
        let mut this = (None, None);
        if let Some(found) = hunk(line) {
            state = Some(found);
        } else if let Some((old, old_left, new, new_left)) = state {
            // `\ No newline at end of file` belongs to no side.
            let (is_old, is_new) = match line.as_bytes().first() {
                Some(b' ') | None => (true, true),
                Some(b'-') => (true, false),
                Some(b'+') => (false, true),
                _ => (false, false),
            };
            this = (is_old.then_some(old), is_new.then_some(new));
            let left = (old_left.saturating_sub(usize::from(is_old)), new_left.saturating_sub(usize::from(is_new)));
            state = Some((old + usize::from(is_old), left.0, new + usize::from(is_new), left.1));
            // Both sides used up: the hunk is over, what follows is the
            // next file's header (or a `-- ` signature line of an e-mail).
            if left == (0, 0) {
                state = None;
            }
        }
        if index >= start {
            numbers.push(this);
        }
    }
    numbers
}

/// Draws a diff into `area`, a bordered pane: the lines from `scroll`
/// on, as `look` says, and real pictures over their half blocks. The
/// caller gives the block with its title and border.
///
/// `look` gets what the frame found out: the sideways position stopped
/// at the longest line shown (and set back to 0 for another text), the
/// columns the line numbers took.
pub fn render_diff_pane(
    frame: &mut Frame,
    area: Rect,
    block: Block<'_>,
    lines: &[String],
    scroll: usize,
    look: &mut DiffLook,
) {
    let (width, height) = (area.width.saturating_sub(2), area.height.saturating_sub(2));
    // Another commit, another file: back to the first column.
    let shown = (lines.as_ptr() as usize, lines.len());
    if look.shown != shown {
        look.shown = shown;
        look.shift = 0;
    }
    if look.wrap {
        look.shift = 0;
    }
    let mut drawn = window(lines, scroll, width, height, look);
    // The sideways position stops where the longest line of the window
    // ends at the right border.
    let room = usize::from(width).saturating_sub(usize::from(drawn.gutter)).max(1);
    let furthest = drawn.longest.saturating_sub(room);
    if look.shift > furthest {
        look.shift = furthest;
        drawn = window(lines, scroll, width, height, look);
    }
    look.gutter = drawn.gutter;
    // Text is cut off at the left: the border under it says from which
    // column on (the upper one is full of the title in a narrow pane).
    let block = match look.shift {
        0 => block,
        shift => block.title_bottom(Line::from(format!(" \u{2039} col {} ", shift + 1)).right_aligned()),
    };
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(drawn.rows).block(block), area);
    overlay_pictures(frame, lines, scroll, area, &drawn.first_row_of);
}

/// How many lines of the diff the pane shows from `scroll` on: fewer
/// than its rows when lines are wrapped. For the title (`diff_label`).
fn lines_shown(lines: &[String], scroll: usize, area: Rect, look: &DiffLook) -> usize {
    let (width, height) = (area.width.saturating_sub(2), area.height.saturating_sub(2));
    if !look.wrap {
        return lines.len().saturating_sub(scroll).min(usize::from(height));
    }
    let drawn = window(lines, scroll, width, height, look);
    // A last line that did not get all its rows still counts as shown.
    drawn.first_row_of.len()
}

/// The scroll label of a diff pane (see `scroll_label`), which counts
/// the lines really shown when long lines are wrapped.
pub fn diff_label(lines: &[String], scroll: usize, area: Rect, look: &DiffLook) -> String {
    if !look.wrap {
        return scroll_label(scroll, lines.len(), area.height);
    }
    let shown = lines_shown(lines, scroll, area, look);
    if lines.is_empty() || shown == 0 {
        return scroll_label(scroll, lines.len(), area.height);
    }
    let start = scroll.min(lines.len() - 1) + 1;
    let end = (scroll + shown).min(lines.len());
    format!("{}% - {start}:{end} / {}", end * 100 / lines.len(), lines.len())
}

/// The furthest a diff pane scrolls: the last line on the last row. With
/// wrapped lines that is found by filling the pane from the end.
pub fn last_scroll(lines: &[String], area: Rect, look: &DiffLook) -> usize {
    let (width, height) = (area.width.saturating_sub(2), usize::from(area.height.saturating_sub(2)).max(1));
    if !look.wrap {
        return lines.len().saturating_sub(height);
    }
    // Rows a line takes, as `window` lays it out. Only the last lines
    // are asked: a pane of rows at most.
    let gutter = window(lines, lines.len().saturating_sub(height), width, height as u16, look).gutter;
    let room = usize::from(width).saturating_sub(usize::from(gutter)).max(1);
    let rows_of = |line: &String| {
        if line.starts_with(crate::git::binary::PICTURE_ROW) {
            return 1;
        }
        let length = sanitize_diff_line(line).chars().count();
        1 + length.saturating_sub(room).div_ceil(room.saturating_sub(1).max(1))
    };
    let mut rows = 0;
    let mut first = lines.len();
    while first > 0 {
        rows += rows_of(&lines[first - 1]);
        if rows > height {
            break;
        }
        first -= 1;
    }
    // One line taller than the pane: it is shown from its start.
    first.min(lines.len().saturating_sub(1))
}

/// The rows of a diff as a pane of `area_height` (borders included)
/// and of any width shows them, nothing cut or wrapped: for the tests.
#[cfg(test)]
pub fn render_diff_window(lines: &[String], scroll: usize, area_height: u16) -> Vec<Line<'static>> {
    window(lines, scroll, u16::MAX, area_height.saturating_sub(2), &DiffLook::default()).rows
}

/// The diff of `lines` was just drawn into `area` (a bordered pane) from
/// line `scroll` on. Where real pictures are on
/// (`app::features::pictures`), each picture that is wholly inside the
/// pane is drawn over its half blocks. One that is partly scrolled out
/// stays half blocks: a terminal picture cannot be cut.
///
/// `first_row_of` gives the row of each line from `scroll` on (wrapped
/// lines above a picture push it down); empty = one row a line.
pub fn overlay_pictures(
    frame: &mut ratatui::Frame,
    lines: &[String],
    scroll: usize,
    area: ratatui::layout::Rect,
    first_row_of: &[u16],
) {
    use crate::git::binary::{PICTURE_ROW, PICTURE_SOURCE};
    let inner = ratatui::layout::Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    };
    // Pictures are made for the pane they are shown in (`git::binary`).
    crate::git::binary::PANE.store(
        u32::from(inner.width) << 16 | u32::from(inner.height),
        std::sync::atomic::Ordering::Relaxed,
    );
    let shown = lines.iter().enumerate().skip(scroll).take(usize::from(inner.height));
    for (index, line) in shown {
        // Wrapped lines above took its place: it is not in the pane.
        if !first_row_of.is_empty() && index - scroll >= first_row_of.len() {
            break;
        }
        if !line.starts_with(PICTURE_ROW) {
            continue;
        }
        // `<source> <column> <columns> <rows>` per picture of the row.
        for note in line.split(PICTURE_SOURCE).skip(1) {
            let fields: Vec<&str> = note.split('\u{3}').collect();
            let [source, column, columns, rows] = fields[..] else {
                continue;
            };
            let (Ok(column), Ok(columns), Ok(rows)) =
                (column.parse::<u16>(), columns.parse::<u16>(), rows.parse::<u16>())
            else {
                continue;
            };
            let place = ratatui::layout::Rect {
                x: inner.x + column,
                y: inner.y
                    + first_row_of.get(index - scroll).copied().unwrap_or((index - scroll) as u16),
                width: columns,
                height: rows,
            };
            // Not wholly inside the pane: the half blocks stay.
            if place.right() > inner.right() || place.bottom() > inner.bottom() {
                continue;
            }
            crate::app::features::pictures::with_picture(source, columns, rows, |picture| {
                frame.render_widget(ratatui_image::Image::new(picture), place);
            });
        }
    }
}

/// A colour of a picture as this terminal can show it: as it is with
/// true colour, else the nearest of the 216 colours of the 256 palette.
fn picture_colour(hex: &str, true_colour: bool) -> Option<Color> {
    let part = |at: usize| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok();
    let (r, g, b) = (part(0)?, part(2)?, part(4)?);
    Some(match true_colour {
        true => Color::Rgb(r, g, b),
        false => {
            // The 6x6x6 cube of the palette has these levels, not even
            // steps; a grey is nearer on the ramp of 24 greys after it.
            const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
            let step = |c: u8| {
                (0..6u8).min_by_key(|level| (i16::from(LEVELS[usize::from(*level)]) - i16::from(c)).abs()).unwrap_or(0)
            };
            let (low, high) = (r.min(g).min(b), r.max(g).max(b));
            if high - low < 12 && (8..=238).contains(&low) {
                Color::Indexed(232 + (u16::from(low).saturating_sub(8) / 10).min(23) as u8)
            } else {
                Color::Indexed(16 + 36 * step(r) + 6 * step(g) + step(b))
            }
        }
    })
}

/// A row of a picture (`git::binary::PICTURE_ROW`): per cell an upper
/// half block in the colour of the upper pixel on the colour of the lower.
fn picture_row(cells: &str, true_colour: bool) -> Line<'static> {
    // After the cells of a first row: where the whole picture is (for
    // `overlay_pictures`), not something to draw.
    let cells = cells.split(crate::git::binary::PICTURE_SOURCE).next().unwrap_or("");
    let mut spans = Vec::with_capacity(cells.len() / 12);
    let mut at = 0;
    while let Some(cell) = cells.get(at..at + 12) {
        at += 12;
        spans.push(
            match (picture_colour(&cell[..6], true_colour), picture_colour(&cell[6..], true_colour)) {
                (Some(upper), Some(lower)) => {
                    Span::styled("\u{2580}", Style::default().fg(upper).bg(lower))
                }
                // An empty cell (dashes), or a row that is not what it should be.
                _ => Span::raw(" "),
            },
        );
    }
    Line::from(spans)
}

/// Does the terminal say it shows 24-bit colours?
fn true_colour() -> bool {
    static KNOWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *KNOWN.get_or_init(|| {
        std::env::var("COLORTERM").is_ok_and(|value| value == "truecolor" || value == "24bit")
    })
}

/// The colour of a diff line, by what it is: added, removed, hunk
/// header, file header, binary file note, the loading placeholder.
fn line_style(line: &str) -> Style {
    if line == "Loading commit data..." {
        Style::default().fg(crate::ui::helpers::MUTED)
    // `+++` / `---` are file headers, not added or removed lines.
    } else if line.starts_with('+') && !line.starts_with("+++") {
        Style::default().fg(Color::Green)
    } else if line.starts_with('-') && !line.starts_with("---") {
        Style::default().fg(Color::Red)
    } else if line.starts_with('@') {
        Style::default().fg(Color::Cyan)
    // A binary file: its name, the version before and the one
    // after (`git::binary`), in the colours of a diff.
    } else if line.starts_with("Binary file ") {
        Style::default().fg(Color::Yellow)
    } else if line.starts_with("  before  ") {
        Style::default().fg(Color::Red)
    } else if line.starts_with("  after   ") {
        Style::default().fg(Color::Green)
    } else if line.starts_with("diff")
        || line.starts_with("index")
        || line.starts_with("+++")
        || line.starts_with("---")
    {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default()
    }
}

/// A diff line that is safe to draw: tabs become four spaces, and any other
/// control character becomes the replacement character — a file's bytes must not reach the
/// terminal as escape sequences.
fn sanitize_diff_line(line: &str) -> String {
    let mut sanitized = String::with_capacity(line.len());
    for character in line.chars() {
        match character {
            '\t' => sanitized.push_str("    "),
            character if character.is_control() => sanitized.push('\u{fffd}'),
            character => sanitized.push(character),
        }
    }
    sanitized
}

#[cfg(test)]
mod tests {
    use super::{render_diff_window, sanitize_diff_line};

    /// With real pictures on, a picture that is wholly in the pane is
    /// handed to the terminal (here: as sixel, an escape sequence in its
    /// first cell); one that is partly scrolled out stays half blocks, and
    /// with real pictures off nothing is drawn over them.
    #[test]
    fn whole_pictures_are_drawn_by_the_terminal() {
        use crate::app::features::pictures;
        use crate::git::refs::testing::{repo, run};
        use ratatui::{Terminal, backend::TestBackend, layout::Rect, widgets::{Block, Borders, Paragraph}};
        let dir = repo("overlay");
        image::RgbImage::from_pixel(40, 40, image::Rgb([200, 30, 30])).save(dir.join("red.png")).unwrap();
        run(&dir, &["add", "."]);
        run(&dir, &["commit", "-qm", "a picture"]);
        let text = crate::git::get_commit_diff(&dir, "HEAD").unwrap();
        let lines: Vec<String> = text.lines().map(String::from).collect();
        let first = lines.iter().position(|line| line.starts_with('\u{1}')).unwrap();
        // The cell where the picture starts, for a scroll position.
        let cell_at = |scroll: usize| -> String {
            let area = Rect::new(0, 0, 80, 30);
            let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
            terminal
                .draw(|frame| {
                    let pane = Paragraph::new(render_diff_window(&lines, scroll, area.height))
                        .block(Block::default().borders(Borders::ALL));
                    frame.render_widget(pane, area);
                    super::overlay_pictures(frame, &lines, scroll, area, &[]);
                })
                .unwrap();
            // Border, then the margin of two cells.
            let y = 1 + first.saturating_sub(scroll) as u16;
            terminal.backend().buffer()[(3, y)].symbol().to_string()
        };
        pictures::stop();
        assert_eq!(cell_at(0), "\u{2580}", "off: the half blocks");
        pictures::start_for_test(&dir, ratatui_image::picker::ProtocolType::Sixel);
        assert!(cell_at(0).contains("\u{1b}P"), "in view: a sixel sequence, not {:?}", cell_at(0));
        // Scrolled so that its first rows are above the pane: the rows
        // that are left are half blocks.
        assert_eq!(cell_at(first + 3), "\u{2580}");
        pictures::stop();
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A picture row becomes half blocks: the upper pixel is the
    /// foreground, the lower the background; dashes are an empty cell.
    /// Without true colour the nearest palette colour is used.
    #[test]
    fn picture_rows_are_drawn_as_half_blocks() {
        use ratatui::style::Color;
        let row = super::picture_row("------------ff000000ff00", true);
        assert_eq!(row.spans.len(), 2);
        assert_eq!(row.spans[0].content, " ");
        assert_eq!(row.spans[1].content, "\u{2580}");
        assert_eq!(row.spans[1].style.fg, Some(Color::Rgb(255, 0, 0)));
        assert_eq!(row.spans[1].style.bg, Some(Color::Rgb(0, 255, 0)));
        let row = super::picture_row("ff0000ffffff", false);
        assert_eq!(row.spans[0].style.fg, Some(Color::Indexed(196)), "pure red of the cube");
        assert_eq!(row.spans[0].style.bg, Some(Color::Indexed(231)), "white of the cube");
        // A dark grey is a grey of the ramp, not the cube's lightest dark.
        let row = super::picture_row("1e1e1e5f8787", false);
        assert_eq!(row.spans[0].style.fg, Some(Color::Indexed(234)));
        assert_eq!(row.spans[0].style.bg, Some(Color::Indexed(66)), "95,135,135 is a level of the cube");
        // In a diff: found by its first character, drawn as a row.
        let lines = vec!["text".to_string(), format!("{}0000ff0000ff", crate::git::binary::PICTURE_ROW)];
        let drawn = render_diff_window(&lines, 0, 6);
        assert_eq!(drawn[1].spans[0].content, "\u{2580}");
    }

    /// `count` lines: "line 0", "line 1", …
    fn sample(count: usize) -> Vec<String> {
        (0..count).map(|i| format!("line {i}")).collect()
    }

    fn texts(lines: &[ratatui::text::Line<'static>]) -> Vec<String> {
        lines.iter().map(|line| line.to_string()).collect()
    }

    /// A tab is four spaces; an escape character is replaced, so the
    /// sequence after it is plain text.
    #[test]
    fn sanitizes_terminal_control_characters() {
        assert_eq!(sanitize_diff_line("\tline\x1b[31m"), "    line\u{fffd}[31m");
    }

    #[test]
    fn window_starts_at_the_scroll_offset_and_fits_the_borders() {
        let lines = sample(100);
        // height 6 => 4 rows inside the block borders
        assert_eq!(
            texts(&render_diff_window(&lines, 10, 6)),
            ["line 10", "line 11", "line 12", "line 13"]
        );
    }

    #[test]
    fn window_stops_at_the_last_line() {
        let lines = sample(12);
        assert_eq!(
            texts(&render_diff_window(&lines, 10, 10)),
            ["line 10", "line 11"]
        );
    }

    /// A scroll beyond the text, a pane of borders only, no text: no lines.
    #[test]
    fn window_is_empty_past_the_end_or_without_room() {
        let lines = sample(12);
        assert!(render_diff_window(&lines, 99, 10).is_empty());
        assert!(render_diff_window(&lines, 0, 2).is_empty());
        assert!(render_diff_window(&[], 0, 10).is_empty());
    }
}

#[cfg(test)]
mod label_and_colour_tests {
    use super::{render_diff_window, scroll_label};
    use ratatui::style::Color;

    /// The title of a pane says where it is: how far (per cent of the last
    /// line shown), the lines shown, the lines there are.
    #[test]
    fn scroll_label_says_which_lines_of_how_many_are_shown() {
        // A pane of 12 rows shows 10 lines.
        assert_eq!(scroll_label(0, 100, 12), "10% - 1:10 / 100");
        assert_eq!(scroll_label(45, 100, 12), "55% - 46:55 / 100");
        assert_eq!(scroll_label(90, 100, 12), "100% - 91:100 / 100");
        assert_eq!(scroll_label(0, 4, 12), "100% - 1:4 / 4", "everything fits");
        assert_eq!(scroll_label(0, 1, 12), "100% - 1:1 / 1");
    }

    /// No text; a pane without a row inside; a position beyond the text.
    #[test]
    fn scroll_label_copes_with_nothing_to_show_and_nowhere_to_show_it() {
        assert_eq!(scroll_label(0, 0, 12), "0% - 0/0");
        assert_eq!(scroll_label(7, 0, 12), "0% - 0/0");
        // Only the border fits: the line the pane is at.
        assert_eq!(scroll_label(4, 10, 2), "50% - 5:5 / 10");
        assert_eq!(scroll_label(4, 10, 0), "50% - 5:5 / 10");
        // A position beyond the text names the last line, not a line
        // that is not there.
        assert_eq!(scroll_label(500, 10, 2), "100% - 10:10 / 10");
    }

    /// Added green, removed red, hunk header cyan, file header yellow, the
    /// rest plain; the placeholder muted.
    #[test]
    fn diff_lines_are_coloured_by_what_they_are() {
        let lines: Vec<String> = [
            "diff --git a/a.rs b/a.rs",
            "index 1..2 100644",
            "--- a/a.rs",
            "+++ b/a.rs",
            "@@ -1 +1 @@",
            "-removed",
            "+added",
            " context",
            "Loading commit data...",
            "Binary file logo.png",
            "  before  10 KB",
            "  after   12 KB",
        ]
        .map(String::from)
        .to_vec();
        let drawn = render_diff_window(&lines, 0, 20);
        let colours: Vec<Option<Color>> = drawn
            .iter()
            .map(|line| line.spans[0].style.fg)
            .collect();
        assert_eq!(
            colours,
            [
                Some(Color::Yellow),
                Some(Color::Yellow),
                Some(Color::Yellow),
                Some(Color::Yellow),
                Some(Color::Cyan),
                Some(Color::Red),
                Some(Color::Green),
                None,
                Some(crate::ui::helpers::MUTED),
                Some(Color::Yellow),
                Some(Color::Red),
                Some(Color::Green),
            ]
        );
        assert_eq!(drawn[6].spans[0].content, "+added", "the text is as it was");
    }
}

// ── Tests: sideways, line numbers, wrapping ─────────────────────────────────

#[cfg(test)]
mod look_tests {
    use super::{diff_label, last_scroll, line_numbers, render_diff_pane, window};
    use crate::app::models::DiffLook;
    use ratatui::{
        Terminal,
        backend::TestBackend,
        layout::Rect,
        widgets::{Block, Borders},
    };

    /// A diff of one file with two hunks, as `git show` prints it.
    fn two_hunks() -> Vec<String> {
        [
            "commit 1234",
            "",
            "diff --git a/a.rs b/a.rs",
            "index 111..222 100644",
            "--- a/a.rs",
            "+++ b/a.rs",
            "@@ -10,4 +10,5 @@ fn first()",
            " ten",
            "-eleven",
            "+eleven, changed",
            "+a new line",
            " twelve",
            " thirteen",
            "@@ -40,2 +41,2 @@",
            " forty",
            "--- a line that starts with two dashes, removed",
            "+forty-one",
            "\\ No newline at end of file",
            "diff --git a/b.rs b/b.rs",
        ]
        .map(String::from)
        .to_vec()
    }

    /// What a pane of `width` x `height` (borders included) shows.
    fn drawn(lines: &[String], scroll: usize, width: u16, height: u16, look: &mut DiffLook) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                let area = Rect::new(0, 0, width, height);
                let block = Block::default().borders(Borders::ALL);
                render_diff_pane(frame, area, block, lines, scroll, look);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect()
    }

    /// The rows inside the borders, blanks at the end cut.
    fn inside(rows: &[String]) -> Vec<String> {
        rows[1..rows.len() - 1]
            .iter()
            .map(|row| {
                let cells: Vec<char> = row.chars().collect();
                cells[1..cells.len() - 1].iter().collect::<String>().trim_end().to_string()
            })
            .collect()
    }

    /// Old and new numbers follow the hunk headers: context lines have
    /// both, a removed line the old one, an added line the new one;
    /// headers and "\ No newline" have none. A removed line that starts
    /// with dashes is still a removed line.
    #[test]
    fn line_numbers_follow_the_hunk_headers() {
        let lines = two_hunks();
        let numbers = line_numbers(&lines, 0, lines.len());
        let none = (None, None);
        assert_eq!(numbers[..7], [none; 7], "nothing before the first hunk, nor on its header");
        assert_eq!(numbers[7], (Some(10), Some(10)), "context");
        assert_eq!(numbers[8], (Some(11), None), "removed");
        assert_eq!(numbers[9], (None, Some(11)), "added");
        assert_eq!(numbers[10], (None, Some(12)));
        assert_eq!(numbers[11], (Some(12), Some(13)));
        assert_eq!(numbers[12], (Some(13), Some(14)));
        assert_eq!(numbers[13], none, "the second header");
        assert_eq!(numbers[14], (Some(40), Some(41)));
        assert_eq!(numbers[15], (Some(41), None), "removed, though it looks like a file header");
        assert_eq!(numbers[16], (None, Some(42)));
        assert_eq!(numbers[17], none, "no newline note");
        assert_eq!(numbers[18], none, "the next file");
    }

    /// A window that starts in the middle of a hunk has the same numbers
    /// as the whole diff has there.
    #[test]
    fn line_numbers_are_right_from_the_middle_of_a_hunk() {
        let lines = two_hunks();
        let all = line_numbers(&lines, 0, lines.len());
        for start in 0..lines.len() {
            assert_eq!(line_numbers(&lines, start, lines.len()), all[start..], "from line {start}");
        }
    }

    /// The numbers stand before the text, old then new, and take no room
    /// when they are off.
    #[test]
    fn numbers_are_drawn_before_the_text() {
        let lines = two_hunks();
        let mut look = DiffLook { numbers: true, ..Default::default() };
        let rows = inside(&drawn(&lines, 6, 60, 9, &mut look));
        assert_eq!(rows[0], "        @@ -10,4 +10,5 @@ fn first()");
        assert_eq!(rows[1], " 10  10  ten");
        assert_eq!(rows[2], " 11     -eleven");
        assert_eq!(rows[3], "     11 +eleven, changed");
        assert_eq!(look.gutter, 8, "two numbers of three digits, a blank after each");
        let rows = inside(&drawn(&lines, 6, 60, 9, &mut DiffLook::default()));
        assert_eq!(rows[1], " ten");
    }

    /// Cut at the left by the sideways position, which stops where the
    /// longest line on screen ends at the right border; the border says
    /// from which column. Another text starts at the first column again.
    #[test]
    fn a_diff_scrolls_sideways_and_stops_at_its_longest_line() {
        let long: String = ('a'..='z').cycle().take(52).collect();
        let lines = vec!["short".to_string(), format!("+{long}")];
        let mut look = DiffLook { shift: 8, ..Default::default() };
        // Shown for this text already: the position is kept.
        look.shown = (lines.as_ptr() as usize, lines.len());
        let rows = drawn(&lines, 0, 22, 4, &mut look);
        assert_eq!(inside(&rows), ["", "hijklmnopqrstuvwxyza"]);
        assert!(rows[3].contains("\u{2039} col 9"), "{:?}", rows[3]);
        // Far to the right: the end of the longest line at the border.
        look.shift = usize::MAX;
        let rows = inside(&drawn(&lines, 0, 22, 4, &mut look));
        assert_eq!(look.shift, 53 - 20);
        assert_eq!(rows[1], "ghijklmnopqrstuvwxyz");
        // Another text: from the first column, no mark on the border.
        let other = vec!["other".to_string()];
        let rows = drawn(&other, 0, 22, 4, &mut look);
        assert_eq!((look.shift, inside(&rows)[0].as_str()), (0, "other"));
        assert!(!rows[3].contains('\u{2039}'));
    }

    /// A long line goes on in the next rows, each marked at its start;
    /// the line after it follows; nothing is lost. Sideways there is
    /// nothing to do.
    #[test]
    fn long_lines_are_wrapped_onto_marked_rows() {
        let lines = vec![
            "+0123456789abcdefghijklmnop".to_string(),
            " next".to_string(),
        ];
        let mut look = DiffLook { wrap: true, shift: 5, ..Default::default() };
        let rows = inside(&drawn(&lines, 0, 12, 7, &mut look));
        assert_eq!(rows, ["+012345678", "\u{21aa}9abcdefgh", "\u{21aa}ijklmnop", " next", ""]);
        assert_eq!(look.shift, 0);
        // With numbers: the mark stands under the sign, after the numbers.
        let hunk = vec!["@@ -1 +1 @@".to_string(), "+0123456789abcdefghijklmnop".to_string()];
        let mut look = DiffLook { wrap: true, numbers: true, ..Default::default() };
        let rows = inside(&drawn(&hunk, 0, 22, 6, &mut look));
        assert_eq!(rows[1], "      1 +0123456789a");
        assert_eq!(rows[2], "        \u{21aa}bcdefghijkl");
    }

    /// With wrapped lines the pane scrolls as far as the last line on its
    /// last row, and the title counts the lines that are really shown.
    #[test]
    fn a_wrapped_diff_can_be_read_to_its_end() {
        let mut lines: Vec<String> = (0..20).map(|n| format!(" line {n}")).collect();
        lines.push(format!("+{}", "x".repeat(25)));
        lines.push(" last".to_string());
        let area = Rect::new(0, 0, 12, 7);
        let plain = DiffLook::default();
        assert_eq!(last_scroll(&lines, area, &plain), 22 - 5);
        assert_eq!(diff_label(&lines, 17, area, &plain), "100% - 18:22 / 22");
        // Wrapped: the long line takes three of the five rows.
        let mut wrapped = DiffLook { wrap: true, ..Default::default() };
        let last = last_scroll(&lines, area, &wrapped);
        assert_eq!(last, 19);
        let rows = inside(&drawn(&lines, last, 12, 7, &mut wrapped));
        assert_eq!(rows[0], " line 19");
        assert_eq!(rows[4], " last", "the last line on the last row");
        assert_eq!(diff_label(&lines, last, area, &wrapped), "100% - 20:22 / 22");
        assert_eq!(diff_label(&lines, 0, area, &wrapped), "22% - 1:5 / 22");
    }

    /// No text at all, one line, a pane without a row inside, a scroll
    /// past the end: every combination of wrapping and numbers draws.
    #[test]
    fn empty_and_tiny_panes_are_drawn_whatever_the_look() {
        let one = ["@@ -1 +1 @@".to_string()];
        for lines in [&[][..], &one[..], &two_hunks()[..]] {
            for (wrap, numbers) in [(false, false), (true, false), (false, true), (true, true)] {
                for (width, height) in [(40, 10), (3, 3), (2, 2), (1, 1), (10, 2)] {
                    for scroll in [0, 1, 5, 500] {
                        let mut look = DiffLook { wrap, numbers, shift: 3, ..Default::default() };
                        drawn(lines, scroll, width, height, &mut look);
                        let area = Rect::new(0, 0, width, height);
                        diff_label(lines, scroll, area, &look);
                        assert!(last_scroll(lines, area, &look) <= lines.len());
                    }
                }
            }
        }
    }

    /// A frame is laid out from the lines on screen only: a diff of two
    /// million lines costs what a short one does.
    #[test]
    fn a_frame_does_not_walk_the_whole_diff() {
        let mut lines: Vec<String> = vec!["@@ -1,2000000 +1,2000000 @@".to_string()];
        lines.extend((0..2_000_000).map(|n| format!(" line {n} {}", "x".repeat(40))));
        let look = DiffLook { wrap: true, numbers: true, ..Default::default() };
        let started = std::time::Instant::now();
        for _ in 0..20 {
            let shown = window(&lines, 5, 30, 20, &look);
            assert_eq!(shown.rows.len(), 20);
        }
        // Twenty frames near the top of the hunk.
        assert!(started.elapsed().as_millis() < 200, "{:?}", started.elapsed());
    }
}
