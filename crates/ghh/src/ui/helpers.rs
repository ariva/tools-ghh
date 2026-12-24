//! Small drawing helpers shared by the screens and popups: the quiet
//! colour, the ASCII fallback for glyphs, cutting text to a width, the
//! title line of the numbered views, search-hit and question highlighting,
//! word geometry for the mouse selection, and the one-line input pieces.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::sync::atomic::{AtomicBool, Ordering};

/// The quiet colour: field labels, hints, dividers, the border of a pane
/// without focus. A fixed mid gray (xterm 246, #949494), not the
/// terminal's "dark gray", which is close to black in many colour schemes
/// and hard to read. It has one name so that the UI uses nothing else.
pub const MUTED: Color = Color::Indexed(246);

/// ASCII symbol fallback (--ascii / GHH_ASCII=1) for terminals or fonts that
/// butcher the Unicode graph glyphs. Set once at startup, read per glyph.
pub static ASCII_SYMBOLS: AtomicBool = AtomicBool::new(false);

/// True when the ASCII fallback is on.
pub fn ascii_symbols() -> bool {
    ASCII_SYMBOLS.load(Ordering::Relaxed)
}

/// In front of what is marked to compare; drawn through `display_glyph`.
pub const MARKED: char = '\u{25C6}';

/// The cell of a sign in a list row. A blank one has no colour: on the
/// selected row it would be drawn as a coloured block.
pub fn sign_cell(sign: char, color: Color) -> Span<'static> {
    match sign {
        ' ' => Span::raw(" "),
        _ => Span::styled(sign.to_string(), Style::default().fg(color)),
    }
}

/// Map a graph glyph to its ASCII stand-in when the fallback is active.
pub fn display_glyph(ch: char) -> char {
    if !ascii_symbols() {
        return ch;
    }
    match ch {
        '\u{25CF}' => 'o',               // ● commit
        '\u{25CB}' => 'O',               // ○ HEAD commit
        '\u{25C6}' => '#',               // ◆ marked to compare
        '\u{25BC}' => 'v',               // ▼ merge (expanded)
        '\u{25BA}' => '>',               // ► merge (collapsed)
        '\u{256D}' | '\u{256F}' => '/',  // ╭ ╯
        '\u{256E}' | '\u{2570}' => '\\', // ╮ ╰
        '\u{2502}' | '\u{250A}' => '|',  // │ ┊
        '\u{2500}' => '-',               // ─
        '\u{2524}' => '+',               // ┤
        '\u{2191}' => '^',               // ↑
        '\u{2193}' => 'v',               // ↓
        other => other,
    }
}

// ── Geometry and cutting text to a width ────────────────

/// A popup area in the middle of `r`: `percent_x` percent of its width,
/// `height` rows (no more than `r` has).
pub fn centered_rect(percent_x: u16, height: u16, r: Rect) -> Rect {
    let popup_width = r.width * percent_x / 100;
    let popup_x = r.x + r.width.saturating_sub(popup_width) / 2;
    let popup_height = height.min(r.height);
    let popup_y = r.y + r.height.saturating_sub(popup_height) / 2;
    Rect::new(popup_x, popup_y, popup_width, popup_height)
}

/// `s` cut to `max_chars` characters (not bytes), the last three of them
/// `...` when something was cut. A text that fits comes back unchanged.
/// With `max_chars` under 3 a cut text is still the three dots.
pub fn truncate(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let truncated: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{truncated}...")
    }
}

