#[path = "matrix.rs"]
mod matrix;
use super::app::{ActiveTab, App, Overlay};
use super::view::Row;
use crate::core::doctor::CheckStatus;
use crate::core::operations::{redact_text, redact_value};
use crate::core::skill_history::tracked::Action;
use crate::paths::{get_agent_mcp_config_path, get_skill_path};
use crossterm::event::KeyCode;
use ratatui::{
    layout::{Constraint as C, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph, Wrap},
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

fn tab_name(tab: ActiveTab) -> &'static str {
    match tab {
        ActiveTab::Skills => "スキル",
        ActiveTab::Mcp => "MCP",
        ActiveTab::Plugins => "プラグイン",
        ActiveTab::Doctor => "診断",
    }
}
fn scope(app: &App) -> String {
    if app.is_home_scope {
        "ホーム（全プロジェクト共通）".into()
    } else {
        format!("プロジェクト  {}", app.project_root.display())
    }
}
fn header(f: &mut Frame, app: &mut App, area: Rect) {
    let [nav, context, search] =
        Layout::vertical([C::Length(1), C::Length(1), C::Length(1)]).areas(area);
    let mut tabs = vec![Span::styled(" ACM ", bold(BG).bg(MINT))];
    for (i, tab) in [
        ActiveTab::Skills,
        ActiveTab::Mcp,
        ActiveTab::Plugins,
        ActiveTab::Doctor,
    ]
    .iter()
    .enumerate()
    {
        let selected = app.active_tab == *tab;
        let label = if area.width < 52 && !selected {
            format!(" {} ", i + 1)
        } else {
            format!(" {} {} ", i + 1, tab_name(*tab))
        };
        if !app.editing && !app.search_mode && app.pending_edit_targets.is_empty() {
            let x = tabs.iter().map(|s| s.content.width() as u16).sum();
            app.work.hits.keys.push((
                Rect::new(x, nav.y, label.width() as u16, 1),
                KeyCode::Char((b'1' + i as u8) as char),
            ));
        }
        tabs.push(Span::styled(
            label,
            if selected {
                bold(MINT).bg(SEL).add_modifier(Modifier::UNDERLINED)
            } else {
                fg(DIM)
            },
        ));
    }
    f.render_widget(
        Paragraph::new(Line::from(tabs)).style(fg(TEXT).bg(PANEL)),
        nav,
    );
    let [place, hint] = Layout::horizontal([
        C::Min(1),
        C::Length(if !app.editing && context.width >= 54 {
            15
        } else {
            0
        }),
    ])
    .areas(context);
    f.render_widget(
        Paragraph::new(format!(" 範囲  {}", scope(app))).style(bold(if app.is_home_scope {
            GOLD
        } else {
            BLUE
        })),
        place,
    );
    f.render_widget(Paragraph::new(" H  範囲を切替").style(fg(DIM)), hint);
    if app.editing {
        f.render_widget(
            Paragraph::new(if app.marked.is_empty() {
                format!(" 変更予定  {}件    まだ反映していません", app.changes.len())
            } else {
                format!(
                    " {}スキル  {}配布先  {}{}件",
                    app.marked.len(),
                    app.changes.len(),
                    app.work.action.label(),
                    app.changes
                        .iter()
                        .map(|&t| app.candidates(t).count())
                        .sum::<usize>()
                )
            })
            .style(fg(GOLD).bg(PANEL)),
            search,
        );
        return;
    }
    let [query, filter] = Layout::horizontal([C::Min(1), C::Length(16)]).areas(search);
    if !app.search_mode && app.pending_edit_targets.is_empty() {
        app.work.hits.keys.extend([
            (hint, KeyCode::Char('H')),
            (query, KeyCode::Char('/')),
            (filter, KeyCode::Char('f')),
        ]);
    }
    let mut text = app.search_query.as_str();
    let prefix = if app.search_mode { " 検索  " } else { " /  " };
    if app.search_mode {
        let mut before = &text[..app.cursor];
        while before.width() + prefix.width() >= query.width as usize && !before.is_empty() {
            let n = before.chars().next().unwrap().len_utf8();
            before = &before[n..];
            text = &text[n..];
        }
        f.set_cursor_position((query.x + (prefix.width() + before.width()) as u16, query.y));
    } else if text.is_empty() {
        text = if app.active_tab == ActiveTab::Skills {
            "名前・説明で検索"
        } else {
            "名前で検索"
        };
    }
    f.render_widget(
        Paragraph::new(format!("{prefix}{text}")).style(if app.search_mode {
            bold(GOLD).bg(SEL)
        } else {
            fg(TEXT).bg(PANEL)
        }),
        query,
    );
    f.render_widget(
        Paragraph::new(format!(" f  {}", app.filter.label())).style(
            bold(if app.filter == Default::default() {
                DIM
            } else {
                GOLD
            })
            .bg(PANEL),
        ),
        filter,
    );
}

