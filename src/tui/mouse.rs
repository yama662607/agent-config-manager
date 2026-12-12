use super::app::App;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

#[derive(Default)]
pub(super) struct Hits {
    pub list: Rect,
    pub offset: usize,
    pub targets: Rect,
    pub target_offset: usize,
    pub keys: Vec<(Rect, KeyCode)>,
    pub popup: Rect,
    pub matrix: Vec<(Rect, usize)>,
    pub sets: Vec<(Rect, usize)>,
}

impl App {
    pub fn handle_mouse(&mut self, event: MouseEvent) {
        use KeyCode::*;
        use MouseEventKind::{ScrollDown, ScrollUp};
        let x = event.column;
        let y = event.row;
        let inside = |r: Rect| x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
        let send = |app: &mut Self, code| app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        match event.kind {
            ScrollUp | ScrollDown => {
                let down = event.kind == ScrollDown;
                if self.expanded
                    && self.overlay.is_none()
                    && !self.search_mode
                    && self.pending_edit_targets.is_empty()
                {
                    self.preview_scroll = if down {
                        self.preview_scroll.saturating_add(3)
                    } else {
                        self.preview_scroll.saturating_sub(3)
                    };
                } else {
                    send(self, if down { Down } else { Up });
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let hits = &self.work.hits;
                if let Some((_, code)) = hits.keys.iter().find(|(area, _)| inside(*area)) {
                    return send(self, *code);
                }
                if let Some((_, i)) = hits.sets.iter().find(|(r, _)| inside(*r)) {
                    self.work.menu_index = *i;
                    return send(self, Enter);
                }
                if self.overlay.is_some() {
                    if !inside(hits.popup) && hits.popup.width > 0 {
                        send(self, Esc);
                    }
                    return;
                }
                if self.search_mode || !self.pending_edit_targets.is_empty() {
                    return;
                }
                if inside(hits.targets) {
                    let i = hits.target_offset + usize::from(y - hits.targets.y);
                    if i >= self.destinations().len() {
                        return;
                    }
                    if !self.editing {
                        send(self, Right);
                    }
                    if self.editing {
                        self.target_index = i;
                        send(self, Char(' '));
                    }
                } else if inside(hits.list) {
                    if self.editing {
                        return send(self, Left);
                    }
                    let index = hits.offset + usize::from(y - hits.list.y);
                    if index >= self.rows().len() {
                        return;
                    }
                    let checkbox = x < hits.list.x + 6;
                    let column = hits
                        .matrix
                        .iter()
                        .find(|(r, _)| inside(*r))
                        .map(|(_, i)| *i);
                    self.select(index);
                    if let Some(col) = column {
                        send(self, Right);
                        if self.editing {
                            self.target_index = col;
                        }
                    } else if checkbox && self.active_tab == super::app::ActiveTab::Skills {
                        send(self, Char(' '));
                    }
                }
            }
            _ => {}
        }
    }
}
