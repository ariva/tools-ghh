//! All screen-geometry math: pane regions, popup rectangles and hit tests.
//!
//! The region functions come in two layers: pure functions that take the
//! screen `area` explicitly (unit-testable without a terminal), and thin
//! `App` wrappers that feed in the live terminal size. The UI and the mouse
//! code both go through these, so they always agree on where each pane is.

use crate::app::App;
use crate::app::models::{Mode, VisibleRow};
use crate::settings::Splits;
use ratatui::layout::{Constraint, Direction, Layout, Rect};

// ── pure geometry (no App, no terminal) ──────────────────────────────────────

/// Vertical skeleton shared by the main screens:
/// title bar / content / details footer / status bar.
pub(crate) fn main_chunks(area: Rect, footer_height: u16) -> std::rc::Rc<[Rect]> {
    Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(5),
            Constraint::Length(footer_height),
            Constraint::Length(1),
        ])
        .split(area)
}

/// Commit list + (optional) diff column. With the diff hidden the list takes
/// the full width and the diff rect is zero-width.
pub(crate) fn commit_list_regions_in(area: Rect, show_diff: bool, splits: Splits) -> (Rect, Rect) {
    let chunks = main_chunks(area, splits.details_height);
    let (list_pct, diff_pct) = if show_diff {
        (splits.list_pct, 100 - splits.list_pct)
    } else {
        (100, 0)
    };
    let mid = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(list_pct),
            Constraint::Percentage(diff_pct),
        ])
        .split(chunks[1]);
    (mid[0], mid[1])
}

/// The diff column: info pane on top; under it the files column and the
/// patch pane.
fn diff_column_parts(area: Rect, splits: Splits) -> (Rect, Rect, Rect) {
    let (_, diff) = commit_list_regions_in(area, true, splits);
    // Top and bottom of the column; then the bottom is cut left and right.
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage(splits.diff_info_pct),
            Constraint::Percentage(100 - splits.diff_info_pct),
        ])
        .split(diff);
    let (files, patch) = files_split(sections[1], splits.files_pct);
    (sections[0], files, patch)
}

/// A Changes pane cut into the Files column (left, `files_pct` percent of
/// it) and the patch. An empty pane gives two empty parts.
pub(crate) fn files_split(pane: Rect, files_pct: u16) -> (Rect, Rect) {
    let files_pct = files_pct.min(100);
    let parts = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(files_pct),
            Constraint::Percentage(100 - files_pct),
        ])
        .split(pane);
    (parts[0], parts[1])
}

/// Info pane (top) and patch pane (bottom) of the diff column.
/// `None` while the diff column is hidden.
pub(crate) fn commit_diff_regions_in(
    area: Rect,
    show_diff: bool,
    splits: Splits,
) -> Option<(Rect, Rect)> {
    show_diff.then(|| {
        let (info, _, patch) = diff_column_parts(area, splits);
        (info, patch)
    })
}

/// The changed files column left of the patch.
pub(crate) fn commit_files_region_in(area: Rect, show_diff: bool, splits: Splits) -> Option<Rect> {
    show_diff.then(|| diff_column_parts(area, splits).1)
}

/// The details footer under the commit list.
pub(crate) fn commit_details_region_in(area: Rect, splits: Splits) -> Rect {
    main_chunks(area, splits.details_height)[2]
}

/// Staging screen: file list, diff, and the one-line commit hint under them.
pub(crate) fn staging_regions_in(area: Rect, splits: Splits) -> (Rect, Rect, Rect) {
    let chunks = main_chunks(area, 1);
    let list_pct = splits.staging.list_pct;
    let mid = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(list_pct),
            Constraint::Percentage(100 - list_pct),
        ])
        .split(chunks[1]);
    (mid[0], mid[1], chunks[2])
}

/// A list, the pane beside it and the details under both, for a view's
/// own sizes. `beside` false: the list has the whole width and the pane
/// beside it is empty (width 0).
fn list_side_details(area: Rect, sizes: crate::settings::PaneSizes, beside: bool) -> (Rect, Rect, Rect) {
    let chunks = main_chunks(area, sizes.details_height);
    let list_pct = if beside { sizes.list_pct } else { 100 };
    let mid = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(list_pct),
            Constraint::Percentage(100 - list_pct),
        ])
        .split(chunks[1]);
    (mid[0], mid[1], chunks[2])
}

/// Stash screen: stash list, patch, and the details pane.
pub(crate) fn stash_regions_in(area: Rect, splits: Splits) -> (Rect, Rect, Rect) {
    list_side_details(area, splits.stashes, true)
}

/// Reflog view: the list of entries, the changes of one, the details.
/// `show_changes` off (`v`): the list takes the whole width.
pub(crate) fn reflog_regions_in(area: Rect, splits: Splits, show_changes: bool) -> (Rect, Rect, Rect) {
    list_side_details(area, splits.reflog, show_changes)
}

/// Compare view: the commits of one side, the changes, the details. The
/// changes are what one came for: shown in a narrow terminal too.
pub(crate) fn compare_regions_in(area: Rect, splits: Splits) -> (Rect, Rect, Rect) {
    list_side_details(area, splits.compare, true)
}

/// Below this width the views strip shows numbers only, with the name
/// of the view on screen spelled out.
const COMPACT_STRIP_BELOW: u16 = 110;

/// The first screen row of the numbered views, laid out for one width:
/// the strip, the page of key hints that fits, and the pagers around it.
/// Drawing (`ui::helpers::view_title`) and click testing both read this.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TitleLayout {
    /// Columns `[start, end)` of the program name, first on the line: a
    /// click on it opens the About popup.
    pub name: (u16, u16),
    /// Text and columns `[start, end)` of each strip item, in strip order.
    pub strip: Vec<(String, u16, u16)>,
    /// The view each strip item goes to. Not `1..`: Options stands
    /// before Undo, and a view the settings hide is left out.
    pub views: Vec<usize>,
    /// No repository is open: the views that need one are drawn gray.
    pub no_repository: bool,
    /// Column of the `│` between strip and hints.
    pub divider: u16,
    /// `‹…`: hints before this page exist.
    pub prev: Option<(u16, u16)>,
    /// Hint items of this page with the column each starts at.
    pub hints: Vec<(String, u16)>,
    /// `…›`: hints after this page exist.
    pub next: Option<(u16, u16)>,
    /// Page shown (clamped to the last one) and how many there are.
    pub page: usize,
    pub pages: usize,
}

/// The program's name at the start of the first line.
pub(crate) const APP_NAME: &str = "ghh";

/// Text of the two pagers.
pub(crate) fn pager_marks() -> (&'static str, &'static str) {
    if crate::ui::helpers::ascii_symbols() {
        ("<..", "..>")
    } else {
        ("\u{2039}\u{2026}", "\u{2026}\u{203a}")
    }
}

/// Whole items only: a hint that does not fit goes to the next page, it
/// is never cut. Every page shows at least one hint, so paging forward
/// reaches the last one at any width.
pub(crate) fn title_layout(
    current: usize,
    views: &[usize],
    hints: &[String],
    width: u16,
    page: usize,
) -> TitleLayout {
    let len = |text: &str| text.chars().count() as u16;
    let compact = width < COMPACT_STRIP_BELOW;
    // ── the strip: one item per view ──
    let mut strip = Vec::new();
    // "│ ghh │ " comes first: the name between two dividers, then the views.
    let name = (2, 2 + len(APP_NAME));
    let mut column = name.1 + 3;
    for &view in views {
        let label = crate::app::features::views::strip_label(view);
        let key = crate::app::features::views::VIEW_KEYS[view - 1];
        let text = if compact && view != current {
            format!("{key}")
        } else {
            format!("{key} {label}")
        };
        let end = column + len(&text);
        strip.push((text, column, end));
        // Compact: one space between the numbers is enough to tell them apart.
        column = end + if compact { 1 } else { 2 };
    }
    let divider = column;
    let (prev_mark, next_mark) = pager_marks();
    let room = width.saturating_sub(divider + 1);
    // ── the hints: cut into pages ──
    // Split the hints into pages; `starts[p]` is the first hint of page p.
    // `fits(from)`: how many hints a page starting at `from` holds. Each
    // hint costs its text and two cells before it; a page that is not the
    // first also holds the back pager, and one that is not the last must
    // leave room for the forward pager.
    let fits = |from: usize| -> usize {
        let mut used = if from > 0 { 2 + len(prev_mark) } else { 0 };
        let mut taken = 0;
        for (offset, hint) in hints[from..].iter().enumerate() {
            let last = from + offset + 1 == hints.len();
            let need = 2 + len(hint) + if last { 0 } else { 2 + len(next_mark) };
            if used + need > room && taken > 0 {
                break;
            }
            used += 2 + len(hint);
            taken += 1;
        }
        taken
    };
    let mut starts = vec![0usize];
    while let Some(&from) = starts.last() {
        // At least one hint a page, or the loop would never end.
        let next = from + fits(from).max(1);
        if next >= hints.len() {
            break;
        }
        starts.push(next);
    }
    let pages = starts.len();
    let page = page.min(pages - 1);
    let from = starts[page];
    let to = starts.get(page + 1).copied().unwrap_or(hints.len());

    // ── the page asked for: where each of its items is ──
    let mut column = divider + 1;
    let pager = |mark: &str, column: &mut u16| {
        let zone = (*column + 2, *column + 2 + len(mark));
        *column = zone.1;
        zone
    };
    let prev = (page > 0).then(|| pager(prev_mark, &mut column));
    let mut shown = Vec::new();
    for hint in &hints[from..to] {
        shown.push((hint.clone(), column + 2));
        column += 2 + len(hint);
    }
    let next = (page + 1 < pages).then(|| pager(next_mark, &mut column));
    TitleLayout {
        name,
        strip,
        views: views.to_vec(),
        no_repository: false,
        divider,
        prev,
        hints: shown,
        next,
        page,
        pages,
    }
}

/// Undo view: the list and the details under it (ten rows by default:
/// what it was, the steps with their commands, limits and state), less
/// only when the terminal is too short for both.
///
/// Returns the list, the Changes pane beside it and the Details. The
/// Changes pane is empty (width 0) when hidden or when the terminal is
/// narrower than `SIDE_PANES_FROM` columns: the list needs its width.
pub(crate) fn undo_regions_in(area: Rect, splits: Splits, show_changes: bool) -> (Rect, Rect, Rect) {
    let mut sizes = splits.undo;
    // Title row, status row and at least five rows of list stay.
    sizes.details_height = (sizes.details_height)
        .min(area.height.saturating_sub(7))
        .max(3);
    list_side_details(area, sizes, show_changes && area.width >= SIDE_PANES_FROM)
}

/// Options view: the list; beside it, what the selected setting means
/// (zero wide when hidden with `v`); under the list, five rows for the
/// button that restores the defaults: an empty row above and under it.
pub(crate) fn options_regions_in(area: Rect, splits: Splits, show_about: bool) -> (Rect, Rect, Rect) {
    let mut sizes = splits.options;
    // No pane across the screen under the two.
    sizes.details_height = 0;
    let (left, about, _) = list_side_details(area, sizes, show_about);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(5)])
        .split(left);
    (rows[0], about, rows[1])
}

/// "Repository switched" popup in the middle of `area`, and its Close
/// button: on the last row inside the border, where
/// `ui::popups::switched` draws it.
pub(crate) fn switched_popup_rects_in(area: Rect) -> (Rect, Rect) {
    let (width, height) = (64.min(area.width), 12.min(area.height));
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    // Centred in the popup; `intersection`: a popup too small for the
    // button has none to click.
    let button = Rect::new(
        popup.x + popup.width.saturating_sub(9) / 2,
        popup.bottom().saturating_sub(2),
        9,
        1,
    )
    .intersection(popup);
    (popup, button)
}