/// Top line of the numbered views, drawn from its layout: the strip with
/// the view on screen highlighted, then the page of key hints that fits
/// (`key: what it does`) in their own colours, with the pagers around it.
pub fn view_title(layout: &crate::app::layout::TitleLayout, current: usize) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut column = 0u16;
    // Fill up to `to` with spaces, then the text: positions come from the
    // layout, so what is drawn is where a click is tested.
    let mut put = |spans: &mut Vec<Span<'static>>, to: u16, text: String, style: Style| {
        if to > column {
            spans.push(Span::raw(" ".repeat(usize::from(to - column))));
        }
        column = to + text.chars().count() as u16;
        spans.push(Span::styled(text, style));
    };
    let view = Style::default().fg(Color::Cyan);
    let quiet = Style::default().fg(MUTED);
    // ── Program name ──
    // The program's name first, as it always was: bold yellow. A click
    // on it opens the About popup.
    put(&mut spans, 0, "\u{2502}".into(), quiet);
    put(
        &mut spans,
        layout.name.0,
        crate::app::layout::APP_NAME.into(),
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
    );
    put(&mut spans, layout.name.1 + 1, "\u{2502}".into(), quiet);
    // ── Strip of views: the one on screen black on cyan ──
    for (index, (text, start, _)) in layout.strip.iter().enumerate() {
        let style = if layout.views.get(index) == Some(&crate::app::features::views::strip_item(current)) {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else if layout.no_repository
            && !(layout.views.get(index)).is_some_and(|view| crate::app::features::views::opens_anywhere(*view))
        {
            quiet
        } else {
            view
        };
        put(&mut spans, *start, text.clone(), style);
    }
    put(&mut spans, layout.divider, "\u{2502}".into(), quiet);
    // ── Key hints of this page, between the pagers ──
    let (prev_mark, next_mark) = crate::app::layout::pager_marks();
    // Pagers in the colour of the views: both are things to click.
    let pager = view.add_modifier(Modifier::BOLD);
    if let Some((start, _)) = layout.prev {
        put(&mut spans, start, prev_mark.into(), pager);
    }
    for (hint, start) in &layout.hints {
        // `key: what it does` — the key in yellow, the rest in gray. A
        // hint without that shape is drawn quiet, as one piece.
        match hint.split_once(": ") {
            Some((key, does)) => {
                put(
                    &mut spans,
                    *start,
                    key.to_string(),
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                );
                let after_key = *start + key.chars().count() as u16;
                put(
                    &mut spans,
                    after_key,
                    format!(": {does}"),
                    Style::default().fg(Color::Gray),
                );
            }
            None => put(&mut spans, *start, hint.clone(), quiet),
        }
    }
    if let Some((start, _)) = layout.next {
        put(&mut spans, start, next_mark.into(), pager);
    }
    Line::from(spans)
}

/// A folder as the Repositories view and the "Repository switched"
/// popup show it: the home folder is `~`.
pub fn short_path(path: &str) -> String {
    let home = crate::settings::home_dir().map(|home| home.to_string_lossy().into_owned()).unwrap_or_default();
    match path.strip_prefix(&home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with(std::path::is_separator)) => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// A file path cut to `room` characters with the file name kept, for every
/// pane that lists files: `.../` and the trailing directories that fit as a
/// whole (`.../features/staging.rs`). A file name too long even for that
/// keeps its end (`...ery_long_name.rs`), where the extension is.
pub fn fit_path(path: &str, room: usize) -> String {
    const MARK: &str = ".../";
    let length = path.chars().count();
    if length <= room {
        return path.to_string();
    }
    // First `/` from the left whose remainder fits = the longest tail.
    // On Windows a `\` too: the root of a repository has them.
    let tail = path
        .match_indices(std::path::is_separator)
        .map(|(at, _)| &path[at + 1..])
        .find(|tail| tail.chars().count() + MARK.len() <= room);
    if let Some(tail) = tail {
        return format!("{MARK}{tail}");
    }
    // No room for the mark itself: the last characters say more than dots.
    let mark = if room > 3 { "..." } else { "" };
    let kept: String = path.chars().skip(length - (room - mark.len())).collect();
    format!("{mark}{kept}")
}

/// Like `truncate`, but when `ranges` (char ranges of search hits) would be
/// cut off, the window shifts so the FIRST hit stays visible, with a leading
/// "..." marking the skipped prefix. Result is at most `max_chars` chars.
pub fn truncate_keeping_match(s: &str, max_chars: usize, ranges: &[(usize, usize)]) -> String {
    let count = s.chars().count();
    let plain_visible = if count <= max_chars {
        max_chars
    } else {
        max_chars.saturating_sub(3)
    };
    // A first hit that starts inside the plain cut needs no window.
    let first = match ranges.first() {
        Some(&(start, _)) if start >= plain_visible => (start, ranges[0].1),
        _ => return truncate(s, max_chars),
    };
    // Too narrow for "..." on both sides and something between them.
    if max_chars < 7 {
        return truncate(s, max_chars);
    }
    // Window: lead-in of a quarter width before the hit, "..." on the left
    // (and right if text continues past the window).
    let body = max_chars - 3;
    let mut window_start = first.0.saturating_sub(body / 4);
    // Near the end of the text: pull the window back so it stays full.
    window_start = window_start.min(count.saturating_sub(body));
    let tail_cut = window_start + body < count;
    let take = if tail_cut { body - 3 } else { body };
    let shown: String = s.chars().skip(window_start).take(take).collect();
    if tail_cut {
        format!("...{shown}...")
    } else {
        format!("...{shown}")
    }
}

/// Split `text` into spans: `base` style everywhere, `hl` over the given
/// char ranges (as produced by `search::match_ranges`). Ranges are taken
/// in order; one that reaches past the text is cut at its end.
pub fn highlight_spans(
    text: &str,
    base: ratatui::style::Style,
    hl: ratatui::style::Style,
    ranges: &[(usize, usize)],
) -> Vec<ratatui::text::Span<'static>> {
    use ratatui::text::Span;
    if ranges.is_empty() {
        return vec![Span::styled(text.to_string(), base)];
    }
    let chars: Vec<char> = text.chars().collect();
    let mut spans = Vec::new();
    let mut pos = 0usize;
    for &(start, end) in ranges {
        let start = start.min(chars.len());
        let end = end.min(chars.len());
        if start > pos {
            spans.push(Span::styled(
                chars[pos..start].iter().collect::<String>(),
                base,
            ));
        }
        if end > start {
            spans.push(Span::styled(
                chars[start..end].iter().collect::<String>(),
                hl,
            ));
        }
        pos = pos.max(end);
    }
    if pos < chars.len() {
        spans.push(Span::styled(chars[pos..].iter().collect::<String>(), base));
    }
    spans
}

