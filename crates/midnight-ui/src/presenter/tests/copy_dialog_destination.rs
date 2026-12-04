//! A typed Copy/Move destination that is not an existing folder: one file may take its
//! name, and a missing folder is made once the user agrees.
use super::copy_dialog::{answer_destination_check, destination_check, loaded};
use super::*;
use crate::presenter::copy_dialog::DESTINATION_FOLDER_REQUIRED;
use std::ffi::OsStr;

fn open(p: &mut Presenter, moving: bool) -> String {
    if moving {
        p.request_move_dialog(PaneId::Left, &|_| true);
    } else {
        p.request_copy_dialog(PaneId::Left, &|_| true);
    }
    p.copies.draft.as_ref().unwrap().token.clone()
}

fn error(p: &Presenter) -> &str {
    &p.copies
        .draft
        .as_ref()
        .expect("the dialog stays open")
        .error
}

fn failed(path: &Path, kind: io::ErrorKind) -> Result<bool, FsError> {
    Err(FsError::from_io("check", path, kind.into()))
}

/// The transfer the last command starts: its folder, and the name its one item takes.
fn started(commands: &[Command], moving: bool) -> (PathBuf, Option<&OsStr>) {
    let (transfer, name) = match commands.last() {
        Some(Command::EnqueueTransferAs(request)) => {
            (&request.transfer, Some(request.name.as_os_str()))
        }
        Some(command) => (command, None),
        None => panic!("nothing started"),
    };
    match transfer {
        Command::EnqueueSelectedCopy(request) if !moving => (request.destination.clone(), name),
        Command::EnqueueSelectedMove(request) if moving => (request.destination.clone(), name),
        _ => panic!("not the dialog's transfer"),
    }
}

/// Several items (or a folder) going to a folder that does not exist: the dialog asks,
/// OK again makes the folder with any missing parents and starts the transfer into it.
/// Something in the way that is not a folder is refused.
#[test]
fn several_items_ask_before_their_missing_destination_folder_is_made() {
    for moving in [false, true] {
        let (mut p, root) = loaded();
        select_row(&mut p, PaneId::Left, 1, true);
        select_row(&mut p, PaneId::Left, 2, true);
        let token = open(&mut p, moving);
        assert!(!p.copies.draft.as_ref().unwrap().single_file());
        let typed = root.join("new").join("deeper");
        let commands = RefCell::new(Vec::new());
        let record = |command| {
            commands.borrow_mut().push(command);
            true
        };
        p.confirm_copy_dialog(&token, &typed.to_string_lossy(), &record);
        let check = destination_check(&commands.borrow());
        assert_eq!(
            (check.path.as_path(), check.create),
            (typed.as_path(), false)
        );
        answer_destination_check(
            &mut p,
            &check,
            failed(&typed, io::ErrorKind::NotFound),
            &record,
        );
        assert_eq!(commands.borrow().len(), 1, "asking starts nothing");
        let verb = if moving { "Move" } else { "Copy" };
        assert!(error(&p).contains("does not exist"), "{}", error(&p));
        assert!(error(&p).contains(&format!("Choose {verb} again")));
        // OK again answers yes: the folder is made first, while the dialog says so.
        p.confirm_copy_dialog(&token, &typed.to_string_lossy(), &record);
        let create = destination_check(&commands.borrow());
        assert_eq!(
            (create.path.as_path(), create.create),
            (typed.as_path(), true)
        );
        assert!(error(&p).starts_with("Creating the folder"));
        // OK while the folder is made asks nothing more.
        p.confirm_copy_dialog(&token, &typed.to_string_lossy(), &record);
        assert_eq!(commands.borrow().len(), 2);
        answer_destination_check(&mut p, &create, Ok(true), &record);
        assert_eq!(started(&commands.borrow(), moving), (typed.clone(), None));
        assert!(p.copies.draft.is_none());

        // A file, or a path through a file, is never made into a folder.
        for result in [Ok(false), failed(&typed, io::ErrorKind::NotADirectory)] {
            let (mut p, root) = loaded();
            select_row(&mut p, PaneId::Left, 1, true);
            select_row(&mut p, PaneId::Left, 2, true);
            let token = open(&mut p, moving);
            let typed = root.join("first.txt");
            commands.borrow_mut().clear();
            p.confirm_copy_dialog(&token, &typed.to_string_lossy(), &record);
            let check = destination_check(&commands.borrow());
            answer_destination_check(&mut p, &check, result, &record);
            assert_eq!(commands.borrow().len(), 1);
            assert_eq!(error(&p), DESTINATION_FOLDER_REQUIRED);
            assert!(p.copies.create_question.is_none());
        }
    }
}

