//! What a typed Copy/Move destination means. An existing folder takes the items. For one
//! file, a path that is not a folder names the file's copy: its folder takes the file
//! under the path's last part (`D:\out\report-2.txt`), and a path that ends with a
//! separator is a folder. A folder that does not exist is created once the user agreed:
//! the dialog asks, and OK on the same destination answers yes. The backend answers each
//! step (`Command::CheckTransferDestination`); the dialog stays open until the transfer
//! starts.
use super::*;
use std::ffi::OsString;

/// What one destination check reads, or creates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CheckStep {
    /// Whether the typed destination is a folder. `named`: it may instead name the one
    /// file of the draft (one file, and no separator at the end).
    Typed { named: bool },
    /// Whether the typed path's folder exists, to take the file as `name`.
    Parent { name: OsString },
    /// Create the folder the user agreed to; the file then takes `name`, if any.
    Create { name: Option<OsString> },
}

/// The choices of the OK that a check resumes.
#[derive(Clone, Copy, Debug)]
pub(super) struct Choices {
    pub(super) metadata: TransferMetadataPolicy,
    pub(super) start_policy: TransferStartPolicy,
    pub(super) links: Option<CopyLinkPolicy>,
}

/// The dialog asked whether to create `folder`; OK on `typed` again answers yes.
pub(crate) struct CreateQuestion {
    token: String,
    typed: PathBuf,
    folder: PathBuf,
    name: Option<OsString>,
}

/// The question the dialog asks before creating `folder`.
pub(crate) fn create_question_text(folder: &Path, intent: TransferIntent) -> String {
    let verb = match intent {
        TransferIntent::Copy => "Copy",
        TransferIntent::Move => "Move",
    };
    format!(
        "The folder {} does not exist. Choose {verb} again to create it, or change the \
         destination.",
        quoted(folder)
    )
}

/// What the dialog says while the backend creates `folder`, which waits until no
/// transfer or file operation runs.
pub(super) fn creating_text(folder: &Path) -> String {
    format!(
        "Creating the folder {}\u{2026} It is made once no other transfer or file \
         operation runs.",
        quoted(folder)
    )
}

/// A path in a sentence, as the dialog quotes names.
fn quoted(path: &Path) -> String {
    format!(
        "\u{201c}{}\u{201d}",
        crate::isolated_name(&crate::shown_text(&path.to_string_lossy()))
    )
}

/// Whether `typed` may name the one file of a draft instead of a folder: it has a folder
/// and a last part that is a name (not `..`), and the user did not end it with a
/// separator.
pub(super) fn may_name_a_file(edited: &str, typed: &Path) -> bool {
    !edited.ends_with(std::path::is_separator)
        && typed.file_name().is_some()
        && typed
            .parent()
            .is_some_and(|parent| !parent.as_os_str().is_empty())
}

impl CopyDraft {
    /// Whether the draft holds one file (not a folder or a folder link), which the
    /// destination may name. Pasted paths, whose kinds only the job learns, never do.
    pub(crate) fn single_file(&self) -> bool {
        match &self.input {
            CopyDraftInput::Native(files) => {
                if files.selection.is_empty() {
                    files.fallback.as_ref().is_some_and(|path| {
                        files
                            .view
                            .by_path
                            .get(path)
                            .is_some_and(|id| !files.view.is_directory(*id))
                    })
                } else {
                    files.selection.len() == 1 && files.selection.folder_count() == 0
                }
            }
            CopyDraftInput::Archive(request) => {
                let id = match request.selected.len() {
                    0 => request.fallback,
                    1 => request.selected.iter().next().copied(),
                    _ => None,
                };
                id.is_some_and(|id| {
                    request.entries.iter().any(|entry| {
                        entry.id == id
                            && !matches!(
                                entry.kind,
                                EntryKind::Directory | EntryKind::DirectoryLink
                            )
                    })
                })
            }
            // A tree capture states metadata for native regular files only.
            CopyDraftInput::Tree { capture, .. } => {
                capture.root_count == 1 && capture.metadata_available
            }
            CopyDraftInput::Clipboard(_) => false,
        }
    }
}

impl Presenter {
    /// OK on the destination the dialog asked about creating answers yes: the folder is
    /// created, then the transfer starts. True when it did; OK on another destination
    /// withdraws the question.
    pub(super) fn answer_create_question(
        &mut self,
        token: &str,
        typed: &Path,
        choices: Choices,
        send: &dyn Fn(Command) -> bool,
    ) -> bool {
        let Some(question) = self.copies.create_question.take() else {
            return false;
        };
        if question.token != token || question.typed != typed {
            return false;
        }
        self.check_copy_destination(
            token,
            question.typed,
            question.folder,
            CheckStep::Create {
                name: question.name,
            },
            choices,
            send,
        );
        true
    }

