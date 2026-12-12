use super::app::{ActiveTab, App, Overlay};
use super::view::Row;
use crate::core::doctor::CheckStatus;
use crate::core::operations::{redact_text, redact_value};
use crate::paths::{get_agent_mcp_config_path, get_skill_path};
use ratatui::{
    layout::{Constraint as C, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap},
    Frame,
};
use unicode_width::UnicodeWidthStr;

const BG: Color = Color::Rgb(17, 23, 34);
const PANEL: Color = Color::Rgb(24, 33, 47);
const SEL: Color = Color::Rgb(32, 68, 84);
const TEXT: Color = Color::Rgb(226, 234, 244);
const DIM: Color = Color::Rgb(148, 167, 191);
const EDGE: Color = Color::Rgb(65, 86, 111);
const MINT: Color = Color::Rgb(101, 228, 199);
const BLUE: Color = Color::Rgb(136, 192, 255);
const GOLD: Color = Color::Rgb(255, 207, 116);
const RED: Color = Color::Rgb(255, 141, 145);

fn fg(color: Color) -> Style {
    Style::default().fg(color)
}
fn bold(color: Color) -> Style {
    fg(color).add_modifier(Modifier::BOLD)
}
fn span(text: impl Into<String>, color: Color) -> Span<'static> {
    Span::styled(text.into(), fg(color))
}
fn heading(text: impl Into<String>) -> Line<'static> {
    Line::from(Span::styled(text.into(), bold(BLUE)))
}
fn fit(text: &str, width: usize) -> String {
    let mut result = String::new();
    let truncated = text.width() > width;
    for c in text.chars() {
        if c.is_control() {
            continue;
        }
        result.push(c);
        if result.width() + usize::from(truncated) > width {
            result.pop();
            break;
        }
    }
    if truncated && width > 0 {
        result.push('…');
    }
    result.push_str(&" ".repeat(width.saturating_sub(result.width())));
    result
}
fn badge_color(code: char) -> Color {
    match code {
        '!' => GOLD,
        'X' => RED,
        'C' | 'I' => BLUE,
        '-' | '~' => DIM,
        _ => MINT,
    }
}
fn frame(title: String, active: bool) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(ratatui::widgets::BorderType::Rounded)
        .border_style(fg(if active { MINT } else { EDGE }))
        .title(Span::styled(
            format!(" {title} "),
            bold(if active { MINT } else { TEXT }),
        ))
}

