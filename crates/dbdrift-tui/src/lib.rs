use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use dbdrift_core::diff::{DiffReport, DiffStatus, ObjectDiff};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Tabs, Wrap};
use ratatui::{Frame, Terminal};
use similar::{ChangeTag, TextDiff};
use std::io;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterTab {
    All,
    Modified,
    Added,
    Removed,
    Unknown,
    Identical,
}

impl FilterTab {
    pub const ALL: [FilterTab; 6] = [
        FilterTab::All,
        FilterTab::Modified,
        FilterTab::Added,
        FilterTab::Removed,
        FilterTab::Unknown,
        FilterTab::Identical,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FilterTab::All => "All",
            FilterTab::Modified => "Modified",
            FilterTab::Added => "Added",
            FilterTab::Removed => "Removed",
            FilterTab::Unknown => "Unknown",
            FilterTab::Identical => "Identical",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&t| t == self).unwrap_or(0)
    }

    pub fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    pub fn matches(self, status: DiffStatus) -> bool {
        match self {
            FilterTab::All => true,
            FilterTab::Modified => status == DiffStatus::Modified,
            FilterTab::Added => status == DiffStatus::Added,
            FilterTab::Removed => status == DiffStatus::Removed,
            FilterTab::Unknown => status == DiffStatus::Unknown,
            FilterTab::Identical => status == DiffStatus::Identical,
        }
    }
}

pub struct TuiState {
    pub report: DiffReport,
    pub tab: FilterTab,
    pub search_query: String,
    pub search_active: bool,
    pub selected: usize,
    pub diff_scroll: u16,
}

impl TuiState {
    pub fn new(report: DiffReport) -> Self {
        Self {
            report,
            tab: FilterTab::All,
            search_query: String::new(),
            search_active: false,
            selected: 0,
            diff_scroll: 0,
        }
    }

    pub fn filtered_objects(&self) -> Vec<&ObjectDiff> {
        let query = self.search_query.to_ascii_lowercase();
        self.report
            .objects
            .iter()
            .filter(|o| self.tab.matches(o.status))
            .filter(|o| {
                query.is_empty()
                    || o.qualified_name().to_ascii_lowercase().contains(&query)
                    || o.kind.as_str().contains(&query)
            })
            .collect()
    }

    pub fn selected_object(&self) -> Option<&ObjectDiff> {
        let items = self.filtered_objects();
        items.get(self.selected).copied()
    }

    pub fn move_down(&mut self) {
        let len = self.filtered_objects().len();
        if len > 0 {
            self.selected = (self.selected + 1).min(len - 1);
            self.diff_scroll = 0;
        }
    }

    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
            self.diff_scroll = 0;
        }
    }

    pub fn set_tab(&mut self, tab: FilterTab) {
        self.tab = tab;
        self.selected = 0;
        self.diff_scroll = 0;
    }

    pub fn clamp_selection(&mut self) {
        let len = self.filtered_objects().len();
        if len == 0 {
            self.selected = 0;
        } else if self.selected >= len {
            self.selected = len - 1;
        }
    }
}

pub fn run_tui(report: DiffReport) -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut state = TuiState::new(report);
    let run_result = event_loop(&mut terminal, &mut state);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    run_result
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    state: &mut TuiState,
) -> Result<()> {
    loop {
        terminal.draw(|f| render_ui(f, state))?;

        if event::poll(Duration::from_millis(200))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                if state.search_active {
                    match key.code {
                        KeyCode::Esc => {
                            state.search_active = false;
                            state.search_query.clear();
                            state.clamp_selection();
                        }
                        KeyCode::Enter => {
                            state.search_active = false;
                        }
                        KeyCode::Backspace => {
                            state.search_query.pop();
                            state.clamp_selection();
                        }
                        KeyCode::Char(c) => {
                            state.search_query.push(c);
                            state.clamp_selection();
                        }
                        _ => {}
                    }
                    continue;
                }

                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Down | KeyCode::Char('j') => state.move_down(),
                    KeyCode::Up | KeyCode::Char('k') => state.move_up(),
                    KeyCode::Tab => state.set_tab(state.tab.next()),
                    KeyCode::Char('1') => state.set_tab(FilterTab::All),
                    KeyCode::Char('2') => state.set_tab(FilterTab::Modified),
                    KeyCode::Char('3') => state.set_tab(FilterTab::Added),
                    KeyCode::Char('4') => state.set_tab(FilterTab::Removed),
                    KeyCode::Char('5') => state.set_tab(FilterTab::Unknown),
                    KeyCode::Char('6') => state.set_tab(FilterTab::Identical),
                    KeyCode::Char('/') => {
                        state.search_active = true;
                    }
                    KeyCode::PageDown | KeyCode::Char('J') => {
                        state.diff_scroll = state.diff_scroll.saturating_add(5);
                    }
                    KeyCode::PageUp | KeyCode::Char('K') => {
                        state.diff_scroll = state.diff_scroll.saturating_sub(5);
                    }
                    _ => {}
                }
            }
        }
    }
}

