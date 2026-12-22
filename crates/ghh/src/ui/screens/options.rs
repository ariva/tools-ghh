//! Options view (`o`): the settings in groups, each with its value; beside
//! the list, what the selected one means, what it takes and where its
//! value comes from.

use crate::app::App;
use crate::app::features::options::{OptionRow, OptionsState, RESTORE_BUTTON, Source};
use crate::settings_list::{Kind, Setting};
use crate::ui::helpers::{MUTED, truncate};
use ratatui::{
    Frame,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph, Wrap},
};

/// Width of the value column of the list.
const VALUE_WIDTH: usize = 20;

/// The Options screen: the list of settings, the Actions pane with the
/// restore button under it, the "About this setting" pane beside it (unless
/// hidden), and the filter line on the status row while it is typed into.
pub fn render_options(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let chunks = crate::app::layout::main_chunks(area, 0);
    // Geometry comes from app::layout so mouse hit-testing always agrees.
    let show_about = app.options.as_ref().is_some_and(|view| !view.hide_about);
    let (list_rect, about_rect, button_rect) =
        crate::app::layout::options_regions_in(area, app.splits, show_about);
    let title = Paragraph::new(crate::ui::helpers::view_title(
        &app.title_layout(chunks[0].width),
        // View 8 in the strip; its key is `o`.
        8,
    ));
    frame.render_widget(title, chunks[0]);
    super::details::render_view_status(frame, app, chunks[3]);

    let Some(view) = app.options.as_ref() else {
        return;
    };
    // Inside the borders and after the "> " cursor column.
    let width = usize::from(list_rect.width).saturating_sub(4);
    let label_width = width.saturating_sub(VALUE_WIDTH + 4).max(12);
    let (open, closed) = match crate::ui::helpers::ascii_symbols() {
        true => ("v", ">"),
        false => ("\u{25be}", "\u{25b8}"),
    };
    let selected = view.list_state.selected();
    let items: Vec<ListItem<'static>> = (view.rows.iter().enumerate())
        .map(|(index, row)| match row {
            OptionRow::Group { name, count, folded } => {
                let mut spans = vec![Span::styled(
                    format!("{} {name}", if *folded { closed } else { open }),
                    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                )];
                if *folded {
                    spans.push(Span::styled(
                        format!("  {count} more: Enter opens"),
                        Style::default().fg(MUTED),
                    ));
                }
                ListItem::new(Line::from(spans))
            }
            OptionRow::Setting(setting) => {
                let value = app.option_value(setting);
                let label = format!("  {:<label_width$}  ", truncate(setting.label, label_width));
                let mut spans = vec![Span::raw(label)];
                // The value being typed is drawn with its cursor, in the
                // selected row only.
                match view.editing.as_ref().filter(|_| selected == Some(index)) {
                    Some((text, cursor)) => spans.extend(crate::ui::helpers::cursor_spans_selecting(
                        text,
                        *cursor,
                        app.input_anchor,
                        VALUE_WIDTH,
                        Style::default(),
                    )),
                    None => {
                        let shown = if value.value.is_empty() { "not set" } else { &value.value };
                        // A value that is not the default stands out.
                        let style = match (value.source, value.value == setting.default) {
                            (Source::Overrides, _) => Style::default().fg(Color::Red),
                            (_, true) => Style::default().fg(MUTED),
                            (_, false) => Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                        };
                        spans.push(Span::styled(truncate(shown, VALUE_WIDTH), style));
                        if value.source == Source::Overrides {
                            spans.push(Span::styled("  locked", Style::default().fg(Color::Red)));
                        }
                    }
                }
                ListItem::new(Line::from(spans))
            }
            OptionRow::Info { label, value } => ListItem::new(Line::from(vec![
                Span::styled(format!("  {label}: "), Style::default().fg(MUTED)),
                Span::raw(truncate(value, width.saturating_sub(label.len() + 4))),
            ])),
        })
        .collect();
    let filtered = if view.filter.is_empty() {
        String::new()
    } else {
        format!(" matching \"{}\"", view.filter)
    };
    let settings = (view.rows.iter())
        .filter(|row| matches!(row, OptionRow::Setting(_)))
        .count();
    let block = Block::default()
        .title(format!(" Options: {settings} settings listed{filtered} "))
        .borders(Borders::ALL)
        .border_style(focus_border(!view.button_focused));
    // Everything read from the view is taken out here: the list widget
    // below needs the view mutably, for its list state.
    let about = about_lines(app, view);
    let button_focused = view.button_focused;
    let filter_line = view.filter_input.then(|| (view.filter.clone(), view.filter_cursor));
    let nothing = view.rows.is_empty();
    let Some(view) = app.options.as_mut() else {
        return;
    };
    if nothing {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "No setting matches. Esc clears the filter.",
                Style::default().fg(MUTED),
            ))
            .block(block),
            list_rect,
        );
    } else {
        let list = List::new(items)
            .block(block)
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD))
            .highlight_symbol("> ");
        frame.render_stateful_widget(list, list_rect, &mut view.list_state);
    }
    // Under the list: a button as in the message popups (`[ SAVE ]`) —
    // brackets, capitals, its text in red. The focus shows in the border
    // of its pane and in bold.
    let filled = Style::default().fg(Color::Red);
    let button = Line::from(vec![
        Span::raw("  "),
        Span::styled(
            format!(" [ {} ] ", RESTORE_BUTTON.to_uppercase()),
            match button_focused {
                true => filled.add_modifier(Modifier::BOLD),
                false => filled,
            },
        ),
        Span::styled(
            match button_focused {
                true => "   Enter: asks first   Tab: back to the list",
                false => "   R, or Tab and Enter",
            },
            Style::default().fg(MUTED),
        ),
    ]);
    frame.render_widget(
        // Room around the button: an empty row above and under it.
        Paragraph::new(vec![Line::raw(""), button]).block(
            Block::default()
                .title(" Actions ")
                .borders(Borders::ALL)
                .border_style(focus_border(button_focused)),
        ),
        button_rect,
    );
    if about_rect.width > 0 {
        frame.render_widget(
            Paragraph::new(about).wrap(Wrap { trim: false }).block(
                Block::default()
                    .title(" About this setting ")
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(MUTED)),
            ),
            about_rect,
        );
    }
    // The filter line takes the status row while it is typed into.
    if let Some((filter, cursor)) = filter_line {
        const LABEL: &str = "Filter: ";
        const HINT: &str = "   Enter: keep  Esc: clear";
        let room = usize::from(chunks[3].width).saturating_sub(LABEL.len() + HINT.len());
        let mut spans = vec![Span::styled(LABEL, Style::default().fg(Color::Yellow))];
        spans.extend(crate::ui::helpers::cursor_spans(&filter, cursor, room, Style::default()));
        spans.push(Span::styled(HINT, Style::default().fg(MUTED)));
        frame.render_widget(ratatui::widgets::Clear, chunks[3]);
        frame.render_widget(Paragraph::new(Line::from(spans)), chunks[3]);
    }
}

