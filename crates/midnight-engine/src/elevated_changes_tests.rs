use super::*;

fn error(kind: io::ErrorKind) -> FsError {
    FsError::from_io("mutate entry", Path::new("/data/item"), kind.into())
}

#[test]
fn only_denials_are_tried_with_root_permission() {
    let none = Authorization::new(None);
    assert!(!none.applies(&error(io::ErrorKind::PermissionDenied)));
    // A service whose changes are not supported (Windows) is dropped.
    struct Listing;
    impl ElevatedDirectoryService for Listing {
        fn read_directory(
            &self,
            path: &Path,
            _: &Cancellation,
            _: &mut dyn FnMut(midnight_core::Entry) -> bool,
        ) -> Result<(), FsError> {
            Err(FsError::from_io(
                "list",
                path,
                io::ErrorKind::Unsupported.into(),
            ))
        }
    }
    let listing = Authorization::new(Some(Arc::new(Listing)));
    assert!(!listing.applies(&error(io::ErrorKind::PermissionDenied)));
    let outside = FsError::outside_authorization(Path::new("/a/b"), Path::new("/a"), "");
    assert!(outside.kind == io::ErrorKind::PermissionDenied);
    let mut supported = Authorization::new(None);
    supported.service = Some(Arc::new(Listing));
    assert!(supported.applies(&error(io::ErrorKind::PermissionDenied)));
    assert!(!supported.applies(&outside));
    for kind in [
        io::ErrorKind::NotFound,
        io::ErrorKind::AlreadyExists,
        io::ErrorKind::Interrupted,
    ] {
        assert!(!supported.applies(&error(kind)), "{kind:?}");
    }
    supported.given_up = true;
    assert!(!supported.applies(&error(io::ErrorKind::PermissionDenied)));
}

#[test]
fn a_session_covers_its_folder_and_plain_names_below_it() {
    let root = Path::new("/data/root");
    assert!(within(root, root));
    assert!(within(root, Path::new("/data/root/a/b")));
    for outside in ["/data", "/data/rooted", "/data/root/../x", "/other/root"] {
        assert!(!within(root, Path::new(outside)), "{outside}");
    }
}