fn render_ui(f: &mut Frame, state: &TuiState) {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Header
            Constraint::Length(3), // Tabs + Search
            Constraint::Min(10),   // Main body
            Constraint::Length(2), // Footer
        ])
        .split(f.area());

    render_header(f, vertical[0], state);
    render_tabs_and_search(f, vertical[1], state);
    render_body(f, vertical[2], state);
    render_footer(f, vertical[3], state);
}

fn render_header(f: &mut Frame, area: Rect, state: &TuiState) {
    let protected_span = if state.report.target_protected {
        Span::styled(
            " [PROTECTED] ",
            Style::default()
                .fg(Color::White)
                .bg(Color::Red)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::raw("")
    };

    let line = Line::from(vec![
        Span::styled(
            format!(" drift v{} ", state.report.drift_version),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" | Read-only | ", Style::default().fg(Color::DarkGray)),
        Span::raw("SOURCE: "),
        Span::styled(
            state.report.source.as_str(),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  ->  TARGET: "),
        Span::styled(
            state.report.target.as_str(),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        protected_span,
    ]);

    let header = Paragraph::new(line).block(Block::default().borders(Borders::ALL));
    f.render_widget(header, area);
}

fn render_tabs_and_search(f: &mut Frame, area: Rect, state: &TuiState) {
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(65), Constraint::Percentage(35)])
        .split(area);

    let titles: Vec<Line> = FilterTab::ALL
        .iter()
        .map(|t| {
            let count = match t {
                FilterTab::All => state.report.summary.total,
                FilterTab::Modified => state.report.summary.modified,
                FilterTab::Added => state.report.summary.added,
                FilterTab::Removed => state.report.summary.removed,
                FilterTab::Unknown => state.report.summary.unknown,
                FilterTab::Identical => state.report.summary.identical,
            };
            Line::from(format!("{} ({})", t.label(), count))
        })
        .collect();

    let tabs = Tabs::new(titles)
        .block(Block::default().borders(Borders::ALL).title("Filter"))
        .select(state.tab.index())
        .highlight_style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        );
    f.render_widget(tabs, chunks[0]);

    let search_title = if state.search_active {
        "Search (typing...)"
    } else {
        "Search (/)"
    };
    let search_border = if state.search_active {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default()
    };
    let search = Paragraph::new(state.search_query.as_str()).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(search_border)
            .title(search_title),
    );
    f.render_widget(search, chunks[1]);
}

fn render_body(f: &mut Frame, area: Rect, state: &TuiState) {
    let panes = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(34), Constraint::Percentage(66)])
        .split(area);

    let filtered = state.filtered_objects();
    let items: Vec<ListItem> = filtered
        .iter()
        .map(|obj| {
            let (sym, color) = match obj.status {
                DiffStatus::Added => ("+", Color::Green),
                DiffStatus::Removed => ("-", Color::Red),
                DiffStatus::Modified => ("~", Color::Yellow),
                DiffStatus::Unknown => ("?", Color::Magenta),
                DiffStatus::Identical => ("=", Color::DarkGray),
            };
            let line = Line::from(vec![
                Span::styled(
                    format!("{sym} "),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::raw(obj.qualified_name()),
                Span::styled(
                    format!(" [{}]", obj.kind.as_str()),
                    Style::default().fg(Color::DarkGray),
                ),
            ]);
            ListItem::new(line)
        })
        .collect();

    let mut list_state = ListState::default();
    if !filtered.is_empty() {
        list_state.select(Some(state.selected.min(filtered.len() - 1)));
    }

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!("Objects ({})", filtered.len())),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        );
    f.render_stateful_widget(list, panes[0], &mut list_state);

    // Right pane: details + side-by-side diff
    if let Some(obj) = state.selected_object() {
        render_detail_pane(f, panes[1], obj, state);
    } else {
        let empty = Paragraph::new("No matching objects.")
            .block(Block::default().borders(Borders::ALL).title("Diff"));
        f.render_widget(empty, panes[1]);
    }
}

