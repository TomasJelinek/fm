//! A new size that takes away the Find window's focused control hands the keyboard to
//! a control that stays: Slint would leave the window without focus, where no key
//! arrives and Escape no longer closes it. The footer hands on the keyboard of its own
//! controls (`DialogFooter`'s `keyboard-left`, see `fitted_footer_focus_tests`); these
//! tests check where the Find window and the Find Log give it.
use crate::{
    fitted_footer_focus_tests::{focus, focused_label, key, resize},
    test_harness::Harness,
};
use midnight_core::{PaneId, UserPreferences};
use slint::platform::{Key, WindowAdapter};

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
