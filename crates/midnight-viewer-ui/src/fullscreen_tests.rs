//! Full screen (`fullscreen.rs`): the button in every mode, Alt+Enter through the
//! configured shortcuts, Escape's order (a whole-file Copy, then full screen, then the
//! window), full screen kept across modes, and that it sends no input and saves nothing.
use super::*;
use crate::image_presentation_tests::{self, bitmap, present};
use i_slint_core::{
    accessibility::AccessibleStringProperty, input::KeyEvent, item_tree::ItemRc,
    window::WindowInner,
};
use midnight_core::{
    MediaControlId, MediaPhase, MediaSessionId, MediaSnapshot, ShortcutContext, ShortcutMap,
    ViewerInput, ViewerOutput, ViewerPreferenceChange,
};
use slint::{ComponentHandle, platform::Key};
use std::{cell::RefCell, time::Duration};

/// An opened viewer that shows a synthetic image, with its timer stopped, the
/// application's default shortcuts, and its input recorded.
fn image() -> (
    image_presentation_tests::TestRuntime,
    image_presentation_tests::TestWindows,
    Rc<OpenWindow>,
    Rc<RefCell<Vec<ViewerInput>>>,
) {
    let (runtime, manager, open, service) = image_presentation_tests::open();
    open.timer.stop();
    present(
        &open,
        &service,
        &|_| {},
        vec![ViewerOutput::Frame(Box::new(
            image_presentation_tests::frame(),
        ))],
    );
    let map = ShortcutMap::new(&[]).unwrap();
    *open.key_resolver.borrow_mut() = Rc::new(move |chord, search| {
        let context = if search {
            ShortcutContext::ViewerSearch
        } else {
            ShortcutContext::Viewer
        };
        map.resolve(chord, context).map(|action| action.id.clone())
    });
    let sent = Rc::new(RefCell::new(Vec::new()));
    let record = sent.clone();
    *open.input.borrow_mut() = Rc::new(move |input| {
        record.borrow_mut().push(input);
        true
    });
    (runtime, manager, open, sent)
}

fn key(text: Key, alt: bool) -> KeyEvent {
    let mut event = KeyEvent::default();
    event.text = text.into();
    event.modifiers.alt = alt;
    event
}

/// Alt+Enter, as the window's key callback receives it; `control` when a control (a
/// video's Play button, say) has the focus instead of the content.
fn alt_enter(open: &OpenWindow, control: bool) -> bool {
    open.window
        .invoke_input_key(key(Key::Return, true), control)
}

fn press_escape(open: &OpenWindow) {
    assert!(open.window.invoke_input_key(key(Key::Escape, false), false));
}

fn is_full_screen(open: &OpenWindow) -> bool {
    open.window.window().is_fullscreen()
}

fn labelled(item: ItemRc, label: &str) -> bool {
    if item
        .accessible_string_property(AccessibleStringProperty::Label)
        .is_some_and(|value| value == label)
    {
        return true;
    }
    let mut child = item.first_child();
    while let Some(item) = child {
        child = item.next_sibling();
        if labelled(item, label) {
            return true;
        }
    }
    false
}

/// Whether the window, as drawn now, has a control with this accessible label.
fn shows(open: &OpenWindow, label: &str) -> bool {
    bitmap();
    labelled(
        ItemRc::new_root(WindowInner::from_pub(open.window.window()).component()),
        label,
    )
}

fn playing(session: MediaSessionId) -> MediaSnapshot {
    MediaSnapshot {
        session,
        control: MediaControlId(0),
        revision: 1,
        position: Duration::from_secs(5),
        duration: Some(Duration::from_secs(120)),
        seekable: true,
        playing: true,
        audio: false,
        phase: MediaPhase::Playing,
    }
}

#[test]
fn the_image_footer_button_enters_and_leaves_full_screen_and_says_which() {
    let (_runtime, _manager, open, sent) = image();
    assert!(shows(&open, "Full screen") && !shows(&open, "Exit full screen"));
    open.window.invoke_toggle_fullscreen();
    assert!(is_full_screen(&open));
    assert!(shows(&open, "Exit full screen") && !shows(&open, "Full screen"));
    open.window.invoke_toggle_fullscreen();
    assert!(!is_full_screen(&open));
    assert!(shows(&open, "Full screen"));
    // The image keeps its fit and zoom: the switch itself sends the viewer nothing (the
    // window's new size reaches it as any resize does).
    assert!(sent.borrow().is_empty(), "{:?}", sent.borrow());
}

#[test]
fn alt_enter_toggles_full_screen_also_while_a_control_has_the_focus() {
    let (_runtime, _manager, open, _sent) = image();
    assert!(alt_enter(&open, false));
    assert!(is_full_screen(&open));
    assert!(alt_enter(&open, true), "a focused control never takes it");
    assert!(!is_full_screen(&open));
    // Plain Enter is not the toggle.
    open.window.invoke_input_key(key(Key::Return, false), false);
    assert!(!is_full_screen(&open));
}

#[test]
fn escape_leaves_full_screen_after_the_zoom_field_and_the_exif_panel_and_before_closing() {
    let (_runtime, _manager, open, _sent) = image();
    assert!(alt_enter(&open, false));
    open.window.set_zoom_editing(true);
    open.window.set_photo_open(true);
    press_escape(&open);
    assert!(!open.window.get_zoom_editing() && open.window.get_photo_open());
    assert!(is_full_screen(&open));
    press_escape(&open);
    assert!(!open.window.get_photo_open() && is_full_screen(&open));
    press_escape(&open);
    assert!(
        !is_full_screen(&open) && !open.closed.get(),
        "leaves, stays open"
    );
    press_escape(&open);
    assert!(open.closed.get(), "then Escape closes as before");
}