/// One file may go to a path that is not a folder: its folder takes the file under the
/// path's last part, whether nothing is there or a file the job then asks to replace.
#[test]
fn one_file_takes_the_name_of_a_typed_path_that_is_not_a_folder() {
    for moving in [false, true] {
        for result in [Ok(false), Err(io::ErrorKind::NotFound)] {
            let (mut p, root) = loaded();
            let token = open(&mut p, moving);
            assert!(p.copies.draft.as_ref().unwrap().single_file());
            let typed = root.join("renamed 文档.txt");
            let commands = RefCell::new(Vec::new());
            let record = |command| {
                commands.borrow_mut().push(command);
                true
            };
            p.confirm_copy_dialog(&token, &typed.to_string_lossy(), &record);
            let check = destination_check(&commands.borrow());
            assert_eq!(check.path, typed);
            let result = result.or_else(|kind| failed(&typed, kind));
            answer_destination_check(&mut p, &check, result, &record);
            // Then whether its folder is one.
            let parent = destination_check(&commands.borrow());
            assert_eq!(
                (parent.path.as_path(), parent.create),
                (root.as_path(), false)
            );
            assert!(error(&p).is_empty());
            answer_destination_check(&mut p, &parent, Ok(true), &record);
            assert_eq!(
                started(&commands.borrow(), moving),
                (root.clone(), Some(OsStr::new("renamed 文档.txt")))
            );
            assert!(p.copies.draft.is_none());
        }
    }
}

/// A new name in a folder that does not exist: the dialog asks to make the folder, and
/// the file then takes the name there. A failed creation says why and makes nothing
/// else; the next OK checks again from the start.
#[test]
fn one_file_named_in_a_missing_folder_asks_to_make_the_folder() {
    let (mut p, root) = loaded();
    let token = open(&mut p, false);
    let folder = root.join("new");
    let typed = folder.join("renamed.txt");
    let commands = RefCell::new(Vec::new());
    let record = |command| {
        commands.borrow_mut().push(command);
        true
    };
    p.confirm_copy_dialog(&token, &typed.to_string_lossy(), &record);
    let check = destination_check(&commands.borrow());
    answer_destination_check(
        &mut p,
        &check,
        failed(&typed, io::ErrorKind::NotFound),
        &record,
    );
    let parent = destination_check(&commands.borrow());
    assert_eq!(parent.path, folder);
    answer_destination_check(
        &mut p,
        &parent,
        failed(&folder, io::ErrorKind::NotFound),
        &record,
    );
    assert!(error(&p).contains("new"), "the question names the folder");
    assert!(error(&p).contains("Choose Copy again"));
    p.confirm_copy_dialog(&token, &typed.to_string_lossy(), &record);
    let create = destination_check(&commands.borrow());
    assert_eq!(
        (create.path.as_path(), create.create),
        (folder.as_path(), true)
    );
    let denied = failed(&folder, io::ErrorKind::PermissionDenied);
    answer_destination_check(&mut p, &create, denied, &record);
    assert!(error(&p).contains("could not be created"), "{}", error(&p));
    assert!(p.copies.create_question.is_none());
    assert_eq!(commands.borrow().len(), 3, "nothing started");
    // OK again checks again, and asks again.
    p.confirm_copy_dialog(&token, &typed.to_string_lossy(), &record);
    let again = destination_check(&commands.borrow());
    assert_eq!(
        (again.path.as_path(), again.create),
        (typed.as_path(), false)
    );
    answer_destination_check(
        &mut p,
        &again,
        failed(&typed, io::ErrorKind::NotFound),
        &record,
    );
    let parent = destination_check(&commands.borrow());
    answer_destination_check(
        &mut p,
        &parent,
        failed(&folder, io::ErrorKind::NotFound),
        &record,
    );
    p.confirm_copy_dialog(&token, &typed.to_string_lossy(), &record);
    let create = destination_check(&commands.borrow());
    assert!(create.create);
    answer_destination_check(&mut p, &create, Ok(true), &record);
    assert_eq!(
        started(&commands.borrow(), false),
        (folder, Some(OsStr::new("renamed.txt")))
    );
}