/// Repositories view, shaped like the Refs screen: the list; beside it
/// the last commits of the selected repository and, under them, the
/// changes of the selected commit; the details.
///
/// The side column is empty (width 0) when hidden with `v` or when the
/// terminal is narrower than `SIDE_PANES_FROM` columns.
pub(crate) fn repos_regions_in(area: Rect, splits: Splits, show_side: bool) -> (Rect, Rect, Rect, Rect) {
    let sizes = splits.repos;
    let (list, beside, details) =
        list_side_details(area, sizes, show_side && area.width >= SIDE_PANES_FROM);
    let side = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage(sizes.top_pct),
            Constraint::Percentage(100 - sizes.top_pct),
        ])
        .split(beside);
    (list, side[0], side[1], details)
}

/// Terminal width from which the Undo and the Refs views have room for
/// the panes beside their list.
const SIDE_PANES_FROM: u16 = 100;

/// Row of the undo list (from the first one drawn) under screen row `y`.
/// `None` on the top or bottom border and above or below the pane.
pub(crate) fn undo_row_at(list_rect: Rect, y: u16) -> Option<usize> {
    let row = y.checked_sub(list_rect.y + 1)?;
    (y + 1 < list_rect.bottom()).then_some(usize::from(row))
}

/// Refs screen: the list; beside it the commits of the selected ref and,
/// under them, the changes of the selected commit; the details.
///
/// The side column is empty (width 0) when hidden with `v` or when the
/// terminal is narrower than `SIDE_PANES_FROM` columns.
pub(crate) fn refs_regions_in(area: Rect, splits: Splits, show_side: bool) -> (Rect, Rect, Rect, Rect) {
    let sizes = splits.refs;
    let (list, beside, details) =
        list_side_details(area, sizes, show_side && area.width >= SIDE_PANES_FROM);
    let side = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage(sizes.top_pct),
            Constraint::Percentage(100 - sizes.top_pct),
        ])
        .split(beside);
    (list, side[0], side[1], details)
}

/// Row of the commits pane (from the first one drawn) under screen row `y`.
pub(crate) fn refs_commit_row_at(commits_rect: Rect, y: u16) -> Option<usize> {
    undo_row_at(commits_rect, y)
}

/// Rows of the refs list pane that are not refs: the top border and the
/// column header under it.
const REFS_LIST_TOP: u16 = 2;

/// List row (from the first one drawn) under screen row `y`; `None` on the
/// border, the header or below the pane.
pub(crate) fn refs_row_at(list_rect: Rect, y: u16) -> Option<usize> {
    let row = y.checked_sub(list_rect.y + REFS_LIST_TOP)?;
    (y + 1 < list_rect.bottom()).then_some(usize::from(row))
}

/// Lines one mouse wheel notch scrolls a bordered pane: three, less in a
/// pane too short to show three new lines without skipping any.
pub(crate) fn pane_wheel_step(rect: Rect) -> usize {
    pane_page_step(rect).min(3)
}

/// Scroll positions the last drawn frame showed, per wheel-scrolled pane.
/// A terminal sends several wheel events per notch and they are all
/// handled before the next frame; measured from here, a burst cannot
/// carry a pane past lines that were never on screen.
#[derive(Default, Clone, Copy)]
pub(crate) struct DrawnScroll {
    /// Commit-info pane and patch pane of the commit list's diff column.
    pub info: usize,
    pub diff: usize,
    /// Details pane of the "Uncommitted changes" row.
    pub details: usize,
    pub staging_diff: usize,
    pub stash_diff: usize,
    pub reflog_diff: usize,
    pub help: usize,
}

/// Where one wheel event takes a pane: `pane_wheel_step` lines from
/// `current`, at most one page away from `drawn`, the position on screen.
pub(crate) fn wheel_target(current: usize, drawn: usize, up: bool, rect: Rect) -> usize {
    let (step, page) = (pane_wheel_step(rect), pane_page_step(rect));
    if up {
        current.saturating_sub(step).max(drawn.saturating_sub(page))
    } else {
        current.saturating_add(step).min(drawn.saturating_add(page))
    }
}

/// Lines a PageUp/PageDown jumps inside a bordered pane.
/// One less than the pane shows, so a line of the old page stays in
/// sight; never less than one.
pub(crate) fn pane_page_step(rect: Rect) -> usize {
    usize::from(rect.height.saturating_sub(2))
        .saturating_sub(1)
        .max(1)
}

