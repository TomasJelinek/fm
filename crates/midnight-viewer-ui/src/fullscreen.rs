//! Full screen for an image or a video: the toggle (the button in the image footer and in
//! the video's controls, and `viewer.fullscreen`, Alt+Enter), Escape's order, and leaving
//! full screen when the window shows other content.
//!
//! Only images (not PDF or other paged documents) and videos offer it
//! (`fullscreen-available` in `viewer.slint`). Text, source, Markdown, hex, HTML and
//! documents keep the window as it is: their find bar, rows of options and selection need
//! the window beside the other applications. A window that the viewer put in full screen
//! leaves it once it shows such content (another mode, or the next file), so no window is
//! left in full screen without the button that leaves it.
//!
//! Slint's `Window::set_fullscreen` asks winit for borderless full screen on the window's
//! monitor, and winit or the window manager restores the window's bounds when it leaves
//! (Windows restores the saved window placement, X11 the position and the manager the
//! size, a Wayland compositor its own). The viewer saves no window geometry of its own,
//! and full screen is no viewer preference, so nothing is saved from it. UI thread only.
use super::{OpenWindow, close, end_zoom_edit, photo_panel};
use slint::ComponentHandle;
use std::rc::Rc;

#[cfg(test)]
#[path = "fullscreen_tests.rs"]
mod tests;

/// The window's button calls back here.
pub(super) fn bind(open: &Rc<OpenWindow>) {
    let weak = Rc::downgrade(open);
    open.window.on_toggle_fullscreen(move || {
        if let Some(open) = weak.upgrade() {
            toggle(&open);
        }
    });
}

/// Enter full screen, or leave it (also one the window was opened with from a main window
/// in full screen). False, changing nothing, while the content offers none.
pub(super) fn toggle(open: &OpenWindow) -> bool {
    if open.closed.get() || !open.window.get_fullscreen_available() {
        return false;
    }
    let window = open.window.window();
    let enter = !window.is_fullscreen();
    open.fullscreen.set(enter);
    window.set_fullscreen(enter);
    true
}

/// Escape: it ends the innermost thing first. The typed zoom field closes and keeps the
/// zoom, then an open Exif panel closes, then the window leaves the full screen that the
/// viewer entered, and only then the viewer closes. A window opened in full screen because
/// the main window was keeps closing at once, as before.
pub(super) fn escape(open: &OpenWindow) {
    if !end_zoom_edit(open) && !photo_panel::close(open) && !leave(open) {
        close(open);
    }
}

/// Leave the full screen that this viewer entered. False when it entered none, or the
/// window manager already took the window out of it.
fn leave(open: &OpenWindow) -> bool {
    let window = open.window.window();
    if !open.fullscreen.replace(false) || !window.is_fullscreen() {
        return false;
    }
    window.set_fullscreen(false);
    true
}

/// Each tick of the window's timer: once the window shows content that offers no full
/// screen, it leaves the full screen that the viewer entered.
pub(super) fn sync(open: &OpenWindow) {
    if open.fullscreen.get() && !open.window.get_fullscreen_available() {
        leave(open);
    }
}