/// The `:` bar (`features::go`) on the lower border of `block`, a pane
/// `width` cells wide: the text with its cursor, in red why `Enter` went
/// nowhere, which of the earlier texts it is (`↑` / `↓`), and what can
/// be typed while nothing is.
pub fn go_bar<'a>(
    block: ratatui::widgets::Block<'a>,
    bar: &crate::app::features::go::GoBar,
    width: usize,
) -> ratatui::widgets::Block<'a> {
    const LABEL: &str = " go: ";
    const HINT: &str = " Enter: go  Esc: back ";
    let muted = Style::default().fg(MUTED);
    let walked = bar.walk.as_ref().and_then(|walk| walk.label());
    let said = match (&bar.notice, walked, bar.text.is_empty(), bar.in_diff) {
        (Some(notice), ..) => Span::styled(format!(" \u{b7} {notice} "), Style::default().fg(Color::Red)),
        // Which of the earlier texts this is.
        (None, Some(label), ..) => Span::styled(format!(" \u{b7} {label} "), muted),
        (None, None, true, true) => Span::styled(" line number ", muted),
        (None, None, true, false) => Span::styled(" row, hash, author X, file X, msg X ", muted),
        (None, None, false, _) => Span::raw(" "),
    };
    // A narrow pane has no room for the keys: the text typed and what
    // is said about it come first.
    let fixed = LABEL.len() + said.content.chars().count();
    let hint = if fixed + bar.text.chars().count() + 1 + HINT.len() + 2 <= width { HINT } else { "" };
    // What the border leaves for the text; a long one scrolls.
    let room = width.saturating_sub(fixed + hint.len() + 2).max(4);
    let mut spans = vec![Span::styled(LABEL, Style::default().fg(Color::Yellow))];
    spans.extend(cursor_spans(&bar.text, bar.cursor, room, Style::default()));
    spans.push(said);
    spans.push(Span::styled(hint, muted));
    block.title_bottom(Line::from(spans))
}

#[cfg(test)]
mod highlight_tests {
    use super::{fit_path, highlight_spans, truncate_keeping_match};
    use ratatui::style::{Color, Style};

    /// The terminal's dark gray is in no drawing code: what is quiet is
    /// drawn in `MUTED`. (Text in dark gray was hardly readable.)
    #[test]
    fn no_dark_gray_in_the_ui() {
        let banned = ["Color", "DarkGray"].join("::");
        let ui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
        let mut files = vec![ui];
        let mut checked = 0;
        while let Some(path) = files.pop() {
            if path.is_dir() {
                files.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                assert!(!text.contains(&banned), "{} uses {banned}", path.display());
                checked += 1;
            }
        }
        assert!(checked > 10, "the ui sources were read");
        assert_eq!(super::MUTED, Color::Indexed(246));
    }