#[test]
fn escape_also_leaves_a_full_screen_the_window_was_opened_with() {
    // A main window in full screen opens its viewers in full screen (`WindowPlacement`).
    let (_runtime, _manager, open, _sent) = image();
    open.window.window().set_fullscreen(true);
    assert!(shows(&open, "Exit full screen"));
    press_escape(&open);
    assert!(!is_full_screen(&open) && !open.closed.get());
    press_escape(&open);
    assert!(open.closed.get());
}

#[test]
fn the_button_and_alt_enter_also_leave_a_full_screen_the_window_was_opened_with() {
    let (_runtime, _manager, open, _sent) = image();
    open.window.window().set_fullscreen(true);
    assert!(alt_enter(&open, false));
    assert!(!is_full_screen(&open));
    open.window.window().set_fullscreen(true);
    open.window.invoke_toggle_fullscreen();
    assert!(!is_full_screen(&open) && !open.closed.get());
}

#[test]
fn every_mode_offers_full_screen_and_keeps_it_across_modes() {
    let (_runtime, _manager, open, sent) = image();
    assert!(alt_enter(&open, false));
    // A PDF page: the image mode with a page number.
    open.window.set_document_page(1);
    open.window.set_document_pages(3);
    open.window.set_document_layout(0);
    assert!(shows(&open, "Exit full screen"));
    open.window.set_document_page(0);
    open.window.set_document_layout(-1);
    // Text, binary (hex), source, Markdown and HTML, as a frame of another mode or the
    // next file presents them: the window stays in full screen, and the button and
    // Alt+Enter work there too.
    for mode in [1, 3, 2, 4, crate::VIEWER_MODE_HTML] {
        crate::apply_mode(&open, mode, false, false);
        assert!(is_full_screen(&open), "mode {mode} keeps full screen");
        assert!(
            shows(&open, "Exit full screen") && !shows(&open, "Full screen"),
            "mode {mode}"
        );
        assert!(alt_enter(&open, false));
        assert!(!is_full_screen(&open) && shows(&open, "Full screen"));
        open.window.invoke_toggle_fullscreen();
        assert!(is_full_screen(&open), "mode {mode}");
    }
    // In text, Escape leaves full screen and keeps the viewer open.
    crate::apply_mode(&open, 1, false, false);
    press_escape(&open);
    assert!(!is_full_screen(&open) && !open.closed.get());
    assert!(sent.borrow().is_empty(), "{:?}", sent.borrow());
}

#[test]
fn escape_stops_a_whole_file_copy_before_it_leaves_full_screen_or_closes() {
    let (_runtime, _manager, open, sent) = image();
    crate::apply_mode(&open, 1, false, false);
    // Without full screen: the first Escape stops the copy, the next closes.
    open.copying.set(true);
    press_escape(&open);
    assert!(!open.closed.get(), "the copy stops, the window stays");
    assert!(matches!(
        sent.borrow().as_slice(),
        [ViewerInput::CancelCopy]
    ));
    // In full screen: the copy, then full screen, then the window.
    assert!(alt_enter(&open, false));
    open.copying.set(true);
    press_escape(&open);
    assert!(is_full_screen(&open) && !open.closed.get());
    assert_eq!(sent.borrow().len(), 2, "{:?}", sent.borrow());
    press_escape(&open);
    assert!(!is_full_screen(&open) && !open.closed.get());
    press_escape(&open);
    assert!(open.closed.get());
    assert_eq!(sent.borrow().len(), 2, "no further CancelCopy");
}

#[test]
fn a_playing_video_keeps_playing_across_the_switch() {
    let (_runtime, _manager, open, sent) = image();
    crate::apply_mode(&open, crate::VIEWER_MODE_VIDEO, false, false);
    let session = MediaSessionId(1);
    assert!(open.media_controls.begin(session));
    assert!(open.media_controls.apply(playing(session)));
    assert!(shows(&open, "Full screen"));
    // From the video's Play button, which keeps the focus after a click.
    assert!(alt_enter(&open, true));
    assert!(is_full_screen(&open));
    assert!(shows(&open, "Exit full screen"));
    open.window.invoke_toggle_fullscreen();
    assert!(!is_full_screen(&open));
    assert!(open.window.get_media_controls().playing);
    assert!(sent.borrow().is_empty(), "{:?}", sent.borrow());
    // The next file shows text: the window stays in full screen.
    assert!(alt_enter(&open, false));
    open.media_controls.retire_active();
    crate::apply_mode(&open, 1, false, false);
    assert!(is_full_screen(&open) && shows(&open, "Exit full screen"));
}

#[test]
fn full_screen_saves_no_preference_or_geometry() {
    // The viewer persists no window bounds; its only saved state is its preferences.
    let (_runtime, manager, open, sent) = image();
    let changes = Rc::new(RefCell::new(Vec::<ViewerPreferenceChange>::new()));
    let record = changes.clone();
    manager.set_preferences_listener(Rc::new(move |change| record.borrow_mut().push(change)));
    assert!(alt_enter(&open, false));
    press_escape(&open);
    assert!(alt_enter(&open, false));
    open.window.invoke_toggle_fullscreen();
    assert!(!is_full_screen(&open) && !open.closed.get());
    assert!(changes.borrow().is_empty(), "{:?}", changes.borrow());
    assert!(sent.borrow().is_empty(), "{:?}", sent.borrow());
}