/// The cell is inside `rect`, borders included. An empty rect contains
/// nothing.
pub(crate) fn rect_contains(rect: Rect, column: u16, row: u16) -> bool {
    column >= rect.x
        && column < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

/// From this width on the sides of a conflict are beside each other: two
/// panes of 58 columns of text and more.
const CONFLICT_WIDE: u16 = 120;

/// The panes of the conflict editor: ours, then theirs and the result;
/// `None` for those where one pane has it all.
pub(crate) fn conflict_regions_in(area: Rect) -> (Rect, Option<(Rect, Rect)>) {
    // A row of keys above, the status row below.
    let panes = Rect { y: area.y + 1, height: area.height.saturating_sub(2), ..area };
    if area.width < CONFLICT_WIDE {
        return (panes, None);
    }
    let upper = Rect { height: panes.height.div_ceil(2), ..panes };
    let lower = Rect { y: upper.bottom(), height: panes.height - upper.height, ..panes };
    let left = Rect { width: upper.width / 2, ..upper };
    let right = Rect { x: left.right(), width: upper.width - left.width, ..upper };
    (left, Some((right, lower)))
}

// ── App wrappers (live terminal size) ────────────────────────────────────────

// Tests: the terminal size the layout sees, for the test's own thread.
// A test that sets none gets `TEST_SCREEN_DEFAULT`, never the terminal
// that runs the tests: there is none on a build server, and a test that
// passed at a desk failed there.
#[cfg(test)]
thread_local! {
    pub(crate) static TEST_SCREEN: std::cell::Cell<Option<Rect>> =
        const { std::cell::Cell::new(None) };
}

/// The screen of a test that did not set one (`set_screen`).
#[cfg(test)]
const TEST_SCREEN_DEFAULT: Rect = Rect::new(0, 0, 80, 24);

impl App {
    /// The whole terminal as a rect; `None` when its size cannot be read
    /// (no terminal). Every region below is `None` then too.
    pub(crate) fn screen_area() -> Option<Rect> {
        #[cfg(test)]
        return Some(TEST_SCREEN.with(|area| area.get()).unwrap_or(TEST_SCREEN_DEFAULT));
        #[cfg(not(test))]
        {
            let (width, height) = crossterm::terminal::size().ok()?;
            Some(Rect::new(0, 0, width, height))
        }
    }

    /// Kept as an associated function so call sites can use `Self::rect_contains`.
    pub(crate) fn rect_contains(rect: Rect, column: u16, row: u16) -> bool {
        rect_contains(rect, column, row)
    }

    // The regions of each screen for the terminal as it is now; what the
    // tuples hold is said at the `_in` function of the same name above.

    pub(crate) fn commit_list_regions(&self) -> Option<(Rect, Rect)> {
        Some(commit_list_regions_in(
            Self::screen_area()?,
            self.show_commit_diff,
            self.splits,
        ))
    }

    pub(crate) fn commit_diff_regions(&self) -> Option<(Rect, Rect)> {
        commit_diff_regions_in(Self::screen_area()?, self.show_commit_diff, self.splits)
    }

    pub(crate) fn commit_files_region(&self) -> Option<Rect> {
        commit_files_region_in(Self::screen_area()?, self.show_commit_diff, self.splits)
    }

    pub(crate) fn commit_details_region(&self) -> Option<Rect> {
        Some(commit_details_region_in(Self::screen_area()?, self.splits))
    }

    pub(crate) fn undo_regions(&self) -> Option<(Rect, Rect, Rect)> {
        let show = self.undo_view.as_ref().is_some_and(|view| !view.hide_changes);
        Some(undo_regions_in(Self::screen_area()?, self.splits, show))
    }

    pub(crate) fn options_regions(&self) -> Option<(Rect, Rect, Rect)> {
        let show = self.options.as_ref().is_some_and(|view| !view.hide_about);
        Some(options_regions_in(Self::screen_area()?, self.splits, show))
    }

    pub(crate) fn repos_regions(&self) -> Option<(Rect, Rect, Rect, Rect)> {
        let show = self.repos.as_ref().is_some_and(|view| !view.side.side.hidden);
        Some(repos_regions_in(Self::screen_area()?, self.splits, show))
    }

    pub(crate) fn refs_regions(&self) -> Option<(Rect, Rect, Rect, Rect)> {
        let show = self.refs.as_ref().is_some_and(|refs| !refs.side.hidden);
        Some(refs_regions_in(Self::screen_area()?, self.splits, show))
    }

    pub(crate) fn stash_regions(&self) -> Option<(Rect, Rect, Rect)> {
        Some(stash_regions_in(Self::screen_area()?, self.splits))
    }

    pub(crate) fn reflog_regions(&self) -> Option<(Rect, Rect, Rect)> {
        let show = self.reflog.as_ref().is_some_and(|view| !view.hide_changes);
        Some(reflog_regions_in(Self::screen_area()?, self.splits, show))
    }

    pub(crate) fn compare_regions(&self) -> Option<(Rect, Rect, Rect)> {
        Some(compare_regions_in(Self::screen_area()?, self.splits))
    }

    /// The pane of the view on screen that holds a Files column and a
    /// patch side by side: the diff column's lower part in the commit
    /// list, the Changes pane of the Stashes, Undo and Refs views. `None`
    /// in the other views and while that pane is hidden.
    pub(crate) fn files_patch_pane(&self) -> Option<Rect> {
        use crate::app::models::Mode;
        let pane = match self.mode() {
            Mode::Normal | Mode::Squash | Mode::Move => {
                let files = self.commit_files_region()?;
                let (_, patch) = self.commit_diff_regions()?;
                Rect::new(files.x, files.y, files.width + patch.width, files.height)
            }
            Mode::Stash => self.stash_regions()?.1,
            Mode::Reflog => self.reflog_regions()?.1,
            Mode::UndoList => self.undo_regions()?.1,
            Mode::Refs => self.refs_regions()?.2,
            Mode::Repos => self.repos_regions()?.2,
            Mode::Compare => self.compare_regions()?.1,
            _ => return None,
        };
        (pane.width > 0).then_some(pane)
    }

    /// Files column and patch of `files_patch_pane`.
    pub(crate) fn files_patch_regions(&self) -> Option<(Rect, Rect)> {
        Some(files_split(self.files_patch_pane()?, self.splits.files_pct))
    }

    pub(crate) fn staging_regions(&self) -> Option<(Rect, Rect, Rect)> {
        Some(staging_regions_in(Self::screen_area()?, self.splits))
    }

    /// Index into `commits` of the commit drawn at this cell of the list.
    /// `None` on a collapsed-branch row, on "Uncommitted changes" and
    /// where there is no row.
    pub(crate) fn commit_list_commit_at(&self, column: u16, row: u16) -> Option<usize> {
        let visible_idx = self.commit_list_row_at(column, row)?;
        match self.visible.get(visible_idx) {
            Some(VisibleRow::Commit { idx, .. } | VisibleRow::DrillHeader { idx, .. }) => {
                Some(*idx)
            }
            Some(VisibleRow::CollapsedBranch { .. } | VisibleRow::WorkingTree) | None => None,
        }
    }

    /// Page steps of the info pane and of the patch pane; one line each
    /// while the diff column is hidden.
    pub(crate) fn commit_diff_page_steps(&self) -> (usize, usize) {
        self.commit_diff_regions()
            .map(|(info_rect, diff_rect)| (pane_page_step(info_rect), pane_page_step(diff_rect)))
            .unwrap_or((1, 1))
    }

    // ── App impl: popup rectangles ────────────────

    /// The right-click menu: at the clicked cell, as wide as its longest
    /// entry (24 columns at least), moved left and up as far as needed to
    /// stay on screen. `None` when no menu is open.
    pub fn context_menu_rect(&self) -> Option<Rect> {
        let state = self.context_menu.as_ref()?;
        let area = Self::screen_area()?;
        // 9 = what is drawn around a label: the border, " - N [" before
        // it, "]" after; one more for the numbers from 10 on.
        let around = 9 + u16::from(state.actions.len() > 9);
        let width = state
            .actions
            .iter()
            .map(|action| action.text(state.clipboard_available).chars().count() as u16 + around)
            .max()
            .unwrap_or(20)
            .max(24)
            .min(area.width);
        let height = (state.content_line_count() as u16 + 2).min(area.height);
        let max_x = area.width.saturating_sub(width);
        let max_y = area.height.saturating_sub(height);
        Some(Rect::new(
            state.x.min(max_x),
            state.y.min(max_y),
            width,
            height,
        ))
    }

    /// The open message editor: its popup, and the Save and Cancel
    /// buttons on the last row inside the border.
    pub fn multiline_editor_button_rects(&self) -> Option<(Rect, Rect, Rect)> {
        let popup = self.multiline_editor_popup_rect()?;
        let inner = Rect {
            x: popup.x + 1,
            y: popup.y + 1,
            width: popup.width.saturating_sub(2),
            height: popup.height.saturating_sub(2),
        };
        let button_y = inner.y + inner.height.saturating_sub(1);
        let save = Rect::new(inner.x, button_y, 12, 1);
        let cancel = Rect::new(inner.x + 14, button_y, 12, 1);
        Some((popup, save, cancel))
    }

    /// Popup of the message editor that is open (staging, commit edit or
    /// squash); `None` in every other mode. It grows with the text.
    pub fn multiline_editor_popup_rect(&self) -> Option<Rect> {
        let lines = match self.mode() {
            Mode::EditCommitMessage | Mode::EditCommitField | Mode::EditConflict => {
                self.commit_msg_editor.as_ref()?.lines.len()
            }
            Mode::SquashMessage => self.squash_msg.as_ref()?.editor.lines.len(),
            _ => return None,
        };
        Some(multiline_editor_popup_rect_in(lines, matches!(self.mode(), Mode::EditConflict), Self::screen_area()?))
    }

    /// The open confirm question: its popup, and the Yes and No buttons.
    /// `None` when no question is open.
    pub fn confirm_popup_button_rects(&self) -> Option<(Rect, Rect, Rect)> {
        let action = match self.mode() {
            Mode::Confirm(action, _) => action,
            _ => return None,
        };
        // The buttons sit under the prompt; the DANGER row pushes them
        // one row down.
        let popup = confirm_popup_rect_in(
            action.is_dangerous(),
            &action.prompt_lines(),
            Self::screen_area()?,
        );
        let button_y = popup.y
            + action.prompt_lines().len() as u16
            + if action.is_dangerous() { 4 } else { 3 };
        let yes = Rect::new(popup.x + 3, button_y, 7, 1);
        let no = Rect::new(popup.x + 13, button_y, 6, 1);
        Some((popup, yes, no))
    }

    /// The commit-edit popup, while it is the active mode.
    pub fn edit_popup_rect(&self) -> Option<Rect> {
        if !matches!(self.mode(), Mode::Edit) {
            return None;
        }
        Some(edit_popup_rect_in(Self::screen_area()?))
    }

    /// The search popup, while it is the active mode.
    pub fn search_popup_rect(&self) -> Option<Rect> {
        if !matches!(self.mode(), Mode::Search) {
            return None;
        }
        Some(search_popup_rect_in(Self::screen_area()?))
    }

    /// What a click inside the search popup lands on. Geometry mirrors
    /// `render_search_popup`; `search_popup_hit_in` holds the pure math so
    /// tests can pin it without a live terminal.
    pub fn search_popup_hit(&self, column: u16, row: u16) -> Option<SearchPopupHit> {
        let popup = self.search_popup_rect()?;
        // Suggestions line: clicking a candidate fills the active input. The
        // cache holds exactly what the renderer just drew.
        let inner_x = popup.x + 2;
        let inner_y = popup.y + 1;
        if row > inner_y + VISUAL_ROWS
            && row < inner_y + VISUAL_ROWS + 1 + SUGGESTION_LINES
            && column >= inner_x
            && let Some((_, _, _, suggestions)) = &self.search.suggestion_cache
            && !suggestions.is_empty()
        {
            let widths: Vec<u16> = suggestions
                .iter()
                .map(|(c, _)| c.chars().count() as u16)
                .collect();
            let inner_width = popup.width.saturating_sub(4);
            let (placed, more) =
                layout_suggestions(&widths, self.search.suggestion_page_start, inner_width);
            let line = row - (inner_y + VISUAL_ROWS + 1);
            let col = column - inner_x;
            if self.search.suggestion_page_start > 0
                && line == 0
                && (SUGGESTION_INDENT..SUGGESTION_INDENT + 3).contains(&col)
            {
                return Some(SearchPopupHit::SuggestionsPrev);
            }
            if let Some((more_line, more_x)) = more
                && line == more_line
                && col >= more_x
                && col < more_x + 3
            {
                return Some(SearchPopupHit::SuggestionsMore);
            }
            for p in placed {
                if p.line == line && col >= p.x && col < p.x + p.width {
                    return Some(SearchPopupHit::Suggestion(p.index));
                }
            }
        }
        // Everything else (fields, their buttons, the rows under the
        // suggestions) needs no cache: the pure function has it.
        let value_lens: [usize; crate::app::SearchField::ALL.len()] = std::array::from_fn(|i| self.search.values[i].chars().count());
        // [ OR ] hides while the tail segment is empty (an " OR " was just
        // appended) — two joiners in a row make no sense.
        // The place of [ OR ] is kept right after a joiner too (it then
        // shows where the next alternative is typed): [ clear ] stays put.
        let or_button_visible = self.search.or_slot_shown();
        search_popup_hit_in(
            popup,
            self.search.reset_backup.is_some(),
            &value_lens,
            self.search.field.index(),
            self.search.cursor,
            or_button_visible,
            column,
            row,
        )
    }

    /// The help popup, sized for the help text of the current screen;
    /// `None` while help is closed.
    pub fn help_popup_rect(&self) -> Option<Rect> {
        if !self.show_help {
            return None;
        }
        // The help it was opened with, also on another page: the popup
        // keeps its size while one types. A short help grows once, or
        // there would be room for few results.
        let least = if self.help_search.is_some() { 30 } else { 0 };
        Some(help_popup_rect_in(
            self.own_help_lines().len().max(least),
            Self::screen_area()?,
        ))
    }

    /// Something lies over the screen: help, the right-click menu, or a
    /// mode that is drawn as a popup. The About popup is not counted.
    pub fn popup_visible(&self) -> bool {
        self.show_help
            || self.context_menu.is_some()
            || matches!(
                self.mode(),
                Mode::Search
                    | Mode::Edit
                    | Mode::EditCommitMessage
                    | Mode::EditCommitField
                    | Mode::EditConflict
                    | Mode::SquashMessage
                    | Mode::RefChoice
                    | Mode::Confirm(..)
            )
    }

    /// The rect of the popup on top: the menu before help, help before
    /// the popup of the mode. `None` when there is none, and for the
    /// choice popup, which has no rect here.
    pub fn modal_popup_rect(&self) -> Option<Rect> {
        if let Some(popup) = self.context_menu_rect() {
            return Some(popup);
        }
        if let Some(popup) = self.help_popup_rect() {
            return Some(popup);
        }
        match self.mode() {
            Mode::Search => self.search_popup_rect(),
            Mode::Edit => self.edit_popup_rect(),
            Mode::EditCommitMessage | Mode::EditCommitField | Mode::EditConflict | Mode::SquashMessage => {
                self.multiline_editor_popup_rect()
            }
            Mode::Confirm(..) => self.confirm_popup_button_rects().map(|(popup, _, _)| popup),
            _ => None,
        }
    }

    // ── App impl: commit list title row and rows ────────────────

    /// Suffix appended after the breadcrumb (filter indicator, non-clickable).
    pub(crate) fn list_title_suffix(&self) -> String {
        if self.filter_applies() {
            format!(
                "\u{25B8} filtered {} (z: remove) ",
                self.search.matches.len()
            )
        } else {
            String::new()
        }
    }

    /// Breadcrumb layout for the current drill stack in a pane of
    /// `pane_width` — shared by the renderer and mouse hit-testing.
    pub(crate) fn breadcrumb(&self, pane_width: u16) -> BreadcrumbLayout {
        let labels: Vec<String> = self
            .drill_stack
            .iter()
            .map(|frame| {
                format!(
                    "{} ({})",
                    &frame.merge_hash[..frame.merge_hash.len().min(8)],
                    frame.count
                )
            })
            .collect();
        let reserved = self.list_title_suffix().chars().count() + 2;
        breadcrumb_layout(
            &labels,
            self.breadcrumb_start,
            usize::from(pane_width).saturating_sub(reserved),
        )
    }

    /// What a click on the list's title row lands on while drilled in.
    pub(crate) fn breadcrumb_click(&self, column: u16, row: u16) -> Option<BreadcrumbHit> {
        if self.drill_stack.is_empty() {
            return None;
        }
        let (list_rect, _) = self.commit_list_regions()?;
        if row != list_rect.y {
            return None;
        }
        // Block titles start one cell after the pane's left border.
        let col = column.checked_sub(list_rect.x.saturating_add(1))?;
        breadcrumb_hit_in(&self.breadcrumb(list_rect.width), col)
    }

    /// Rows a page key moves the list cursor; ten when the terminal size
    /// is unknown.
    pub(crate) fn commit_list_page_size(&self) -> usize {
        self.commit_list_regions()
            .map(|(list_rect, _)| pane_page_step(list_rect))
            .unwrap_or(10)
    }

    /// Index into `visible` of the list row drawn at this cell. `None` on
    /// the pane's borders, outside it and below the last row.
    pub(crate) fn commit_list_row_at(&self, column: u16, row: u16) -> Option<usize> {
        let (list_rect, _) = self.commit_list_regions()?;
        if !rect_contains(list_rect, column, row) || list_rect.height <= 2 {
            return None;
        }
        let content_top = list_rect.y.saturating_add(1);
        let content_bottom = list_rect
            .y
            .saturating_add(list_rect.height.saturating_sub(1));
        if row < content_top || row >= content_bottom {
            return None;
        }

        // Screen row to list row: add the scroll offset of the list.
        let viewport_row = usize::from(row.saturating_sub(content_top));
        let start = self.list_state.offset();
        let visible_idx = start.saturating_add(viewport_row);
        (visible_idx < self.visible.len()).then_some(visible_idx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 120,
        height: 40,
    };

    const SPLITS: Splits = Splits::DEFAULT;

    #[test]
    fn commit_list_fills_width_without_diff() {
        let (list, diff) = commit_list_regions_in(AREA, false, SPLITS);
        assert_eq!(list.width, 120);
        assert_eq!(diff.width, 0);
    }

    #[test]
    fn commit_list_splits_40_60_with_diff() {
        let (list, diff) = commit_list_regions_in(AREA, true, SPLITS);
        assert_eq!(list.width + diff.width, 120);
        assert_eq!(list.width, 48); // 40 % of 120
        assert_eq!(diff.x, list.right());
    }

    #[test]
    fn commit_list_split_follows_custom_percentage() {
        let custom = Splits {
            list_pct: 25,
            ..SPLITS
        };
        let (list, diff) = commit_list_regions_in(AREA, true, custom);
        assert_eq!(list.width, 30); // 25 % of 120
        assert_eq!(list.width + diff.width, 120);
    }

    /// The Files column and the patch tile a Changes pane; a hidden pane
    /// (width 0) gives no column.
    #[test]
    fn files_split_tiles_a_changes_pane() {
        for (_, pane, _) in [stash_regions_in(AREA, SPLITS), undo_regions_in(AREA, SPLITS, true)] {
            let (files, patch) = files_split(pane, 30);
            assert_eq!((files.x, patch.right()), (pane.x, pane.right()));
            assert_eq!(files.right(), patch.x);
            assert_eq!((files.y, files.height), (pane.y, pane.height));
            assert_eq!((patch.y, patch.height), (pane.y, pane.height));
            assert!(files.width > 0 && files.width < patch.width);
            assert!(files_split(pane, 60).0.width > files.width);
        }
        let (.., changes, _) = refs_regions_in(AREA, SPLITS, true);
        let (files, patch) = files_split(changes, 30);
        assert_eq!(files.width + patch.width, changes.width);
        let (_, hidden, _) = undo_regions_in(AREA, SPLITS, false);
        let (files, patch) = files_split(hidden, 30);
        assert_eq!((files.width, patch.width), (0, 0));
    }

    /// Info pane on top, files and patch side by side under it; no diff
    /// regions while the column is hidden.
    #[test]
    fn diff_regions_stack_inside_diff_column() {
        let (info, patch) = commit_diff_regions_in(AREA, true, SPLITS).unwrap();
        let files = commit_files_region_in(AREA, true, SPLITS).unwrap();
        assert_eq!(info.x, files.x);
        assert_eq!((info.bottom(), info.bottom()), (files.y, patch.y));
        assert!(commit_diff_regions_in(AREA, false, SPLITS).is_none());
        // A custom info percentage moves the boundary.
        let custom = Splits {
            diff_info_pct: 70,
            ..SPLITS
        };
        let (big_info, _) = commit_diff_regions_in(AREA, true, custom).unwrap();
        assert!(big_info.height > info.height);
    }

    /// The Files column is cut out of the patch pane's row: the info
    /// pane keeps the full width of the diff column.
    #[test]
    fn files_column_takes_its_width_from_the_diff_column() {
        let column = SPLITS;
        let (_, diff) = commit_list_regions_in(AREA, true, SPLITS);
        assert!(commit_files_region_in(AREA, false, column).is_none());
        let files = commit_files_region_in(AREA, true, column).unwrap();
        let (info_with, patch_with) = commit_diff_regions_in(AREA, true, column).unwrap();
        let (info, patch) = (
            Rect::new(diff.x, diff.y, diff.width, info_with.height),
            Rect::new(diff.x, patch_with.y, diff.width, patch_with.height),
        );
        assert_eq!(info_with, info, "info pane keeps the full width");
        assert_eq!(
            (files.x, files.y, files.height),
            (patch.x, patch.y, patch.height)
        );
        assert_eq!(files.right(), patch_with.x);
        assert_eq!(files.width + patch_with.width, patch.width);
        // A dragged border changes the share.
        let wide = Splits {
            files_pct: 60,
            ..column
        };
        assert!(commit_files_region_in(AREA, true, wide).unwrap().width > files.width);
    }

    #[test]
    fn panes_share_the_content_row_band() {
        // List/diff and the details footer must tile the vertical space
        // between the title bar (1 row) and status bar (1 row).
        let (list, _) = commit_list_regions_in(AREA, true, SPLITS);
        let details = commit_details_region_in(AREA, SPLITS);
        assert_eq!(list.y, 1);
        assert_eq!(details.y, list.bottom());
        assert_eq!(details.height, 8);
        assert_eq!(details.bottom(), 39); // status bar takes the last row
    }

    #[test]
    fn staging_regions_tile_the_screen() {
        let (files, diff, hint) = staging_regions_in(AREA, SPLITS);
        assert_eq!(files.y, 1);
        assert_eq!(files.width + diff.width, 120);
        assert_eq!(hint.height, 1);
        assert_eq!(hint.y, files.bottom());
    }

    /// A wheel notch never moves further than a page: in a pane with one
    /// or two text rows it would skip lines the user never saw.
    #[test]
    fn wheel_step_is_three_lines_but_never_more_than_a_page() {
        let pane = |height| Rect::new(0, 0, 40, height);
        assert_eq!(pane_wheel_step(pane(20)), 3);
        assert_eq!(pane_wheel_step(pane(6)), 3); // 4 text rows
        assert_eq!(pane_wheel_step(pane(5)), 2); // 3 text rows
        assert_eq!(pane_wheel_step(pane(4)), 1); // 2 text rows
        assert_eq!(pane_wheel_step(pane(3)), 1); // 1 text row
    }

    /// A burst of wheel events between two frames: the pane moves one
    /// page at most, so the next frame starts on a line already seen.
    #[test]
    fn wheel_burst_moves_at_most_one_page_from_the_drawn_frame() {
        let pane = Rect::new(0, 0, 40, 8); // 6 text rows, page step 5
        let burst = |from: usize, up: bool| {
            (0..5).fold(from, |scroll, _| wheel_target(scroll, from, up, pane))
        };
        assert_eq!(burst(0, false), 5, "line 5 was the last one on screen");
        assert_eq!(burst(20, true), 15);
        assert_eq!(burst(2, true), 0);
        // One event alone still moves the usual three lines.
        assert_eq!(wheel_target(0, 0, false, pane), 3);
    }

    #[test]
    fn page_step_accounts_for_borders_and_is_at_least_one() {
        assert_eq!(pane_page_step(Rect::new(0, 0, 10, 20)), 17);
        assert_eq!(pane_page_step(Rect::new(0, 0, 10, 3)), 1);
        assert_eq!(pane_page_step(Rect::new(0, 0, 10, 0)), 1);
    }

    /// A breadcrumb that fits shows every level; a narrow one shows the
    /// deepest levels with a pager in front, and a paged one gets pagers
    /// on the sides where levels are left out. Each zone is clickable.
    #[test]
    fn breadcrumb_fits_elides_and_pages() {
        use super::{BreadcrumbHit, breadcrumb_hit_in, breadcrumb_layout};
        let labels: Vec<String> = (0..6).map(|i| format!("hash000{i} (3)")).collect();
        // Everything fits: no pagers, all segments clickable.
        let all = breadcrumb_layout(&labels, None, 200);
        assert!(all.front.is_none() && all.back.is_none());
        assert_eq!(all.segments.len(), 6);
        assert!(all.text.starts_with(" Commits \u{25B8} hash0000 (3)"));
        // Root zone hits.
        assert_eq!(breadcrumb_hit_in(&all, 3), Some(BreadcrumbHit::Root));
        let (idx, x, _) = all.segments[2];
        assert_eq!(
            breadcrumb_hit_in(&all, x),
            Some(BreadcrumbHit::Segment(idx))
        );

        // Narrow pane, auto mode: tail shown, front pager present.
        let tail = breadcrumb_layout(&labels, None, 40);
        assert!(tail.front.is_some() && tail.back.is_none());
        assert_eq!(tail.segments.last().unwrap().0, 5, "deepest level visible");
        assert!(tail.text.chars().count() <= 40);
        let front = tail.front.unwrap();
        assert_eq!(
            breadcrumb_hit_in(&tail, front.0 + 1),
            Some(BreadcrumbHit::PagePrev)
        );

        // Paged to the front: back pager appears, prev/next starts sane.
        let head = breadcrumb_layout(&labels, Some(0), 40);
        assert!(head.front.is_none() && head.back.is_some());
        assert_eq!(head.segments.first().unwrap().0, 0);
        let back = head.back.unwrap();
        assert_eq!(
            breadcrumb_hit_in(&head, back.0 + 1),
            Some(BreadcrumbHit::PageNext)
        );
        assert!(head.next_start > 0 && head.next_start < 6);
        // Middle window: both pagers.
        let mid = breadcrumb_layout(&labels, Some(2), 40);
        assert!(mid.front.is_some() && mid.back.is_some());
        assert!(mid.prev_start < 2);
    }

    #[test]
    fn rect_contains_is_edge_exclusive_on_right_and_bottom() {
        let rect = Rect::new(2, 3, 4, 5);
        assert!(rect_contains(rect, 2, 3));
        assert!(rect_contains(rect, 5, 7));
        assert!(!rect_contains(rect, 6, 3));
        assert!(!rect_contains(rect, 2, 8));
    }
}

// ── drill breadcrumb (list title row) ────────────────────────────────────────

/// Click target on the drill breadcrumb in the commit list's title row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreadcrumbHit {
    /// "Commits" root: back to the outer list.
    Root,
    /// A drill-level hash: back to that level (stack index).
    Segment(usize),
    /// Leading "…": page toward earlier levels.
    PagePrev,
    /// Trailing "…": page toward later levels.
    PageNext,
}

/// Layout of the breadcrumb: rendered text plus the click zones (x/width in
/// chars relative to the title's first char). ONE source for renderer and
/// mouse hit-testing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreadcrumbLayout {
    /// The title as drawn: " Commits ▸ … ▸ hash (n) ".
    pub text: String,
    /// (stack index, x, width) of each shown segment label.
    pub segments: Vec<(usize, u16, u16)>,
    /// (x, width) of the " ▸ …" before the shown levels / after them;
    /// `None` when nothing is left out on that side.
    pub front: Option<(u16, u16)>,
    pub back: Option<(u16, u16)>,
    /// Window starts for the pagers (valid when front/back is Some).
    pub prev_start: usize,
    pub next_start: usize,
}

