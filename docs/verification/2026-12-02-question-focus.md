# A job's question in front of its progress window (`files_question_focus`)

Recorded on 2 December 2026, branch `claude/question-focus` on top of 4ad7e82e. Reported:
when a Copy asks a question (a name conflict, an error to retry or skip), the question
window opens behind the copy's progress window, where it cannot be seen. The behavior
now is described in [Job questions](../developer/dialog-ergonomics.md#job-questions).

## Cause

Two parts, both in `crates/midnight-ui`:

- **Owner.** Every question window (`decision_windows.rs`) was a native dialog of the
  main window, like the progress window itself (`job_progress_windows.rs`). Windows
  keeps an owned window in front of its owner only; two windows of one owner are
  ordered by activation and creation, so the progress window could stand in front of
  the question. A progress window that opened by itself in the refresh that also
  showed its job's question only asked to activate the question before either window
  was realized, which did nothing (`DialogHost::activate` needs a realized window).
- **Activation.** A dialog was created active only while its owner had the keyboard
  (`with_active(owner.has_focus())` in the creation hook). The owner was the main
  window, so a question that a job asked while the user worked in the progress window
  (which has the keyboard after it opens over the main window) was shown inactive:
  Winit shows it with `SW_SHOWNOACTIVATE`, without the keyboard, and nothing raised it.

## Change

- A question is a dialog of its job's progress window while one is open and not
  minimized, else of the main window (`decision_windows::owner_for`,
  `jobs_windows::JobWindows`); `DialogHost::create_question` creates it.
- It is created active while any window of the application has the keyboard
  (`Activation::WithApplication`, `dialog_host::application_has_focus`); another
  application's foreground is never taken. On X11, where Winit ignores the creation
  attribute, the realized question asks for the focus once.
- A question moves to the right owner by being asked again there: onto a progress
  window that opens for its job, once that window is realized (`DialogHost::
  when_realized`), and off one that closes, before the native owner goes (it would take
  the question with it). Shutdown closes the questions before the progress windows.
- Removed: the progress window's activation of its job's question at its own opening.

No timer, sleep or repeated raise: ownership keeps the question in front, and the
creation attribute activates it once.

## Tests

| Check | Result |
| --- | --- |
| `midnight-ui` unit tests `decision_windows::owner_tests` (5; software windows: owner and activation requests) | 5 passed (Windows 11) |
| the same with the former owner (main window) and activation (owner's keyboard) | 4 of 5 failed: the question is not a dialog of the progress window (4); the 5th (a minimized progress window) holds either way |
| the same with the new owner but the former activation | 2 of 5 failed: "the progress window opened after the question does not keep the keyboard", "the question takes the keyboard wherever the user works in the application" |
| `cargo test -p midnight-ui --lib` | 1799 passed, 15 ignored (Windows 11) |

Pending (the shared desktop was held by the 0.7.2 release acceptance on 2 December):
the opt-in desktop tests `native_question_comes_to_the_front_of_its_progress_window`
(new) and `native_jobs_close_preserves_work_and_background_decision_preserves_foreground`
(now finds the question under the copy's window) on Windows, before and after the
change; the acceptance scenario `files_question_focus` on Windows and Linux; and the
question's focus and stacking on Linux X11 and Wayland (WSLg).
