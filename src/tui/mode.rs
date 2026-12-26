//! Popups and editor choices resume the pane that opened them.
use super::app::{App, Overlay};
use crate::types::TargetName;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pane {
    List,
    Details,
    Targets,
}

pub(super) enum Mode {
    Browse(Pane),
    Search,
    ChooseEditor(Vec<TargetName>, Pane),
    Popup(Overlay, Pane),
}

impl Mode {
    pub fn pane(&self) -> Pane {
        match self {
            Self::Browse(pane) | Self::Popup(_, pane) | Self::ChooseEditor(_, pane) => *pane,
            Self::Search => Pane::List,
        }
    }

    pub fn resume(&mut self) {
        *self = Self::Browse(self.pane());
    }
}

impl App {
    pub fn overlay(&self) -> Option<Overlay> {
        if let Mode::Popup(panel, _) = self.mode {
            Some(panel)
        } else {
            None
        }
    }

    pub fn editing(&self) -> bool {
        matches!(self.mode, Mode::Browse(Pane::Targets))
    }
    pub fn expanded(&self) -> bool {
        self.mode.pane() == Pane::Details
    }
    pub fn search_mode(&self) -> bool {
        matches!(self.mode, Mode::Search)
    }
    pub fn pending_edit_targets(&self) -> &[TargetName] {
        if let Mode::ChooseEditor(ref targets, _) = self.mode {
            targets
        } else {
            &[]
        }
    }

    pub(super) fn browsing(&self) -> bool {
        matches!(self.mode, Mode::Browse(Pane::List | Pane::Details))
    }
    pub(super) fn captures_text_or_choice(&self) -> bool {
        matches!(self.mode, Mode::Search | Mode::ChooseEditor(..))
    }
}
