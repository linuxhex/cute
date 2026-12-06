pub mod accept_autosuggestion_keybinding_view;
pub mod autosuggestion_ignore_view;
mod soft_wrap;
mod view;

use std::cmp;
use std::ops::Range;

pub use panelui::text::point::Point;
use panelui::AppContext;
/// Consumers of the editor should only interface with the view.
/// They should _not_ be able to interface with the internal
/// details of the editor (e.g. the [`Buffer`]).
pub use view::*;

/// Target for opening a file in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenFileTarget {
    /// Open in the current pane.
    CurrentPane,
    /// Open in a new pane.
    NewPane,
}

pub fn init(app: &mut AppContext) {
    view::init(app);
}

trait RangeExt<T> {
    fn sorted(&self) -> (T, T);
}

impl<T: Ord + Clone> RangeExt<T> for Range<T> {
    fn sorted(&self) -> (T, T) {
        (
            cmp::min(&self.start, &self.end).clone(),
            cmp::max(&self.start, &self.end).clone(),
        )
    }
}
