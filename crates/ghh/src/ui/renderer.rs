//! Draws one frame: picks the screen for the current mode, then lays the
//! mouse selection, the dimming behind a popup, the popup of the mode, and
//! the About, help and context-menu overlays on top, in that order.

use crate::app::features::input_history::Offer;
use crate::app::{App, ConfirmAction, Mode};
use crate::ui::popups;
use ratatui::{Frame, layout::Rect, style::{Color, Style}};

/// Paints the mouse selection over what was just drawn and reads the
/// selected text back from the screen buffer into `selection.text`.
///
/// The one-shot requests of the mouse (word under the click, next word,
/// to the end of the row, to the end of the pane, the whole pane) are
/// worked out here and then cleared: only the drawn buffer knows where
/// the words are. Must run after the screen is drawn and before any popup.
fn render_text_selection(frame: &mut Frame, app: &mut App) {
    let Some(selection) = app.text_selection.as_mut() else {
        return;
    };
    let area = frame.area();
    let buffer = frame.buffer_mut();
    // The pane of the selection, kept inside the screen (it may have
    // shrunk since the click).
    let panel_start_column = selection.panel_start_column.max(area.x);
    let panel_start_row = selection.panel_start_row.max(area.y);
    let panel_end_column = selection
        .panel_end_column
        .min(area.right().saturating_sub(1));
    let panel_end_row = selection.panel_end_row.min(area.bottom().saturating_sub(1));
    // ── One-shot requests: each changes the corners once ──
    if selection.select_word {
        let row = selection.start_row.max(panel_start_row).min(panel_end_row);
        let column = selection
            .start_column
            .max(panel_start_column)
            .min(panel_end_column);
        if let Some((start, end)) = crate::ui::helpers::word_bounds_at(
            buffer,
            panel_start_column,
            panel_end_column,
            column,
            row,
        ) {
            selection.start_column = start;
            selection.end_column = end;
            selection.start_row = row;
            selection.end_row = row;
        }
        selection.select_word = false;
    }
    if selection.expand_next_word {
        let row = selection.end_row;
        if let Some(end) =
            crate::ui::helpers::next_word_end(buffer, panel_end_column, row, selection.end_column)
        {
            selection.end_column = end;
            selection.end_row = row;
        }
        selection.expand_next_word = false;
    }
    if selection.extend_to_row_end {
        selection.end_column = panel_end_column;
        selection.end_row = selection.start_row;
        selection.extend_to_row_end = false;
    }
    if selection.extend_to_panel_end {
        selection.end_column = panel_end_column;
        selection.end_row = panel_end_row;
        selection.extend_to_panel_end = false;
    }
    if selection.select_all_panel {
        selection.start_column = panel_start_column;
        selection.start_row = panel_start_row;
        selection.end_column = panel_end_column;
        selection.end_row = panel_end_row;
        selection.select_all_panel = false;
    }
    // ── Corners in reading order: a drag up or left gives them swapped ──
    let (start_row, start_column, end_row, end_column) =
        if (selection.start_row, selection.start_column)
            <= (selection.end_row, selection.end_column)
        {
            (
                selection.start_row,
                selection.start_column,
                selection.end_row,
                selection.end_column,
            )
        } else {
            (
                selection.end_row,
                selection.end_column,
                selection.start_row,
                selection.start_column,
            )
        };
    let start_row = start_row.max(panel_start_row).min(panel_end_row);
    let end_row = end_row.max(panel_start_row).min(panel_end_row);
    // ── Paint the cells and collect their text ──
    // The first row starts at the start column, the last ends at the end
    // column, rows between them take the full width of the pane.
    let mut lines = Vec::new();
    for row in start_row..=end_row {
        let left = if row == start_row {
            start_column.max(panel_start_column)
        } else {
            panel_start_column
        };
        let right = if row == end_row {
            end_column.min(panel_end_column)
        } else {
            panel_end_column
        };
        if left > right {
            continue;
        }
        let mut line = String::new();
        for column in left..=right {
            if let Some(cell) = buffer.cell_mut((column, row)) {
                line.push_str(cell.symbol());
                cell.set_bg(crate::ui::helpers::MUTED).set_fg(Color::White);
            }
        }
        lines.push(line.trim_end().to_string());
    }
    // A selection grown to the end of the pane, or over all of it, comes
    // with its text ready: the pane's own lines, not only the rows that
    // fit on screen.
    selection.text = selection
        .all_panel_text
        .clone()
        .unwrap_or_else(|| lines.join("\n"));
}