    /// A cut path keeps its file name and as many whole trailing
    /// directories as fit, counts characters, and is never wider than
    /// the room.
    #[test]
    fn fit_path_keeps_the_file_name() {
        let path = "crates/ghh/src/app/features/staging.rs";
        assert_eq!(fit_path(path, 80), path, "fits: untouched");
        assert_eq!(fit_path(path, path.len()), path);
        // Whole directories from the right, as many as fit.
        assert_eq!(fit_path(path, 30), ".../app/features/staging.rs");
        assert_eq!(fit_path(path, 24), ".../features/staging.rs");
        assert_eq!(fit_path(path, 14), ".../staging.rs");
        // The name alone does not fit: its end, with the extension.
        assert_eq!(fit_path(path, 10), "...ging.rs");
        assert_eq!(fit_path("a_very_long_file_name.rs", 12), "...e_name.rs");
        // Never longer than the room, down to nothing.
        for room in 0..path.len() {
            assert!(fit_path(path, room).chars().count() <= room, "room {room}");
        }
        assert_eq!(fit_path(path, 3), ".rs");
        // Characters, not bytes.
        assert_eq!(
            fit_path("katalogas/ąčęėįšųū/failas.rs", 14),
            ".../failas.rs"
        );
    }

    /// A hit the plain cut would hide moves the window to it; no hit, a
    /// visible hit or a very narrow width fall back to the plain cut.
    #[test]
    fn truncate_keeping_match_windows_to_first_hit() {
        let text = "prefix prefix prefix TARGET tail";
        // Hit fits in plain truncation -> plain truncate.
        assert_eq!(truncate_keeping_match(text, 40, &[(21, 27)]), text);
        // Hit would be cut off -> window shifts, leading "...", hit visible.
        let windowed = truncate_keeping_match(text, 16, &[(21, 27)]);
        assert!(windowed.contains("TARGET"), "hit visible in {windowed:?}");
        assert!(windowed.starts_with("..."));
        assert!(windowed.chars().count() <= 16);
        // No hits -> plain truncate with trailing "...".
        assert_eq!(truncate_keeping_match(text, 10, &[]), "prefix ...");
        // Degenerate width falls back to plain truncate without panicking.
        assert_eq!(
            truncate_keeping_match(text, 4, &[(21, 27)]).chars().count(),
            4
        );
    }

    /// The text comes back whole, split into base and highlighted spans
    /// at the ranges; no ranges give one span, a range past the end is cut.
    #[test]
    fn highlight_spans_splits_at_ranges() {
        let base = Style::default();
        let hl = Style::default().fg(Color::Yellow);
        let spans = highlight_spans("fix auth bug", base, hl, &[(4, 8)]);
        let parts: Vec<(&str, bool)> = spans
            .iter()
            .map(|s| (s.content.as_ref(), s.style == hl))
            .collect();
        assert_eq!(
            parts,
            vec![("fix ", false), ("auth", true), (" bug", false)]
        );
        // No ranges → single base span, text unchanged.
        let plain = highlight_spans("abc", base, hl, &[]);
        assert_eq!(plain.len(), 1);
        assert_eq!(plain[0].content.as_ref(), "abc");
        // Range clamped to text length.
        let clamped = highlight_spans("ab", base, hl, &[(1, 99)]);
        let text: String = clamped.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "ab");
    }
}

// ── Word geometry for the mouse selection ────────────────
// Read from the drawn buffer: only what is on screen says where a word is.

/// True when the drawn cell holds something other than whitespace. A cell
/// outside the buffer counts as blank.
fn cell_has_text(buffer: &ratatui::buffer::Buffer, column: u16, row: u16) -> bool {
    buffer
        .cell((column, row))
        .is_some_and(|cell| cell.symbol().chars().any(|ch| !ch.is_whitespace()))
}