/// "Commits" root zone within the title text (after the leading space).
pub const BREADCRUMB_ROOT: (u16, u16) = (1, 7);

/// Compute the breadcrumb window. `requested_start` = None follows the tail
/// (deepest levels shown); Some(s) is a user-paged window. Both ends elide
/// with a clickable " ▸ …" when levels don't fit `max_width`.
pub fn breadcrumb_layout(
    labels: &[String],
    requested_start: Option<usize>,
    max_width: usize,
) -> BreadcrumbLayout {
    const SEP: usize = 3; // " ▸ "
    const MORE: usize = 1; // "…"
    let n = labels.len();
    let widths: Vec<usize> = labels.iter().map(|label| label.chars().count()).collect();
    let base = " Commits".chars().count();
    // Do the levels from `s` to the deepest all fit? (+1: the closing space.)
    let fits_from = |s: usize| -> bool {
        let mut width = base + if s > 0 { SEP + MORE } else { 0 } + 1;
        for w in &widths[s..] {
            width += SEP + w;
        }
        width <= max_width
    };
    let start = match requested_start {
        Some(s) => s.min(n.saturating_sub(1)),
        None => (0..n)
            .find(|&s| fits_from(s))
            .unwrap_or(n.saturating_sub(1)),
    };
    // Greedy forward, reserving room for the trailing pager while more remain.
    let mut shown = 0usize;
    let mut width = base + if start > 0 { SEP + MORE } else { 0 } + 1;
    for (i, w) in widths.iter().enumerate().skip(start) {
        let reserve_back = if i + 1 < n { SEP + MORE } else { 0 };
        if width + SEP + w + reserve_back > max_width && shown > 0 {
            break;
        }
        width += SEP + w;
        shown += 1;
    }
    // One level is shown even when it does not fit (none when there are none).
    let shown = shown.max(usize::from(start < n));
    let end = start + shown;

    // Build the text, noting where each click zone starts.

    let mut text = String::from(" Commits");
    let mut segments = Vec::new();
    let mut front = None;
    let mut back = None;
    if start > 0 {
        front = Some((text.chars().count() as u16, (SEP + MORE) as u16));
        text.push_str(" \u{25B8} \u{2026}");
    }
    for (i, label) in labels.iter().enumerate().take(end).skip(start) {
        text.push_str(" \u{25B8} ");
        segments.push((i, text.chars().count() as u16, widths[i] as u16));
        text.push_str(label);
    }
    if end < n {
        back = Some((text.chars().count() as u16, (SEP + MORE) as u16));
        text.push_str(" \u{25B8} \u{2026}");
    }
    text.push(' ');
    BreadcrumbLayout {
        text,
        segments,
        front,
        back,
        prev_start: start.saturating_sub(shown.max(1)),
        next_start: end.min(n.saturating_sub(1)),
    }
}

