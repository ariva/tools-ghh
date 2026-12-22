//! Choice popup: a question with several answers, one of them possibly
//! DANGER, and a one-line input for the answers that need a name.

use crate::app::features::ref_actions::RefChoice;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

/// Draws the choice popup, top to bottom: the question lines, the input
/// with its row under it (when the choice asks for a name), the answers,
/// the keys. The rectangle comes from `choice_popup_rect_in`, the same one
/// the mouse is tested against.
pub fn render_choice_popup(
    frame: &mut Frame,
    choice: &RefChoice,
    area: Rect,
    refs: &crate::ui::helpers::RefKinds,
    // What the history of the input offers (`App::choice_offer`).
    offer: &crate::app::features::input_history::Offer,
    // Where the selection in the input starts (`App::input_anchor`).
    anchor: Option<usize>,
) {
    let popup = crate::app::layout::choice_popup_rect_in(choice, area);
    frame.render_widget(Clear, popup);
    let border = Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD);
    let block = Block::default()
        .title(format!(" {} ", choice.title))
        .borders(Borders::ALL)
        .border_style(border);

    // ── The question, with the names in it coloured ──
    let mut lines: Vec<Line<'static>> = vec![Line::raw("")];
    for (index, text) in choice.lines.iter().enumerate() {
        let colour = if choice.warn_first && index == 0 { Color::Yellow } else { Color::White };
        let mut spans = vec![Span::raw("  ")];
        spans.extend(crate::ui::helpers::highlight_question(
            text,
            refs,
            Style::default().fg(colour),
        ));
        lines.push(Line::from(spans));
    }
    if !choice.lines.is_empty() {
        lines.push(Line::raw(""));
    }
    // ── The input and the row under it ──
    if let Some((label, text)) = &choice.input {
        let label = format!("  {label}: ");
        // Inside the borders, after the label; a long name scrolls there.
        let room = usize::from(popup.width).saturating_sub(2 + label.chars().count() + 1);
        let mut spans = vec![Span::styled(label, Style::default().fg(Color::Yellow))];
        spans.extend(crate::ui::helpers::cursor_spans_selecting(
            text,
            choice.cursor,
            anchor,
            room,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ));
        lines.push(Line::from(spans));
        // Set apart by an empty row above and under it, and always
        // there, so the popup does not jump: why the name was not taken,
        // else what the history offers (as the search popup's suggestions).
        lines.push(Line::raw(""));
        lines.push(match choice.error.as_deref() {
            Some(reason) => Line::styled(format!("  {reason}"), Style::default().fg(Color::Red)),
            None => crate::ui::helpers::offer_line(offer, usize::from(popup.width).saturating_sub(2)),
        });
        lines.push(Line::raw(""));
    }
    // ── The answers: the selected one filled, a DANGER one red ──
    for (index, option) in choice.options.iter().enumerate() {
        let selected = index == choice.selected;
        let color = if option.danger {
            Color::Red
        } else {
            Color::White
        };
        let style = if selected {
            Style::default()
                .fg(Color::Black)
                .bg(if option.danger {
                    Color::Red
                } else {
                    Color::Green
                })
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(color)
        };
        lines.push(Line::from(vec![
            Span::raw(if selected { "  > " } else { "    " }),
            Span::styled(option.label.clone(), style),
        ]));
    }
    lines.push(Line::raw(""));
    // ── What the selected answer does, under a divider ──
    let rows = choice.options.iter().map(|option| option.help.len()).max().unwrap_or(0);
    let divider = (rows > 0).then_some(lines.len() as u16);
    if rows > 0 {
        lines.push(Line::raw(""));
        let help = choice.options.get(choice.selected).map_or(&[][..], |option| &option.help);
        for row in 0..rows {
            let text = help.get(row).map_or("", String::as_str);
            let mut spans = vec![Span::raw("  ")];
            spans.extend(crate::ui::helpers::highlight_question(text, refs, Style::default().fg(Color::Gray)));
            lines.push(Line::from(spans));
        }
        lines.push(Line::raw(""));
    }
    lines.push(Line::styled(
        // An input with a history: the arrows walk it, Tab completes from
        // it (and moves between the options when there is nothing to
        // complete; Ctrl with the arrows moves between them always).
        if crate::app::features::input_history::kind_of(choice).is_some() {
            "  \u{2191}\u{2193} earlier names   Tab complete   Enter accept   Esc cancel"
        } else if choice.title == crate::app::features::repos::ADD_TITLE {
            "  Tab complete   \u{2191}\u{2193} choose   Enter accept   Esc cancel"
        } else if choice.input.is_some() {
            "  \u{2191}\u{2193} choose   type the name   Enter accept   Esc cancel"
        } else {
            "  \u{2191}\u{2193} choose   Enter accept   Esc cancel"
        },
        Style::default().fg(crate::ui::helpers::MUTED),
    ));
    frame.render_widget(Paragraph::new(lines).block(block), popup);
    // From border to border; left out where the popup was cut above it.
    if let Some(row) = divider.map(|row| popup.y + 1 + row).filter(|row| row + 1 < popup.bottom()) {
        let line = format!("\u{251c}{}\u{2524}", "\u{2500}".repeat(usize::from(popup.width.saturating_sub(2))));
        frame.buffer_mut().set_string(popup.x, row, line, border);
    }
}