/// Dims every cell outside `popup`, so the popup stands out from the
/// screen behind it. With no rectangle the whole screen is dimmed.
fn render_modal_overlay(frame: &mut Frame, popup: Option<Rect>) {
    let area = frame.area();
    let buffer = frame.buffer_mut();
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            if popup
                .map(|rect| rect.contains((x, y).into()))
                .unwrap_or(false)
            {
                continue;
            }
            if let Some(cell) = buffer.cell_mut((x, y)) {
                // Indexed, not Rgb: Terminal.app (pre-macOS 26) drops truecolor.
                cell.set_fg(Color::Indexed(245)).set_bg(Color::Indexed(233));
            }
        }
    }
}

/// Draws the whole frame for the current state of the app.
pub fn render(frame: &mut Frame, app: &mut App) {
    render_frame(frame, app);
    // After drawing, so the positions are the ones the frame really shows
    // (drawing stops them at the end of each pane).
    app.remember_drawn_scroll();
}

/// The frame itself: screen, selection, dimming, then the popups. Later
/// layers cover earlier ones, so the order of the blocks is the stacking
/// order.
fn render_frame(frame: &mut Frame, app: &mut App) {
    // Debugger overlay takes the whole screen, also under its question.
    if app.debug_log_shown() {
        super::screens::render_debugger(frame, app);
        render_text_selection(frame, app);
        // This branch returns early, so it draws its popups itself.
        if matches!(app.mode(), Mode::Confirm(..)) {
            render_modal_overlay(frame, app.modal_popup_rect());
        }
        if app.show_help {
            popups::render_help(frame, app, frame.area());
        } else if let Mode::Confirm(action, yes_selected) = app.mode() {
            let refs = super::helpers::ref_kinds(app);
            popups::render_confirm_popup(frame, action, *yes_selected, frame.area(), &refs);
        }
        if let Some(menu_area) = app.context_menu_rect()
            && let Some(menu) = app.context_menu.as_ref()
        {
            popups::render_context_menu(frame, menu_area, menu, false);
        }
        return;
    }

    // ── Search: the commit list with the search popup over it ──
    if matches!(app.mode(), Mode::Search) {
        super::screens::render_normal(frame, app, frame.area(), false);
        render_text_selection(frame, app);
        if app.context_menu.is_none() {
            render_modal_overlay(frame, app.modal_popup_rect());
        }
        // This branch returns early, so it must draw the help overlay itself
        // (the [ Help ] button sets show_help while the popup is open).
        if app.show_help {
            popups::render_help(frame, app, frame.area());
        } else {
            popups::render_search_popup(frame, app, frame.area());
        }
        if let Some(menu_area) = app.context_menu_rect()
            && let Some(menu) = app.context_menu.as_ref()
        {
            popups::render_context_menu(frame, menu_area, menu, app.switch_blocked().is_some());
        }
        return;
    }

    let area = frame.area();

    // ── Which screen lies under the popup of this mode ──
    // A popup replaces the mode of its screen, so the screen is found
    // from what the popup asks about.
    let under_staging = matches!(
        &app.mode(),
        Mode::Staging
            | Mode::Confirm(ConfirmAction::Commit { .. }, _)
            | Mode::Confirm(ConfirmAction::DiscardStagingMessageEditor, _)
            | Mode::Confirm(ConfirmAction::Conflict { .. }, _)
            | Mode::EditCommitMessage
    )
        // A question asked from staging (the fixup, the name of a
        // stash) stays over staging.
        || (app.staging.is_some()
            && matches!(
                &app.mode(),
                Mode::Confirm(ConfirmAction::RefOp { .. }, _) | Mode::RefChoice
            ));
    let under_squash_confirm =
        matches!(&app.mode(), Mode::Confirm(ConfirmAction::Squash { .. }, _));
    let squash_msg_active = matches!(app.mode(), Mode::SquashMessage)
        || matches!(&app.mode(), Mode::Confirm(ConfirmAction::Squash { .. }, _));

    let under_stash = matches!(
        &app.mode(),
        Mode::Stash
            | Mode::Confirm(
                ConfirmAction::StashPop { .. } | ConfirmAction::StashDrop { .. },
                _
            )
    );

    // The Refs screen stays behind its popups (choice, confirm, help): its
    // state exists exactly while the screen is open.
    if app.conflict.is_some() {
        super::screens::render_conflict(frame, app);
    } else if app.compare.is_some() {
        super::screens::render_compare(frame, app);
    } else if app.reflog.is_some() {
        super::screens::render_reflog(frame, app);
    } else if app.repos.is_some() {
        super::screens::render_repos(frame, app);
    } else if app.options.is_some() {
        super::screens::render_options(frame, app);
    } else if app.undo_view.is_some() {
        super::screens::render_undo(frame, app);
    } else if app.refs.is_some() {
        super::screens::render_refs(frame, app);
    } else if under_stash {
        super::screens::render_stash(frame, app);
    } else if under_staging {
        super::screens::render_staging(frame, app);
    } else {
        super::screens::render_normal(
            frame,
            app,
            area,
            under_squash_confirm || matches!(app.mode(), Mode::Squash) || squash_msg_active,
        );
    }

    render_text_selection(frame, app);

    // The shell of `!`: over the view; nothing else has keys meanwhile,
    // but for the question of its `[x]`, a popup drawn below.
    if app.shell.shown
        && let Some(shell) = app.shell.shell.as_ref()
    {
        let popup = crate::app::layout::shell_popup_rect_in(area, app.shell.size, app.shell.placed);
        render_modal_overlay(frame, Some(popup));
        popups::render_shell_popup(frame, shell, &app.repo_name, app.shell.size, popup);
    } else if app.shell.shell.is_some() {
        // Hidden and alive: a mark at the end of the status row, which a
        // click takes as `!`.
        let mark = crate::app::layout::shell_mark_rect_in(area);
        let style = Style::default().fg(Color::Black).bg(Color::Yellow);
        frame.render_widget(ratatui::widgets::Paragraph::new(crate::app::layout::SHELL_MARK).style(style), mark);
    }

    // ── Popups ──
    // A context menu is small and opens at the pointer: nothing is dimmed
    // for it.
    if app.popup_visible() && app.context_menu.is_none() {
        render_modal_overlay(frame, app.modal_popup_rect());
    }

    // Help covers the popup of the mode instead of stacking on it.
    let render_mode_popup = !app.show_help;

    if render_mode_popup
        && matches!(app.mode(), Mode::SquashMessage)
        && let Some(sm) = &app.squash_msg
    {
        popups::render_multiline_editor_popup(
            frame,
            &sm.editor,
            &app.editor_title("Edit Squash Message"),
            area,
            app.editor_save_selected,
            app.multiline_editor_changed(),
            &app.editor_offer(&sm.editor),
        );
    }

    if render_mode_popup
        && matches!(app.mode(), Mode::EditCommitMessage)
        && let Some(editor) = &app.commit_msg_editor
    {
        popups::render_multiline_editor_popup(
            frame,
            editor,
            &app.editor_title("Edit Commit Message"),
            area,
            app.editor_save_selected,
            app.multiline_editor_changed(),
            &app.editor_offer(editor),
        );
    }

    if render_mode_popup
        && matches!(app.mode(), Mode::EditConflict)
        && let Some(editor) = &app.commit_msg_editor
    {
        popups::render_multiline_editor_popup(
            frame,
            editor,
            &app.conflict_editor_title(),
            area,
            app.editor_save_selected,
            app.multiline_editor_changed(),
            &Offer { code: true, ..Default::default() },
        );
    }

    if render_mode_popup && let Mode::Confirm(action, yes_selected) = &app.mode() {
        let refs = super::helpers::ref_kinds(app);
        super::popups::render_confirm_popup(frame, action, *yes_selected, area, &refs);
    }

    if render_mode_popup
        && matches!(app.mode(), Mode::Edit)
        && let Some(edit) = &app.edit
    {
        popups::render_edit_popup(frame, edit, area, app.input_anchor);
    }

    if render_mode_popup
        && matches!(app.mode(), Mode::EditCommitField)
        && let Some(editor) = &app.commit_msg_editor
    {
        popups::render_multiline_editor_popup(
            frame,
            editor,
            &app.editor_title("Edit Message"),
            area,
            app.editor_save_selected,
            app.multiline_editor_changed(),
            &app.editor_offer(editor),
        );
    }

    if render_mode_popup
        && matches!(app.mode(), Mode::RefChoice)
        && let Some(choice) = &app.ref_choice
    {
        popups::render_choice_popup(
            frame,
            choice,
            area,
            &super::helpers::ref_kinds(app),
            &app.choice_offer(),
            app.input_anchor,
        );
    }

    // ── Overlays that are not modes: About, help, context menu ──
    if app.show_about {
        popups::render_about_popup(frame, area);
    }
    if let Some(notice) = &app.switched_notice {
        popups::render_switched_popup(frame, notice, &app.repo_name, area);
    }
    if app.show_help && app.context_menu.is_none() {
        popups::render_help(frame, app, area);
    }

    if let Some(menu_area) = app.context_menu_rect()
        && let Some(menu) = app.context_menu.as_ref()
    {
        popups::render_context_menu(frame, menu_area, menu, app.switch_blocked().is_some());
    }
}
