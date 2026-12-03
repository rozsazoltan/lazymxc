use crate::{app::{App, Focus, Mode, View}, project::CONFIGS};
use ratatui::{layout::{Alignment, Constraint, Direction, Layout, Rect}, style::{Color, Modifier, Style}, text::{Line, Span}, widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap}, Frame};

const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::DarkGray;
type HelpSection = (&'static str, &'static [(&'static str, &'static str)]);
const HELP: &[HelpSection] = &[
    ("Global", &[("?", "Open or close this help"), ("Esc", "Close help / cancel dialog"), ("q", "Quit lazymxc"), ("Tab / Shift+Tab", "Switch focus"), ("1 / 2 / 3", "Focus actions, files, output"), ("r", "Reload project files"), ("Actions", "Only actions valid now are listed")]),
    ("Navigation", &[("j / k, Up / Down", "Move selection, scroll output"), ("PageUp / PageDown", "Scroll output or config preview"), ("End", "Follow output / reset preview"), ("Enter", "Run selected action or edit config")]),
    ("Lifecycle", &[("b", "Probe backends"), ("i", "Initialize missing sample configs"), ("p", "Provision container"), ("s", "Start session"), ("e", "Run exec.json"), ("c", "Run custom command"), ("x", "Stop session"), ("d", "Deprovision (type DELETE)")]),
    ("Panels", &[("o", "Show output"), ("Enter", "Open selected config file in editor")]),
];
fn block(title: &str, active: bool) -> Block<'_> {
    Block::default().title(title).borders(Borders::ALL).border_style(Style::default().fg(if active { ACCENT } else { MUTED }))
}
fn selected() -> Style { Style::default().bg(Color::Blue).fg(Color::White).add_modifier(Modifier::BOLD) }

pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();
    if area.width < 64 || area.height < 18 {
        frame.render_widget(Paragraph::new("lazymxc — resize terminal to at least 64 × 18.\nq: quit").wrap(Wrap { trim: true }), area);
        return;
    }
    let rows = Layout::default().direction(Direction::Vertical).constraints([Constraint::Length(1), Constraint::Min(10), Constraint::Length(2)]).split(area);
    let header = Line::from(vec![Span::styled(" LAZYMXC ", Style::default().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD)), Span::raw(format!("  {}  /  {}", app.client.project.name(), app.backend))]);
    frame.render_widget(Paragraph::new(header), rows[0]);
    let cols = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Length(30), Constraint::Min(34)]).split(rows[1]);
    let left = Layout::default().direction(Direction::Vertical).constraints([Constraint::Min(8), Constraint::Length(5)]).split(cols[0]);
    let right = Layout::default().direction(Direction::Vertical).constraints([Constraint::Length(6), Constraint::Min(4)]).split(cols[1]);

    let actions: Vec<ListItem> = app.available().into_iter().map(|action| {
        let color = if matches!(action, crate::app::Action::Deprovision) { Color::Red } else { Color::Reset };
        ListItem::new(Line::from(vec![Span::styled(format!(" {} ", action.key()), Style::default().fg(ACCENT)), Span::styled(action.label(), Style::default().fg(color))]))
    }).collect();
    let mut state = ListState::default().with_selected(Some(app.action));
    frame.render_stateful_widget(List::new(actions).block(block(" [1] Actions ", app.focus == Focus::Actions)).highlight_style(selected()).highlight_symbol("› "), left[0], &mut state);
    let files: Vec<ListItem> = CONFIGS.iter().map(|name| {
        let exists = app.client.project.path(name).is_file();
        ListItem::new(Line::from(vec![Span::styled(if exists { " ● " } else { " ○ " }, Style::default().fg(if exists { Color::Green } else { MUTED })), Span::raw(*name)]))
    }).collect();
    let mut file_state = ListState::default().with_selected(Some(app.file));
    frame.render_stateful_widget(List::new(files).block(block(" [2] Config files ", app.focus == Focus::Files)).highlight_style(selected()), left[1], &mut file_state);

    let busy = app.busy.map(|op| format!("Running: {}", op.name())).unwrap_or_else(|| "Idle".into());
    let details = vec![
        detail("Path", app.client.project.root.display().to_string()),
        detail("ID", app.id.clone()),
        detail("State", app.observed.clone()),
        Line::from(vec![Span::styled("Task   ", Style::default().fg(MUTED)), Span::styled(busy, Style::default().fg(if app.busy.is_some() { Color::Yellow } else { Color::Green }))]),
    ];
    frame.render_widget(Paragraph::new(details).block(block(" Container / last observed state ", false)), right[0]);
    match app.view {
        View::Output => {
            let height = right[1].height.saturating_sub(2) as usize;
            let end = app.logs.len().saturating_sub(app.scroll.min(app.logs.len().saturating_sub(1)));
            let start = end.saturating_sub(height);
            let lines: Vec<Line> = app.logs.iter().skip(start).take(end-start).map(|line| {
                let color = if line.starts_with("[error]") || line.starts_with("[stderr]") { Color::Red }
                    else if line.starts_with("[ok]") { Color::Green }
                    else if line.starts_with('$') || line.starts_with("---") { ACCENT } else { Color::Reset };
                Line::styled(line.as_str(), Style::default().fg(color))
            }).collect();
            let title = if app.scroll == 0 { " [3] Output / following " } else { " [3] Output / scrolled " };
            frame.render_widget(Paragraph::new(lines).block(block(title, app.focus == Focus::Output)), right[1]);
        }
        View::Config => {
            let title = format!(" {} / Enter: edit ", CONFIGS[app.file]);
            frame.render_widget(Paragraph::new(app.preview.as_str()).block(block(&title, app.focus == Focus::Files)).scroll((app.preview_scroll, 0)), right[1]);
        }
    }
    let footer = vec![Line::styled(app.notice.as_str(), Style::default().fg(if app.busy.is_some() { Color::Yellow } else { ACCENT })), Line::styled(" Tab: panel  j/k: move  Enter: select  PgUp/PgDn: scroll  r: reload  ?: help  q: quit ", Style::default().fg(MUTED))];
    frame.render_widget(Paragraph::new(footer), rows[2]);
    match &app.mode {
        Mode::Normal => {}
        Mode::Help { scroll } => help_overlay(frame, *scroll),
        Mode::Command(value) => modal(frame, " Execute command ", "Raw MXC commandLine (non-interactive). Enter: run · Esc: cancel", value, ACCENT),
        Mode::Confirm(value) => modal(frame, " Deprovision container ", "Permanent removal of the isolated user and its data. Type DELETE and press Enter.", value, Color::Red),
    }
}
fn detail<'a>(label: &'a str, value: String) -> Line<'a> {
    Line::from(vec![Span::styled(format!("{label:<7}"), Style::default().fg(MUTED)), Span::raw(value)])
}
fn help_overlay(frame: &mut Frame, scroll: u16) {
    let a = frame.area();
    let width = a.width.saturating_sub(6).min(76);
    let height = a.height.saturating_sub(4).min(30);
    let rect = Rect::new(a.x + (a.width-width)/2, a.y + (a.height-height)/2, width, height);
    frame.render_widget(Clear, rect);
    let mut lines: Vec<Line> = Vec::new();
    for (index, (section, bindings)) in HELP.iter().enumerate() {
        if index > 0 { lines.push(Line::raw("")); }
        lines.push(Line::styled(format!(" {section}"), Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)));
        for (key, description) in *bindings {
            lines.push(Line::from(vec![Span::raw("  "), Span::styled(format!("{key:<20}"), Style::default().fg(ACCENT)), Span::raw(*description)]));
        }
    }
    let block = Block::default().title(" Help ").title_bottom(" Esc/? close · j/k/PgUp/PgDn scroll ").borders(Borders::ALL).border_style(Style::default().fg(ACCENT));
    frame.render_widget(Paragraph::new(lines).block(block).scroll((scroll, 0)), rect);
}
fn modal(frame: &mut Frame, title: &str, message: &str, value: &str, color: Color) {
    let a = frame.area();
    let width = a.width.saturating_sub(6).min(88);
    let height = 8.min(a.height);
    let rect = Rect::new(a.x + (a.width-width)/2, a.y + (a.height-height)/2, width, height);
    frame.render_widget(Clear, rect);
    let lines = vec![Line::raw(message), Line::raw(""), Line::styled(format!("> {value}▌"), Style::default().fg(color)), Line::raw(""), Line::styled("Esc: cancel", Style::default().fg(MUTED))];
    frame.render_widget(Paragraph::new(lines).block(Block::default().title(title).borders(Borders::ALL).border_style(Style::default().fg(color))).wrap(Wrap { trim: false }).alignment(Alignment::Left), rect);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn help_overlay_lists_shortcuts() {
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
        terminal.draw(|frame| help_overlay(frame, 0)).unwrap();
        let buffer = terminal.backend().buffer();
        let rendered: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(rendered.contains("Help"));
        assert!(rendered.contains("Deprovision"));
    }
}
