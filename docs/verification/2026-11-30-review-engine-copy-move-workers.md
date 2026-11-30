# Engine review: copy and move workers — 2026-11-30

## Scope

A time-boxed (about 45 minutes) review of the copy and move workers of
`crates/midnight-engine` that the [copy, archive and comparison review of the same
day](2026-11-30-review-engine-copy-archive-compare.md) left unread. It looked for real
defects only: correctness (conflicts, Replace, Skip, Retry and Cancel leaving partial
state, verification, recovery stages, progress totals, links, metadata, error mapping),
threading safety, data structures unsuited to their access pattern and obsolete code. It
is a partial review: what was read is listed below, and nothing beyond it is claimed.

## Coverage

Read, without a finding unless one is listed below:

- `move_worker.rs`: preparation (`prepare_*`, `admit_root`, `validate_link_source`,
  `reject_nested_roots`), the `Captures` map, `MoveWork` admission of roots, children and
  directory links, the proof phases (`advance`, `validate`, `capture`, `finalize`),
  `remove_directory`, `remove_materialized_link`, `cleanup` and its drop order,
  `PendingRemoval` and the deferred rename confirmations.
- `move_retry.rs` (Retry only of a pre-removal failure with its proof complete; Skip
  restores the source before the next file), `move_native.rs` (every native outcome
  consumes the attempt; the authority is released before a committed failure is asked
  about).
- `tree_copy.rs`: capture, `prepare_with_links`, Move preparation, archive overlap, and
  every leased wrapper (`LeasedSource`, `LeasedMoveCapture`, `LeasedDirectoryLinkCapture`,
  `LeasedFinalizer`, `LeasedConfirmation`, `LeasedCleanup`). Each forwards every method of
  its trait, so no provider behavior falls back to a trait default.
- `copy_input.rs` (admission, root bounds, de-duplication, the captured intent and
  prepared-authority checks; the link and preserve options reach every job kind through
  `copy_preparation.rs`), `file_targets.rs`, `operation_worker.rs` (preparation, the
  create jobs, terminal states, the field drop order).
- `copy_work_budget.rs`, `copy_discovery.rs`, `copy_metadata_worker.rs`,
  `copy_preserve_worker.rs`, and in `copy_streamed_roots.rs` the identity pass, `scan`,
  `take_streamed_root` and `reject_pending_ancestors`.

Not read: `copy_link_worker.rs`, `copy_failures.rs`, `copy_job_construction.rs`, the rest
of `copy_streamed_roots.rs`, and the copy helpers named in the earlier record.

## Findings

| Severity | Area | Finding | State |
| --- | --- | --- | --- |
| Medium | Tree Move, links | F6 from the folder tree with **Copy the files links point to** (`FollowLinks`) failed before anything was moved, with "Following links is available only for Copy". The dialog offers that choice for Move and makes it the default for a removable drive, a network location or a destination that cannot store links, and a Move from a panel with it works: it copies what a link points to and removes only the link. `Sources::prepare_with_links` (`tree_copy.rs`) still refused it, a check from before Move supported `FollowLinks`. | Fixed |

Seen and not changed:

- `midnight-core/src/tree_copy.rs`: the doc comment of
  `CapturedTransferSources::prepare_with_links` still says "FollowLinks is available only
  for Copy". It is outside this review's files and should be updated by its owner.
- `move_worker.rs` `capture`: a `RecoveryRequired` outcome with several retained objects
  keeps only the last as the active recovery, so the residual report at cleanup names
  that one. Whether a provider returns more than one was not checked; not changed
  without a case.

## Fix and evidence

- `tree_copy.rs`: `prepare_with_links` no longer refuses `FollowLinks` for a Move; a Move
  with any explicit link policy prepares `MoveWithDirectoryLinks` entries, as with
  `Preserve`. Test
  `copy_operations::tests::tree_copy::linux::a_tree_move_that_follows_links_copies_the_target_and_removes_only_the_link`
  (new `tree_copy_linux_tests.rs`): a tree Move of a file link and a file with
  `FollowLinks` completes, the destination holds the link target's bytes as a regular
  file, the link and the file leave the source, and what the link pointed to stays.

Run against the sources without the fix (Linux, `TMPDIR` on disk), the test failed:
state `Failed` instead of `Completed`, with the error "tree transfer: Following links is
available only for Copy." With the fix it passes, in well under a second.

## Validation

Linux, `TMPDIR` on disk, `umask 022`:

- `cargo fmt --all -- --check`: clean.
- `cargo clippy -p midnight-engine --all-targets --locked -- -D warnings`: clean.
- `cargo test -p midnight-engine --locked --no-fail-fast`: library 2,097 passed, 0
  failed, 44 ignored; integration 439 passed, 0 failed, 12 ignored.

No event or type that `midnight-ui` consumes changed, so its tests were not run.
