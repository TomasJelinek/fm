use super::*;
use crate::{
    helper::Session,
    native::{encode_path, open_directory},
    protocol::{FailureKind, Request},
};
use std::{
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

fn opened(path: &Path) -> Directory {
    open_directory(path).unwrap()
}

/// Rename gives the item the new name in the same folder, a link itself and not its
/// target, and never replaces an existing name or takes a name that is no plain name.
#[test]
fn rename_renames_the_named_item_only_and_never_replaces() {
    let root = tempfile::tempdir().unwrap();
    let folder = opened(root.path());
    fs::write(root.path().join("a"), b"a").unwrap();
    fs::write(root.path().join("taken"), b"kept").unwrap();
    fs::create_dir(root.path().join("target")).unwrap();
    symlink("target", root.path().join("link")).unwrap();

    rename_in(&folder, b"a", b"b").unwrap();
    assert_eq!(fs::read(root.path().join("b")).unwrap(), b"a");
    assert!(!root.path().join("a").exists());

    let error = rename_in(&folder, b"b", b"taken").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    assert_eq!(fs::read(root.path().join("taken")).unwrap(), b"kept");
    assert!(root.path().join("b").exists());

    rename_in(&folder, b"link", b"link2").unwrap();
    assert!(
        fs::symlink_metadata(root.path().join("link2"))
            .unwrap()
            .is_symlink()
    );
    assert!(root.path().join("target").is_dir());

    for (from, to) in [
        (&b"b"[..], &b""[..]),
        (b"b", b"."),
        (b"b", b".."),
        (b"b", b"x/y"),
        (b"..", b"c"),
        (b"b", b"x\0y"),
    ] {
        let error = rename_in(&folder, from, to).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{from:?} {to:?}");
    }
    assert!(root.path().join("b").exists());
}

/// Delete removes a file, a link without its target, and a folder with everything in it,
/// links inside it included, without touching what those links point to.
#[test]
fn delete_removes_a_tree_without_following_links() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("precious"), b"keep").unwrap();
    let folder = opened(root.path());

    fs::write(root.path().join("file"), b"x").unwrap();
    delete_in(&folder, b"file", &Cancellation::default()).unwrap();
    assert!(!root.path().join("file").exists());

    symlink(outside.path(), root.path().join("link")).unwrap();
    delete_in(&folder, b"link", &Cancellation::default()).unwrap();
    assert!(fs::symlink_metadata(root.path().join("link")).is_err());
    assert!(outside.path().join("precious").exists());

    let tree = root.path().join("tree");
    fs::create_dir_all(tree.join("a/b/c")).unwrap();
    fs::write(tree.join("a/b/c/deep"), b"d").unwrap();
    fs::write(tree.join("a/file"), b"f").unwrap();
    symlink(outside.path(), tree.join("a/b/to-outside")).unwrap();
    symlink("missing", tree.join("dangling")).unwrap();
    fs::create_dir(tree.join("empty")).unwrap();
    delete_in(&folder, b"tree", &Cancellation::default()).unwrap();
    assert!(!tree.exists());
    assert_eq!(fs::read(outside.path().join("precious")).unwrap(), b"keep");

    let error = delete_in(&folder, b"missing", &Cancellation::default()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    for name in [&b""[..], b".", b"..", b"a/b"] {
        let error = delete_in(&folder, name, &Cancellation::default()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{name:?}");
    }
}

/// A cancelled delete stops before it removes anything more; a denial inside a folder
/// stops the delete and keeps what it had not removed.
#[test]
fn a_cancelled_or_denied_delete_keeps_what_it_did_not_remove() {
    let root = tempfile::tempdir().unwrap();
    let folder = opened(root.path());
    fs::create_dir_all(root.path().join("tree/inner")).unwrap();
    fs::write(root.path().join("tree/inner/file"), b"x").unwrap();
    let cancel = Cancellation::default();
    cancel.cancel();
    let error = delete_in(&folder, b"tree", &cancel).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!(root.path().join("tree/inner/file").exists());

    // Root ignores folder modes, so this part checks only an ordinary user's run.
    // SAFETY: a process identity query without arguments or side effects.
    if unsafe { libc::geteuid() } != 0 {
        let inner = root.path().join("tree/inner");
        fs::set_permissions(&inner, fs::Permissions::from_mode(0o500)).unwrap();
        let error = delete_in(&folder, b"tree", &Cancellation::default()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
        assert!(inner.join("file").exists());
        fs::set_permissions(&inner, fs::Permissions::from_mode(0o700)).unwrap();
    }
}

/// Folders nested deeper than the delete enters are kept, with the folders above them.
#[test]
fn a_delete_stops_at_its_depth_bound() {
    let root = tempfile::tempdir().unwrap();
    let folder = opened(root.path());
    let mut deepest = root.path().join("tree");
    for _ in 0..MAX_DEPTH + 1 {
        deepest.push("d");
    }
    fs::create_dir_all(&deepest).unwrap();
    let error = delete_in(&folder, b"tree", &Cancellation::default()).unwrap_err();
    assert!(error.to_string().contains("nested more than"), "{error}");
    assert!(deepest.exists());
}

/// A change session serves only changes, only inside its folder, and refuses listings;
/// a listing session refuses changes; neither may change its kind.
#[test]
fn sessions_serve_only_their_own_kind_of_request_inside_their_folder() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("inner")).unwrap();
    fs::write(root.path().join("inner/file"), b"x").unwrap();
    fs::write(outside.path().join("other"), b"o").unwrap();
    symlink(outside.path(), root.path().join("escape")).unwrap();
    let cancel = Cancellation::default();
    let path = |path: &Path| encode_path(path);

    let mut changes = Session::default();
    let begun = changes.serve(Request::Change(path(root.path())), &cancel);
    assert!(begun.session && begun.result.unwrap().is_empty());
    let reply = changes.serve(
        Request::Rename {
            folder: path(&root.path().join("inner")),
            from: b"file".to_vec(),
            to: b"renamed".to_vec(),
        },
        &cancel,
    );
    assert!(reply.session);
    reply.result.unwrap();
    assert!(root.path().join("inner/renamed").exists());
    // Outside by name, and outside through a link inside the folder.
    for folder in [outside.path().to_owned(), root.path().join("escape")] {
        let reply = changes.serve(
            Request::Delete {
                folder: path(&folder),
                name: b"other".to_vec(),
            },
            &cancel,
        );
        assert!(reply.session);
        assert_eq!(reply.result.unwrap_err().kind, FailureKind::Outside);
    }
    assert!(outside.path().join("other").exists());
    let reply = changes.serve(Request::List(path(root.path())), &cancel);
    assert_eq!(reply.result.unwrap_err().kind, FailureKind::Other);
    let reply = changes.serve(Request::Change(path(outside.path())), &cancel);
    assert_eq!(reply.result.unwrap_err().kind, FailureKind::Other);
    let reply = changes.serve(
        Request::Delete {
            folder: path(root.path()),
            name: b"inner".to_vec(),
        },
        &cancel,
    );
    reply.result.unwrap();
    assert!(!root.path().join("inner").exists());

    let mut listing = Session::default();
    assert!(
        listing
            .serve(Request::List(path(root.path())), &cancel)
            .session
    );
    for request in [
        Request::Change(path(root.path())),
        Request::Delete {
            folder: path(root.path()),
            name: b"escape".to_vec(),
        },
    ] {
        let reply = listing.serve(request, &cancel);
        assert!(reply.session);
        assert_eq!(reply.result.unwrap_err().kind, FailureKind::Other);
    }
    assert!(fs::symlink_metadata(root.path().join("escape")).is_ok());

    // Changes before a session began are refused, and a relative folder cannot begin one.
    let mut fresh = Session::default();
    let reply = fresh.serve(
        Request::Rename {
            folder: path(root.path()),
            from: b"escape".to_vec(),
            to: b"x".to_vec(),
        },
        &cancel,
    );
    assert!(!reply.session);
    assert!(reply.result.is_err());
    let reply = fresh.serve(Request::Change(b"relative".to_vec()), &cancel);
    assert!(!reply.session && reply.result.is_err());
}
