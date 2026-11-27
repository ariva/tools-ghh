//! Drawing of a diff, shared by every pane that shows one: the scroll
//! label of the title, the coloured lines of the viewport, and pictures
//! (as half blocks, or handed to the terminal).

use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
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

/// Style only the diff lines that fit the visible viewport.
///
/// `area_height` is the full widget height, borders included. Callers render the
/// result at scroll offset 0 — the window itself carries the offset, so the cost
/// of a frame stays proportional to the viewport instead of the whole diff.
pub fn render_diff_window(lines: &[String], scroll: usize, area_height: u16) -> Vec<Line<'static>> {
    let visible = area_height.saturating_sub(2) as usize;
    if visible == 0 {
        return Vec::new();
    }
    let start = scroll.min(lines.len());
    let end = start.saturating_add(visible).min(lines.len());
    render_diff_lines(&lines[start..end])
}

/// The diff of `lines` was just drawn into `area` (a bordered pane) from
/// line `scroll` on. Where real pictures are on
/// (`app::features::pictures`), each picture that is wholly inside the
/// pane is drawn over its half blocks. One that is partly scrolled out
/// stays half blocks: a terminal picture cannot be cut.
pub fn overlay_pictures(frame: &mut ratatui::Frame, lines: &[String], scroll: usize, area: ratatui::layout::Rect) {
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
                y: inner.y + (index - scroll) as u16,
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

/// One styled line per diff line, coloured by what it is: added, removed,
/// hunk header, file header, binary file note, the loading placeholder.
/// A picture row becomes half blocks.
fn render_diff_lines(lines: &[String]) -> Vec<Line<'static>> {
    lines
        .iter()
        .map(|line| {
            if let Some(cells) = line.strip_prefix(crate::git::binary::PICTURE_ROW) {
                return picture_row(cells, true_colour());
            }
            let style = if line == "Loading commit data..." {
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
            };
            Line::from(Span::styled(sanitize_diff_line(line), style))
        })
        .collect()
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
                    super::overlay_pictures(frame, &lines, scroll, area);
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