fn check_status(s: CheckStatus) -> (&'static str, Color) {
    match s {
        CheckStatus::Pass => ("正常", MINT),
        CheckStatus::Error => ("エラー", RED),
        CheckStatus::Warning => ("警告", GOLD),
        CheckStatus::Info => ("情報", BLUE),
    }
}

fn list(f: &mut Frame, app: &mut App, area: Rect) {
    let rows = app.rows();
    let n = rows.len();
    let selected = app.index();
    let block = frame(
        if !app.marked.is_empty() {
            let hidden = app.marked.len()
                - rows
                    .iter()
                    .filter(|r| app.marked.contains(r.name()))
                    .count();
            if hidden > 0 {
                format!("{}件選択中（非表示{}件）", app.marked.len(), hidden)
            } else {
                format!("スキル  {}件選択中", app.marked.len())
            }
        } else {
            format!(
                "{}一覧  {}/{}",
                tab_name(app.active_tab),
                if n == 0 { 0 } else { selected + 1 },
                n
            )
        },
        !app.editing,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);
    if n == 0 {
        let message = if !app.search_query.is_empty() || app.filter != Default::default() {
            "該当なし。Esc で絞り込みを解除"
        } else {
            "この範囲に項目はありません。"
        };
        f.render_widget(
            Paragraph::new(message)
                .wrap(Wrap { trim: true })
                .style(fg(DIM)),
            inner,
        );
        return;
    }
    let targets = app.destinations();
    let items: Vec<_> = rows
        .iter()
        .map(|&row| {
            let (tag, color) = if let Row::Check(c) = row {
                check_status(c.status)
            } else if row.attention() {
                ("要確認", GOLD)
            } else if row.active() {
                ("有効", MINT)
            } else {
                ("未使用", DIM)
            };
            let label = if row.active() && !row.attention() && app.active_tab != ActiveTab::Doctor {
                format!(
                    "{}件",
                    targets.iter().filter(|&&t| row.installed(t)).count()
                )
            } else {
                tag.into()
            };
            let name = if let Row::Check(c) = row {
                redact_text(&c.title)
            } else {
                row.name().to_string()
            };
            let (mark, tint) = match row {
                Row::Skill(s) if app.marked.contains(&s.name) => ("[x] ", MINT),
                Row::Skill(s) if s.source == "catalog" => ("[ ] ", DIM),
                Row::Skill(_) => ("    ", DIM),
                _ => ("", DIM),
            };
            ListItem::new(Line::from(vec![
                span(mark, tint),
                span(
                    fit(
                        &name,
                        (inner.width.saturating_sub(10) as usize).saturating_sub(mark.len()),
                    ),
                    TEXT,
                ),
                span(format!(" {} ", fit(&label, 6)), color),
            ]))
        })
        .collect();
    let state = match app.active_tab {
        ActiveTab::Skills => &mut app.skill_list_state,
        ActiveTab::Mcp => &mut app.mcp_list_state,
        ActiveTab::Plugins => &mut app.plugin_list_state,
        ActiveTab::Doctor => &mut app.check_list_state,
    };
    state.select(Some(selected));
    f.render_stateful_widget(
        List::new(items)
            .highlight_symbol("› ")
            .highlight_style(bold(TEXT).bg(if app.editing { PANEL } else { SEL })),
        inner,
        state,
    );
    app.work.hits.list = inner;
    app.work.hits.offset = state.offset();
}

fn description(app: &App, row: Row) -> String {
    match row {
        Row::Skill(s) => app
            .work
            .descriptions
            .get(&s.name)
            .filter(|d| !d.is_empty())
            .cloned()
            .unwrap_or_else(|| "説明なし。i で内容を表示".into()),
        Row::Mcp(m) => m
            .plugin
            .as_ref()
            .map(|p| format!("プラグイン「{p}」が管理しています。"))
            .unwrap_or_else(|| "チェックを外すと設定を残して無効にします。".into()),
        Row::Plugin(p) => format!(
            "{}  v{}\n{}\n表示はACMの導入記録です。",
            p.name, p.version, p.description
        ),
        Row::Check(_) => String::new(),
    }
}

