//! Confirm popup: a Yes / No question before something is done, with
//! DANGER written above it when the answer can lose work.

use crate::app::ConfirmAction;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

/// Draws the question of `action` with its two buttons. `yes_selected`
/// says which button is filled — the one Enter takes. The rectangle comes
/// from `confirm_popup_rect_in`, the same one the mouse is tested against,
/// so the rows here (blank, DANGER, question, blank, buttons) must stay in
/// step with `App::confirm_popup_button_rects`.
pub fn render_confirm_popup(
    frame: &mut Frame,
    action: &ConfirmAction,
    yes_selected: bool,
    area: Rect,
    refs: &crate::ui::helpers::RefKinds,
) {
    let popup = crate::app::layout::confirm_popup_rect_in(
        action.is_dangerous(),
        &action.prompt_lines(),
        area,
    );
    frame.render_widget(Clear, popup);

    let block = Block::default()
        .title(format!(" {} ", action.title()))
        .borders(Borders::ALL)
        .border_style(
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        );

    let mut lines: Vec<Line<'static>> = vec![Line::raw("")];
    if action.is_dangerous() {
        lines.push(Line::styled(
            "  DANGER",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ));
    }
    // The question itself is bold; what explains it under it is plain
    // text — a popup of ten bold lines shouts, and nothing in it stands out.
    let question = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);
    let text = Style::default();
    for (index, l) in action.prompt_lines().iter().enumerate() {
        let base = if index == 0 { question } else { text };
        let mut spans = vec![Span::raw("  ")];
        spans.extend(crate::ui::helpers::highlight_question(l, refs, base));
        lines.push(Line::from(spans));
    }
    lines.push(Line::raw(""));

    // ── Buttons: the selected one filled, the other in its colour ──
    let yes_style = if yes_selected {
        Style::default()
            .fg(Color::Black)
            .bg(Color::Green)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Green)
    };
    let no_style = if !yes_selected {
        Style::default()
            .fg(Color::Black)
            .bg(Color::Red)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Red)
    };
    lines.push(Line::from(vec![
        Span::raw("  "),
        Span::styled("  Yes  ", yes_style),
        Span::raw("   "),
        Span::styled("  No  ", no_style),
        Span::styled(
            "      \u{2190}\u{2192} switch  Enter accept",
            Style::default().fg(crate::ui::helpers::MUTED),
        ),
    ]));

    let para = Paragraph::new(lines).block(block);
    frame.render_widget(para, popup);
}

#[cfg(test)]
mod tests {
    use super::render_confirm_popup;
    use crate::app::ConfirmAction;
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    /// An undo is named in the title; every other question is "Confirm".
    #[test]
    fn undo_is_named_in_the_title() {
        use crate::app::features::ref_actions::RefOp;
        let title = |action: &ConfirmAction| -> String {
            let area = Rect::new(0, 0, 90, 24);
            let mut terminal = Terminal::new(TestBackend::new(90, 24)).unwrap();
            terminal
                .draw(|frame| render_confirm_popup(frame, action, true, area, &Default::default()))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            let popup = crate::app::layout::confirm_popup_rect_in(
                action.is_dangerous(),
                &action.prompt_lines(),
                area,
            );
            (popup.x..popup.right())
                .map(|x| buffer[(x, popup.y)].symbol().to_string())
                .collect()
        };
        let ref_op = |op| ConfirmAction::RefOp {
            op,
            lines: vec!["Recreate branch x?".into()],
            danger: false,
        };
        assert!(title(&ref_op(RefOp::Undo { id: "1".into() })).contains(" Confirm Undo "));
        let forget = title(&ref_op(RefOp::Forget { id: "1".into() }));
        assert!(forget.contains(" Confirm ") && !forget.contains("Undo"));
    }