pub fn render(f: &mut Frame, app: &mut App) {
    let area = f.area();
    f.render_widget(Block::default().style(fg(TEXT).bg(BG)), area);
    if area.width < 32 || area.height < 9 {
        f.render_widget(
            Paragraph::new("Resize to 32 × 9 or larger").style(fg(GOLD)),
            area,
        );
        return;
    }
    let status = app.status_message.is_some();
    let [header, toolbar, body, message, keys] = Layout::vertical([
        C::Length(1),
        C::Length(1),
        C::Min(4),
        C::Length(status as u16),
        C::Length(2),
    ])
    .areas(area);
    render_header(f, app, header, toolbar);
    let rows = app.rows();
    let index = app.index();
    let selected = rows.get(index).copied();
    let split = body.width >= 80;
    let show_detail = app.expanded || split;
    let [list, details] = Layout::horizontal([
        C::Length(if app.expanded {
            0
        } else if split {
            (u32::from(body.width) * 51 / 100) as u16
        } else {
            body.width
        }),
        C::Min(0),
    ])
    .areas(body);
    let detail_lines = if show_detail {
        selected.map(|row| details_for(app, row, details.width))
    } else {
        None
    };
    let title = selected.map(|r| {
        fit(
            &redact_text(r.name()),
            details.width.saturating_sub(9) as usize,
        )
        .trim()
        .to_owned()
    });
    let list_len = rows.len();
    let active = rows.iter().filter(|r| r.active()).count();
    let issues = rows.iter().filter(|r| r.attention()).count();
    let width = list.width.saturating_sub(4) as usize;
    let mut columns = String::new();
    if app.active_tab != ActiveTab::Doctor {
        for t in &app.targets {
            columns.push_str(&format!(" {:>3}", t.short_code()));
        }
    }
    let compact = columns.width() + 16 > width;
    if compact {
        columns = "  On  ".to_string();
    }
    let items = if app.expanded {
        vec![]
    } else {
        rows.into_iter()
            .map(|row| item(row, app, width.saturating_sub(columns.width()), compact))
            .collect()
    };
    app.page_size = body.height.saturating_sub(3).max(1) as usize;
    if !app.expanded {
        let label = if list_len == 0 {
            "0 results".into()
        } else {
            format!("{} / {}", index + 1, list_len)
        };
        let summary = if app.active_tab == ActiveTab::Doctor {
            format!(
                " {active} passed   {issues} issue{} ",
                if issues == 1 { "" } else { "s" }
            )
        } else {
            format!(
                " {active} active   {issues} alert{} ",
                if issues == 1 { "" } else { "s" }
            )
        };
        let block =
            frame(label, true).title_bottom(span(summary, if issues > 0 { GOLD } else { DIM }));
        if list_len == 0 {
            let hint = if !app.search_query.is_empty() || app.filter != Default::default() {
                "No matches. Esc clears filters."
            } else if app.active_tab == ActiveTab::Doctor {
                "No checks available."
            } else {
                "No items in this scope."
            };
            f.render_widget(
                Paragraph::new(hint)
                    .wrap(Wrap { trim: true })
                    .block(block)
                    .style(fg(DIM)),
                list,
            );
        } else {
            let [labels, entries] =
                Layout::vertical([C::Length(1), C::Min(1)]).areas(block.inner(list));
            f.render_widget(block, list);
            let label = if app.active_tab == ActiveTab::Doctor {
                "  STATE CHECK".to_string()
            } else {
                format!(
                    "    {}{columns}",
                    fit("NAME", width.saturating_sub(columns.width() + 2))
                )
            };
            f.render_widget(Paragraph::new(label).style(bold(DIM).bg(PANEL)), labels);
            let state = match app.active_tab {
                ActiveTab::Skills => &mut app.skill_list_state,
                ActiveTab::Mcp => &mut app.mcp_list_state,
                ActiveTab::Plugins => &mut app.plugin_list_state,
                ActiveTab::Doctor => &mut app.check_list_state,
            };
            state.select(Some(index));
            f.render_stateful_widget(
                List::new(items)
                    .highlight_symbol("❯ ")
                    .highlight_style(bold(TEXT).bg(SEL)),
                entries,
                state,
            );
        }
    }
    if show_detail {
        let lines = detail_lines
            .unwrap_or_else(|| vec![Line::from(span("Select an item to inspect it.", DIM))]);
        scroll_panel(
            f,
            details,
            title.unwrap_or_else(|| "Details".into()),
            lines,
            &mut app.preview_scroll,
            app.expanded,
        );
    }
    if let Some(msg) = &app.status_message {
        let color = if msg.contains("Error") || msg.contains("failed") {
            RED
        } else {
            GOLD
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                span(" ! More  ", color),
                span(redact_text(msg), TEXT),
            ]))
            .style(fg(TEXT).bg(PANEL)),
            message,
        );
    }
    footer(f, app, keys);
    if let Some(overlay) = app.overlay {
        popup(f, app, overlay);
    }
}

fn render_header(f: &mut Frame, app: &App, area: Rect, bar: Rect) {
    let wide = area.width >= 80;
    let scope = if app.is_home_scope { "HOME" } else { "PROJECT" };
    let mut tabs = vec![Span::styled(" ACM ", bold(BG).bg(MINT))];
    let counts = [
        app.skills.len(),
        app.mcps.len(),
        app.plugins.len(),
        app.doctor_report.as_ref().map_or(0, |r| r.checks.len()),
    ];
    for (i, name) in ["Skills", "MCP", "Plugins", "Doctor"].iter().enumerate() {
        let text = if area.width < 48 {
            format!(
                " {}{} ",
                i + 1,
                if i == app.active_tab as usize {
                    *name
                } else {
                    ""
                }
            )
        } else if wide && (i < 3 || app.doctor_report.is_some()) {
            format!("  {} {} {}  ", i + 1, name, counts[i])
        } else {
            format!(" {} {} ", i + 1, name)
        };
        tabs.push(Span::styled(
            text,
            if app.active_tab as usize == i {
                bold(MINT).bg(SEL)
            } else {
                fg(DIM)
            },
        ));
    }
    f.render_widget(
        Paragraph::new(Line::from(tabs)).style(fg(TEXT).bg(PANEL)),
        area,
    );
    let w = if area.width >= 60 {
        (area.width / 3).clamp(20, 42)
    } else {
        11
    };
    let [scope_area, filter, search] =
        Layout::horizontal([C::Length(w), C::Length(13), C::Min(1)]).areas(bar);
    let folder = if app.is_home_scope {
        "~".into()
    } else {
        app.project_root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    };
    f.render_widget(
        Paragraph::new(format!(" H {scope}  {folder}")).style(bold(if app.is_home_scope {
            GOLD
        } else {
            BLUE
        })),
        scope_area,
    );
    f.render_widget(
        Paragraph::new(format!(" f {}", app.filter.label())).style(fg(
            if app.filter == Default::default() {
                DIM
            } else {
                GOLD
            },
        )),
        filter,
    );
    let prompt = if app.search_mode { " › " } else { " / " };
    let mut text = app.search_query.as_str();
    if app.search_mode {
        let mut prefix = &text[..app.cursor];
        while prefix.width() + 4 > search.width as usize && !prefix.is_empty() {
            let n = prefix.chars().next().unwrap().len_utf8();
            prefix = &prefix[n..];
            text = &text[n..];
        }
        if search.width >= 4 {
            f.set_cursor_position((search.x + 3 + prefix.width() as u16, search.y));
        }
    } else if text.is_empty() {
        text = "Search";
    }
    f.render_widget(
        Paragraph::new(format!("{prompt}{text}")).style(if app.search_mode {
            bold(GOLD).bg(SEL)
        } else {
            fg(if app.search_query.is_empty() {
                DIM
            } else {
                TEXT
            })
        }),
        search,
    );
}