/// Pure hit-test on a breadcrumb layout; `col` is relative to the title's
/// first char.
pub fn breadcrumb_hit_in(layout: &BreadcrumbLayout, col: u16) -> Option<BreadcrumbHit> {
    let inside = |zone: (u16, u16)| col >= zone.0 && col < zone.0 + zone.1;
    if inside(BREADCRUMB_ROOT) {
        return Some(BreadcrumbHit::Root);
    }
    if layout.front.is_some_and(inside) {
        return Some(BreadcrumbHit::PagePrev);
    }
    if layout.back.is_some_and(inside) {
        return Some(BreadcrumbHit::PageNext);
    }
    layout
        .segments
        .iter()
        .find(|(_, x, w)| inside((*x, *w)))
        .map(|(i, _, _)| BreadcrumbHit::Segment(*i))
}

// ── search popup: click targets and line layout ──────────────────────────────

/// Click target inside the search popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchPopupHit {
    /// A field row (index into `SearchField::ALL`).
    Field(usize),
    /// The clear mark at the right edge of a field row.
    ClearField(usize),
    /// Bottom button: 0 Search, 1 Cancel, 2 Reset/Undo Reset, 3 Help.
    Button(usize),
    /// The "Full history" checkbox row (shown when the file field has text).
    FullHistoryToggle,
    /// One option on the "File action" selector row (index into FileAction::ALL).
    FileAction(usize),
    /// A candidate on the Suggestions line (index into the current list).
    Suggestion(usize),
    /// The [OR] button on a multi-value row (every field but the dates).
    OrAppend(usize),
    /// The "..." pager at the end of the suggestions area: next page.
    SuggestionsMore,
    /// The "..." pager at the start of the first line: previous page.
    SuggestionsPrev,
    /// "..." at the start of a long input value: page the cursor left.
    ValueScrollLeft(usize),
    /// "..." at the end of a long input value: page the cursor right.
    ValueScrollRight(usize),
}

/// Layout of one single-field input line: where the visible text window,
/// optional "..." pagers and buttons sit. Shared by renderer and hit-testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldLineLayout {
    /// First visible char (window start) and how many chars show.
    pub window_start: usize,
    pub window_len: usize,
    /// Column (from the inner left edge, like every `_x` here) where the
    /// visible text starts.
    pub text_x: u16,
    /// "..." zones (3 cells each), if the value overflows that side.
    pub left_more_x: Option<u16>,
    pub right_more_x: Option<u16>,
    /// Buttons; None when the value is empty.
    pub or_x: Option<u16>,
    pub clear_x: Option<u16>,
}

/// Compute the line layout. `cursor` is Some for the focused field — the
/// window follows it; unfocused long values window from 0. Buttons stay
/// inside `inner_width` ("smart": after the text while it fits, pinned at
/// the right edge once it doesn't).
///
/// `value_chars` is the length of the value, `label` the width of the
/// label column before it; `show_or` / `show_clear` say which buttons the
/// row has when the value is not empty.
pub fn layout_field_line(
    inner_width: u16,
    value_chars: usize,
    cursor: Option<usize>,
    show_or: bool,
    show_clear: bool,
    label: u16,
) -> FieldLineLayout {
    const MORE: u16 = 4; // "... " / " ..."
    // The focused field needs one cell more: the cursor after the text.
    let cursor_cell = u16::from(cursor.is_some());
    let buttons = if value_chars > 0 {
        (if show_clear { CLEAR_MARK_WIDTH } else { 0 })
            + if show_or { OR_BUTTON_WIDTH + 1 } else { 0 }
    } else {
        0
    };
    let natural = label + value_chars as u16 + cursor_cell + 2 + buttons;
    if natural <= inner_width {
        // Everything fits: buttons trail the text (original behavior).
        let mark = label + value_chars as u16 + cursor_cell + 2;
        return FieldLineLayout {
            window_start: 0,
            window_len: value_chars,
            text_x: label,
            left_more_x: None,
            right_more_x: None,
            or_x: (buttons > 0 && show_or).then_some(mark),
            clear_x: (buttons > 0 && show_clear)
                .then(|| mark + if show_or { OR_BUTTON_WIDTH + 1 } else { 0 }),
        };
    }
    // Overflow: pin buttons at the right edge, window the text.
    let clear_edge = if show_clear {
        inner_width.saturating_sub(CLEAR_MARK_WIDTH)
    } else {
        inner_width
    };
    let or_x = show_or.then(|| clear_edge.saturating_sub(OR_BUTTON_WIDTH + 1));
    let clear_x = show_clear.then_some(clear_edge);
    let area_end = or_x.unwrap_or(clear_edge).saturating_sub(1);
    let area = area_end.saturating_sub(label);
    // Assume both pagers first; drop the left one when windowing from 0.
    let mut shown = area.saturating_sub(2 * MORE + cursor_cell).max(1) as usize;
    let mut start = match cursor {
        Some(c) => c.saturating_sub(shown.saturating_sub(1)),
        None => 0,
    };
    if start == 0 {
        // Without the left pager more text fits — unless the cursor is
        // then past the wider window: back to both pagers.
        shown = area.saturating_sub(MORE + cursor_cell).max(1) as usize;
        if let Some(c) = cursor
            && c > shown.saturating_sub(1)
        {
            shown = area.saturating_sub(2 * MORE + cursor_cell).max(1) as usize;
            start = c.saturating_sub(shown.saturating_sub(1));
        }
    }
    let window_len = shown.min(value_chars - start);
    let left = (start > 0).then_some(label);
    let text_x = label + if left.is_some() { MORE } else { 0 };
    let right =
        (start + window_len < value_chars).then_some(text_x + window_len as u16 + cursor_cell + 1);
    FieldLineLayout {
        window_start: start,
        window_len,
        text_x,
        left_more_x: left,
        right_more_x: right,
        or_x,
        clear_x,
    }
}

/// Suggestion area height (lines under the fields).
pub const SUGGESTION_LINES: u16 = 3;
/// Indent of every suggestion line ("Suggestions: " on the first).
pub const SUGGESTION_INDENT: u16 = 13;

/// Start index of the page BEFORE the one starting at `current` — pages are
/// derived by replaying the greedy layout from 0, so prev/next stay
/// perfectly symmetric.
pub fn previous_page_start(widths: &[u16], inner_width: u16, current: usize) -> usize {
    let mut start = 0usize;
    // Walk the pages from the first; stop at the one whose next page is
    // `current` (or at the last page).
    loop {
        let (placed, more) = layout_suggestions(widths, start, inner_width);
        let next = placed.last().map(|p| p.index + 1).unwrap_or(widths.len());
        if next >= current || more.is_none() {
            return start;
        }
        start = next;
    }
}

/// Char position for a click at `col` (inner-relative) on a field line —
/// used to drop the cursor where the user clicked.
pub fn char_pos_at(layout: FieldLineLayout, value_chars: usize, col: u16) -> usize {
    if col <= layout.text_x {
        return layout.window_start;
    }
    (layout.window_start + (col - layout.text_x) as usize)
        .min(layout.window_start + layout.window_len)
        .min(value_chars)
}

/// One suggestion placed on the wrapped page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacedSuggestion {
    /// Index into the full candidate list.
    pub index: usize,
    /// Line 0..SUGGESTION_LINES and x within the inner area.
    pub line: u16,
    pub x: u16,
    pub width: u16,
}

/// Greedy wrap of candidates (never split mid-candidate) into up to
/// [`SUGGESTION_LINES`] lines starting at `start`. Returns placements and,
/// when more candidates remain, where the clickable "..." sits. Shared by
/// the renderer and hit-testing.
pub fn layout_suggestions(
    widths: &[u16],
    start: usize,
    inner_width: u16,
) -> (Vec<PlacedSuggestion>, Option<(u16, u16)>) {
    const GAP: u16 = 2;
    const MORE: u16 = 3; // "..."
    let mut placed = Vec::new();
    let mut line = 0u16;
    // A back-pager occupies the head of the first line on pages > 0.
    let mut x = SUGGESTION_INDENT + if start > 0 { MORE + 1 } else { 0 };
    let mut i = start.min(widths.len());
    while i < widths.len() {
        // A candidate wider than a whole line is cut to the line.
        let width = widths[i].min(inner_width.saturating_sub(SUGGESTION_INDENT).max(1));
        if x + width > inner_width {
            line += 1;
            x = SUGGESTION_INDENT;
            if line >= SUGGESTION_LINES {
                break;
            }
        }
        placed.push(PlacedSuggestion {
            index: i,
            line,
            x,
            width,
        });
        x += width + GAP;
        i += 1;
    }
    if i < widths.len() {
        // Make room for "..." on the last used line.
        while let Some(last) = placed.last().copied() {
            if last.line < SUGGESTION_LINES - 1 || last.x + last.width + GAP + MORE <= inner_width {
                break;
            }
            placed.pop();
        }
        let (line, x) = placed
            .last()
            .map(|p| (p.line, p.x + p.width + GAP))
            .unwrap_or((0, SUGGESTION_INDENT));
        return (placed, Some((line, x)));
    }
    (placed, None)
}

/// Width of the [OR] button on multi-value rows.
pub const OR_BUTTON_WIDTH: u16 = 6;

// ── popup rectangles (pure) ──────────────────────────────────────────────────

/// Help popup rect for a given line count — ONE source for renderer and
/// hit-testing (same lesson as the search popup's off-by-one clicks).
pub fn help_popup_rect_in(lines: usize, area: Rect) -> Rect {
    // At least what the longest line needs (71 and the margins; a test
    // keeps them so): the text is not wrapped.
    let width = (area.width * 64 / 100).max(area.width.min(76));
    let height = (lines as u16 + 4).max(8).min(area.height.saturating_sub(2));
    Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    )
}

/// The part of the help popup the key list scrolls in: the popup without
/// the blank row and the [ OK ] row at the bottom. Shaped like a bordered
/// pane so `pane_page_step` / `wheel_target` apply to it.
pub(crate) fn help_text_pane(popup: Rect) -> Rect {
    Rect::new(
        popup.x,
        popup.y,
        popup.width,
        popup.height.saturating_sub(2),
    )
}

/// Furthest the help text scrolls: its last line on the last text row.
/// Zero when everything fits.
pub(crate) fn help_max_scroll(lines: usize, popup: Rect) -> usize {
    lines.saturating_sub(usize::from(help_text_pane(popup).height.saturating_sub(2)))
}

/// Help popup [X] close mark: top-right corner of the border row.
/// Shared by renderer and mouse hit-testing.
pub fn help_close_rect(popup: Rect) -> Rect {
    Rect::new(popup.x + popup.width.saturating_sub(4), popup.y, 3, 1)
}

/// Help popup [ OK ] button: bottom row, left-aligned like every other
/// popup's buttons (search, confirm, editor).
pub fn help_ok_rect(popup: Rect) -> Rect {
    Rect::new(popup.x + 2, popup.y + popup.height.saturating_sub(2), 6, 1)
}

// ── The one-line row of suggestions under an input ───────────────────

/// What a piece of the row of suggestions is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferPiece {
    /// What is said about the typed text itself.
    Note,
    /// "Suggestions: ".
    Label,
    /// `...` before the candidates: the ones before.
    Prev,
    /// A candidate (index into the offer's list).
    Candidate(usize),
    /// `...` after the candidates: the next ones, from this index.
    More(usize),
}

/// A piece of the row: what it is, its first cell and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferPart {
    pub piece: OfferPiece,
    pub x: usize,
    pub text: String,
}

/// What a click on the row of suggestions means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferHit {
    /// This candidate into the input.
    Candidate(usize),
    /// Show the candidates from this one on.
    Page(usize),
}

