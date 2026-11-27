//! About popup: what this program is, its version and build. Opened by a
//! click on `ghh` at the start of the first line; any key or click closes it.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

/// Label and value of each line, top to bottom.
pub fn about_lines() -> Vec<(&'static str, String)> {
    let fixed = [
        ("Version", env!("CARGO_PKG_VERSION")),
        ("Build", env!("GIT_HELPER_BUILD_HASH")),
        ("Built", env!("GIT_HELPER_BUILD_DATE")),
        ("Author", "Arunas Ivanauskas"),
        ("License", env!("CARGO_PKG_LICENSE")),
        ("Source", env!("CARGO_PKG_REPOSITORY")),
    ];
    let mut lines: Vec<(&'static str, String)> = (fixed.iter())
        .map(|(label, value)| (*label, value.to_string()))
        .collect();
    // The file this user's ghh reads, as `ghh --version` prints it.
    let config = crate::settings::global_settings_path();
    lines.push(("Config", config.display().to_string()));
    lines
}

/// Draws the About popup in the middle of `area`, as wide as its longest
/// line needs and never larger than `area`.
pub fn render_about_popup(frame: &mut Frame, area: Rect) {
    let lines = about_lines();
    let description = env!("CARGO_PKG_DESCRIPTION");
    // 12: the label column (two spaces, label padded to 9, one space).
    let longest = (lines.iter())
        .map(|(_, value)| value.chars().count() + 12)
        .max()
        .unwrap_or(0)
        .max(description.chars().count());
    let width = (longest as u16 + 6).min(area.width);
    let height = (lines.len() as u16 + 8).min(area.height);
    let popup = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    let quiet = Style::default().fg(crate::ui::helpers::MUTED);
    let mut text: Vec<Line<'static>> = vec![
        Line::raw(""),
        Line::from(vec![
            Span::styled(
                "  ghh",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "  GIT Handy Helper",
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::styled(format!("  {description}"), Style::default().fg(Color::White)),
        Line::raw(""),
    ];
    for (label, value) in lines {
        text.push(Line::from(vec![
            Span::styled(format!("  {label:<9} "), quiet),
            Span::styled(value, Style::default().fg(Color::Cyan)),
        ]));
    }
    text.push(Line::raw(""));
    text.push(Line::styled("  h: keys of the screen    any key closes", quiet));
    frame.render_widget(
        Paragraph::new(text).block(
            Block::default()
                .title(" About ")
                .borders(Borders::ALL)
                .border_style(
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
        ),
        popup,
    );
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    /// Every line of the popup is on screen with its value, and a
    /// terminal smaller than the popup does not make it panic.
    #[test]
    fn about_names_the_program_its_version_and_build() {
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| super::render_about_popup(frame, Rect::new(0, 0, 120, 30)))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let screen: String = (0..30)
            .map(|y| (0..120).map(|x| buffer[(x, y)].symbol()).collect::<String>() + "\n")
            .collect();
        for part in [
            " About ",
            "ghh  GIT Handy Helper",
            env!("CARGO_PKG_DESCRIPTION"),
            &format!("Version   {}", env!("CARGO_PKG_VERSION")),
            &format!("Build     {}", env!("GIT_HELPER_BUILD_HASH")),
            &format!("Built     {}", env!("GIT_HELPER_BUILD_DATE")),
            "Author    Arunas Ivanauskas",
            "License   MIT",
            "Source    https://",
            "Config    ",
            "ghh-settings.json",
            "any key closes",
        ] {
            assert!(screen.contains(part), "{part:?} missing in\n{screen}");
        }
        // A terminal too small for it draws what fits and does not panic.
        let mut tiny = Terminal::new(TestBackend::new(20, 5)).unwrap();
        tiny.draw(|frame| super::render_about_popup(frame, Rect::new(0, 0, 20, 5)))
            .unwrap();
    }
}