/// Word bounds around (column,row) within the panel columns: expands over
/// contiguous non-whitespace cells. None when the clicked cell is blank.
pub fn word_bounds_at(
    buffer: &ratatui::buffer::Buffer,
    panel_start_column: u16,
    panel_end_column: u16,
    column: u16,
    row: u16,
) -> Option<(u16, u16)> {
    if !cell_has_text(buffer, column, row) {
        return None;
    }
    let mut start = column;
    let mut end = column;
    while start > panel_start_column && cell_has_text(buffer, start - 1, row) {
        start -= 1;
    }
    while end < panel_end_column && cell_has_text(buffer, end + 1, row) {
        end += 1;
    }
    Some((start, end))
}

/// End column of the next word to the right of `from` on `row` (skips the
/// whitespace gap first). None when only blanks remain up to the panel edge.
pub fn next_word_end(
    buffer: &ratatui::buffer::Buffer,
    panel_end_column: u16,
    row: u16,
    from: u16,
) -> Option<u16> {
    let mut next = from.saturating_add(1);
    while next <= panel_end_column && !cell_has_text(buffer, next, row) {
        next = next.saturating_add(1);
    }
    if next > panel_end_column {
        return None;
    }
    let mut end = next;
    while end < panel_end_column && cell_has_text(buffer, end.saturating_add(1), row) {
        end = end.saturating_add(1);
    }
    Some(end)
}

#[cfg(test)]
mod selection_geometry_tests {
    use super::{next_word_end, word_bounds_at};
    use ratatui::{Terminal, backend::TestBackend, widgets::Paragraph};

    /// A 30x3 screen buffer with `text` drawn from its top left corner.
    fn buffer_with(text: &str) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(30, 3);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| frame.render_widget(Paragraph::new(text), frame.area()))
            .unwrap();
        terminal.backend().buffer().clone()
    }

    /// A click inside a word gives the first and last column of that
    /// word; a click on a blank cell gives nothing.
    #[test]
    fn word_bounds_expand_over_the_word_only() {
        let buffer = buffer_with("fix search bug");
        assert_eq!(
            word_bounds_at(&buffer, 0, 29, 5, 0),
            Some((4, 9)),
            "inside 'search'"
        );
        assert_eq!(
            word_bounds_at(&buffer, 0, 29, 0, 0),
            Some((0, 2)),
            "'fix' at edge"
        );
        assert_eq!(word_bounds_at(&buffer, 0, 29, 3, 0), None, "blank cell");
    }

    /// Growing a selection by a word jumps the gap and lands on the last
    /// column of the next word; after the last word there is nothing.
    #[test]
    fn next_word_end_skips_gap_and_stops_at_word_end() {
        let buffer = buffer_with("fix search bug");
        assert_eq!(
            next_word_end(&buffer, 29, 0, 2),
            Some(9),
            "from 'fix' to end of 'search'"
        );
        assert_eq!(
            next_word_end(&buffer, 29, 0, 9),
            Some(13),
            "to end of 'bug'"
        );
        assert_eq!(
            next_word_end(&buffer, 29, 0, 13),
            None,
            "nothing right of the last word"
        );
    }
}

// ── Questions: colours for what a popup names ────────────────

/// Names of the branches and tags ghh knows, with what each is: the
/// names a question in a popup can be about.
pub type RefKinds = std::collections::HashMap<String, crate::git::RefKind>;

/// Every branch and tag that has a label in the commit list.
pub fn ref_kinds(app: &crate::app::App) -> RefKinds {
    (app.ref_labels.values().flatten())
        .map(|label| (label.name.clone(), label.kind))
        .collect()
}