#[cfg(test)]
mod tests {
    use super::render_choice_popup;
    use crate::app::features::ref_actions::{ChoiceAction, ChoiceOption, RefChoice};
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    /// Under the input, as the search popup shows suggestions: the
    /// candidates with the typed letters picked out; a reason why the
    /// name was refused takes the row instead.
    #[test]
    fn suggestions_stand_under_the_input() {
        use crate::app::features::input_history::Offer;
        use ratatui::style::Color;
        let offer = Offer {
            walking: None,
            candidates: vec!["feature/coupons".into(), "hotfix/coupon-fix".into()],
            typed: "coup".into(),
            limit: 0,
            ..Default::default()
        };
        let line = crate::ui::helpers::offer_line(&offer, 66);
        let text: String = line.spans.iter().map(|span| span.content.as_ref()).collect();
        assert!(text.starts_with("  Suggestions: feature/coupons   hotfix/coupon-fix"), "{text}");
        let yellow: String = (line.spans.iter())
            .filter(|span| span.style.fg == Some(Color::Yellow))
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(yellow, "coupcoup", "what was typed, in both");
        // Too many for the row: whole names, then "...".
        let many = Offer {
            walking: None,
            candidates: (0..9).map(|n| format!("feature/number-{n}")).collect(),
            typed: String::new(),
            limit: 0,
            ..Default::default()
        };
        let text: String = (crate::ui::helpers::offer_line(&many, 66).spans.iter())
            .map(|span| span.content.as_ref())
            .collect();
        assert!(text.ends_with("...") && text.chars().count() <= 66, "{text}");
        // A long candidate is cut at 40 characters with "..."; the
        // settings may say another number.
        let long = Offer {
            walking: None,
            candidates: vec!["a".repeat(60), "short".into()],
            typed: String::new(),
            limit: 0,
            ..Default::default()
        };
        let text = crate::ui::helpers::offer_line(&long, 100).to_string();
        assert!(text.contains(&format!("{}...   short", "a".repeat(37))), "{text}");
        assert!(!text.contains(&"a".repeat(38)), "{text}");
        let text = crate::ui::helpers::offer_line(&Offer { limit: 12, ..long }, 100).to_string();
        assert!(text.contains(&format!("{}...   short", "a".repeat(9))), "{text}");
        let walking = Offer {
            walking: Some("history 2 / 5".into()),
            ..Default::default()
        };
        assert_eq!(crate::ui::helpers::offer_line(&walking, 66).to_string(), "  history 2 / 5");
        assert_eq!(crate::ui::helpers::offer_line(&Offer::default(), 66).to_string(), "");
    }