/// The row of suggestions of `offer` in `width` cells, from its `start`.
/// ONE source for the renderer (`ui::helpers::offer_line`) and the mouse:
/// whole candidates only, each cut at the offer's limit, `...` after them
/// when more are left and before them when the row does not start at the
/// first one. A walk through the history has no pieces.
pub fn offer_parts(offer: &crate::app::features::input_history::Offer, width: usize) -> Vec<OfferPart> {
    use crate::ui::helpers::truncate;
    const LABEL: &str = "  Suggestions: ";
    let mut parts = Vec::new();
    if offer.walking.is_some() {
        return parts;
    }
    let mut used = 0;
    let mut push = |piece, x: usize, text: String| parts.push(OfferPart { piece, x, text });
    if let Some((_, text)) = &offer.note {
        let shown = format!("  {}", truncate(text, width.saturating_sub(2)));
        used = shown.chars().count();
        push(OfferPiece::Note, 0, shown);
        // The note goes first: candidates only where one of them has room.
        if used + LABEL.len() + 12 > width {
            return parts;
        }
        used += 1;
    }
    if offer.candidates.is_empty() {
        return parts;
    }
    push(OfferPiece::Label, used, LABEL.into());
    used += LABEL.len();
    let start = if offer.start < offer.candidates.len() { offer.start } else { 0 };
    if start > 0 {
        push(OfferPiece::Prev, used, "...".into());
        used += 6;
    }
    // Longest a candidate may be: the setting, or the default when the
    // offer carries no limit (0).
    let most = match offer.limit {
        0 => crate::app::features::input_history::SUGGESTION_WIDTH,
        limit => limit,
    };
    for (index, candidate) in offer.candidates.iter().enumerate().skip(start) {
        let length = candidate.chars().count().min(most);
        // Whole candidates only, and room for the "..." after them while
        // another one follows.
        let after = if index + 1 < offer.candidates.len() { 6 } else { 0 };
        if used + length + after > width && index > start {
            // Inside the row also after a first candidate that took what
            // there was: up to two cells nearer to it.
            let x = used.min(width.saturating_sub(3)).max(used.saturating_sub(2));
            push(OfferPiece::More(index), x, "...".into());
            break;
        }
        // Not longer than the settings allow (`suggestion_width`), nor
        // than the row: cut with "...".
        let shown = truncate(candidate, most.min(width.saturating_sub(used + 1)).max(4));
        let cells = shown.chars().count();
        push(OfferPiece::Candidate(index), used, shown);
        used += cells + 3;
    }
    parts
}

/// What is under cell `column` of the row of suggestions of `offer`.
/// The page before the one shown is found by laying out the pages from
/// the first one, so `...` on both sides lead to the same pages.
pub fn offer_hit_in(
    offer: &crate::app::features::input_history::Offer,
    width: usize,
    column: usize,
) -> Option<OfferHit> {
    let next_of = |start: usize| {
        let page = crate::app::features::input_history::Offer { start, ..offer.clone() };
        offer_parts(&page, width).iter().find_map(|part| match part.piece {
            OfferPiece::More(next) => Some(next),
            _ => None,
        })
    };
    let parts = offer_parts(offer, width);
    let part = parts.iter().find(|part| (part.x..part.x + part.text.chars().count()).contains(&column))?;
    match part.piece {
        OfferPiece::Candidate(index) => Some(OfferHit::Candidate(index)),
        OfferPiece::More(next) => Some(OfferHit::Page(next)),
        OfferPiece::Prev => {
            let mut at = 0;
            while let Some(next) = next_of(at).filter(|next| *next < offer.start) {
                at = next;
            }
            Some(OfferHit::Page(at))
        }
        OfferPiece::Note | OfferPiece::Label => None,
    }
}

impl App {
    /// Where the text of the open message editor is drawn: inside the
    /// borders, above the six rows of suggestions, keys and buttons.
    pub(crate) fn editor_text_area(&self) -> Option<Rect> {
        let popup = self.multiline_editor_popup_rect()?;
        let height = popup.height.saturating_sub(8);
        (height > 0).then(|| Rect::new(popup.x + 1, popup.y + 1, popup.width.saturating_sub(2), height))
    }

    /// The (line, column) of the open message editor's text under a
    /// cell. A cell beside the text counts as the nearest one of it (a
    /// drag goes on outside), a cell after the end of a line as its end.
    pub(crate) fn editor_position_at(&self, column: u16, row: u16) -> Option<(usize, usize)> {
        let area = self.editor_text_area()?;
        let editor = match self.mode() {
            Mode::SquashMessage => &self.squash_msg.as_ref()?.editor,
            _ => self.commit_msg_editor.as_ref()?,
        };
        let first = editor_first_line(editor.lines.len(), editor.cursor_line, usize::from(area.height));
        let row = usize::from(row.clamp(area.y, area.bottom() - 1) - area.y);
        let line = (first + row).min(editor.lines.len() - 1);
        let cell = usize::from(column.clamp(area.x, area.right().saturating_sub(1)) - area.x);
        let scrolled = match line == editor.cursor_line {
            true => editor_first_column(editor.cursor_col, usize::from(area.width)),
            false => 0,
        };
        // Below the last line: the end of the text.
        let col = if first + row > line { usize::MAX } else { scrolled + cell };
        Some((line, col.min(editor.lines[line].chars().count())))
    }

    /// The row of suggestions of the popup that is open, and what it
    /// offers: under the text of a message editor, under the input of a
    /// choice popup. `None`: no such popup, or the row says something
    /// else (why a name was refused).
    pub(crate) fn offer_row(&self) -> Option<(Rect, crate::app::features::input_history::Offer)> {
        match self.mode() {
            Mode::EditCommitMessage | Mode::EditCommitField | Mode::SquashMessage => {
                let popup = self.multiline_editor_popup_rect()?;
                let editor = match self.mode() {
                    Mode::SquashMessage => &self.squash_msg.as_ref()?.editor,
                    _ => self.commit_msg_editor.as_ref()?,
                };
                // The row says how much is selected then.
                if editor.selection().is_some() {
                    return None;
                }
                // From the bottom: border, buttons, blank, hints, blank,
                // suggestions (`render_multiline_editor_popup`).
                let row = popup.bottom().checked_sub(6).filter(|row| *row > popup.y)?;
                let area = Rect::new(popup.x + 1, row, popup.width.saturating_sub(2), 1);
                Some((area, self.editor_offer(editor)))
            }
            Mode::RefChoice => {
                let choice = self.ref_choice.as_ref()?;
                if choice.input.is_none() || choice.error.is_some() {
                    return None;
                }
                let popup = choice_popup_rect_in(choice, Self::screen_area()?);
                // Border, blank, the question and its blank, the input,
                // blank (`render_choice_popup`).
                let question = choice.lines.len() + usize::from(!choice.lines.is_empty());
                let row = popup.y + 4 + question as u16;
                if row + 1 >= popup.bottom() {
                    return None;
                }
                let area = Rect::new(popup.x + 1, row, popup.width.saturating_sub(2), 1);
                Some((area, self.choice_offer()))
            }
            _ => None,
        }
    }
}

/// Choice popup: as tall as its question, input and options need.
pub fn choice_popup_rect_in(
    choice: &crate::app::features::ref_actions::RefChoice,
    area: Rect,
) -> Rect {
    let question = choice.lines.len() + usize::from(!choice.lines.is_empty());
    // The input; under it, between two empty rows, the suggestions (or
    // why the name was refused).
    let input = if choice.input.is_some() { 4 } else { 0 };
    // A divider, the longest explanation of an answer and a blank row: the
    // popup does not jump when the cursor moves.
    let help = match choice.options.iter().map(|option| option.help.len()).max() {
        None | Some(0) => 0,
        Some(rows) => rows + 2,
    };
    // Borders, the blank row on top, and blank + hint at the bottom.
    let height = (question + input + choice.options.len() + help + 5) as u16;
    // With explanations the names in them decide: nothing is cut while
    // there is room. Labels have the cursor's `>` before them.
    let wide = |text: &String, margin: usize| text.chars().count() + margin;
    let longest = (choice.options.iter().filter(|_| help > 0))
        .flat_map(|option| option.help.iter().map(|line| wide(line, 6)).chain([wide(&option.label, 8)]))
        .chain(choice.lines.iter().filter(|_| help > 0).map(|line| wide(line, 6)))
        .max()
        .unwrap_or(0) as u16;
    let width = longest.max(70).min(area.width.saturating_sub(2));
    let height = height.min(area.height.saturating_sub(2));
    Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    )
}

/// The popup of the shell (`!`). ONE source for the renderer, the mouse
/// and the size the shell is told. `Normal`: where the mouse has put it
/// (`placed`, brought back onto the screen when the window shrank), else
/// nearly the whole screen with the view seen at its edges.
pub fn shell_popup_rect_in(
    area: Rect,
    size: crate::app::features::shell::PopupSize,
    placed: Option<Rect>,
) -> Rect {
    use crate::app::features::shell::PopupSize;
    match (size, placed) {
        (PopupSize::Whole, _) => area,
        (PopupSize::Lower, _) => {
            let height = (area.height / 2).max(area.height.min(6));
            Rect::new(area.x, area.bottom() - height, area.width, height)
        }
        (PopupSize::Normal, Some(placed)) => {
            let width = placed.width.max(22).min(area.width);
            let height = placed.height.max(6).min(area.height);
            let x = placed.x.max(area.x).min(area.right() - width);
            let y = placed.y.max(area.y).min(area.bottom() - height);
            Rect::new(x, y, width, height)
        }
        (PopupSize::Normal, None) => {
            let width = (area.width.saturating_sub(6)).max(area.width.min(20));
            let height = (area.height.saturating_sub(4)).max(area.height.min(6));
            Rect::new(area.x + (area.width - width) / 2, area.y + (area.height - height) / 2, width, height)
        }
    }
}

/// The buttons in the title of the shell's popup, `[-] [+] [x]`: hide,
/// next size, end. None on a popup too narrow for them beside its name.
pub fn shell_buttons_in(popup: Rect) -> Option<[Rect; 3]> {
    if popup.width < 34 {
        return None;
    }
    let first = popup.right() - 13;
    Some([0, 4, 8].map(|step| Rect::new(first + step, popup.y, 3, 1)))
}

/// The button of the shell's popup at this cell.
pub fn shell_button_at(popup: Rect, column: u16, row: u16) -> Option<crate::app::features::shell::Button> {
    use crate::app::features::shell::Button;
    let buttons = shell_buttons_in(popup)?;
    let at = buttons.iter().position(|button| rect_contains(*button, column, row))?;
    Some([Button::Hide, Button::Size, Button::End][at])
}

/// The mark of a hidden shell, at the right end of the status row.
pub fn shell_mark_rect_in(area: Rect) -> Rect {
    let width = SHELL_MARK.len() as u16;
    Rect::new(area.right().saturating_sub(width), area.bottom().saturating_sub(1), width.min(area.width), 1)
}

/// What the mark of a hidden shell says.
pub const SHELL_MARK: &str = " ! shell ";

/// Edit popup rect — ONE source for renderer and hit-testing.
pub fn edit_popup_rect_in(area: Rect) -> Rect {
    crate::ui::helpers::centered_rect(78, 19, area)
}

/// The confirm popup's rectangle — the ONE source for drawing and for
/// hit-testing.
///
/// As tall as the question needs: borders, a blank row, the DANGER row,
/// the `lines` of the prompt, a blank row and the buttons. 58 % of the
/// screen wide, and wider when a line needs it (a commit named with its
/// whole message), up to the screen.
pub fn confirm_popup_rect_in(dangerous: bool, lines: &[String], area: Rect) -> Rect {
    let danger_row = u16::from(dangerous);
    let needed = lines.len() as u16 + 5 + danger_row;
    let usual = crate::ui::helpers::centered_rect(58, needed.max(9 + danger_row), area);
    // Two columns of margin on each side, and the borders.
    let longest = lines.iter().map(|line| line.chars().count()).max().unwrap_or(0) as u16;
    let width = usual.width.max(longest + 6).min(area.width);
    Rect {
        x: area.x + (area.width - width) / 2,
        width,
        ..usual
    }
}