/// A line of a question (confirm and choice popups) with what it names
/// set off in colour. The text itself is not changed; `base` is the style
/// of everything else.
///
/// - a branch or tag ghh knows: local branch blue, remote branch orange,
///   tag light yellow — also a name the popup had to cut (`feature/lo...`)
///   and a `<remote>/…` branch that does not exist yet (a first push);
/// - a commit hash: yellow;
/// - a commit message (between double quotes): plain, not bold;
/// - the author right after it (`"message" (Author)`): cyan.
pub fn highlight_question(line: &str, refs: &RefKinds, base: Style) -> Vec<Span<'static>> {
    use crate::git::RefKind;
    const LOCAL: Color = Color::Indexed(75);
    const REMOTE: Color = Color::Indexed(172);
    let kind_colour = |kind: &RefKind| match kind {
        RefKind::Branch => LOCAL,
        RefKind::RemoteBranch => REMOTE,
        RefKind::Tag => Color::LightYellow,
    };
    // Remotes: what the known remote branches start with, and `origin`.
    let is_remote = |name: &str| {
        name == "origin"
            || refs.iter().any(|(known, kind)| {
                *kind == RefKind::RemoteBranch
                    && known.split('/').next() == Some(name)
            })
    };
    let mut spans: Vec<Span<'static>> = Vec::new();
    // Text in the base style gathers in `plain` and goes out as one span
    // right before each coloured one (and at the end).
    let mut plain = String::new();
    let flush = |spans: &mut Vec<Span<'static>>, plain: &mut String| {
        if !plain.is_empty() {
            spans.push(Span::styled(std::mem::take(plain), base));
        }
    };
    // A word without what a sentence puts around it: "(main)", "topic?".
    // The colour it gets, or None for an ordinary word.
    let colour_of = |word: &str| -> Option<Color> {
        if let Some(kind) = refs.get(word) {
            return Some(kind_colour(kind));
        }
        // Cut by the popup: the start of exactly the names it could be.
        if let Some(stem) = word.strip_suffix("...").filter(|stem| stem.len() >= 3) {
            let mut kinds = refs
                .iter()
                .filter(|(known, _)| known.starts_with(stem))
                .map(|(_, kind)| kind);
            if let Some(first) = kinds.next() {
                return Some(kind_colour(first));
            }
        }
        // A branch on a remote that is not there yet: `origin/new-branch`.
        if let Some((remote, branch)) = word.split_once('/')
            && !branch.is_empty()
            && is_remote(remote)
        {
            return Some(REMOTE);
        }
        // A commit hash: 7 to 40 hex characters with at least one digit,
        // so a word like "deadbeef" or "accedes" stays plain.
        let hash = (7..=40).contains(&word.len())
            && word.chars().all(|c| c.is_ascii_hexdigit())
            && word.chars().any(|c| c.is_ascii_digit());
        hash.then_some(Color::Yellow)
    };
    let mut rest = line;
    while !rest.is_empty() {
        // A commit message: from one double quote to the next; and the
        // author in brackets right after it.
        if let Some(inner) = rest.strip_prefix('"')
            && let Some(end) = inner.find('"')
        {
            plain.push('"');
            flush(&mut spans, &mut plain);
            spans.push(Span::styled(
                inner[..end].to_string(),
                base.remove_modifier(Modifier::BOLD),
            ));
            plain.push('"');
            rest = &inner[end + 1..];
            if let Some(author) = rest.strip_prefix(" (")
                && let Some(close) = author.find(')')
            {
                plain.push_str(" (");
                flush(&mut spans, &mut plain);
                spans.push(Span::styled(author[..close].to_string(), base.fg(Color::Cyan)));
                plain.push(')');
                rest = &author[close + 1..];
            }
            continue;
        }
        // The next word: up to whitespace, or to a quote inside it.
        let stop = rest
            .char_indices()
            .find(|(at, c)| c.is_whitespace() || (*c == '"' && *at > 0))
            .map_or(rest.len(), |(at, _)| at);
        if stop == 0 {
            // Whitespace, or a quote that opens nothing.
            let c = rest.chars().next().unwrap_or(' ');
            plain.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let word = &rest[..stop];
        rest = &rest[stop..];
        let around: &[char] = &['(', ')', '[', ']', '\'', '?', ',', ':', ';', '!'];
        let core = word.trim_matches(around);
        // A full stop ends a sentence, and is part of a name like v1.2 or
        // of the three that mark a cut name.
        let core = if refs.contains_key(core) || core.ends_with("...") {
            core
        } else {
            core.trim_end_matches('.')
        };
        match (colour_of(core), word.find(core)) {
            (Some(colour), Some(at)) if !core.is_empty() => {
                plain.push_str(&word[..at]);
                flush(&mut spans, &mut plain);
                spans.push(Span::styled(core.to_string(), base.fg(colour)));
                plain.push_str(&word[at + core.len()..]);
            }
            _ => plain.push_str(word),
        }
    }
    flush(&mut spans, &mut plain);
    spans
}

// ── One-line inputs: suggestions row and cursor ────────────────

