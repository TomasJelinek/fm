//! The Find Log window: it takes the keyboard from the Find window it is opened from
//! (the main window, its owner, has not got it then), and it follows the main window's
//! fonts while its search stands still. The software windows here have no platform:
//! the tests read which window the application asks to activate and play the window
//! manager's part by moving the active state.
use crate::{
    dialog_host::activation_requested, fitted_footer_focus_tests::resize, test_harness::Harness,
};
use i_slint_core::{
    item_tree::ItemRc,
    items::{ComplexText, SimpleText},
    window::WindowInner,
};
use midnight_core::{PaneId, UserPreferences};
use slint::{
    ComponentHandle,
    platform::{WindowAdapter, WindowEvent, software_renderer::MinimalSoftwareWindow},
};
use std::rc::Rc;

/// The Find window, shown and holding the keyboard as it does when the user works in it.
fn working_find(h: &mut Harness) -> (midnight_core::FindSessionId, Rc<MinimalSoftwareWindow>) {
    let id = h.presenter.borrow_mut().create_find(PaneId::Left).unwrap();
    h.refresh();
    let find = h.children.borrow().last().cloned().expect("a Find window");
    h.window
        .window()
        .dispatch_event(WindowEvent::WindowActiveChanged(false));
    find.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(true));
    (id, find)
}

fn open_log(h: &mut Harness, id: midnight_core::FindSessionId) -> Rc<MinimalSoftwareWindow> {
    h.presenter.borrow_mut().open_find_log(id);
    h.refresh();
    h.children.borrow().last().cloned().expect("a Find Log")
}

/// The size of the log's heading text, which a log tall enough for its text shows.
fn heading_size(log: &MinimalSoftwareWindow) -> f32 {
    let window = WindowInner::from_pub(log.window());
    window.ensure_tree_instantiated();
    let root = ItemRc::new_root(window.component());
    let mut pending = vec![root];
    while let Some(item) = pending.pop() {
        let found = if let Some(text) = item.downcast::<SimpleText>() {
            let text = text.as_pin_ref();
            (text.text() == "Messages generated during searching:").then(|| text.font_size())
        } else {
            item.downcast::<ComplexText>().and_then(|text| {
                let text = text.as_pin_ref();
                (text.text() == "Messages generated during searching:").then(|| text.font_size())
            })
        };
        if let Some(size) = found {
            return size.get();
        }
        let mut child = item.first_child();
        while let Some(item) = child {
            child = item.next_sibling();
            pending.push(item);
        }
    }
    panic!("the Find Log has no heading");
}

#[test]
fn the_find_log_takes_the_keyboard_from_the_find_window_it_is_opened_from() {
    let mut h = Harness::new(UserPreferences::default());
    let (id, find) = working_find(&mut h);
    let log = open_log(&mut h, id);
    assert!(!Rc::ptr_eq(&find, &log) && log.window().is_visible());
    assert!(
        activation_requested(log.window()),
        "the log opened from the Find window that has the keyboard takes it"
    );

    // With another application in front, a log opened later leaves the keyboard alone.
    h.presenter.borrow_mut().close_find_log(id);
    h.refresh();
    find.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(false));
    let log = open_log(&mut h, id);
    assert!(log.window().is_visible());
    assert!(
        !activation_requested(log.window()),
        "a log never takes another application's keyboard"
    );
}

#[test]
fn the_log_of_a_search_standing_still_follows_the_main_windows_fonts() {
    let mut h = Harness::new(UserPreferences::default());
    let (id, _find) = working_find(&mut h);
    let log = open_log(&mut h, id);
    resize(&mut h, &log, 1300, 800);
    let before = heading_size(&log);
    // Nothing in the search changes; only the text size does.
    h.presenter
        .borrow_mut()
        .preferences
        .values
        .desktop_font_size = 32;
    h.refresh();
    assert!(
        heading_size(&log) > before,
        "the log restyles with its Find window: {before} px stayed"
    );
}