/// A separator at the end means a folder, also for one file; a folder is never renamed.
#[test]
fn a_trailing_separator_or_a_folder_never_takes_a_new_name() {
    let (mut p, root) = loaded();
    let token = open(&mut p, false);
    let typed = root.join("new");
    let edited = format!("{}{}", typed.display(), std::path::MAIN_SEPARATOR);
    let commands = RefCell::new(Vec::new());
    let record = |command| {
        commands.borrow_mut().push(command);
        true
    };
    p.confirm_copy_dialog(&token, &edited, &record);
    let check = destination_check(&commands.borrow());
    answer_destination_check(
        &mut p,
        &check,
        failed(&check.path, io::ErrorKind::NotFound),
        &record,
    );
    assert_eq!(commands.borrow().len(), 1, "no check of its folder");
    assert!(p.copies.create_question.is_some(), "{}", error(&p));

    // A focused folder is not one file.
    let root = std::env::temp_dir().join("F5 folder");
    let mut p = Presenter::new(root.clone(), root.join("target"));
    let navigation = begin(&mut p, PaneId::Left, root.to_str().unwrap());
    let entries = vec![Entry::new(
        EntryId(1),
        root.join("folder"),
        EntryKind::Directory,
    )];
    finish(&mut p, PaneId::Left, navigation, entries);
    p.focus_display_row(PaneId::Left, 1);
    let token = open(&mut p, false);
    assert!(!p.copies.draft.as_ref().unwrap().single_file());
    commands.borrow_mut().clear();
    let typed = root.join("renamed");
    p.confirm_copy_dialog(&token, &typed.to_string_lossy(), &record);
    let check = destination_check(&commands.borrow());
    answer_destination_check(&mut p, &check, Ok(false), &record);
    assert_eq!(error(&p), DESTINATION_FOLDER_REQUIRED);
}

/// The question is for the destination it names: OK on another destination, or
/// choosing one with Browse, withdraws it, and a later OK checks from the start.
#[test]
fn a_changed_destination_withdraws_the_create_question() {
    let (mut p, root) = loaded();
    select_row(&mut p, PaneId::Left, 1, true);
    select_row(&mut p, PaneId::Left, 2, true);
    let token = open(&mut p, false);
    let commands = RefCell::new(Vec::new());
    let record = |command| {
        commands.borrow_mut().push(command);
        true
    };
    let ask = |p: &mut Presenter, typed: &Path| {
        p.confirm_copy_dialog(&token, &typed.to_string_lossy(), &record);
        let check = destination_check(&commands.borrow());
        answer_destination_check(p, &check, failed(typed, io::ErrorKind::NotFound), &record);
        assert!(p.copies.create_question.is_some());
    };
    let first = root.join("first new");
    ask(&mut p, &first);
    let second = root.join("second new");
    p.confirm_copy_dialog(&token, &second.to_string_lossy(), &record);
    let check = destination_check(&commands.borrow());
    assert_eq!(
        (check.path.as_path(), check.create),
        (second.as_path(), false)
    );
    assert!(p.copies.create_question.is_none());

    ask(&mut p, &second);
    p.browse_copy_destination(
        &token,
        &second.to_string_lossy(),
        PathPickerOwner::None,
        &record,
    );
    assert!(p.copies.create_question.is_none());
    assert!(error(&p).is_empty(), "the question is gone from the dialog");
}