/// Multiline editor popup rect (commit/squash message editors) — ONE source
/// for renderer and hit-testing. `code`: the lines of a file, which need
/// the width of the screen.
pub fn multiline_editor_popup_rect_in(lines: usize, code: bool, area: Rect) -> Rect {
    // Borders, the text, then six rows: an empty one, the suggestions, an
    // empty one, the keys, an empty one, the buttons.
    let height = (lines as u16 + 11).min(area.height.saturating_sub(2)).max(11);
    crate::ui::helpers::centered_rect(if code { 100 } else { 80 }, height, area)
}

/// The first line of the text a message editor shows in `height` rows.
/// ONE source for the renderer and the mouse. A text that fits is shown
/// from its start; a longer one with the cursor's line in the middle,
/// and never past its end.
pub fn editor_first_line(lines: usize, cursor_line: usize, height: usize) -> usize {
    match lines.checked_sub(height) {
        None | Some(0) => 0,
        Some(most) => cursor_line.saturating_sub(height / 2).min(most),
    }
}

/// The first character shown of the cursor's line of a message editor:
/// 0 while the cursor fits in `width`, then just enough to keep the
/// cursor in the last cell. Every other line shows its start.
pub fn editor_first_column(cursor_col: usize, width: usize) -> usize {
    cursor_col.saturating_sub(width.max(1) - 1)
}

/// Search popup height — ONE source for renderer and hit-testing; a mismatch
/// centers them differently and every click lands off by a row.
/// Two rows more than its content needs: an empty row above and under the
/// popup's status line. A terminal too low for them gets the popup without
/// (`SEARCH_POPUP_MIN_HEIGHT`).
pub const SEARCH_POPUP_HEIGHT: u16 = 26;

/// The lowest search popup that still holds every row.
pub const SEARCH_POPUP_MIN_HEIGHT: u16 = 23;

/// Rows under the fields and the suggestions, counted from the first row
/// inside the popup: the file action, an empty row, the full-history
/// checkbox, an empty row, the buttons. The two file rows are there only
/// while the File field has text.
pub const FILE_ACTION_ROW: u16 = VISUAL_ROWS + SUGGESTION_LINES + 2;
pub const FULL_HISTORY_ROW: u16 = FILE_ACTION_ROW + 2;
pub const SEARCH_BUTTONS_ROW: u16 = FULL_HISTORY_ROW + 2;
/// Column of the full-history checkbox: under the first file action.
pub const FULL_HISTORY_X: u16 = 16;

/// The popup rect for a given screen area — the ONLY place popup geometry
/// is computed; renderer and hit-testing both call this.
pub fn search_popup_rect_in(area: Rect) -> Rect {
    crate::ui::helpers::centered_rect(82, SEARCH_POPUP_HEIGHT, area)
}

/// File-action selector labels, same order as `FileAction::ALL`.
pub const FILE_ACTION_LABELS: [&str; 5] = ["All", "Added", "Modified", "Deleted", "Renamed"];

/// (x, width) zones of the file-action options, offsets from inner left.
/// Options start at the shared value column (16), each "(Label)" wide + gap.
pub fn file_action_zones() -> [(u16, u16); 5] {
    let mut zones = [(0u16, 0u16); 5];
    let mut x = 16u16;
    for (i, label) in FILE_ACTION_LABELS.iter().enumerate() {
        let width = label.len() as u16 + 2;
        zones[i] = (x, width);
        x += width + 1;
    }
    zones
}

/// Checkbox label on the row above the popup buttons; "[x] " precedes it.
pub const FULL_HISTORY_LABEL: &str =
    "Full history file search (slower, but captures files changed in merges)";

/// Width of the red `[ clear ]` button.
pub const CLEAR_MARK_WIDTH: u16 = 9;

// ── search popup row geometry (10 logical fields on 9 visual rows) ─────────
// The two date fields share one row: `Date: <from> - <to> [ clear ]`.
/// Rows the fields take in the popup.
pub const VISUAL_ROWS: u16 = 9;
/// The row (from 0) the two date fields share.
pub const DATE_ROW: u16 = 4;
/// Cells reserved for the From value (dates are 10 chars + padding).
pub const DATE_FROM_SLOT: u16 = 18; // same as To: full date + cursor, no windowing
/// x of the ` - ` separator (relative to inner): label 16 + from slot.
pub const DATE_SEP_X: u16 = 16 + DATE_FROM_SLOT;
/// x where the To value starts: separator is 3 cells (` - `).
pub const DATE_TO_X: u16 = DATE_SEP_X + 3;
/// Cells reserved for the To value (fits the END placeholder).
pub const DATE_TO_SLOT: u16 = 18;
/// x of the date row's [ clear ] (staged: To first, then From).
pub const DATE_CLEAR_X: u16 = DATE_TO_X + DATE_TO_SLOT + 1;

/// Fields that own a whole visual row, in row order (dates excluded).
pub const SINGLE_FIELD_ROWS: [crate::app::SearchField; 8] = [
    crate::app::SearchField::Quick,
    crate::app::SearchField::Hash,
    crate::app::SearchField::Message,
    crate::app::SearchField::Author,
    crate::app::SearchField::File,
    crate::app::SearchField::Code,
    crate::app::SearchField::Branch,
    crate::app::SearchField::Tag,
];

/// Visual row of a field (dates share DATE_ROW).
pub fn visual_row_of(field: crate::app::SearchField) -> u16 {
    use crate::app::SearchField as F;
    match field {
        F::Quick => 0,
        F::Hash => 1,
        F::Message => 2,
        F::Author => 3,
        F::DateFrom | F::DateTo => DATE_ROW,
        F::File => 5,
        F::Code => 6,
        F::Branch => 7,
        F::Tag => 8,
    }
}

/// Field on a visual row for hit-testing (dates resolved by column).
fn field_on_row(row: u16, column_in_row: u16) -> crate::app::SearchField {
    use crate::app::SearchField as F;
    match row {
        0 => F::Quick,
        1 => F::Hash,
        2 => F::Message,
        3 => F::Author,
        4 => {
            if column_in_row < DATE_TO_X {
                F::DateFrom
            } else {
                F::DateTo
            }
        }
        5 => F::File,
        6 => F::Code,
        7 => F::Branch,
        _ => F::Tag,
    }
}

/// Pure geometry for [`App::search_popup_hit`] — must mirror
/// `render_search_popup`: inner margin 2/1, 8 field rows, then a blank
/// row and the suggestion lines. Counted from the end of the suggestion
/// area's rows (`VISUAL_ROWS + SUGGESTION_LINES`): the file-action row at
/// +2, the full-history checkbox at +3, the buttons at +5, `[ label ]`
/// separated by three spaces. The suggestions themselves are hit-tested
/// by the caller, which has the list that was drawn.
// The argument list IS the popup state the renderer drew from — bundling it
// into a struct would just rename the same eight values.
#[allow(clippy::too_many_arguments)]
pub fn search_popup_hit_in(
    popup: Rect,
    has_undo_reset: bool,
    value_lens: &[usize; crate::app::SearchField::ALL.len()],
    active_field_index: usize,
    active_cursor: usize,
    or_button_visible: bool,
    column: u16,
    row: u16,
) -> Option<SearchPopupHit> {
    use crate::app::SearchField;
    let inner_x = popup.x + 2;
    let inner_y = popup.y + 1;
    let inner_width = popup.width.saturating_sub(4);
    // ── a field row ──
    if row >= inner_y
        && row < inner_y + VISUAL_ROWS
        && column >= inner_x
        && column < inner_x + inner_width
    {
        let visual = row - inner_y;
        let field = field_on_row(visual, column - inner_x);
        let index = field.index();
        if visual == DATE_ROW {
            // One [ clear ] for the whole date row, at a fixed column.
            let has_date = value_lens[SearchField::DateFrom.index()] > 0
                || value_lens[SearchField::DateTo.index()] > 0;
            let mark_x = inner_x + DATE_CLEAR_X;
            if has_date && column >= mark_x && column < mark_x + CLEAR_MARK_WIDTH {
                return Some(SearchPopupHit::ClearField(SearchField::DateFrom.index()));
            }
            return Some(SearchPopupHit::Field(index));
        }
        let active = index == active_field_index;
        let multi =
            crate::app::features::search::SearchState::multi_value_separator(field).is_some();
        let layout = layout_field_line(
            inner_width,
            value_lens[index],
            active.then_some(active_cursor),
            // The place of [ OR ]: only on the focused multi-value field
            // that has text.
            multi && active && or_button_visible,
            true,
            16,
        );
        let col = column - inner_x;
        if let Some(x) = layout.left_more_x
            && col >= x
            && col < x + 3
        {
            return Some(SearchPopupHit::ValueScrollLeft(index));
        }
        if let Some(x) = layout.right_more_x
            && col >= x
            && col < x + 3
        {
            return Some(SearchPopupHit::ValueScrollRight(index));
        }
        if let Some(x) = layout.or_x
            && col >= x
            && col < x + OR_BUTTON_WIDTH
        {
            return Some(SearchPopupHit::OrAppend(index));
        }
        if let Some(x) = layout.clear_x
            && col >= x
            && col < x + CLEAR_MARK_WIDTH
        {
            return Some(SearchPopupHit::ClearField(index));
        }
        return Some(SearchPopupHit::Field(index));
    }
    // ── the rows of the file options: only while the File field has text ──
    if row == inner_y + FILE_ACTION_ROW
        && value_lens[SearchField::File.index()] > 0
    {
        let col = column.checked_sub(inner_x)?;
        for (i, (x, width)) in file_action_zones().into_iter().enumerate() {
            if col >= x && col < x + width {
                return Some(SearchPopupHit::FileAction(i));
            }
        }
        return None;
    }
    if row == inner_y + FULL_HISTORY_ROW
        && value_lens[SearchField::File.index()] > 0
        && column >= inner_x + FULL_HISTORY_X
        && column < inner_x + FULL_HISTORY_X + 4 + FULL_HISTORY_LABEL.len() as u16
    {
        return Some(SearchPopupHit::FullHistoryToggle);
    }
    // ── the buttons ──
    if row == inner_y + SEARCH_BUTTONS_ROW {
        let labels = [
            "Search",
            "Cancel",
            if has_undo_reset {
                "Undo Reset"
            } else {
                "Reset"
            },
            "Help",
        ];
        let mut x = inner_x;
        for (button, label) in labels.into_iter().enumerate() {
            let width = label.len() as u16 + 4; // "[ label ]"
            if column >= x && column < x + width {
                return Some(SearchPopupHit::Button(button));
            }
            x += width + 3;
        }
    }
    None
}

#[cfg(test)]
mod search_hit_tests {
    use super::{Rect, SearchPopupHit, layout_suggestions, search_popup_hit_in};

    /// Candidates wrap whole onto three lines; what does not fit goes to
    /// the next page, which starts where this one ended.
    /// The one-line row: whole candidates, `...` to the next ones and,
    /// from the second page on, `...` back; the last page has no `...`
    /// after it, and the way back ends on the first page.
    #[test]
    fn the_row_of_suggestions_pages_forth_and_back() {
        use super::{OfferHit, OfferPiece, offer_hit_in, offer_parts};
        use crate::app::features::input_history::Offer;
        let offer = |start| Offer {
            candidates: (1..=9).map(|n| format!("feature/number-{n}")).collect(),
            typed: "fea".into(),
            start,
            ..Default::default()
        };
        let shown = |start| -> Vec<usize> {
            (offer_parts(&offer(start), 66).iter())
                .filter_map(|part| match part.piece {
                    OfferPiece::Candidate(index) => Some(index),
                    _ => None,
                })
                .collect()
        };
        let pager = |start, piece: fn(&OfferPiece) -> bool| {
            let parts = offer_parts(&offer(start), 66);
            let part = parts.iter().find(|part| piece(&part.piece))?;
            offer_hit_in(&offer(start), 66, part.x + 1)
        };
        let more = |start| pager(start, |piece| matches!(piece, OfferPiece::More(_)));
        let prev = |start| pager(start, |piece| matches!(piece, OfferPiece::Prev));
        assert_eq!(shown(0), [0, 1]);
        assert_eq!(prev(0), None, "the first page: nothing before it");
        assert_eq!(more(0), Some(OfferHit::Page(2)));
        assert_eq!(shown(2), [2, 3]);
        assert_eq!(more(2), Some(OfferHit::Page(4)));
        assert_eq!(prev(4), Some(OfferHit::Page(2)));
        assert_eq!(prev(2), Some(OfferHit::Page(0)));
        assert_eq!(shown(7), [7, 8]);
        assert_eq!(more(7), None, "the last page");
        // A candidate is hit on its cells only, not on the gap after it.
        let parts = offer_parts(&offer(0), 66);
        let second = parts.iter().find(|part| part.piece == OfferPiece::Candidate(1)).unwrap();
        assert_eq!(offer_hit_in(&offer(0), 66, second.x), Some(OfferHit::Candidate(1)));
        assert_eq!(offer_hit_in(&offer(0), 66, second.x - 1), None);
        assert_eq!(offer_hit_in(&offer(0), 66, 3), None, "the label");
        assert_eq!(shown(99), [0, 1], "a start past the end: the first page");
    }

