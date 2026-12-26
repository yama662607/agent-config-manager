pub mod app;
mod batch;
mod matrix;
mod mode;
mod mouse;
mod navigation;
mod outcome;
pub use outcome::Outcome;

fn fits_terminal(width: u16, height: u16) -> bool {
    width >= 32 && height >= 9
}
pub mod ui;
pub mod view;
mod workspace;

pub use app::run_tui;