fn destinations(f: &mut Frame, app: &App, single: Option<Row>, area: Rect) -> (Rect, usize) {
    let targets = app.destinations();
    let title = if single.is_none() {
        match app.work.action {
            Action::Add => "一括配布（追加のみ）",
            Action::Update => "一括更新（コピーのみ）",
            Action::Remove => "一括解除",
        }
    } else if matches!(single, Some(Row::Mcp(_))) {
        "有効にする環境"
    } else {
        "配布先"
    };
    let mut block = frame(title.into(), app.editing);
    if !app.is_home_scope
        && app.active_tab != ActiveTab::Plugins
        && targets.len() != app.targets.len()
    {
        block = block.title_bottom(span(" 同じアプリの全プロファイルで共有 ", DIM));
    }
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [name, options, about] = Layout::vertical([
        C::Length(1),
        C::Length((targets.len() as u16).min(inner.height.saturating_sub(1))),
        C::Min(0),
    ])
    .areas(inner);
    f.render_widget(
        Paragraph::new(match single {
            Some(row) => format!(" {}", row.name()),
            None => format!(
                " {}件選択中  {}",
                app.marked.len(),
                match app.work.action {
                    Action::Add => "配布済みは維持",
                    Action::Remove => "選んだ配布先から削除",
                    Action::Update => "更新があるコピーのみ",
                }
            ),
        })
        .style(bold(BLUE)),
        name,
    );
    let mut state = ratatui::widgets::ListState::default();
    if app.editing {
        state.select(Some(app.target_index));
    }
    let items: Vec<_> = targets
        .iter()
        .map(|&target| {
            let changed = app.changes.contains(&target);
            let (marker, label, color) = if let Some(row) = single {
                let checked = row.installed(target) ^ changed;
                let (code, placement) = row.placement(target);
                if app.unavailable(target) {
                    ("    ", "ホームのみ".to_string(), DIM)
                } else if changed && checked {
                    ("[x] ", "追加予定".into(), MINT)
                } else if changed {
                    ("[ ] ", "解除予定".into(), GOLD)
                } else {
                    let color = match code {
                        '!' | 'X' => GOLD,
                        _ if checked => MINT,
                        _ => DIM,
                    };
                    (
                        if checked { "[x] " } else { "[ ] " },
                        placement.into(),
                        color,
                    )
                }
            } else {
                let count = app.candidates(target).count();
                if count == 0 {
                    (
                        "    ",
                        if app.work.action == Action::Add {
                            "配布済み"
                        } else {
                            "対象なし"
                        }
                        .into(),
                        DIM,
                    )
                } else if changed {
                    (
                        "[x] ",
                        format!("{}{}件", app.work.action.label(), count),
                        if app.work.action == Action::Remove {
                            GOLD
                        } else {
                            MINT
                        },
                    )
                } else {
                    ("[ ] ", format!("対象{}件", count), DIM)
                }
            };
            let space = options.width.saturating_sub(7) as usize;
            let label_width = label.width().min(space / 2);
            ListItem::new(Line::from(vec![
                span(marker, color),
                span(
                    fit(&app.target_label(target), space.saturating_sub(label_width)),
                    if app.unavailable(target) { DIM } else { TEXT },
                ),
                span(fit(&label, label_width), color),
            ]))
        })
        .collect();
    f.render_stateful_widget(
        List::new(items)
            .highlight_spacing(ratatui::widgets::HighlightSpacing::Always)
            .highlight_symbol("› ")
            .highlight_style(bold(TEXT).bg(SEL)),
        options,
        &mut state,
    );
    if about.height > 1 {
        let info = match single {
            Some(row) => description(app, row),
            None => format!(
                "選択中のスキル\n{}",
                app.marked.iter().cloned().collect::<Vec<_>>().join("、")
            ),
        };
        f.render_widget(
            Paragraph::new(format!("\n{info}"))
                .style(fg(DIM))
                .wrap(Wrap { trim: true }),
            about,
        );
    }
    (options, state.offset())
}
fn details(app: &App, row: Row) -> Vec<Line<'static>> {
    let mut lines = vec![heading(redact_text(row.name()))];
    if let Row::Check(c) = row {
        let (state, color) = check_status(c.status);
        lines.push(Line::from(span(format!("{}  {state}", c.category), color)));
        if let Some(d) = &c.detail {
            lines.push(Line::from(redact_text(d)));
        }
        if let Some(d) = &c.fix_applied {
            lines.push(Line::from(span(redact_text(d), MINT)));
        }
        return lines;
    }
    for t in app.destinations() {
        let path = match row {
            Row::Skill(s) => get_skill_path(&app.project_root, t, &s.name),
            Row::Mcp(_) => get_agent_mcp_config_path(&app.project_root, t),
            _ => break,
        };
        lines.push(Line::from(format!(
            "{}  {}",
            app.target_label(t),
            path.display()
        )));
    }
    lines.push(Line::from(""));
    match row {
        Row::Skill(s) => {
            lines.push(heading("SKILL.md"));
            let content = app
                .skill_editor_path(&s.name)
                .map(|p| {
                    std::fs::read_to_string(p).unwrap_or_else(|e| format!("読み込み失敗  {e}"))
                })
                .unwrap_or_else(|| "SKILL.md が見つかりません".into());
            lines.extend(content.lines().map(|l| {
                if l.starts_with('#') {
                    heading(l)
                } else {
                    Line::from(l.to_owned())
                }
            }));
        }
        Row::Mcp(m) => {
            lines.push(heading("設定内容"));
            let recipe = serde_json::to_value(&m.recipe).unwrap_or_default();
            if let Ok(json) = serde_json::to_string_pretty(&redact_value(&recipe)) {
                lines.extend(json.lines().map(|l| Line::from(l.to_owned())));
            }
        }
        Row::Plugin(p) => {
            lines.push(Line::from(description(app, row)));
            lines.push(Line::from(format!("配布元  {}", p.source_path)));
            for (name, items) in [("スキル", &p.skills), ("MCP", &p.mcp_servers)] {
                lines.push(heading(format!("{name}  {}件", items.len())));
                lines.extend(items.iter().map(|s| Line::from(s.clone())));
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
        let keys = if active { "Ctrl+N/P" } else { "J/K" };
        block = block.title_bottom(span(
            format!(" {keys}  {} / {} ", *scroll as usize + 1, max as usize + 1),
            DIM,
        ));
    }
    f.render_widget(block, area);
    f.render_widget(p.scroll((*scroll, 0)), inner);
}

fn guide(f: &mut Frame, app: &App, area: Rect) {
    let narrow = area.width < 66;
    let (next, more) = if app.search_mode {
        ("検索語を入力  Enter で決定", "↑↓ 候補   Esc 取り消す")
    } else if !app.pending_edit_targets.is_empty() {
        ("↑↓ 編集先を選択   Enter 編集", "Esc 戻る")
    } else if app.expanded {
        ("Ctrl+N/P スクロール  ← 戻る", "↑↓ 前後の項目   ? ヘルプ")
    } else if app.editing && !app.marked.is_empty() {
        if narrow {
            ("↑↓ 移動  Space 選択  a 全選択", "Enter 確認  ← 戻る")
        } else {
            (
                "↑↓ 配布先を選ぶ   Space 切替   a 全選択・解除",
                "Enter 変更内容を確認   ← 一覧へ戻る   ? 操作方法",
            )
        }
    } else if app.editing {
        if narrow {
            ("↑↓ 選択  Space 切替", "Enter 確認   ← 戻る")
        } else {
            (
                "↑↓ 配布先を選ぶ    Space チェックを切替    Enter 変更を確認",
                "← 一覧へ戻る    Ctrl+G 取り消し    ? 操作方法",
            )
        }
    } else if app.active_tab == ActiveTab::Doctor {
        (
            "↑↓ 選択  → 詳細  Space 修復確認",
            "f 絞り込み  ? 操作方法  q 終了",
        )
    } else if app.active_tab == ActiveTab::Skills {
        if narrow {
            (
                "↑↓ 移動  Space 選択  → 配布先",
                "/ 検索  a 全選択  ? 操作方法",
            )
        } else if !app.marked.is_empty() {
            (
                "↑↓ 移動   Space 選択・解除   → 一括配布へ   / 検索",
                "a 表示分を全選択・解除   Esc 戻る   ? 操作方法",
            )
        } else {
            (
                "↑↓ 移動   Space 複数選択   → 配布先   / 検索   i 詳細",
                "a 表示分を全選択   Tab 種類   f 絞り込み   ? 操作方法   q 終了",
            )
        }
    } else if narrow {
        ("↑↓ 選択  → 配布先  / 検索", "Tab 切替  ? 操作方法  q 終了")
    } else {
        (
            "↑↓ 項目を選ぶ    → 配布先を選ぶ    / 検索    i 詳細",
            "Tab 種類を切替    f 絞り込み    ? 操作方法    q 終了",
        )
    };
    f.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(format!(" {next}"), bold(MINT))),
            Line::from(span(format!(" {more}"), TEXT)),
        ])
        .style(fg(TEXT).bg(PANEL)),
        area,
    );
}
fn popup(f: &mut Frame, app: &mut App, panel: Overlay) {
    let area = f.area();
    let width = area.width.min(82);

    let mut lines = Vec::new();
    let mut set_rows = vec![];
    let title = match panel {
        Overlay::Help => {
            lines.extend([
                heading("スキルの管理"),
                Line::from("m  配布状況の表と一覧を切替    [ / ]  表の列を移動"),
                Line::from("Space で選択後、→ 追加  u 更新  d 解除。配布先を選び Enter。"),
                Line::from(
                    "s  選択をセットに保存    l  読込    h  履歴    z  直近の操作を取り消す",
                ),
                Line::from("一覧のチェック欄・配布先はクリックで切替。ホイールで移動。"),
                Line::from("検索語と位置は自動保存。Esc で絞り込みを解除。"),
                heading("スキルをまとめて追加する"),
                Line::from("一覧で Space を押して選択。a で表示中のカタログ分を全選択・解除。"),
                Line::from("検索を変えても選択は維持。→ で配布先へ。Space または a で選択。"),
                Line::from("Enter で未配布分を確認し、y で追加。配布済みは変更しません。"),
                heading("1件の配布先を変更する（一覧でチェックなし）"),
                Line::from("1  上部で範囲を確認。/ で名前を検索し、Enter で決定。"),
                Line::from("2  → で配布先へ。↑↓ で配布先を選び、Space でチェック。"),
                Line::from("3  Enter で変更点を確認。y で反映。Esc で選び直す。"),
                Line::from("[x] 使用する    [ ] 使用しない    予定は確定まで未反映"),
                heading("一覧でできること"),
                Line::from("H  範囲を切替    Tab / Shift+Tab  種類を切替    1〜4  直接移動"),
                Line::from("f  絞り込み   i  詳細   Ctrl+N/P  詳細をスクロール   !  結果"),
                Line::from("e  外部編集（保存で反映）   u  更新確認   d  一括解除確認"),
                Line::from("診断では Space で修復確認。非表示の項目も対象です。"),
                heading("Emacs キー"),
                Line::from("Ctrl+N/P  下・上    Ctrl+F/B  右・左    Ctrl+G  戻る"),
                Line::from("Ctrl+A/E  先頭・末尾    Ctrl+V / Alt+V  次・前のページ"),
                Line::from("Ctrl+S/R  検索・次候補・前候補   Ctrl+L  再読み込み"),
                Line::from("検索中は Ctrl+B/F で文字移動、Alt+B/F で単語移動。"),
                Line::from("Ctrl+U/K  左・右を削除    Ctrl+W  直前の単語を削除"),
            ]);
            "操作方法"
        }
        Overlay::Result => {
            let msg = app.status_message.as_deref().unwrap_or_default();
            let failed = msg.contains("Error") || msg.contains("failed") || msg.contains("失敗");
            if failed {
                lines.push(Line::from(span(
                    "失敗した処理があります。対象ごとの結果を確認してください。",
                    GOLD,
                )));
            }
            lines.extend(
                redact_text(msg)
                    .split("; ")
                    .map(|s| Line::from(s.to_owned())),
            );
            "操作結果"
        }
        Overlay::Save | Overlay::Overwrite | Overlay::DeleteSet => {
            lines.push(heading(format!(
                "セット名  {}{}",
                app.work.name,
                if panel == Overlay::Save { "▏" } else { "" }
            )));
            if panel == Overlay::Save {
                lines.push(Line::from("名前を入力して Enter で保存します。"));
            }
            if panel != Overlay::DeleteSet {
                lines.extend(app.marked.iter().map(|n| Line::from(n.clone())));
            }
            match panel {
                Overlay::Save => "配布セットの保存",
                Overlay::Overwrite => "同名のセットを上書きしますか？",
                _ => "セットを削除しますか？（配布先は変更しません）",
            }
        }
        Overlay::Sets => {
            if app.work.sets.is_empty() {
                lines.push(Line::from(
                    "一覧で Space でスキルを選び、s で保存できます。",
                ));
            }
            let index = app.work.menu_index;
            for (i, (name, items)) in app
                .work
                .sets
                .iter()
                .enumerate()
                .skip(index.saturating_sub(2))
            {
                set_rows.push((lines.len(), i));
                let text = format!(
                    "{} {}  {}件",
                    if i == index { "›" } else { " " },
                    name,
                    items.len()
                );
                lines.push(Line::from(span(
                    fit(&text, (width - 3) as usize),
                    if i == index { MINT } else { TEXT },
                )));
            }
            if let Some((_, items)) = app.work.sets.iter().nth(index) {
                lines.push(Line::from(""));
                lines.push(Line::from(span(
                    items.iter().cloned().collect::<Vec<_>>().join("、"),
                    DIM,
                )));
            }
            "配布セット"
        }
        Overlay::History | Overlay::Undo => {
            lines.push(Line::from(scope(app)));
            for group in app
                .work
                .log
                .iter()
                .filter(|g| panel == Overlay::History || !g.undone)
                .take(if panel == Overlay::History { 100 } else { 1 })
            {
                lines.push(heading(format!(
                    "{}  {}件 {}",
                    group.time,
                    group.items.len(),
                    if group.undone { "取消済み" } else { "" }
                )));
                for (i, item) in group.items.iter().enumerate() {
                    lines.push(Line::from(format!(
                        "  {}  {}  {} {}",
                        item.action.label(),
                        item.name,
                        item.target,
                        if group.restored.contains(&i) {
                            "取消済み"
                        } else {
                            ""
                        }
                    )));
                }
            }
            if app.work.log.is_empty() {
                lines.push(Line::from("この範囲の操作はまだありません。"));
            }
            if panel == Overlay::Undo {
                "この操作を取り消しますか？"
            } else {
                "スキルの操作履歴  z で取り消しを確認"
            }
        }
        Overlay::Apply | Overlay::Remove | Overlay::Update
            if app.active_tab == ActiveTab::Skills =>
        {
            lines.push(Line::from(scope(app)));
            let batch = !app.marked.is_empty();
            let plans = &app.work.plans;
            if batch {
                let count = plans.len();
                let skipped = app.marked.len() * app.changes.len() - count;
                let info = if app.work.action == Action::Add {
                    format!("配布済み{skipped}件は維持")
                } else {
                    format!("対象外{skipped}件")
                };
                lines.push(heading(format!(
                    "{}スキル × {}配布先  {}{}件  {}",
                    app.marked.len(),
                    app.changes.len(),
                    app.work.action.label(),
                    count,
                    info
                )));
            } else if let Some(row) = app.rows().get(app.index()) {
                lines.push(heading(row.name()));
            }
            if plans.is_empty() {
                lines.push(Line::from(
                    "変更対象はありません。リンクは配布元を直接参照します。",
                ));
            }
            let blocked = plans.iter().filter(|p| p.error.is_some()).count();
            if blocked > 0 {
                lines.push(Line::from(span(
                    format!("実行不可 {blocked}件。実行できる項目だけを反映します。"),
                    RED,
                )));
            }
            let mut last = None;
            for plan in plans {
                if batch && last != Some(plan.target) {
                    lines.push(heading(app.target_label(plan.target)));
                    last = Some(plan.target);
                }
                let label = if batch {
                    format!(
                        "  {} {}",
                        match plan.action {
                            Action::Add => "+",
                            Action::Update => "更新",
                            Action::Remove => "解除",
                        },
                        plan.name
                    )
                } else {
                    format!(
                        " {}する   {}",
                        plan.action.label(),
                        app.target_label(plan.target)
                    )
                };
                lines.push(Line::from(span(
                    label,
                    if plan.action == Action::Remove {
                        GOLD
                    } else {
                        MINT
                    },
                )));
                if let Some(error) = &plan.error {
                    lines.push(Line::from(span(
                        format!("実行不可  {}", redact_text(error)),
                        RED,
                    )));
                }
                for detail in &plan.detail {
                    let color = match detail.chars().next() {
                        Some('-') => RED,
                        Some('+') => MINT,
                        _ => TEXT,
                    };
                    lines.push(Line::from(span(detail.clone(), color)));
                }
            }
            if batch {
                match app.work.action {
                    Action::Add => "一括配布の確認",
                    Action::Remove => "一括解除の確認",
                    Action::Update => "一括更新の差分",
                }
            } else {
                "変更内容の確認"
            }
        }
        Overlay::Discard => {
            lines.push(heading(format!(
                "未反映の変更が {} 件あります。",
                app.changes.len()
            )));
            lines.push(Line::from("配布先の選択を破棄して一覧に戻りますか？"));
            "選択の取り消し"
        }
        _ => {
            lines.push(Line::from(scope(app)));
            let rows = app.rows();
            let row = rows.get(app.index()).copied();
            if panel != Overlay::Repair {
                if let Some(r) = row {
                    lines.push(heading(r.name()));
                }
            }
            lines.push(Line::from(""));
            match panel {
                Overlay::Apply => {
                    if let Some(r) = row {
                        for &t in &app.changes {
                            let off = r.installed(t);
                            let verb = match (r, off) {
                                (Row::Mcp(_), true) => "無効にする",
                                (Row::Mcp(_), false) => "有効にする",
                                (_, true) => "解除する",
                                (_, false) => "追加する",
                            };
                            lines.push(Line::from(vec![
                                span(format!(" {verb}   "), if off { GOLD } else { MINT }),
                                span(app.target_label(t), TEXT),
                            ]));
                        }
                    }
                }
                _ => {
                    lines.push(Line::from(span(
                        match panel {
                            Overlay::Repair => {
                                "絞り込みで隠れた項目も含め、修復可能な問題を修復します。"
                            }
                            Overlay::Update => "選択した項目の更新を実行します。",
                            _ => "以下の配布先から一括解除します。",
                        },
                        GOLD,
                    )));
                    for t in app.destinations() {
                        lines.push(Line::from(format!("  {}", app.target_label(t))));
                    }
                }
            }
            "変更内容の確認"
        }
    };
    let rows = Paragraph::new(lines.clone())
        .wrap(Wrap { trim: false })
        .line_count(width - 2);
    let height = area.height.min((rows + 4).clamp(7, 26) as u16);
    let rect = Rect::new(
        (area.width - width) / 2,
        (area.height - height) / 2,
        width,
        height,
    );
    f.render_widget(Block::default().style(fg(TEXT).bg(PANEL)), rect);
    let [content, hint] = Layout::vertical([C::Min(1), C::Length(1)]).areas(rect);
    scroll_panel(
        f,
        content,
        title.into(),
        lines,
        &mut app.overlay_scroll,
        true,
    );
    for (line, index) in set_rows {
        if line < content.height.saturating_sub(2) as usize {
            app.work.hits.sets.push((
                Rect::new(rect.x + 1, rect.y + 1 + line as u16, rect.width - 2, 1),
                index,
            ));
        }
    }
    app.work.hits.popup = rect;
    let text = match panel {
        Overlay::Sets => " ↑↓ 選択   Enter 読込   d 削除   Esc 戻る",
        Overlay::Save => " Enter 保存   Esc 戻る",
        Overlay::History => " ↑↓ 移動   z 取り消し確認   Esc 戻る",
        Overlay::Undo => " y 取り消す   Esc 戻る",
        Overlay::Discard => " y 破棄   Esc 選び直す",
        Overlay::Apply => " y 反映   Esc 選び直す",
        Overlay::Help | Overlay::Result => " Enter 閉じる   ↑↓ 移動",
        _ => " y 実行   n 中止",
    };
    let mut x = hint.x;
    for word in text.trim_start().split("   ") {
        let key = match word.split_whitespace().next() {
            Some("Enter") => Some(KeyCode::Enter),
            Some("Esc") => Some(KeyCode::Esc),
            Some("y") => Some(KeyCode::Char('y')),
            Some("n") => Some(KeyCode::Char('n')),
            Some("z") => Some(KeyCode::Char('z')),
            Some("d") => Some(KeyCode::Char('d')),
            _ => None,
        };
        if let Some(key) = key {
            app.work
                .hits
                .keys
                .push((Rect::new(x + 1, hint.y, word.width() as u16, 1), key));
        }
        x += word.width() as u16 + 3;
    }
    f.render_widget(
        Paragraph::new(text).style(bold(BG).bg(if panel.is_review() { GOLD } else { MINT })),
        hint,
    );
}

