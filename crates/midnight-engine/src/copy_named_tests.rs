//! One item copied or moved under a name of its own (`Command::EnqueueTransferAs`), as
//! the Copy/Move dialog asks for a destination such as `D:\out\report-2.txt`.
use super::*;

/// `sources` copied (or moved) to `destination`, the one item taking `name` there.
fn named(id: u64, sources: &[PathBuf], destination: &Path, name: &str, moving: bool) -> CopyInput {
    let request = request(id, sources, destination);
    let transfer = if moving {
        Command::EnqueueMove(request)
    } else {
        Command::EnqueueCopy(request)
    };
    let command = Command::EnqueueTransferAs(Box::new(midnight_core::TransferAsRequest {
        name: name.into(),
        transfer,
    }));
    assert_eq!(input::copy_command_id(&command), Some(OperationId(id)));
    match CopyInput::from_command(command) {
        Ok(input) => input,
        Err(_) => panic!("a named transfer is a Copy-family command"),
    }
}

/// The file takes the new name; a file of the item's own name there stays as it was. A
/// Move removes the source. A file already of the new name is the job's question.
#[tokio::test]
async fn one_file_is_copied_and_moved_under_a_new_name() {
    for moving in [false, true] {
        let (_temp, folder) = moves::protected_fixture();
        let source = folder.join("report.txt");
        fs::write(&source, b"report").unwrap();
        let target = folder.join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("report.txt"), b"keep").unwrap();
        let mut h = Harness::native();
        h.controller
            .enqueue_input(named(
                1,
                std::slice::from_ref(&source),
                &target,
                "report-2.txt",
                moving,
            ))
            .await;
        let done = h.terminal(1).await;
        assert_eq!(done.state, CopyOperationState::Completed, "{done:?}");
        assert_eq!(done.completed_roots, 1);
        assert_eq!(fs::read(target.join("report-2.txt")).unwrap(), b"report");
        assert_eq!(fs::read(target.join("report.txt")).unwrap(), b"keep");
        assert_eq!(source.exists(), !moving, "moving {moving}");

        // The new name is taken: the job asks before replacing it.
        fs::write(&source, b"second").unwrap();
        h.controller
            .enqueue_input(named(
                2,
                std::slice::from_ref(&source),
                &target,
                "report-2.txt",
                moving,
            ))
            .await;
        let conflict = h.conflict(2).await;
        assert_eq!(conflict.target.path, target.join("report-2.txt"));
        h.controller
            .decide(CopyDecision {
                id: conflict.id,
                version: conflict.version,
                choice: CopyChoice::ReplaceRecoverable { all: false },
            })
            .await;
        let done = h.terminal(2).await;
        assert_eq!(done.state, CopyOperationState::Completed, "{done:?}");
        assert_eq!(fs::read(target.join("report-2.txt")).unwrap(), b"second");
        h.close().await;
    }
}

/// Only one item that is not a folder takes a new name, and only a plain name: several
/// items, a folder or a name with a folder in it fail the job, which makes nothing.
#[tokio::test]
async fn a_new_name_is_refused_for_several_items_a_folder_or_a_path() {
    let temp = fixture();
    let first = temp.path().join("first.txt");
    let second = temp.path().join("second.txt");
    let folder = temp.path().join("folder");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second").unwrap();
    fs::create_dir(&folder).unwrap();
    let target = temp.path().join("target");
    fs::create_dir(&target).unwrap();
    let mut h = Harness::native();
    let cases: [(&[PathBuf], &str); 5] = [
        (&[first.clone(), second.clone()], "renamed.txt"),
        (std::slice::from_ref(&folder), "renamed"),
        (std::slice::from_ref(&first), "sub/renamed.txt"),
        (std::slice::from_ref(&first), ".."),
        (std::slice::from_ref(&first), ""),
    ];
    for (id, (sources, name)) in (1..).zip(cases) {
        h.controller
            .enqueue_input(named(id, sources, &target, name, false))
            .await;
        let done = h.terminal(id).await;
        assert_eq!(done.state, CopyOperationState::Failed, "{name:?}: {done:?}");
        assert!(
            !done.message.is_empty() || !done.errors.is_empty(),
            "{name:?}"
        );
    }
    assert_eq!(
        fs::read_dir(&target).unwrap().count(),
        0,
        "nothing was made"
    );
    h.close().await;
}
