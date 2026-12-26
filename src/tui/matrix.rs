use super::{
    app::App,
    ui::{bold, fg, fit, frame, span, BLUE, DIM, GOLD, MINT, PANEL, SEL, TEXT},
    view::Row,
};
use ratatui::{
    layout::{Constraint as C, Layout, Rect},
    text::Line,
    widgets::{List, ListItem, Paragraph},
    Frame,
};

pub(super) fn draw(f: &mut Frame, app: &mut App, area: Rect) -> usize {
    let targets = app.destinations();
    let start = app.work.column.min(targets.len().saturating_sub(1));
    let width = area.width.saturating_sub(2) as usize;
    let cols = ((width.saturating_sub(22) / 10).max(1)).min(targets.len() - start);
    let end = start + cols;
    let block = frame(
        format!(
            "配布状況  {}–{}/{}  [ ] 列移動",
            start + usize::from(cols > 0),
            end,
            targets.len()
        ),
        true,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [header, rows] = Layout::vertical([C::Length(1), C::Min(1)]).areas(inner);
    let cell = width
        .saturating_sub(26)
        .checked_div(cols)
        .unwrap_or(0)
        .clamp(9, 18);
    let names = width.saturating_sub(cell * cols);
    let mut labels = vec![span(
        fit(&format!("  スキル  {}件選択", app.marked.len()), names),
        BLUE,
    )];
    for (i, &t) in targets[start..end].iter().enumerate() {
        let label = app.label_target(t).compact_label(cell);
        labels.push(span(fit(label, cell), BLUE));
        app.work.hits.matrix.push((
            Rect::new(
                rows.x + (names + cell * i) as u16,
                rows.y,
                cell as u16,
                rows.height,
            ),
            start + i,
        ));
    }
    f.render_widget(
        Paragraph::new(Line::from(labels)).style(fg(TEXT).bg(PANEL)),
        header,
    );
    let skills = app.filtered_skills();
    let items: Vec<_> = skills
        .iter()
        .map(|s| {
            let mark = if app.marked.contains(&s.name) {
                "[x] "
            } else if s.source == crate::types::ResourceSource::Catalog {
                "[ ] "
            } else {
                "    "
            };
            let mut parts = vec![
                span(mark, MINT),
                span(fit(&s.name, names.saturating_sub(7)), TEXT),
            ];
            parts.push(span(" ", DIM));
            for &t in &targets[start..end] {
                let (code, status) = Row::Skill(s).placement(t);
                let (text, color) = match code {
                    '-' => ("−", DIM),
                    '!' | 'X' => (status, GOLD),
                    _ => (status, MINT),
                };
                parts.push(span(fit(text, cell), color));
            }
            ListItem::new(Line::from(parts))
        })
        .collect();
    if items.is_empty() {
        f.render_widget(Paragraph::new("該当なし。Esc で絞り込みを解除"), rows);
    }
    let state = app.selection.state(app.active_tab);
    f.render_stateful_widget(
        List::new(items)
            .highlight_symbol("› ")
            .highlight_style(bold(TEXT).bg(SEL)),
        rows,
        state,
    );
    app.work.hits.list = rows;
    app.work.hits.offset = state.offset();
    rows.height.max(1) as usize
}