fn item(row: Row, app: &App, width: usize, compact: bool) -> ListItem<'static> {
    if let Row::Check(c) = row {
        let (status, color) = match c.status {
            CheckStatus::Pass => ("PASS", MINT),
            CheckStatus::Warning => ("WARN", GOLD),
            CheckStatus::Error => ("FAIL", RED),
            CheckStatus::Info => ("INFO", BLUE),
        };
        return ListItem::new(Line::from(vec![
            span(format!("{status}  "), color),
            span(redact_text(&c.title), TEXT),
        ]));
    }
    let badges = if compact {
        let count = app
            .targets
            .iter()
            .filter(|t| !matches!(row.placement(**t).0, '-' | '~' | 'X'))
            .count();
        vec![span(
            format!("{:>6}", format!("{count}/{}", app.targets.len())),
            DIM,
        )]
    } else {
        app.targets
            .iter()
            .map(|&t| {
                let (code, _) = row.placement(t);
                span(
                    format!("{code:>w$} ", w = t.short_code().width().max(3)),
                    badge_color(code),
                )
            })
            .collect()
    };
    let icon = if row.attention() {
        span("! ", GOLD)
    } else if row.active() {
        span("● ", MINT)
    } else {
        span("○ ", DIM)
    };
    let mut parts = vec![icon, span(fit(row.name(), width.saturating_sub(2)), TEXT)];
    parts.extend(badges);
    ListItem::new(Line::from(parts))
}