/// The row of suggestions under an input, as the search popup draws
/// them: the candidates in gray with the typed words picked out, `...`
/// when not all of them fit in `width`. A walk through the history shows
/// where it is instead. A note about the typed text stands before the
/// candidates. Nothing offered: an empty line.
pub fn offer_line(offer: &crate::app::features::input_history::Offer, width: usize) -> Line<'static> {
    let gray = Style::default().fg(Color::Gray);
    if let Some(walking) = &offer.walking {
        return Line::styled(format!("  {}", truncate(walking, width.saturating_sub(2))), gray);
    }
    use crate::app::features::input_history::Note;
    use crate::app::layout::{OfferPiece, offer_parts};
    let hit = Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD);
    let pager = Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD);
    let words: Vec<String> = offer.typed.to_lowercase().split_whitespace().map(String::from).collect();
    let mut spans = Vec::new();
    let mut used = 0;
    for part in offer_parts(offer, width) {
        // The cells between two pieces.
        if part.x > used {
            spans.push(Span::raw(" ".repeat(part.x - used)));
        }
        used = part.x + part.text.chars().count();
        let candidate = match part.piece {
            OfferPiece::Candidate(index) => &offer.candidates[index],
            OfferPiece::Note => {
                let color = match offer.note.as_ref().map(|(kind, _)| kind) {
                    Some(Note::Good) => Color::Green,
                    Some(Note::Bad) => Color::Red,
                    _ => MUTED,
                };
                spans.push(Span::styled(part.text, Style::default().fg(color)));
                continue;
            }
            OfferPiece::Label => {
                spans.push(Span::styled(part.text, gray));
                continue;
            }
            OfferPiece::Prev | OfferPiece::More(_) => {
                spans.push(Span::styled(part.text, pager));
                continue;
            }
        };
        // A git repository among the folders of a path stands out.
        let plain = match offer.repositories.contains(candidate) {
            true => Style::default().fg(Color::Green),
            false => gray,
        };
        // The characters of the candidate that a typed word covers.
        let lower: Vec<char> = part.text.to_lowercase().chars().collect();
        let mut covered = vec![false; lower.len()];
        for word in &words {
            let word: Vec<char> = word.chars().collect();
            if word.is_empty() || word.len() > lower.len() {
                continue;
            }
            for start in 0..=lower.len() - word.len() {
                if lower[start..start + word.len()] == word[..] {
                    covered[start..start + word.len()].fill(true);
                }
            }
        }
        for (at, ch) in part.text.chars().enumerate() {
            let style = if covered.get(at) == Some(&true) { hit } else { plain };
            spans.push(Span::styled(ch.to_string(), style));
        }
    }
    Line::from(spans)
}

/// A one-line input with its cursor, for a field `width` cells wide: the
/// character under the cursor is shown black on yellow (a yellow cell
/// after the last one), and a text longer than the field scrolls so the
/// cursor stays in sight.
pub fn cursor_spans(text: &str, cursor: usize, width: usize, style: Style) -> Vec<Span<'static>> {
    cursor_spans_selecting(text, cursor, None, width, style)
}

/// Selected text of an input and of the message editor: as a selection in
/// a pane, and not the yellow of the cursor.
pub fn selected_style() -> Style {
    Style::default().fg(Color::White).bg(MUTED)
}

/// `cursor_spans` for an input with a selection: the characters from
/// `anchor` to the cursor are drawn selected.
pub fn cursor_spans_selecting(
    text: &str,
    cursor: usize,
    anchor: Option<usize>,
    width: usize,
    style: Style,
) -> Vec<Span<'static>> {
    let (shown, at) = crate::app::editor::line::window(text, cursor, width);
    // The window starts this many characters into the text.
    let start = cursor.min(text.chars().count()) - at;
    let selected = crate::app::editor::line::selection(text, cursor, anchor);
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (index, ch) in shown.chars().chain([' ']).enumerate() {
        let in_text = index < shown.chars().count();
        let style = if index == at {
            Style::default().fg(Color::Black).bg(Color::Yellow)
        } else if selected.is_some_and(|(from, to)| (from..to).contains(&(start + index))) && in_text {
            selected_style()
        } else {
            style
        };
        // After the last character: the cursor's own cell, when it is there.
        if in_text || index == at {
            spans.push(Span::styled(ch.to_string(), style));
        }
    }
    spans
}
