//! A new size that takes away the Find window's focused control hands the keyboard to
//! a control that stays: Slint would leave the window without focus, where no key
//! arrives and Escape no longer closes it.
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

fn resize(h: &mut Harness, window: &MinimalSoftwareWindow, width: u32, height: u32) {
    window.set_size(slint::PhysicalSize::new(width, height));
    window.window().dispatch_event(WindowEvent::Resized {
        size: slint::LogicalSize::new(width as f32, height as f32),
    });
    // The new layout's controls, as the next frame builds them.
    WindowInner::from_pub(window.window()).ensure_tree_instantiated();
    h.settle();
}

fn key(h: &mut Harness, window: &MinimalSoftwareWindow, key: Key) {
    let text = SharedString::from(key);
    window
        .window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window
        .window()
        .dispatch_event(WindowEvent::KeyReleased { text });
    h.settle();
}

fn focus(window: &MinimalSoftwareWindow) -> Option<ItemRc> {
    WindowInner::from_pub(window.window())
        .focus_item
        .borrow()
        .upgrade()
}

/// The label of the focused control: the focused item's or its nearest labelled
/// ancestor's.
fn focused_label(window: &MinimalSoftwareWindow) -> Option<String> {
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

#[test]
fn widening_away_the_focused_more_button_keeps_escape_closing_the_window() {
    let mut h = Harness::new(UserPreferences::default());
    h.presenter.borrow_mut().create_find(PaneId::Left).unwrap();
    h.refresh();
    let find = h.children.borrow().last().cloned().expect("a Find window");
    assert!(find.window().is_visible());
    // At 320×200 the footer shows Find and More…; Tab takes the keyboard to More….
    resize(&mut h, &find, 320, 200);
    let mut tabs = 0;
    while focused_label(&find).as_deref() != Some("More…") {
        assert!(
            tabs < 40,
            "Tab never reached More…: {:?}",
            focused_label(&find)
        );
        key(&mut h, &find, Key::Tab);
        tabs += 1;
    }
    // Wide enough for every action: More… goes, and the results take the keyboard.
    resize(&mut h, &find, 1300, 900);
    assert!(
        focus(&find).is_some_and(|item| item.is_visible()),
        "the Find window kept no focus: {:?}",
        focused_label(&find)
    );
    key(&mut h, &find, Key::Escape);
    assert!(!find.window().is_visible(), "Escape closes the Find window");
}

#[test]
fn narrowing_the_focused_copy_button_into_more_keeps_escape_closing_the_find_log() {
    // 32 px text: at 320×200 the Find Log's footer shows Focus alone, Copy is in More….
    let mut h = Harness::new(UserPreferences {
        desktop_font_size: 32,
        ..UserPreferences::default()
    });
    let id = h.presenter.borrow_mut().create_find(PaneId::Left).unwrap();
    h.refresh();
    let find = h.children.borrow().last().cloned().expect("a Find window");
    h.presenter.borrow_mut().open_find_log(id);
    h.refresh();
    let log = h.children.borrow().last().cloned().expect("a Find Log");
    assert!(!std::rc::Rc::ptr_eq(&find, &log) && log.window().is_visible());
    // Wide, Copy is a button; Tab takes the keyboard to it.
    resize(&mut h, &log, 1300, 800);
    let mut tabs = 0;
    while focused_label(&log).as_deref() != Some("Copy") {
        assert!(
            tabs < 40,
            "Tab never reached Copy: {:?}",
            focused_label(&log)
        );
        key(&mut h, &log, Key::Tab);
        tabs += 1;
    }
    // At 320×200 Copy moves into More…, and the messages take the keyboard.
    resize(&mut h, &log, 320, 200);
    assert_eq!(focused_label(&log).as_deref(), Some("Messages"));
    key(&mut h, &log, Key::Escape);
    assert!(!log.window().is_visible(), "Escape closes the Find Log");
    assert!(find.window().is_visible(), "the Find window stays");
}