    /// What a question names stands out: a branch in its colour, a hash,
    /// the author of a commit; the words around them do not.
    #[test]
    fn question_names_are_coloured() {
        use crate::app::features::ref_actions::RefOp;
        use crate::git::RefKind;
        use crate::ui::helpers::{RefKinds, highlight_question};
        use ratatui::style::{Color, Modifier, Style};
        let refs: RefKinds = [
            ("feature", RefKind::Branch),
            ("feature/a-long-name-of-a-branch", RefKind::Branch),
            ("origin/feature", RefKind::RemoteBranch),
            ("v1.2", RefKind::Tag),
            ("to", RefKind::Branch),
        ]
        .map(|(name, kind)| (name.to_string(), kind))
        .into();
        let base = Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD);
        let coloured = |line: &str| -> Vec<(String, Color)> {
            highlight_question(line, &refs, base)
                .into_iter()
                .filter(|span| span.style.fg != Some(Color::White))
                .map(|span| (span.content.to_string(), span.style.fg.unwrap()))
                .collect()
        };
        let text = |line: &str| -> String {
            (highlight_question(line, &refs, base).iter())
                .map(|span| span.content.to_string())
                .collect()
        };
        let branch = Color::Indexed(75);
        let remote = Color::Indexed(172);
        let line = "Push feature to origin/feature up to 7c1d2aa?";
        assert_eq!(text(line), line, "the text is not changed");
        assert_eq!(
            coloured(line),
            [
                ("feature".to_string(), branch),
                // A branch that is named like a word of the sentence.
                ("to".to_string(), branch),
                ("origin/feature".to_string(), remote),
                ("to".to_string(), branch),
                ("7c1d2aa".to_string(), Color::Yellow),
            ]
        );
        // A message is plain (not bold, nothing picked out inside it); the
        // author after it is cyan.
        let line = "\"search: tabs, 7c1d2aa and feature\" (Ned Flanders)";
        assert_eq!(text(line), line);
        assert_eq!(coloured(line), [("Ned Flanders".to_string(), Color::Cyan)]);
        let spans = highlight_question(line, &refs, base);
        let message = spans.iter().find(|span| span.content.starts_with("search")).unwrap();
        assert!(!message.style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(
            coloured("At 0123abc \"subject\" (Ann), tracking origin/feature"),
            [
                ("0123abc".to_string(), Color::Yellow),
                ("Ann".to_string(), Color::Cyan),
                ("origin/feature".to_string(), remote),
            ]
        );
        // Brackets that are not an author stay as they are.
        assert_eq!(coloured("Undo \"Deleted x\"? (2 min ago) (feature)"), [("feature".to_string(), branch)]);
        // A branch that is not on the remote yet (a first push), on a known
        // remote and on origin; a path that only looks like one is not.
        assert_eq!(
            coloured("First push: fresh will track origin/fresh."),
            [("origin/fresh".to_string(), remote)]
        );
        assert_eq!(coloured("see docs/README and upstream/x"), []);
        // A name the popup had to cut.
        assert_eq!(
            coloured("Push feature/a-long-na... to origin/feat..."),
            [
                ("feature/a-long-na...".to_string(), branch),
                ("to".to_string(), branch),
                ("origin/feat...".to_string(), remote),
            ]
        );
        // Around a name: brackets, a comma, the full stop of the sentence —
        // and the full stop that is part of a tag.
        assert_eq!(
            coloured("At (feature), tag v1.2. Was 0123abc."),
            [
                ("feature".to_string(), branch),
                ("v1.2".to_string(), Color::LightYellow),
                ("0123abc".to_string(), Color::Yellow),
            ]
        );
        // Not hashes: too short, no digit, not hex; a quote that opens nothing.
        for line in ["added decade 123456", "defaced facade", "0123abz 10 commits", "5\" tall", ""] {
            assert_eq!(coloured(line), [], "{line}");
            assert_eq!(text(line), line);
        }
        assert_eq!(coloured(&"1f".repeat(20)).len(), 1, "a full hash");

        // Drawn: the cells of the names carry the colours; an empty line
        // of the question is an empty row.
        let action = ConfirmAction::RefOp {
            op: RefOp::Forget { id: "1".into() },
            lines: vec![
                "Push feature up to 7c1d2aa?".into(),
                "\"search: tabs\" (Ned)".into(),
                String::new(),
                "2 commits go, 3 newer stay local.".into(),
                String::new(),
            ],
            danger: false,
        };
        let area = Rect::new(0, 0, 90, 24);
        let mut terminal = Terminal::new(TestBackend::new(90, 24)).unwrap();
        // (Without the branch named "to": the line has that word.)
        let mut refs = refs;
        refs.remove("to");
        terminal
            .draw(|frame| render_confirm_popup(frame, &action, true, area, &refs))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let drawn_in = |colour: Color| -> String {
            (buffer.content().iter())
                .filter(|cell| cell.fg == colour && cell.bg == Color::Reset)
                .map(|cell| cell.symbol())
                .collect()
        };
        assert_eq!(drawn_in(branch), "feature");
        assert_eq!(drawn_in(Color::Cyan), "Ned");
        assert!(drawn_in(Color::Yellow).contains("7c1d2aa"));
        let row = |y: u16| -> String {
            (0..90).map(|x| buffer[(x, y)].symbol().to_string()).collect()
        };
        let at = (0..24).find(|y| row(*y).contains("2 commits go")).unwrap();
        for y in [at - 1, at + 1] {
            assert_eq!(row(y).replace('\u{2502}', "").trim(), "", "a blank row at {y}");
        }
        // The popup's own blank row, then the buttons: all inside it.
        assert!(row(at + 3).contains("Yes"), "then the buttons");
    }