    #[test]
    fn suggestion_wrap_places_lines_and_pager() {
        // Width 40: line fits from x=13 to 40.
        let widths = vec![10u16, 10, 10, 10, 10, 10, 10, 10, 10, 10];
        let (placed, more) = layout_suggestions(&widths, 0, 40);
        assert!(placed.len() < widths.len(), "must paginate");
        assert!(more.is_some(), "pager expected");
        assert!(placed.iter().all(|p| p.line < super::SUGGESTION_LINES));
        assert_eq!(placed[0].x, super::SUGGESTION_INDENT);
        // Two 10-wide fit per line (13+10+2+10=35 <= 40); 3 lines => 6 shown.
        assert_eq!(placed.len(), 6);
        // Next page starts where this one ended.
        let next_start = placed.last().unwrap().index + 1;
        let (placed2, more2) = layout_suggestions(&widths, next_start, 40);
        assert_eq!(placed2[0].index, 6);
        assert!(placed2.len() == 4 && more2.is_none(), "last page, no pager");
    }

    /// From page two on the first line starts after the back pager, and
    /// paging back lands on the start of the page before.
    #[test]
    fn back_pager_shifts_first_line_and_round_trips() {
        use super::previous_page_start;
        let widths = vec![10u16, 10, 10, 10, 10, 10, 10, 10, 10, 10];
        // Page 2 starts at 6 (see wrap test): first line indented past "...".
        let (placed, _) = super::layout_suggestions(&widths, 6, 40);
        assert_eq!(
            placed[0].x,
            super::SUGGESTION_INDENT + 4,
            "room for back pager"
        );
        // Prev from page 2 lands back at page 1's start.
        assert_eq!(previous_page_start(&widths, 40, 6), 0);
        assert_eq!(
            previous_page_start(&widths, 40, 0),
            0,
            "no page before the first"
        );
    }

    /// A value longer than its row shows a window around the cursor with
    /// "..." on the cut sides, the buttons pinned at the right edge; a
    /// click maps back to the character under it.
    #[test]
    fn long_values_window_pin_buttons_and_page() {
        use super::{char_pos_at, layout_field_line};
        // Short value: buttons trail the text.
        let short = layout_field_line(60, 5, Some(5), false, true, 16);
        assert_eq!(short.window_start, 0);
        assert_eq!(short.clear_x, Some(16 + 5 + 1 + 2));
        assert!(short.left_more_x.is_none() && short.right_more_x.is_none());

        // Long value, cursor at end: window follows cursor, left "...",
        // buttons pinned at the right edge.
        let long = layout_field_line(60, 100, Some(100), true, true, 16);
        assert!(long.window_start > 0);
        assert!(long.left_more_x.is_some());
        assert_eq!(long.clear_x, Some(60 - super::CLEAR_MARK_WIDTH));
        assert_eq!(
            long.or_x,
            Some(60 - super::CLEAR_MARK_WIDTH - super::OR_BUTTON_WIDTH - 1)
        );
        assert!(
            long.window_start + long.window_len >= 100,
            "cursor visible at end"
        );

        // Cursor at start of a long value: no left pager, right "..." shown.
        let head = layout_field_line(60, 100, Some(0), false, true, 16);
        assert_eq!(head.window_start, 0);
        assert!(head.left_more_x.is_none());
        assert!(head.right_more_x.is_some());

        // Click mapping: text_x maps to window start, clicks land in-window.
        assert_eq!(char_pos_at(head, 100, head.text_x), 0);
        assert_eq!(char_pos_at(head, 100, head.text_x + 5), 5);
        let mid = layout_field_line(60, 100, Some(50), false, true, 16);
        assert_eq!(char_pos_at(mid, 100, mid.text_x + 3), mid.window_start + 3);
    }

    /// Repeated paging walks the whole value: cursor steps drive the window
    /// monotonically to the front and to the end (10-pages scenario).
    #[test]
    fn value_paging_reaches_both_ends() {
        use super::layout_field_line;
        let len = 500usize; // ~10 windows at width 60
        let page = 28usize; // (60-4)/2
        // Walk left from the end: window start must strictly decrease to 0.
        let mut cursor = len;
        let mut prev_start = usize::MAX;
        for _ in 0..40 {
            let l = layout_field_line(60, len, Some(cursor), false, true, 16);
            assert!(l.window_start < prev_start || l.window_start == 0);
            prev_start = l.window_start;
            if l.left_more_x.is_none() {
                break;
            }
            cursor = cursor.saturating_sub(page);
        }
        assert_eq!(prev_start, 0, "left paging must reach the front");
        // Walk right from the front: window must reach the very end.
        let mut cursor = 0usize;
        let mut reached_end = false;
        for _ in 0..40 {
            let l = layout_field_line(60, len, Some(cursor), false, true, 16);
            if l.right_more_x.is_none() {
                assert_eq!(l.window_start + l.window_len, len);
                reached_end = true;
                break;
            }
            cursor = (cursor + page).min(len);
        }
        assert!(reached_end, "right paging must reach the end");
    }

    /// Clicks in the popup land on the field row, its [ OR ] and
    /// [ clear ], the shared date row, or a bottom button; the gaps and
    /// what is outside hit nothing.
    #[test]
    fn hits_fields_clear_and_buttons() {
        use crate::app::SearchField;
        let popup = Rect::new(10, 5, 70, 20);
        let mut lens = [0usize; SearchField::ALL.len()];
        lens[0] = 5; // Quick holds "hello"
        // inner starts at (12, 6); visual rows 6..15; buttons at row 24.
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, true, 20, 6),
            Some(SearchPopupHit::Field(0))
        );
        // Bottom visual row (8) is Tag; the code row is under the file row.
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, true, 20, 14),
            Some(SearchPopupHit::Field(SearchField::Tag.index()))
        );
        for field in super::SINGLE_FIELD_ROWS {
            let row = 6 + super::visual_row_of(field);
            assert_eq!(
                search_popup_hit_in(popup, false, &[0; SearchField::ALL.len()], 0, 0, true, 14, row),
                Some(SearchPopupHit::Field(field.index())),
                "{field:?} is hit where it is drawn"
            );
        }
        // Quick is multi-value: [ OR ] first at 12+16+5+1+2 = 36..42, then
        // [ clear ] at 43..52.
        for x in 36..42 {
            assert_eq!(
                search_popup_hit_in(popup, false, &lens, 0, 0, true, x, 6),
                Some(SearchPopupHit::OrAppend(0)),
                "column {x}"
            );
        }
        for x in 43..52 {
            assert_eq!(
                search_popup_hit_in(popup, false, &lens, 0, 0, true, x, 6),
                Some(SearchPopupHit::ClearField(0)),
                "column {x}"
            );
        }
        // Past the buttons is plain field focus; with the OR button hidden
        // (empty tail segment) the clear moves back left.
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, true, 53, 6),
            Some(SearchPopupHit::Field(0))
        );
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, false, 36, 6),
            Some(SearchPopupHit::ClearField(0))
        );
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, true, 30, 7),
            Some(SearchPopupHit::Field(1))
        );

        // The shared date row (visual row 4 = terminal row 10): left of the
        // separator is From, right is To; the row's [ clear ] targets both.
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, true, 12 + 20, 10),
            Some(SearchPopupHit::Field(SearchField::DateFrom.index()))
        );
        assert_eq!(
            search_popup_hit_in(
                popup,
                false,
                &lens,
                0,
                0,
                true,
                12 + super::DATE_TO_X + 2,
                10
            ),
            Some(SearchPopupHit::Field(SearchField::DateTo.index()))
        );
        let mut with_date = lens;
        with_date[SearchField::DateFrom.index()] = 10;
        let clear_x = 12 + super::DATE_CLEAR_X;
        assert_eq!(
            search_popup_hit_in(popup, false, &with_date, 0, 0, true, clear_x, 10),
            Some(SearchPopupHit::ClearField(SearchField::DateFrom.index()))
        );
        // No date content -> the clear zone is just field focus.
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, true, clear_x, 10),
            Some(SearchPopupHit::Field(SearchField::DateTo.index()))
        );

        // Buttons at row 6 + 9 + 3 + 6 = 24: [ Search ] from x=12 width 10.
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, true, 12, 24),
            Some(SearchPopupHit::Button(0))
        );
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, true, 25, 24),
            Some(SearchPopupHit::Button(1))
        );
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, true, 38, 24),
            Some(SearchPopupHit::Button(2))
        );
        // Gap between buttons hits nothing.
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, true, 22, 24),
            None
        );
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, true, 5, 5),
            None
        );
    }

    /// File-option rows (action selector + checkbox, above the buttons) are
    /// targets only while the file field has text.
    #[test]
    fn full_history_checkbox_hit_needs_file_value() {
        use crate::app::SearchField;
        let popup = Rect::new(10, 5, 70, 22);
        let lens = [0usize; SearchField::ALL.len()];
        // Checkbox row 6 + 9 + 3 + 4 = 22, from column 12 + 16 = 28 on. Empty file field: nothing there.
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, true, 28, 22),
            None
        );
        let mut with_file = lens;
        with_file[SearchField::File.index()] = 8;
        assert_eq!(
            search_popup_hit_in(popup, false, &with_file, 0, 0, true, 28, 22),
            Some(SearchPopupHit::FullHistoryToggle)
        );
        // Left of it, under the label column, and the empty row above.
        assert_eq!(search_popup_hit_in(popup, false, &with_file, 0, 0, true, 12, 22), None);
        assert_eq!(search_popup_hit_in(popup, false, &with_file, 0, 0, true, 28, 21), None);
        // Past the label is dead space.
        let past = 28 + 4 + super::FULL_HISTORY_LABEL.len() as u16;
        assert_eq!(
            search_popup_hit_in(popup, false, &with_file, 0, 0, true, past, 22),
            None
        );

        // Action row 6 + 9 + 3 + 2 = 20: options at their zones, gaps dead.
        let zones = super::file_action_zones();
        assert_eq!(
            search_popup_hit_in(popup, false, &with_file, 0, 0, true, 12, 20),
            None
        );
        for (i, (x, width)) in zones.into_iter().enumerate() {
            assert_eq!(
                search_popup_hit_in(popup, false, &with_file, 0, 0, true, 12 + x, 20),
                Some(SearchPopupHit::FileAction(i)),
                "option {i} start"
            );
            assert_eq!(
                search_popup_hit_in(popup, false, &with_file, 0, 0, true, 12 + x + width - 1, 20),
                Some(SearchPopupHit::FileAction(i)),
                "option {i} end"
            );
        }
        // Empty file field: the action row is inert too.
        assert_eq!(
            search_popup_hit_in(popup, false, &lens, 0, 0, true, 12 + zones[0].0, 20),
            None
        );
    }
}
