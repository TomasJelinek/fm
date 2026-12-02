//! A Jobs window's action that leaves while it has the keyboard hands it to the job list:
//! the Clear finished buttons move between the page and the footer at 350 px height, and
//! Resolve goes once the selected job needs no decision. Slint 1.18.1 would keep the
//! removed button as the window's focus and deliver no key to it, Escape included.
use crate::support::modeless;
#[path = "support/jobs_form.rs"]
mod ui;
use i_slint_core::{
    accessibility::AccessibleStringProperty,
    item_tree::{ItemRc, ParentItemTraversalMode},
    window::WindowInner,
};
use midnight_ui::{JobsView, OperationRow};
use slint::{ComponentHandle, Model, ModelRc, VecModel, platform::Key};

/// The focused control's label: the focused item's or its nearest labelled ancestor's.
fn focused_label(test: &ui::TestUi) -> Option<String> {
    let mut item: ItemRc = WindowInner::from_pub(test.window.window())
        .focus_item
        .borrow()
        .upgrade()?;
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

fn press(test: &mut ui::TestUi, key: Key) {
    ui::key(&test.window, key);
    test.draw();
}

fn tab_to(test: &mut ui::TestUi, label: &str) {
    let mut tabs = 0;
    while focused_label(test).as_deref() != Some(label) {
        assert!(
            tabs < 40,
            "Tab never reached {label}: {:?}",
            focused_label(test)
        );
        press(test, Key::Tab);
        tabs += 1;
    }
}

/// The list has the keyboard, and Escape closes the window.
fn assert_list_has_the_keyboard(test: &mut ui::TestUi) {
    let focus = WindowInner::from_pub(test.window.window())
        .focus_item
        .borrow()
        .upgrade();
    assert!(
        focus.is_some_and(|item| item.is_visible()),
        "the window kept no focus: {:?}",
        focused_label(test)
    );
    // The list's key scope, which has no label of its own (its list below it has).
    assert_eq!(focused_label(test), None);
    press(test, Key::Escape);
    assert!(!ui::has_popup(&test.window), "Escape closes the window");
}

fn job(id: &str, edit: impl FnOnce(&mut OperationRow)) -> OperationRow {
    let mut row = OperationRow {
        identity: id.into(),
        title: format!("Job {id}").into(),
        cancellable: true,
        active: true,
        ..Default::default()
    };
    edit(&mut row);
    row
}

/// A Jobs window with a running job and a finished one, at 900×600.
fn jobs_window(rows: Vec<OperationRow>) -> ui::TestUi {
    let mut test = ui::TestUi::new();
    test.window
        .global::<JobsView>()
        .on_has_finished(|rows, _| rows.iter().any(|row| !row.active));
    test.window.set_rows(ModelRc::new(VecModel::from(rows)));
    test.resize(900, 600);
    test
}

fn finished(row: &mut OperationRow) {
    row.active = false;
    row.cancellable = false;
}

#[test]
fn a_shorter_window_moving_the_focused_clear_button_gives_the_keyboard_to_the_list() {
    let mut test = jobs_window(vec![job("a", |_| {}), job("b", finished)]);
    // Tall, the Clear finished buttons are on the page; under 350 px they move into the
    // footer.
    tab_to(&mut test, "Clear all finished");
    test.resize(900, 300);
    assert_list_has_the_keyboard(&mut test);
}

#[test]
fn a_taller_window_moving_the_focused_clear_button_gives_the_keyboard_to_the_list() {
    let mut test = jobs_window(vec![job("a", |_| {}), job("b", finished)]);
    test.resize(900, 300);
    tab_to(&mut test, "Clear all finished");
    test.resize(900, 600);
    assert_list_has_the_keyboard(&mut test);
}

#[test]
fn a_decision_made_under_the_focused_resolve_gives_the_keyboard_to_the_list() {
    let mut test = jobs_window(vec![job("a", |row| row.attention = true)]);
    tab_to(&mut test, "Resolve");
    test.window
        .set_rows(ModelRc::new(VecModel::from(vec![job("a", |_| {})])));
    test.draw();
    assert_list_has_the_keyboard(&mut test);
}

#[test]
fn a_focused_clear_button_that_stays_keeps_the_keyboard() {
    let mut test = jobs_window(vec![job("a", |_| {}), job("b", finished)]);
    tab_to(&mut test, "Clear all finished");
    test.resize(800, 500);
    assert_eq!(focused_label(&test).as_deref(), Some("Clear all finished"));
}