fn details_for(app: &App, row: Row, width: u16) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if let Row::Check(c) = row {
        lines.push(heading(format!("{}   {:?}", c.category, c.status)));
        lines.push(Line::from(redact_text(&c.title)));
        if let Some(detail) = &c.detail {
            lines.push(Line::from(""));
            lines.push(Line::from(redact_text(detail)));
        }
        if let Some(fix) = &c.fix_applied {
            lines.push(Line::from(span(redact_text(fix), MINT)));
        }
        return lines;
    }
    if app.expanded {
        lines.push(heading(row.name()));
    }
    lines.push(heading(if matches!(row, Row::Plugin(_)) {
        "Installation records"
    } else {
        "Targets"
    }));
    for &t in &app.targets {
        let key = if t.tui_key() == '\0' {
            " ".into()
        } else {
            t.tui_key().to_string()
        };
        let (code, state) = row.placement(t);
        lines.push(Line::from(vec![
            span(format!(" {key}  "), GOLD),
            span(format!("{:<17} ", t.display_name()), TEXT),
            span(
                if width < 46 {
                    state.to_string()
                } else {
                    format!("{}:{code}  {state}", t.short_code())
                },
                badge_color(code),
            ),
        ]));
    }
    lines.push(Line::from(""));
    if app.expanded && !matches!(row, Row::Plugin(_)) {
        lines.push(heading("Paths"));
        for &t in &app.targets {
            let path = match row {
                Row::Skill(s) => get_skill_path(&app.project_root, t, &s.name),
                _ => get_agent_mcp_config_path(&app.project_root, t),
            };
            lines.push(Line::from(format!(
                "{}  {}",
                t.short_code(),
                path.display()
            )));
        }
        lines.push(Line::from(""));
    }
    match row {
        Row::Skill(s) => {
            lines.push(heading("SKILL.md"));
            let content = app
                .skill_editor_path(&s.name)
                .map(|path| {
                    std::fs::read_to_string(path)
                        .unwrap_or_else(|e| format!("Cannot read SKILL.md: {e}"))
                })
                .unwrap_or_else(|| "No SKILL.md available".into());
            let mut body = content.as_str();
            if !app.expanded {
                let meta = crate::catalog::store::parse_skill_frontmatter(&content);
                if !meta.description.is_empty() {
                    if let Some((_, rest)) = content.split_once("\n---\n") {
                        lines.push(Line::from(meta.description));
                        lines.push(Line::from(""));
                        body = rest.trim_start();
                    }
                }
            }
            for line in body.lines() {
                lines.push(if line.starts_with('#') {
                    heading(line)
                } else {
                    Line::from(line.to_owned())
                });
            }
        }
        Row::Mcp(m) => {
            if let Some(plugin) = &m.plugin {
                lines.push(Line::from(span(format!("Managed by {plugin}"), GOLD)));
            }
            lines.push(heading("Recipe"));
            let recipe = serde_json::to_value(&m.recipe).unwrap_or_default();
            if let Ok(json) = serde_json::to_string_pretty(&redact_value(&recipe)) {
                lines.extend(json.lines().map(|l| Line::from(l.to_owned())));
            }
        }
        Row::Plugin(p) => {
            lines.push(heading(format!("{}  v{}", p.name, p.version)));
            lines.push(Line::from(p.description.clone()));
            lines.push(Line::from(span(format!("Source  {}", p.source_path), DIM)));
            lines.push(Line::from("Run acm plugin verify to check live state."));
            for (label, names) in [("Skills", &p.skills), ("MCP servers", &p.mcp_servers)] {
                lines.push(heading(format!("{label}  {}", names.len())));
                lines.extend(names.iter().map(|s| Line::from(format!("  {s}"))));
            }
        }
        Row::Check(_) => unreachable!(),
    }
    lines
}

fn scroll_panel(
    f: &mut Frame,
    area: Rect,
    title: String,
    lines: Vec<Line<'static>>,
    scroll: &mut u16,
    active: bool,
) {
    let mut block = frame(title, active);
    let inner = block.inner(area);
    let p = Paragraph::new(lines).wrap(Wrap { trim: false });
    let max = p
        .line_count(inner.width)
        .saturating_sub(inner.height as usize)
        .min(u16::MAX as usize) as u16;
    *scroll = (*scroll).min(max);
    if max > 0 {
        block = block.title_bottom(span(
            format!(" J/K  {} / {} ", *scroll as usize + 1, max as usize + 1),
            DIM,
        ));
    }
    f.render_widget(block, area);
    f.render_widget(p.scroll((*scroll, 0)), inner);
}

fn footer(f: &mut Frame, app: &App, area: Rect) {
    let keys = app
        .targets
        .iter()
        .map(|t| t.tui_key())
        .filter(|k| *k != '\0')
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join("/");
    let (a, b) = if app.search_mode {
        (
            "Enter apply   Esc cancel   ↑↓ results".into(),
            "^A/E ends   ^B/F move   ^U/K cut   ^W word".into(),
        )
    } else if !app.pending_edit_targets.is_empty() {
        (
            format!("Edit on {}", app.pending_edit_targets[app.target_index]),
            "↑↓ choose   Enter edit   Esc cancel".into(),
        )
    } else {
        let a = match app.active_tab {
            ActiveTab::Doctor => "Space review repairs   f filter".into(),
            ActiveTab::Mcp => format!("{keys} toggle   Space review   e edit"),
            _ => format!("{keys} toggle   Space review   e edit   u update   d remove"),
        };
        let b = if area.width >= 76 {
            "? help   q quit   ↵ details   ↑↓ move   Tab tabs   J/K scroll   ^L reload"
        } else {
            "? help   q quit   ↵ details   ↑↓ move"
        };
        (a, b.to_owned())
    };
    f.render_widget(
        Paragraph::new(vec![
            Line::from(span(format!(" {a}"), MINT)),
            Line::from(span(format!(" {b}"), DIM)),
        ])
        .style(fg(TEXT).bg(PANEL)),
        area,
    );
}