    /// The backend's answer for the destination the dialog is checking. A folder lets
    /// the transfer start; for one file, a path that is not a folder names the file in
    /// its own folder; a missing folder is offered for creation; anything else keeps
    /// the dialog open with its own text. When the backend cannot tell (no permission to
    /// look, an unsupported provider), the transfer starts and reports what stops it.
    pub(crate) fn transfer_destination_checked(
        &mut self,
        checked: DestinationCheckResult,
        send: &dyn Fn(Command) -> bool,
    ) {
        let Some(check) = self
            .copies
            .destination_check
            .take_if(|check| check.request == checked.request && check.path == checked.path)
        else {
            return;
        };
        if !self
            .copies
            .draft
            .as_ref()
            .is_some_and(|draft| draft.token == check.token && !draft.retire_requested)
        {
            return;
        }
        let missing = |result: &Result<bool, FsError>| matches!(result, Err(error) if error.kind == std::io::ErrorKind::NotFound);
        let not_a_folder = |result: &Result<bool, FsError>| {
            matches!(result, Ok(false))
                || matches!(result, Err(error) if error.kind == std::io::ErrorKind::NotADirectory)
        };
        let DestinationCheck {
            token,
            typed,
            path,
            step,
            choices,
            ..
        } = check;
        match step {
            CheckStep::Typed { named }
                if named && (matches!(checked.result, Ok(false)) || missing(&checked.result)) =>
            {
                // One file under the typed name, in the typed path's folder; a file of
                // that name already there is the job's question to replace.
                let (Some(parent), Some(name)) = (typed.parent(), typed.file_name()) else {
                    return self.refuse_destination(DESTINATION_FOLDER_REQUIRED.into());
                };
                let (parent, name) = (parent.to_owned(), name.to_owned());
                self.check_copy_destination(
                    &token,
                    typed.clone(),
                    parent,
                    CheckStep::Parent { name },
                    choices,
                    send,
                );
            }
            CheckStep::Typed { .. } if missing(&checked.result) => {
                self.ask_to_create(token, typed, path, None);
            }
            CheckStep::Parent { name } if missing(&checked.result) => {
                self.ask_to_create(token, typed, path, Some(name));
            }
            CheckStep::Typed { .. } | CheckStep::Parent { .. } if not_a_folder(&checked.result) => {
                self.refuse_destination(DESTINATION_FOLDER_REQUIRED.into());
            }
            CheckStep::Create { .. } if checked.result.is_err() => {
                let reason = checked
                    .result
                    .as_ref()
                    .err()
                    .map(crate::error_presentation::describe)
                    .unwrap_or_default();
                self.refuse_destination(format!(
                    "The folder {} could not be created. {reason}",
                    quoted(&path)
                ));
            }
            CheckStep::Create { .. } if not_a_folder(&checked.result) => {
                self.refuse_destination(DESTINATION_FOLDER_REQUIRED.into());
            }
            step => {
                let name = match step {
                    CheckStep::Typed { .. } => None,
                    CheckStep::Parent { name } => Some(name),
                    CheckStep::Create { name } => name,
                };
                self.start_checked_transfer(&token, path, name, checked.links, choices, send);
            }
        }
    }

    /// The checked folder takes the transfer, unless the Move or link handling stops it
    /// there first.
    fn start_checked_transfer(
        &mut self,
        token: &str,
        folder: PathBuf,
        name: Option<OsString>,
        facts: Option<TransferLinkFacts>,
        choices: Choices,
        send: &dyn Fn(Command) -> bool,
    ) {
        if !self.owned_command_scope_available() {
            self.copy_dialog_reclaim_busy(token);
        } else if let Some(message) = self.copy_move_refusal(&folder, facts.as_ref()) {
            self.refuse_destination(message);
        } else if let Some(message) = self.copy_links_hold(&folder, choices.links, facts) {
            // The typed folder's link handling is shown, or explained, before starting.
            self.refuse_destination(message);
        } else {
            self.submit_copy_draft(folder, name, choices, send);
        }
    }

    /// The dialog stays open and says `message`.
    fn refuse_destination(&mut self, message: String) {
        if let Some(draft) = self.copies.draft.as_mut() {
            draft.error = message;
        }
    }

    /// Ask whether to create `folder`; OK on the same destination answers yes.
    fn ask_to_create(
        &mut self,
        token: String,
        typed: PathBuf,
        folder: PathBuf,
        name: Option<OsString>,
    ) {
        let Some(draft) = self.copies.draft.as_mut() else {
            return;
        };
        draft.error = create_question_text(&folder, draft.intent);
        self.copies.create_question = Some(CreateQuestion {
            token,
            typed,
            folder,
            name,
        });
    }
}