    /// Everything the popup has is on screen: title, question, input with
    /// its cursor, the reason a name was refused, the answers with the
    /// selected one marked; names in the question get their colour.
    #[test]
    fn popup_shows_question_input_error_and_options() {
        let option = |label: &str, danger: bool| ChoiceOption {
            label: label.into(),
            danger,
            action: ChoiceAction::Cancel,
            help: Vec::new(),
        };
        let choice = RefChoice {
            title: "Switch to topic".into(),
            lines: vec!["You have uncommitted changes: 2 unstaged.".into()],
            input: Some(("Name".into(), "feature/x".into())),
            cursor: 9,
            error: Some("A branch named feature/x exists already.".into()),
            warn_first: false,
            options: vec![
                option("Stash them, switch", false),
                option("Discard them and switch   DANGER", true),
                option("Cancel", false),
            ],
            selected: 1,
        };
        let area = Rect::new(0, 0, 100, 30);
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|frame| render_choice_popup(frame, &choice, area, &Default::default(), &Default::default(), None))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let screen: String = (0..30u16)
            .map(|y| {
                (0..100)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        // The cursor: a yellow cell after the name; inside it, the
        // character under it.
        let cursor_cell = |buffer: &ratatui::buffer::Buffer| -> String {
            (buffer.content().iter())
                .filter(|cell| cell.bg == ratatui::style::Color::Yellow)
                .map(|cell| cell.symbol())
                .collect()
        };
        assert_eq!(cursor_cell(&buffer), " ");
        let inside = RefChoice {
            cursor: 3,
            ..choice.clone()
        };
        terminal
            .draw(|frame| render_choice_popup(frame, &inside, area, &Default::default(), &Default::default(), None))
            .unwrap();
        assert_eq!(cursor_cell(terminal.backend().buffer()), "t");
        // Names in the question lines are coloured as in the confirm popup.
        let named = RefChoice {
            lines: vec!["Leave main for topic at 7c1d2aa?".into()],
            ..choice.clone()
        };
        let refs: crate::ui::helpers::RefKinds = [("topic".to_string(), crate::git::RefKind::Branch)].into();
        terminal
            .draw(|frame| render_choice_popup(frame, &named, area, &refs, &Default::default(), None))
            .unwrap();
        let blue: String = (terminal.backend().buffer().content().iter())
            .filter(|cell| cell.fg == ratatui::style::Color::Indexed(75))
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(blue, "topic", "main is not a known name here");
        for part in [
            "Switch to topic",
            "You have uncommitted changes: 2 unstaged.",
            "Name: feature/x",
            "exists already",
            "    Stash them, switch",
            "  > Discard them and switch   DANGER",
            "    Cancel",
            "Enter accept",
        ] {
            assert!(screen.contains(part), "{part:?} missing in\n{screen}");
        }
    }

    /// The selected answer is the filled one: green, or red when it is
    /// the DANGER answer, which is written in red also when it is not
    /// selected. The last line names the keys the popup has.
    #[test]
    fn the_selected_answer_is_filled_and_the_danger_one_is_red() {
        use ratatui::style::Color;
        let option = |label: &str, danger: bool| ChoiceOption {
            label: label.into(),
            danger,
            action: ChoiceAction::Cancel,
            help: Vec::new(),
        };
        let choice = |selected: usize| RefChoice {
            title: "Switch to topic".into(),
            lines: vec!["You have uncommitted changes: 2 unstaged.".into()],
            input: None,
            cursor: 0,
            error: None,
            warn_first: false,
            options: vec![
                option("Stash them, switch", false),
                option("Discard them and switch", true),
                option("Cancel", false),
            ],
            selected,
        };
        let area = Rect::new(0, 0, 100, 30);
        // (foreground, background) of the first letter of each answer.
        let draw = |choice: &RefChoice| -> (String, Vec<(Color, Color)>) {
            let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
            terminal
                .draw(|frame| render_choice_popup(frame, choice, area, &Default::default(), &Default::default(), None))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            let rows: Vec<String> = (0..30)
                .map(|y| (0..100).map(|x| buffer[(x, y)].symbol().to_string()).collect())
                .collect();
            let colours = (choice.options.iter())
                .map(|option| {
                    let y = rows.iter().position(|row| row.contains(&option.label)).unwrap();
                    let x = rows[y][..rows[y].find(&option.label).unwrap()].chars().count();
                    let cell = &buffer[(x as u16, y as u16)];
                    (cell.fg, cell.bg)
                })
                .collect();
            (rows.join("\n"), colours)
        };

        let (text, colours) = draw(&choice(0));
        assert!(text.contains("  > Stash them, switch"), "{text}");
        assert_eq!(colours[0], (Color::Black, Color::Green), "selected: filled green");
        assert_eq!(colours[1], (Color::Red, Color::Reset), "DANGER is red where it stands");
        assert_eq!(colours[2], (Color::White, Color::Reset));
        assert!(text.contains("choose   Enter accept   Esc cancel"), "{text}");
        assert!(!text.contains("type the name"), "no input, no such key: {text}");

        let (text, colours) = draw(&choice(1));
        assert!(text.contains("  > Discard them and switch"), "{text}");
        assert_eq!(colours[1], (Color::Black, Color::Red), "selected DANGER: filled red");
        assert_eq!(colours[0], (Color::White, Color::Reset));

        // A name to type, without and with a history of names.
        let upstream = RefChoice {
            title: "Upstream of topic".into(),
            input: Some(("Track".into(), "origin/topic".into())),
            ..choice(0)
        };
        assert!(draw(&upstream).0.contains("choose   type the name   Enter accept"));
        let branch = RefChoice {
            title: "New branch".into(),
            input: Some(("Name".into(), String::new())),
            ..choice(0)
        };
        let text = draw(&branch).0;
        assert!(text.contains("earlier names   Tab complete   Enter accept"), "{text}");
    }

    /// The add popup of the Repositories view: what is at the typed path
    /// in its colour, then the folders with the repositories among them
    /// green; Tab is named first among the keys.
    #[test]
    fn a_path_input_says_what_is_at_the_path() {
        use crate::app::features::input_history::{Note, Offer};
        use ratatui::style::Color;
        let choice = RefChoice {
            title: crate::app::features::repos::ADD_TITLE.into(),
            lines: Vec::new(),
            input: Some(("Path".into(), "~/dev/".into())),
            cursor: 6,
            error: None,
            warn_first: false,
            options: vec![ChoiceOption {
                label: "Add and open".into(),
                danger: false,
                action: ChoiceAction::Cancel,
                help: Vec::new(),
            }],
            selected: 0,
        };
        let area = Rect::new(0, 0, 100, 30);
        // The text of the screen, and the text drawn in `color`.
        let draw = |offer: &Offer, color: Color| -> (String, String) {
            let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
            terminal
                .draw(|frame| render_choice_popup(frame, &choice, area, &Default::default(), offer, None))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text = |only: Option<Color>| -> String {
                (buffer.content().iter())
                    .filter(|cell| only.is_none_or(|color| cell.fg == color))
                    .map(|cell| cell.symbol())
                    .collect()
            };
            (text(None), text(Some(color)).trim().to_string())
        };
        let offer = |note: Option<(Note, &str)>, candidates: &[&str]| Offer {
            candidates: candidates.iter().map(|name| name.to_string()).collect(),
            note: note.map(|(kind, text)| (kind, text.to_string())),
            repositories: vec!["tools-x/".into()],
            ..Default::default()
        };
        let (text, green) = draw(&offer(Some((Note::Good, "Repository: ~/dev/tools-x")), &["src/"]), Color::Green);
        assert!(text.contains("Repository: ~/dev/tools-x   Suggestions: src/"), "{text}");
        assert!(green.starts_with("Repository: ~/dev/tools-x"), "{green}");
        assert!(text.contains("Tab complete   \u{2191}\u{2193} choose   Enter accept   Esc cancel"), "{text}");
        let (text, green) = draw(&offer(None, &["docs/", "tools-x/"]), Color::Green);
        assert!(text.contains("Suggestions: docs/   tools-x/"), "{text}");
        assert!(green.contains("tools-x/") && !green.contains("docs/"), "the repository only: {green}");
        let (_, red) = draw(&offer(Some((Note::Bad, "No such folder")), &[]), Color::Red);
        assert_eq!(red, "No such folder");
        let (_, muted) = draw(&offer(Some((Note::Quiet, "Not a git repository")), &[]), crate::ui::helpers::MUTED);
        assert!(muted.contains("Not a git repository"), "{muted}");
        // A note that fills the row leaves no room for half a candidate.
        let long = format!("Repository: ~/{}", "deep/".repeat(12));
        let (text, _) = draw(&offer(Some((Note::Good, &long)), &["src/"]), Color::Green);
        assert!(!text.contains("Suggestions"), "{text}");
    }
}
