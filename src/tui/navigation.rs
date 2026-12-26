use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum Focus {
    List,
    Search,
    Targets,
    Popup,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Movement {
    Next,
    Previous,
    Forward,
    Backward,
    First,
    Last,
}

impl Movement {
    pub fn decode(key: KeyEvent, focus: Focus) -> Option<Self> {
        use Focus::*;
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let plain = !ctrl && !alt;
        let letters = focus == Popup || (focus != Search && plain);
        let pages = matches!(focus, Targets | Popup);
        Some(match key.code {
            Down => Self::Next,
            Up => Self::Previous,
            Char('n') if ctrl => Self::Next,
            Char('p') if ctrl => Self::Previous,
            Char('j') if letters => Self::Next,
            Char('k') if letters => Self::Previous,
            Char('J') if focus == Popup => Self::Next,
            Char('K') if focus == Popup => Self::Previous,
            Char('v') if ctrl => Self::Forward,
            Char('v') if alt => Self::Backward,
            PageDown if pages => Self::Forward,
            PageUp if pages => Self::Backward,
            Home if pages || (focus == List && plain) => Self::First,
            End if pages || (focus == List && plain) => Self::Last,
            Char('a') if ctrl && focus != Search => Self::First,
            Char('e') if ctrl && focus != Search => Self::Last,
            Char('<') if alt && matches!(focus, List | Targets) => Self::First,
            Char('>') if alt && matches!(focus, List | Targets) => Self::Last,
            _ => return None,
        })
    }

    pub fn bounded(&self, current: usize, page: usize, last: usize) -> usize {
        match self {
            Self::Next => current.saturating_add(1).min(last),
            Self::Previous => current.saturating_sub(1),
            Self::Forward => current.saturating_add(page).min(last),
            Self::Backward => current.saturating_sub(page),
            Self::First => 0,
            Self::Last => last,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn navigation_respects_search_input_and_preview_shortcuts() {
        use Focus::*;
        use KeyCode::*;
        use KeyModifiers as Mods;
        let decode = |code, mods, focus| Movement::decode(KeyEvent::new(code, mods), focus);
        assert_eq!(decode(Char('j'), Mods::NONE, Search), None);
        assert_eq!(
            decode(Char('n'), Mods::CONTROL, Search),
            Some(Movement::Next)
        );
        assert_eq!(decode(Char('a'), Mods::CONTROL, Search), None);
        assert_eq!(decode(Char('J'), Mods::SHIFT, Popup), Some(Movement::Next));
        assert_eq!(decode(Char('J'), Mods::SHIFT, List), None);
        assert_eq!(decode(PageDown, Mods::NONE, List), None);
        assert_eq!(
            decode(PageDown, Mods::NONE, Targets),
            Some(Movement::Forward)
        );
        assert_eq!(Movement::Forward.bounded(4, 5, 7), 7);
        assert_eq!(Movement::Backward.bounded(1, 5, 7), 0);
    }
}
