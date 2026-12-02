//! A fitted dialog footer (`DialogFooter` with `footer-actions`) whose focused control
//! leaves the row hands the keyboard to a control that stays: a new size can take More…
//! away once every action fits, or move the focused button into More…. Slint would keep
//! the removed button as the window's focus, where no key arrives and Escape no longer
//! closes the window. The Checksums window uses the footer's default, its Close button.
use crate::test_harness::Harness;
use i_slint_core::{
    accessibility::AccessibleStringProperty,
    item_tree::{ItemRc, ParentItemTraversalMode},
    window::WindowInner,
};
use midnight_core::{PaneId, UserPreferences};
use slint::{
    SharedString,
    platform::{Key, WindowAdapter, WindowEvent, software_renderer::MinimalSoftwareWindow},
};
use std::rc::Rc;

pub(crate) fn resize(h: &mut Harness, window: &MinimalSoftwareWindow, width: u32, height: u32) {
    window.set_size(slint::PhysicalSize::new(width, height));
    window.window().dispatch_event(WindowEvent::Resized {
        size: slint::LogicalSize::new(width as f32, height as f32),
    });
    // The new layout's controls, as the next frame builds them: the removed button goes.
    WindowInner::from_pub(window.window()).ensure_tree_instantiated();
    h.settle();
}

pub(crate) fn key(h: &mut Harness, window: &MinimalSoftwareWindow, key: Key) {
    let text = SharedString::from(key);
    window
        .window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window
        .window()
        .dispatch_event(WindowEvent::KeyReleased { text });
    h.settle();
}

pub(crate) fn focus(window: &MinimalSoftwareWindow) -> Option<ItemRc> {
    WindowInner::from_pub(window.window())
        .focus_item
        .borrow()
        .upgrade()
}

/// The label of the focused control: the focused item's or its nearest labelled
/// ancestor's.
pub(crate) fn focused_label(window: &MinimalSoftwareWindow) -> Option<String> {
    let mut item = focus(window)?;
    loop {
        if let Some(label) = item
            .accessible_string_property(AccessibleStringProperty::Label)
            .filter(|label| !label.is_empty())
        {
            return Some(label.to_string());
        }
        item = item.parent_item(ParentItemTraversalMode::StopAtPopups)?;
    }
}

/// Tab until the control labelled `label` has the keyboard.
fn tab_to(h: &mut Harness, window: &MinimalSoftwareWindow, label: &str) {
    let mut tabs = 0;
    while focused_label(window).as_deref() != Some(label) {
        assert!(
            tabs < 40,
            "Tab never reached {label}: {:?}",
            focused_label(window)
        );
        key(h, window, Key::Tab);
        tabs += 1;
    }
}

/// A Checksums window on the left panel's folder, on its Calculate page.
fn open_checksums(h: &mut Harness) -> Rc<MinimalSoftwareWindow> {
    let before = h.children.borrow().len();
    h.presenter
        .borrow_mut()
        .request_checksums(PaneId::Left, &|_| true);
    h.refresh();
    assert_eq!(h.children.borrow().len(), before + 1, "a Checksums window");
    let window = h.children.borrow().last().cloned().unwrap();
    assert!(window.window().is_visible());
    window
}

/// The focus is on a control that is still there, and Escape closes the window.
fn assert_escape_closes(h: &mut Harness, window: &MinimalSoftwareWindow, home: &str) {
    assert!(
        focus(window).is_some_and(|item| item.is_visible()),
        "the window kept no focus: {:?}",
        focused_label(window)
    );
    assert_eq!(focused_label(window).as_deref(), Some(home));
    key(h, window, Key::Escape);
    h.refresh();
    assert!(!window.window().is_visible(), "Escape closes the window");
}

#[test]
fn widening_away_the_focused_more_button_keeps_escape_closing_checksums() {
    let mut h = Harness::new(UserPreferences::default());
    let checksums = open_checksums(&mut h);
    // At 320×300 Copy and Save… do not fit beside Calculate and Close: More… holds them.
    resize(&mut h, &checksums, 320, 300);
    tab_to(&mut h, &checksums, "More…");
    // Wide enough for every action: More… goes, and Close takes the keyboard.
    resize(&mut h, &checksums, 1300, 900);
    assert_escape_closes(&mut h, &checksums, "Close");
}

#[test]
fn narrowing_the_focused_calculate_into_more_keeps_escape_closing_checksums() {
    let mut h = Harness::new(UserPreferences::default());
    let checksums = open_checksums(&mut h);
    // Wide, Calculate is a button. It is the one action a fresh window enables, so it is
    // the one Tab reaches.
    resize(&mut h, &checksums, 1300, 900);
    tab_to(&mut h, &checksums, "Calculate");
    // So narrow that only More… and Close are left (the footer's last step, at 120 px
    // with the default font): Calculate moves into More…, and Close takes the keyboard.
    resize(&mut h, &checksums, 120, 300);
    assert_escape_closes(&mut h, &checksums, "Close");
}

#[test]
fn a_focused_more_button_stays_focused_while_it_stays() {
    let mut h = Harness::new(UserPreferences::default());
    let checksums = open_checksums(&mut h);
    resize(&mut h, &checksums, 320, 300);
    tab_to(&mut h, &checksums, "More…");
    // Narrower still (every action fits from about 400 px): More… stays, and so does the
    // keyboard.
    resize(&mut h, &checksums, 240, 360);
    assert_eq!(focused_label(&checksums).as_deref(), Some("More…"));
}