/// Border of the pane that has the focus, and of the other one.
fn focus_border(focused: bool) -> Style {
    Style::default().fg(if focused { Color::Yellow } else { MUTED })
}

/// What a setting takes, in words.
fn takes(setting: &Setting) -> String {
    match setting.kind {
        Kind::Bool => "yes | no".into(),
        Kind::Choice(choices) => choices.join(" | "),
        Kind::Number(low, high) => format!("a number, {low} to {high}"),
        Kind::Text => "text; empty = not set".into(),
    }
}

/// The text of the pane beside the list as it is copied: a paragraph a
/// line, not wrapped. `None`: the view is not open or lists nothing.
pub(crate) fn about_text(app: &App) -> Option<String> {
    let view = app.options.as_ref()?;
    let lines = about_lines(app, view);
    (!lines.is_empty()).then(|| lines.iter().map(Line::to_string).collect::<Vec<_>>().join("\n"))
}

/// The pane beside the list, for the selected row: a setting (what it
/// means, its value, where the value comes from, the keys that change it),
/// a group, or a line that is only for reading. With the focus on the
/// restore button it explains the button instead.
fn about_lines(app: &App, view: &OptionsState) -> Vec<Line<'static>> {
    let quiet = Style::default().fg(MUTED);
    let heading = Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD);
    let field = |label: &str, value: String| {
        Line::from(vec![Span::styled(format!("{label:<9}"), quiet), Span::raw(value)])
    };
    let (global, repo, local) = app.settings.paths();
    if view.button_focused {
        return vec![
            Line::styled("Restore default settings", heading),
            Line::raw(""),
            Line::raw(
                "Puts every setting of this repository back to its default: behaviour, looks, the sizes and panes of every view, diagnostics.",
            ),
            Line::raw(""),
            Line::raw("Asks first and lists what will change. Enter here, a click, or R from the list."),
            Line::raw(""),
            Line::styled(
                "Not touched: settings locked by `overrides`, other repositories, the sections `defaults` and `overrides` of the settings file, the session and the undo list. d on a line puts back that one setting only.",
                quiet,
            ),
        ];
    }
    match view.selected() {
        Some(OptionRow::Setting(setting)) => {
            let value = app.option_value(setting);
            let shown = |text: &str| if text.is_empty() { "not set".to_string() } else { text.to_string() };
            let from = match value.source {
                Source::BuiltIn => "the built-in default".to_string(),
                Source::Defaults => format!("`defaults` in {}", global.display()),
                Source::Repo => repo.display().to_string(),
                Source::Local => local.display().to_string(),
                Source::Overrides => format!("`overrides` in {}", global.display()),
                Source::Here => "changed in this ghh, saved on quit".to_string(),
            };
            let mut lines = vec![
                Line::styled(setting.label.to_string(), heading),
                Line::styled(setting.key.to_string(), quiet),
                Line::raw(""),
                Line::raw(setting.text.to_string()),
                Line::raw(""),
                field("Value", shown(&value.value)),
                field("Takes", takes(setting)),
                field("Default", shown(&value.inherited)),
                field("From", from),
                field(
                    "Applies",
                    match setting.at_once {
                        true => "at once".to_string(),
                        false => "at the next start of ghh".to_string(),
                    },
                ),
                Line::raw(""),
            ];
            lines.push(match value.source {
                Source::Overrides => Line::styled(
                    "Locked: `overrides` wins over every change made here. Change it in that file.",
                    Style::default().fg(Color::Red),
                ),
                _ => Line::styled(
                    match setting.kind {
                        Kind::Bool => "Space or Enter changes it. d: back to the default.",
                        Kind::Choice(_) => "Space or Enter: next value; + / -: next / previous. d: back to the default.",
                        Kind::Number(..) => "+ / -: one up / down; Enter: type it. d: back to the default.",
                        Kind::Text => "Enter: type it. d: back to the default.",
                    },
                    quiet,
                ),
            });
            lines
        }
        Some(OptionRow::Group { name, count, .. }) => {
            let text = match *name {
                "Session" => "What ghh puts back when it starts, what it does when another ghh saved the session of this repository, and whether it asks before it quits.",
                "Remote" => "Pull, the tags of the remote, the main branch, and when ghh asks whether to force a push that git refused. The force-push settings only decide whether the question is asked: nothing is forced without it.",
                "Commit and input" => "What Enter does in staging, and what ghh remembers and offers again in the fields you type into.",
                "Undo" => "How many changes the undo list keeps, and where.",
                "Loading" => "What ghh reads ahead, and how often it looks for changes made outside.",
                "Looks" => "What the commit list and the first line show.",
                "Layout" => "Sizes of the panes of every view and whether the panes beside a list are shown. Set by dragging a border and by v in each view; here they can be read, set by number, and put back: d on this line resets them all.",
                "Diagnostics" => "The debug log (F12) and the log file.",
                _ => "Where the settings are kept, this repository, and ghh itself: version, build, author, source. For reading.",
            };
            vec![
                Line::styled(name.to_string(), heading),
                Line::styled(format!("{count} lines"), quiet),
                Line::raw(""),
                Line::raw(text.to_string()),
                Line::raw(""),
                Line::styled("Enter or Space folds and unfolds the group.", quiet),
                Line::raw(""),
                Line::raw("A change is used at once where it can be, and written at once to:"),
                Line::raw(format!("  {}", repo.display())),
                Line::styled(
                    "the settings file of this repository; other repositories keep their own values.",
                    quiet,
                ),
            ]
        }
        Some(OptionRow::Info { label, value }) => vec![
            Line::styled(label.to_string(), heading),
            Line::raw(""),
            Line::raw(value.clone()),
            Line::raw(""),
            Line::styled(
                "For reading. Every repository has a settings file of its own; `global`, `defaults` and `overrides` of the settings file for all of them are written by hand (docs/SETTINGS.md).",
                quiet,
            ),
        ],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};

    /// The Options screen drawn 140x30, a row a line.
    fn draw(app: &mut App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(140, 30)).unwrap();
        terminal.draw(|frame| super::render_options(frame, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..30u16)
            .map(|y| (0..140).map(|x| buffer[(x, y)].symbol().to_string()).collect::<String>() + "\n")
            .collect()
    }

    /// The list names groups, settings and values; the pane beside it
    /// explains the selected one and says where its value comes from.
    #[test]
    fn options_view_lists_settings_and_explains_the_selected_one() {
        let dir = std::env::temp_dir().join(format!("ghh-options-ui-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(dir.clone(), true);
        // Nothing is left behind in the temp folder: the app needs it
        // only to start.
        let _ = std::fs::remove_dir(&dir);
        app.initial_history_loader_rx = None;
        app.process_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        let screen = draw(&mut app);
        for part in [
            "o Options",
            "u Undo",
            "Session",
            "Start where you left",
            "Remote",
            "Pull: both sides have new commits",
            "About this setting",
            "restore_session",
            "yes | no",
            "the built-in default",
            "at the next start of ghh",
        ] {
            assert!(screen.contains(part), "{part:?} missing in\n{screen}");
        }
        // Layout is folded (it is further down than this screen shows).
        let folded = app.options.as_ref().unwrap().rows.iter().any(|row| {
            matches!(row, crate::app::features::options::OptionRow::Group { name: "Layout", folded: true, .. })
        });
        assert!(folded);
        // The end of the list: ghh itself.
        app.process_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));
        let screen = draw(&mut app);
        for part in ["More Information", "Author: Arunas Ivanauskas", "Source: http"] {
            assert!(screen.contains(part), "{part:?} missing in\n{screen}");
        }
        // The button is in its own pane under the list.
        assert!(screen.contains("Actions") && screen.contains("[ RESTORE DEFAULT SETTINGS ]    R, or Tab and Enter"), "{screen}");
        app.process_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        let screen = draw(&mut app);
        assert!(screen.contains("Asks first and lists what will change"), "{screen}");
        app.process_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        // Hidden with v: the list takes the width.
        app.process_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        assert!(!draw(&mut app).contains("About this setting"));
        assert!(!app.side_panes.options);
        let _ = std::fs::remove_dir_all(dir);
    }
}