    /// A line longer than the popup's usual width (a commit named with
    /// its whole message) widens the popup instead of being cut; only the
    /// question itself is bold.
    #[test]
    fn a_long_line_widens_the_popup_and_only_the_question_is_bold() {
        let long = format!("  1234abc \"{}\" (Ines Duarte)", "a message of some length ".repeat(3).trim());
        let action = ConfirmAction::RestoreOptions {
            lines: vec!["Do it?".into(), String::new(), long.clone(), "Plain words.".into()],
        };
        let area = Rect::new(0, 0, 140, 24);
        let mut terminal = Terminal::new(TestBackend::new(140, 24)).unwrap();
        terminal
            .draw(|frame| render_confirm_popup(frame, &action, false, area, &Default::default()))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let popup = crate::app::layout::confirm_popup_rect_in(false, &action.prompt_lines(), area);
        assert!(usize::from(popup.width) >= long.chars().count() + 6, "{popup:?}");
        let row = |y: u16| -> String { (0..140).map(|x| buffer[(x, y)].symbol().to_string()).collect() };
        let at = (0..24).find(|y| row(*y).contains("1234abc")).unwrap();
        assert!(row(at).contains("some length\" (Ines Duarte)"), "whole: {}", row(at));
        let bold = |y: u16, needle: &str| {
            let line = row(y);
            // A column, not a byte: the borders are wider than a byte.
            let x = line[..line.find(needle).unwrap()].chars().count() as u16;
            buffer[(x, y)].modifier.contains(ratatui::style::Modifier::BOLD)
        };
        assert!(bold(at - 2, "Do it?"), "the question is bold");
        assert!(!bold(at + 1, "Plain words."), "the rest is not");
    }

    /// Drift catcher: the rendered Yes/No must sit on the button zones
    /// App::confirm_popup_button_rects hands to mouse hit-testing — and
    /// inside the popup, however many lines the question has: a prompt
    /// of five lines once had its buttons under the bottom border.
    #[test]
    fn buttons_drawn_on_hit_zones() {
        use crate::app::features::ref_actions::RefOp;
        let area = Rect::new(0, 0, 90, 24);
        let question = |count: usize, danger: bool| ConfirmAction::RefOp {
            op: RefOp::Forget { id: "1".into() },
            lines: (1..=count).map(|n| format!("line {n} of the question")).collect(),
            danger,
        };
        let actions = [
            ConfirmAction::RemoveOrSegment {
                field_index: 3,
                segment_index: 0,
                preview: "OR alice".into(),
            },
            question(1, false),
            question(4, false),
            // Push up to a commit: five lines with its warning.
            question(5, false),
            question(5, true),
            question(7, false),
            question(8, true),
        ];
        for action in actions {
            let lines = action.prompt_lines();
            let backend = TestBackend::new(90, 24);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal
                .draw(|frame| render_confirm_popup(frame, &action, true, area, &Default::default()))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            let find = |needle: &str| -> (u16, u16) {
                let n: Vec<String> = needle.chars().map(|c| c.to_string()).collect();
                for y in 0..24u16 {
                    for x in 0..90u16.saturating_sub(n.len() as u16) {
                        if (0..n.len()).all(|i| buffer[(x + i as u16, y)].symbol() == n[i]) {
                            return (x, y);
                        }
                    }
                }
                panic!("{needle:?} not drawn for a question of {} lines", lines.len());
            };
            let popup = crate::app::layout::confirm_popup_rect_in(
                action.is_dangerous(),
                &lines,
                area,
            );
            // Same math as App::confirm_popup_button_rects.
            let button_y = popup.y
                + lines.len() as u16
                + if action.is_dangerous() { 4 } else { 3 };
            assert!(button_y + 1 < popup.bottom(), "buttons above the bottom border");
            let (yes_x, yes_y) = find("  Yes  ");
            assert_eq!(yes_y, button_y, "Yes on the hit row ({} lines)", lines.len());
            assert!(
                (popup.x + 1..popup.x + 10).contains(&yes_x),
                "Yes inside its zone (x={yes_x}, zone starts {})",
                popup.x + 3
            );
            let (no_x, no_y) = find("  No  ");
            assert_eq!(no_y, button_y);
            assert!(
                (popup.x + 11..popup.x + 19).contains(&no_x),
                "No inside its zone (x={no_x}, zone starts {})",
                popup.x + 13
            );
            // Every line of the question is there too, the last one included.
            let (_, last_y) = find(lines.last().unwrap().split(' ').next().unwrap());
            assert!(last_y < button_y);
            if action.is_dangerous() {
                find("DANGER");
            }
        }
    }