fn popup(f: &mut Frame, app: &mut App, panel: Overlay) {
    let area = f.area();
    let width = area.width.min(72);
    let height = area.height.min(if panel.is_review() {
        (app.targets.len() as u16).saturating_add(10)
    } else {
        21
    });
    let rect = Rect::new(
        (area.width - width) / 2,
        (area.height - height) / 2,
        width,
        height,
    );
    f.render_widget(Clear, rect);
    f.render_widget(Block::default().style(fg(TEXT).bg(PANEL)), rect);
    let mut lines = Vec::new();
    let title = match panel {
        Overlay::Help => {
            lines.extend([
                heading("Navigate"),
                Line::from("Tab / Shift+Tab / 1–4   Change view"),
                Line::from("↑ ↓   j k   Ctrl+P/N    Previous / next"),
                Line::from("Alt+V / Ctrl+V          Page up / down"),
                Line::from("Ctrl+A/E   Alt+</>      First / last"),
                Line::from("Enter   Ctrl+B/F        List / full details"),
                Line::from("J/K   PgDn/PgUp         Scroll details"),
                Line::from("H   Scope    Ctrl+L   Reload    !   Last result"),
                heading("Find"),
                Line::from("/   Ctrl+S/R   Search   f   Cycle filter"),
                Line::from("Ctrl+A/E   Ends   Ctrl+B/F   Move   Alt+B/F   Word"),
                Line::from("Ctrl+U/K   Erase left/right   Ctrl+W   Erase word"),
                Line::from("Enter   Apply    Esc / Ctrl+G   Cancel"),
                heading("Placement"),
                Line::from("L link   C copy   R registered   + synced / recorded"),
                Line::from("I inline / injected   ~ off   - missing   ! stale   X broken"),
                Line::from("Target keys apply immediately. Space opens review."),
                Line::from("In review, Ctrl+B/F selects a target. Press y to apply."),
            ]);
            "Keyboard shortcuts"
        }
        Overlay::Result => {
            if let Some(msg) = &app.status_message {
                lines.extend(
                    redact_text(msg)
                        .split("; ")
                        .map(|s| Line::from(s.to_owned())),
                );
            }
            "Last result"
        }
        _ => {
            let rows = app.rows();
            let row = rows.get(app.index()).copied();
            let target = app
                .target_index
                .checked_sub(1)
                .and_then(|i| app.targets.get(i))
                .copied();
            let disable =
                row.is_some_and(|r| target.map_or_else(|| r.active(), |t| r.installed(t)));
            let action = match panel {
                Overlay::Repair => "Repair all eligible checks, even hidden ones",
                Overlay::Remove => "Remove from targets",
                _ => match row {
                    Some(Row::Plugin(_)) if disable => "Uninstall",
                    Some(Row::Plugin(_)) => "Install",
                    Some(Row::Skill(_)) if disable => "Remove skill",
                    Some(_) if disable => "Disable",
                    _ => "Enable",
                },
            };
            let destination = target
                .map(|t| t.to_string())
                .unwrap_or_else(|| "all targets".into());
            lines.push(Line::from(Span::styled(
                if panel == Overlay::Toggle {
                    format!("{action}  →  {destination}")
                } else {
                    action.into()
                },
                bold(GOLD),
            )));
            if panel != Overlay::Repair {
                if let Some(r) = row {
                    lines.push(heading(r.name()));
                }
            }
            lines.push(Line::from(format!(
                "Scope   {}",
                app.project_root.display()
            )));
            lines.push(Line::from(""));
            for &t in &app.targets {
                if target.is_some_and(|selected| selected != t) {
                    continue;
                }
                let current = if panel == Overlay::Repair {
                    ""
                } else {
                    row.map(|r| r.placement(t).1).unwrap_or_default()
                };
                lines.push(Line::from(format!("  {:<24} {current}", t.as_str())));
            }
            "Review changes"
        }
    };
    let [content, hint] = Layout::vertical([C::Min(1), C::Length(1)]).areas(rect);
    scroll_panel(
        f,
        content,
        title.into(),
        lines,
        &mut app.overlay_scroll,
        true,
    );
    let text = if panel == Overlay::Toggle {
        if width >= 55 {
            " y apply   n cancel   ←/→ or ^B/F target"
        } else {
            " y apply   n cancel   ←→ target"
        }
    } else if panel.is_review() {
        " y apply   n / Esc cancel"
    } else {
        " Esc close   ↑↓ scroll"
    };
    f.render_widget(
        Paragraph::new(text).style(bold(BG).bg(if panel.is_review() { GOLD } else { MINT })),
        hint,
    );
}