fn render_detail_pane(f: &mut Frame, area: Rect, obj: &ObjectDiff, state: &TuiState) {
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(5), Constraint::Min(6)])
        .split(area);

    let mut summary_lines = vec![Line::from(vec![
        Span::styled(
            obj.qualified_name(),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!("  ({:?} · {})", obj.status, obj.kind.as_str())),
    ])];
    if let Some(reason) = &obj.reason {
        summary_lines.push(Line::styled(
            reason.as_str(),
            Style::default().fg(Color::Magenta),
        ));
    }
    for d in &obj.details {
        summary_lines.push(Line::styled(
            format!("• {d}"),
            Style::default().fg(Color::Gray),
        ));
    }

    let info = Paragraph::new(summary_lines)
        .wrap(Wrap { trim: false })
        .block(Block::default().borders(Borders::ALL).title("Summary"));
    f.render_widget(info, sections[0]);

    // Side-by-side panes: TARGET (Current) | SOURCE (Desired)
    let sides = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(sections[1]);

    let tgt_text = obj
        .target_sql
        .as_deref()
        .unwrap_or("-- (not present or SQL not captured)");
    let src_text = obj
        .source_sql
        .as_deref()
        .unwrap_or("-- (not present or SQL not captured)");

    let (tgt_lines, src_lines) = build_side_by_side_lines(tgt_text, src_text);

    let left = Paragraph::new(tgt_lines)
        .scroll((state.diff_scroll, 0))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!("{} · Current", state.report.target)),
        );
    let right = Paragraph::new(src_lines)
        .scroll((state.diff_scroll, 0))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!("{} · Desired", state.report.source)),
        );

    f.render_widget(left, sides[0]);
    f.render_widget(right, sides[1]);
}

fn build_side_by_side_lines<'a>(
    target_sql: &'a str,
    source_sql: &'a str,
) -> (Vec<Line<'a>>, Vec<Line<'a>>) {
    let diff = TextDiff::from_lines(target_sql, source_sql);
    let mut left = Vec::new();
    let mut right = Vec::new();

    for change in diff.iter_all_changes() {
        let text = change.value().trim_end_matches('\n');
        match change.tag() {
            ChangeTag::Equal => {
                left.push(Line::styled(
                    format!("  {text}"),
                    Style::default().fg(Color::Gray),
                ));
                right.push(Line::styled(
                    format!("  {text}"),
                    Style::default().fg(Color::Gray),
                ));
            }
            ChangeTag::Delete => {
                left.push(Line::styled(
                    format!("- {text}"),
                    Style::default().fg(Color::Red),
                ));
                right.push(Line::styled("", Style::default().fg(Color::DarkGray)));
            }
            ChangeTag::Insert => {
                left.push(Line::styled("", Style::default().fg(Color::DarkGray)));
                right.push(Line::styled(
                    format!("+ {text}"),
                    Style::default().fg(Color::Green),
                ));
            }
        }
    }

    (left, right)
}

fn render_footer(f: &mut Frame, area: Rect, state: &TuiState) {
    let text = format!(
        " {} objects · {} diffs | j/k: move | Tab / 1-6: filter | /: search | PgUp/PgDn: scroll diff | q: quit",
        state.report.summary.total,
        state.report.summary.difference_count()
    );
    let footer = Paragraph::new(text).style(Style::default().fg(Color::DarkGray));
    f.render_widget(footer, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbdrift_core::config::DiffPolicy;
    use dbdrift_core::diff::compare_schemas;
    use dbdrift_core::model::{DatabaseEngine, DatabaseSchema, ProgrammableObject};
    use std::collections::BTreeMap;

    #[test]
    fn tui_state_filters_by_tab_and_search() {
        let mut src = DatabaseSchema::empty(DatabaseEngine::Mssql, "dev");
        let mut tgt = DatabaseSchema::empty(DatabaseEngine::Mssql, "prod");
        src.procedures.push(ProgrammableObject {
            schema: "dbo".into(),
            name: "SP_REGISTER_ORDER".into(),
            definition: Some("SELECT 1".into()),
            definition_accessible: true,
            parameters: vec![],
            options: BTreeMap::new(),
        });
        tgt.procedures.push(ProgrammableObject {
            schema: "dbo".into(),
            name: "SP_REGISTER_ORDER".into(),
            definition: Some("SELECT 2".into()),
            definition_accessible: true,
            parameters: vec![],
            options: BTreeMap::new(),
        });
        src.views.push(ProgrammableObject {
            schema: "dbo".into(),
            name: "VW_SAME".into(),
            definition: Some("SELECT 1".into()),
            definition_accessible: true,
            parameters: vec![],
            options: BTreeMap::new(),
        });
        tgt.views.push(ProgrammableObject {
            schema: "dbo".into(),
            name: "VW_SAME".into(),
            definition: Some("SELECT 1".into()),
            definition_accessible: true,
            parameters: vec![],
            options: BTreeMap::new(),
        });

        let report = compare_schemas(
            "dev",
            "prod",
            true,
            &src,
            &tgt,
            &DiffPolicy::default(),
            &BTreeMap::new(),
            None,
        );
        let mut state = TuiState::new(report);
        assert_eq!(state.filtered_objects().len(), 2);

        state.set_tab(FilterTab::Modified);
        assert_eq!(state.filtered_objects().len(), 1);
        assert_eq!(
            state.selected_object().unwrap().qualified_name(),
            "dbo.SP_REGISTER_ORDER"
        );

        state.set_tab(FilterTab::All);
        state.search_query = "vw_".into();
        assert_eq!(state.filtered_objects().len(), 1);
        assert_eq!(
            state.selected_object().unwrap().qualified_name(),
            "dbo.VW_SAME"
        );
    }
}