    /// A question that can lose work says DANGER above it and comes with
    /// No filled in; a plain one does not, and comes with Yes. The filled
    /// button is the one Enter takes.
    #[test]
    fn danger_is_written_out_and_the_preselected_answer_is_the_filled_button() {
        use crate::app::features::ref_actions::RefOp;
        use ratatui::style::Color;
        let entry = crate::git::StashEntry {
            name: "stash@{0}".into(),
            hash: "7c1d2aa0".repeat(5),
            date: "2026-11-20 14:02".into(),
            author: "Ann".into(),
            base: "9f8e7d6".into(),
            message: "On main: fix auth".into(),
        };
        let ref_op = |danger| ConfirmAction::RefOp {
            op: RefOp::Forget { id: "1".into() },
            lines: vec!["Delete branch topic?".into()],
            danger,
        };
        let area = Rect::new(0, 0, 90, 24);
        // (the text drawn, background of Yes, background of No)
        let draw = |action: &ConfirmAction, yes: bool| -> (String, Color, Color) {
            let mut terminal = Terminal::new(TestBackend::new(90, 24)).unwrap();
            terminal
                .draw(|frame| render_confirm_popup(frame, action, yes, area, &Default::default()))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            let rows: Vec<String> = (0..24)
                .map(|y| (0..90).map(|x| buffer[(x, y)].symbol().to_string()).collect())
                .collect();
            let y = rows.iter().position(|row| row.contains("  Yes  ")).expect("the buttons");
            let background = |label: &str| {
                let row = &rows[y];
                let x = row[..row.find(label).unwrap()].chars().count();
                buffer[(x as u16, y as u16)].bg
            };
            (rows.join("\n"), background("Yes"), background("No "))
        };

        for dangerous in [ConfirmAction::StashDrop { entry: entry.clone() }, ref_op(true)] {
            assert!(dangerous.is_dangerous());
            let (text, yes, no) = draw(&dangerous, false);
            assert!(text.contains("DANGER"), "{text}");
            assert_eq!((yes, no), (Color::Reset, Color::Red), "No is filled");
            // Moved to Yes with the arrow: the popup shows that too.
            let (_, yes, no) = draw(&dangerous, true);
            assert_eq!((yes, no), (Color::Green, Color::Reset));
        }
        let (text, ..) = draw(&ConfirmAction::StashDrop { entry: entry.clone() }, false);
        assert!(text.contains("Drop stash@{0}?") && text.contains("On main: fix auth"), "{text}");
        assert!(text.contains("U puts the stash back"), "{text}");

        for plain in [ConfirmAction::StashPop { entry: entry.clone() }, ref_op(false)] {
            assert!(!plain.is_dangerous());
            let (text, yes, no) = draw(&plain, true);
            assert!(!text.contains("DANGER"), "{text}");
            assert_eq!((yes, no), (Color::Green, Color::Reset), "Yes is filled");
        }
        let (text, ..) = draw(&ConfirmAction::StashPop { entry }, true);
        assert!(text.contains("Pop stash@{0}?") && text.contains("kept if it conflicts"), "{text}");
    }
}