pub fn render(f: &mut Frame, app: &mut App) {
    app.work.hits = Default::default();
    let area = f.area();
    f.render_widget(Block::default().style(fg(TEXT).bg(BG)), area);
    if area.width < 32 || area.height < 9 {
        f.render_widget(
            Paragraph::new("32列×9行以上に広げてください").style(fg(GOLD)),
            area,
        );
        return;
    }
    if let Some(panel) = app.overlay {
        popup(f, app, panel);
        return;
    }
    let message = app.status_message.is_some() || !app.pending_edit_targets.is_empty();
    let [top, tools, body, status, bottom] = Layout::vertical([
        C::Length(3),
        C::Length(u16::from(
            area.height >= 12
                && app.active_tab == ActiveTab::Skills
                && !app.expanded
                && !app.search_mode
                && app.pending_edit_targets.is_empty(),
        )),
        C::Min(4),
        C::Length(u16::from(message)),
        C::Length(2),
    ])
    .areas(area);
    header(f, app, top);
    if tools.height > 0 {
        let choices: &[(char, &str)] = if app.editing {
            &[(' ', "選択"), ('\n', "確認"), ('\x1b', "戻る")]
        } else if !app.marked.is_empty() {
            &[
                ('m', if app.work.matrix { "一覧" } else { "表" }),
                ('s', "保存"),
                ('\n', "追加"),
                ('u', "更新"),
                ('d', "解除"),
                ('l', "読込"),
                ('h', "履歴"),
                ('z', "取消"),
            ]
        } else {
            &[
                ('m', if app.work.matrix { "一覧" } else { "表" }),
                ('l', "セット"),
                ('h', "履歴"),
                ('z', "取消"),
                ('u', "更新"),
                ('d', "解除"),
                ('i', "詳細"),
            ]
        };
        let mut x = 0;
        for &(key, label) in choices {
            let (code, key) = match key {
                '\n' => (KeyCode::Enter, "Enter".into()),
                ' ' => (KeyCode::Char(' '), "Space".into()),
                '\x1b' => (KeyCode::Esc, "Esc".into()),
                _ => (KeyCode::Char(key), key.to_string()),
            };
            let text = format!(" {key} {label} ");
            let w = text.width() as u16;
            if x + w > tools.width {
                break;
            }
            let button = Rect::new(x, tools.y, w, 1);
            f.render_widget(Paragraph::new(text).style(fg(BLUE).bg(PANEL)), button);
            app.work.hits.keys.push((button, code));
            x += w + 1;
        }
    }
    app.page_size = body.height.saturating_sub(2).max(1) as usize;
    let wide = area.width >= 74;
    let (left, right) = if app.expanded || (!wide && app.editing) {
        (Rect::default(), body)
    } else if wide {
        let [a, b] = Layout::horizontal([C::Percentage(47), C::Percentage(53)]).areas(body);
        (a, b)
    } else {
        (body, Rect::default())
    };
    if app.work.matrix && app.active_tab == ActiveTab::Skills && !app.editing && !app.expanded {
        matrix::draw(f, app, body);
    } else {
        if left.width > 0 {
            list(f, app, left);
        }
        if right.width > 0 {
            if !app.marked.is_empty() && !app.expanded {
                (app.work.hits.targets, app.work.hits.target_offset) =
                    destinations(f, app, None, right);
            } else if let Some(&row) = app.rows().get(app.index()) {
                if app.expanded || app.active_tab == ActiveTab::Doctor {
                    let lines = details(app, row);
                    scroll_panel(
                        f,
                        right,
                        "詳細".into(),
                        lines,
                        &mut app.preview_scroll,
                        app.expanded,
                    );
                } else {
                    (app.work.hits.targets, app.work.hits.target_offset) =
                        destinations(f, app, Some(row), right);
                }
            }
        }
    }
    if let Some(t) = app.pending_edit_targets.get(app.target_index) {
        f.render_widget(
            Paragraph::new(format!(" 編集先  {}", t.display_name())).style(bold(GOLD)),
            status,
        );
    } else if let Some(msg) = &app.status_message {
        let message = redact_text(msg);
        let summary = match message.split_once("; ") {
            Some((first, _)) => format!(" {first}   ! 詳細"),
            None => format!(" !  {message}"),
        };
        f.render_widget(Paragraph::new(summary).style(fg(GOLD)), status);
    }
    guide(f, app, bottom);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_fills_the_exact_display_width() {
        for (text, width, expected) in [
            ("abc", 5, "abc  "),
            ("abcdef", 4, "abc…"),
            ("日本語", 6, "日本語"),
            ("日本語", 5, "日本…"),
            ("日本語", 4, "日… "),
            ("a\tb", 3, "ab "),
            ("abc", 0, ""),
        ] {
            assert_eq!(fit(text, width), expected, "{text:?} at {width}");
        }
    }
}
