//! Bounded native traversal; no UI or host filesystem calls live in this worker.
#[path = "find_content.rs"]
mod content;
#[path = "find_duplicates.rs"]
mod duplicates;
use content::ContentMatch;
use midnight_core::*;
#[path = "find_archive_search.rs"]
pub(crate) mod archive;
#[path = "find_predicate.rs"]
mod predicate;
pub(crate) use archive::ArchiveSearch;
use std::{
    io,
    mem::size_of,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

/// Progress samples and partial result batches are published at most this often.
pub(crate) const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Default)]
pub(crate) struct CurrentDirectory(Arc<Mutex<Option<Arc<std::path::PathBuf>>>>);
impl CurrentDirectory {
    pub(crate) fn get(&self) -> Option<Arc<std::path::PathBuf>> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
    fn set(&self, path: &Path) -> bool {
        // Status resource bound, never path truncation or a replacement identity.
        if path.as_os_str().as_encoded_bytes().len() > 1024 * 1024 {
            return false;
        }
        let mut current = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if current.as_deref().is_none_or(|old| old != path) {
            *current = Some(Arc::new(path.to_owned()));
        }
        true
    }
}

/// Searches the native `service`. `locale` formats the modification time of each
/// published result: never of an examined node that does not match, nor of a
/// duplicate candidate that joins no group or whose group the result limit omits.
/// A group is formatted before its strings are charged, so the one group that the
/// retained-bytes budget refuses (which ends the search) is formatted unpublished.
#[allow(
    dead_code,
    reason = "test seam: the integration tests compile this worker standalone"
)]
pub(crate) fn search_with_location(
    service: &dyn FindService,
    locale: Option<&dyn LocaleService>,
    request: &FindRequest,
    cancel: &Cancellation,
    emit: &mut dyn FnMut(FindUpdate) -> bool,
    location: &CurrentDirectory,
    accepted_at: SystemTime,
) -> FindSummary {
    search_with_progress_interval(
        service,
        locale,
        request,
        cancel,
        emit,
        location,
        accepted_at,
        PROGRESS_INTERVAL,
    )
}

/// `search_with_location` publishing progress and partial batches at most
/// once per `progress_interval` (tests drive the cadence without real waits).
#[allow(
    clippy::too_many_arguments,
    dead_code,
    reason = "the test seam plus its cadence; the integration tests compile this worker standalone"
)]
pub(crate) fn search_with_progress_interval(
    service: &dyn FindService,
    locale: Option<&dyn LocaleService>,
    request: &FindRequest,
    cancel: &Cancellation,
    emit: &mut dyn FnMut(FindUpdate) -> bool,
    location: &CurrentDirectory,
    accepted_at: SystemTime,
    progress_interval: Duration,
) -> FindSummary {
    search(
        service,
        None,
        locale,
        request,
        cancel,
        emit,
        location,
        accepted_at,
        progress_interval,
    )
}

/// `search_with_location` that also searches inside the archives it finds when the
/// request asks for it and `archives` can open them.
#[allow(
    clippy::too_many_arguments,
    dead_code,
    reason = "the production seam with its archive provider; test copies of this worker may not call it"
)]
pub(crate) fn search_with_archives(
    service: &dyn FindService,
    archives: Option<&dyn ArchiveSearch>,
    locale: Option<&dyn LocaleService>,
    request: &FindRequest,
    cancel: &Cancellation,
    emit: &mut dyn FnMut(FindUpdate) -> bool,
    location: &CurrentDirectory,
    accepted_at: SystemTime,
) -> FindSummary {
    search(
        service,
        archives,
        locale,
        request,
        cancel,
        emit,
        location,
        accepted_at,
        PROGRESS_INTERVAL,
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "the shared body of the seams above"
)]
fn search(
    service: &dyn FindService,
    archives: Option<&dyn ArchiveSearch>,
    locale: Option<&dyn LocaleService>,
    request: &FindRequest,
    cancel: &Cancellation,
    emit: &mut dyn FnMut(FindUpdate) -> bool,
    location: &CurrentDirectory,
    accepted_at: SystemTime,
    progress_interval: Duration,
) -> FindSummary {
    let mut work = Work {
        request,
        cancel,
        emit,
        locale,
        progress: FindProgress::default(),
        budgets: Vec::new(),
        diagnostics: Vec::new(),
        issues_reported: 0,
        retained: 0,
        batch: Vec::new(),
        cancelled: false,
        failed: false,
        last_progress: Instant::now(),
        progress_interval,
        archives_reported: false,
    };
    if cancel.is_cancelled() {
        work.cancelled = true;
        return work.finish();
    }
    if let Err(error) = request.validate() {
        work.failed = true;
        work.error(find_error(
            Path::new(""),
            io::ErrorKind::InvalidInput,
            error,
        ));
        return work.finish();
    }
    let filter = match predicate::Predicate::new(request) {
        Ok(filter) => filter,
        Err(error) => {
            work.failed = true;
            work.error(find_error(
                Path::new(""),
                io::ErrorKind::InvalidInput,
                &error,
            ));
            return work.finish();
        }
    };
    let mut content = match request
        .content
        .as_ref()
        .map(content::PreparedContent::new)
        .transpose()
    {
        Ok(content) => content,
        Err(message) => {
            work.failed = true;
            work.error(find_error(
                Path::new(""),
                io::ErrorKind::InvalidInput,
                &message,
            ));
            return work.finish();
        }
    };
    if !(work.emit)(FindUpdate::Started) {
        work.cancelled = true;
        return work.finish();
    }
    let mut candidates = duplicates::Candidates::default();
    let searched = searched_roots(&request.roots);
    let admits = |entry: &FindEntry| {
        filter.matches(entry)
            && request.modified_within.is_none_or(|maximum| {
                entry.metadata.modified.is_some_and(|modified| {
                    accepted_at
                        .duration_since(modified)
                        .is_ok_and(|age| age <= maximum)
                })
            })
    };
    'roots: for (root, searched) in request.roots.iter().zip(searched) {
        if work.stopped() {
            break;
        }
        if !location.set(root) {
            work.budget(FindBudget::RetainedBytes);
            break;
        }
        let source = match service.open_find_source(root, cancel) {
            Ok(source) if source.entry().kind == EntryKind::Directory => source,
            Ok(_) => {
                work.error(find_error(
                    root,
                    io::ErrorKind::InvalidInput,
                    "Find starting locations must be ordinary directories.",
                ));
                continue;
            }
            Err(error) => {
                work.error(error);
                continue;
            }
        };
        // A root inside another is still checked (a missing one is reported) but walked
        // only as part of the other.
        if !searched {
            continue;
        }
        let root_cost = entry_cost(source.entry());
        if !work.reserve(root_cost) {
            break;
        }
        let mut stack = vec![(source, root_cost)];
        work.progress.directories = work.progress.directories.saturating_add(1);
        while !stack.is_empty() {
            if work.stopped() {
                break 'roots;
            }
            let next = match stack.last_mut() {
                Some((source, _)) => {
                    if !location.set(&source.entry().path) {
                        work.budget(FindBudget::RetainedBytes);
                        break 'roots;
                    }
                    source.next_child(cancel)
                }
                None => break,
            };
            let child = match next {
                Ok(Some(child)) => child,
                Ok(None) => {
                    if let Some((_, cost)) = stack.pop() {
                        work.retained -= cost;
                    }
                    continue;
                }
                Err(error) => {
                    work.error(error);
                    if let Some((_, cost)) = stack.pop() {
                        work.retained -= cost;
                    }
                    continue;
                }
            };
            if !work.visit_node() {
                break 'roots;
            }
            let mut source = match child {
                FindChild::Entry(source) => source,
                FindChild::Skipped { reason, .. } => {
                    match reason {
                        FindSkipReason::Link => {
                            work.progress.skipped_links =
                                work.progress.skipped_links.saturating_add(1)
                        }
                        FindSkipReason::Special => {
                            work.progress.skipped_special =
                                work.progress.skipped_special.saturating_add(1)
                        }
                        FindSkipReason::MountBoundary => {
                            work.progress.skipped_mounts =
                                work.progress.skipped_mounts.saturating_add(1)
                        }
                    }
                    work.progress_if_due();
                    continue;
                }
                FindChild::Failed(error) => {
                    work.error(error);
                    work.progress_if_due();
                    continue;
                }
            };
            match source.entry().kind {
                EntryKind::Directory => {
                    work.progress.directories = work.progress.directories.saturating_add(1)
                }
                EntryKind::File => work.progress.files = work.progress.files.saturating_add(1),
                _ => {
                    work.error(find_error(
                        &source.entry().path,
                        io::ErrorKind::Unsupported,
                        "Find provider returned a non-ordinary object.",
                    ));
                    continue;
                }
            }
            if source.entry().kind == EntryKind::File
                && filter.needs_opened_file(source.entry(), request.modified_within.is_some())
                && let Err(error) = source.pin(cancel)
            {
                if cancel.is_cancelled() {
                    work.cancelled = true;
                    break 'roots;
                }
                work.error(error);
                work.progress_if_due();
                continue;
            }
            let mut matches = admits(source.entry());
            if request.duplicates {
                matches &= source.entry().kind == EntryKind::File;
            }
            if let Some(content) = &mut content {
                matches &= source.entry().kind == EntryKind::File;
                if matches {
                    matches = match content.matches(
                        source.as_mut(),
                        request.limits,
                        &mut work.progress,
                        cancel,
                    ) {
                        ContentMatch::Match(matches) => matches,
                        ContentMatch::Limited(budget) => {
                            work.progress.limited_files =
                                work.progress.limited_files.saturating_add(1);
                            work.budget(budget);
                            false
                        }
                        ContentMatch::Failed(error) => {
                            work.error(error);
                            false
                        }
                        ContentMatch::Cancelled => {
                            work.cancelled = true;
                            break 'roots;
                        }
                    };
                }
            }
            if matches {
                match source.revalidate(cancel) {
                    // A file the provider described by its directory record is opened
                    // by this revalidation; its own facts must match too.
                    Ok(()) if !admits(source.entry()) => {}
                    Ok(()) => {
                        if request.duplicates {
                            // Candidates stay unformatted; a published group formats
                            // the copies it publishes.
                            if !candidates.collect(source.entry(), &mut work) {
                                break 'roots;
                            }
                            work.progress_if_due();
                            continue;
                        }
                        let entry = work.localized(source.entry());
                        if !work.publish(entry, None) {
                            break 'roots;
                        }
                    }
                    Err(error) => work.error(error),
                }
            }
            // Search inside archives: the members of an archive file, whether or not
            // the archive itself matched.
            if request.archives
                && !request.duplicates
                && source.entry().kind == EntryKind::File
                && archive::eligible(source.entry())
            {
                let searched = match archives {
                    Some(archives) => archive::search(
                        archives,
                        source.as_mut(),
                        stack.len(),
                        &filter,
                        &mut content,
                        &mut work,
                        accepted_at,
                    ),
                    None => {
                        work.archives_unavailable();
                        true
                    }
                };
                if !searched {
                    break 'roots;
                }
            }
            if request.recursive && source.entry().kind == EntryKind::Directory {
                if stack.len() >= request.limits.max_depth {
                    work.budget(FindBudget::Depth);
                } else if source.entry().identity.is_known()
                    && stack
                        .iter()
                        .any(|(ancestor, _)| ancestor.entry().identity == source.entry().identity)
                {
                    work.error(find_error(
                        &source.entry().path,
                        io::ErrorKind::InvalidData,
                        "Find refused a directory identity cycle.",
                    ));
                } else {
                    let cost = entry_cost(source.entry());
                    if !work.reserve(cost) {
                        break 'roots;
                    }
                    stack.push((source, cost));
                }
            }
            work.progress_if_due();
        }
    }
    if request.duplicates && !work.stopped() {
        candidates.examine(service, &mut work, location);
    }
    work.finish()
}

pub(crate) fn validate_result(
    service: &dyn FindService,
    captured: &FindEntry,
    cancel: &Cancellation,
) -> Result<FindEntry, FsError> {
    let source = service.open_find_source(&captured.path, cancel)?;
    if !source.entry().matches_capture_except_change_time(captured) {
        return Err(find_error(
            &captured.path,
            io::ErrorKind::InvalidData,
            "Find result identity or revision changed; search again.",
        ));
    }
    source.revalidate(cancel)?;
    Ok(source.entry().clone())
}

/// Fills a missing localized modification time of a Find entry, as panel
/// listings do (`localize_metadata`).
pub(crate) fn localize(entry: &mut FindEntry, locale: Option<&dyn LocaleService>) {
    localize_metadata(&mut entry.metadata, locale);
}

/// The engine's one fill-when-absent rule for localized modification times, used by
/// listings, archive and transfer timestamps and Find results (lib.rs re-exports it
/// as `crate::localize_metadata`). It lives here because tests compile this worker
/// standalone. A time the provider formatted is kept; without a locale the UI shows
/// its labelled UTC fallback.
pub(crate) fn localize_metadata(metadata: &mut EntryMetadata, locale: Option<&dyn LocaleService>) {
    if metadata.localized_modified.is_none()
        && let (Some(locale), Some(modified)) = (locale, metadata.modified)
    {
        metadata.localized_modified = locale.format_datetime(modified);
    }
}

struct Work<'a> {
    request: &'a FindRequest,
    cancel: &'a Cancellation,
    emit: &'a mut dyn FnMut(FindUpdate) -> bool,
    locale: Option<&'a dyn LocaleService>,
    progress: FindProgress,
    budgets: Vec<FindBudget>,
    diagnostics: Vec<FsError>,
    /// How many of `diagnostics` an `Issues` update has published.
    issues_reported: usize,
    retained: usize,
    batch: Vec<Arc<FindResult>>,
    cancelled: bool,
    failed: bool,
    last_progress: Instant,
    progress_interval: Duration,
    /// Search inside archives was requested without an archive provider; said once.
    archives_reported: bool,
}
impl Work<'_> {
    /// Native traversal and archive members share an optional scan-count budget.
    fn visit_node(&mut self) -> bool {
        let maximum = self.request.limits.max_nodes;
        if maximum != 0 && self.progress.examined >= maximum {
            self.budget(FindBudget::Nodes);
            return false;
        }
        self.progress.examined = self.progress.examined.saturating_add(1);
        true
    }

    /// Charges and batches one result. False when the search must end (result
    /// or memory limit, or the receiver stopped).
    fn publish(&mut self, entry: FindEntry, archive: Option<Arc<FindArchiveMember>>) -> bool {
        if self.progress.results >= self.request.limits.max_results as u64 {
            self.budget(FindBudget::Results);
            return false;
        }
        let member = archive.as_ref().map_or(0, |member| {
            size_of::<FindArchiveMember>()
                + entry_cost(&member.container)
                + member.name.len()
                + member
                    .folder
                    .components
                    .iter()
                    .map(|part| part.len() + size_of::<Vec<u8>>())
                    .sum::<usize>()
                + member.folder.source_version.len()
                + member.folder.provider.len()
        });
        if !self.reserve(
            entry_cost(&entry)
                + member
                + size_of::<FindResult>()
                + 2 * size_of::<Arc<FindResult>>(),
        ) {
            return false;
        }
        self.progress.results += 1;
        self.batch.push(Arc::new(FindResult {
            id: FindResultId(self.progress.results),
            entry,
            duplicate_group: None,
            duplicate_group_size: 0,
            archive,
        }));
        !(self.batch.len() == FIND_BATCH_SIZE && !self.flush())
    }
    fn archives_unavailable(&mut self) {
        if !self.archives_reported {
            self.archives_reported = true;
            self.error(find_error(
                Path::new(""),
                io::ErrorKind::Unsupported,
                "Search inside archives is unavailable: no archive provider is installed.",
            ));
        }
    }
    /// A published copy of a result or duplicate group member with its localized
    /// time. Nodes that never match and candidates that join no group are not
    /// formatted: a name search over a million nodes formats only its results.
    fn localized(&self, entry: &FindEntry) -> FindEntry {
        let mut entry = entry.clone();
        localize(&mut entry, self.locale);
        entry
    }
    fn stopped(&mut self) -> bool {
        self.cancelled |= self.cancel.is_cancelled();
        self.cancelled
    }
    fn budget(&mut self, budget: FindBudget) {
        if !self.budgets.contains(&budget) {
            self.budgets.push(budget);
        }
    }
    fn reserve(&mut self, bytes: usize) -> bool {
        match self.retained.checked_add(bytes) {
            Some(total) if total <= self.request.limits.max_retained_bytes => {
                self.retained = total;
                true
            }
            _ => {
                self.budget(FindBudget::RetainedBytes);
                false
            }
        }
    }
    fn error(&mut self, error: FsError) {
        if self.cancel.is_cancelled() {
            self.cancelled = true;
            return;
        }
        self.progress.errors = self.progress.errors.saturating_add(1);
        if self.diagnostics.len() < MAX_FIND_DIAGNOSTICS {
            let cost = size_of::<FsError>()
                + error.path.as_os_str().as_encoded_bytes().len()
                + error.message.len();
            if self.reserve(cost) {
                self.diagnostics.push(error);
            }
        }
    }
    fn flush(&mut self) -> bool {
        if self.batch.is_empty() {
            return true;
        }
        let batch = std::mem::take(&mut self.batch).into();
        if !(self.emit)(FindUpdate::Batch(batch)) {
            self.cancelled = true;
            return false;
        }
        true
    }
    fn progress_if_due(&mut self) {
        if self.last_progress.elapsed() >= self.progress_interval {
            self.report_progress();
            self.last_progress = Instant::now();
        }
    }
    /// Publishes the partial batch (a sparse search shows its matches while traversal
    /// continues), the failures sampled since the last report, then the counts. False,
    /// with the search cancelled, when the receiver stopped.
    fn report_progress(&mut self) -> bool {
        if !self.flush() {
            return false;
        }
        if self.issues_reported < self.diagnostics.len() {
            let issues: Arc<[FsError]> = self.diagnostics[self.issues_reported..].into();
            self.issues_reported = self.diagnostics.len();
            if !(self.emit)(FindUpdate::Issues(issues)) {
                self.cancelled = true;
                return false;
            }
        }
        if !(self.emit)(FindUpdate::Progress(self.progress.clone())) {
            self.cancelled = true;
            return false;
        }
        true
    }
    fn finish(mut self) -> FindSummary {
        self.stopped();
        // Stop retains every match already found and revalidated: the controller
        // still accepts this generation's final batch after cancellation, while
        // Close, restart and shutdown reject it.
        self.flush();
        let completion = if self.cancelled {
            FindCompletion::Cancelled
        } else if self.failed {
            FindCompletion::Failed
        } else if self.progress.errors != 0 || !self.budgets.is_empty() {
            FindCompletion::Incomplete
        } else {
            FindCompletion::Completed
        };
        FindSummary {
            completion,
            progress: self.progress,
            reached_budgets: self.budgets,
            diagnostics: self.diagnostics,
        }
    }
}
fn entry_cost(entry: &FindEntry) -> usize {
    size_of::<FindEntry>()
        + entry.path.as_os_str().as_encoded_bytes().len()
        + entry
            .metadata
            .localized_modified
            .as_ref()
            .map_or(0, |date| date.date.len() + date.time.len())
}

/// Which roots to walk: a root equal to or inside another root is not walked on its own,
/// because the other root's walk lists it (the first of equal roots is walked). Paths compare by
/// their components, without case on Windows, so `C:\Data` and `c:\data\Logs` are one
/// tree. Duplicate mode counts native identities once anyway; without this, every file
/// under an overlap would be listed twice.
fn searched_roots(roots: &[std::path::PathBuf]) -> Vec<bool> {
    let names = |path: &std::path::Path| -> Vec<String> {
        path.components()
            .map(|component| {
                let name = component.as_os_str().to_string_lossy();
                if cfg!(windows) {
                    name.to_lowercase()
                } else {
                    name.into_owned()
                }
            })
            .collect()
    };
    let named: Vec<Vec<String>> = roots.iter().map(|root| names(root)).collect();
    named
        .iter()
        .enumerate()
        .map(|(index, root)| {
            !named.iter().enumerate().any(|(other, wider)| {
                other != index
                    && root.starts_with(wider)
                    && (root.len() > wider.len() || other < index)
            })
        })
        .collect()
}

#[cfg(test)]
mod searched_roots_tests {
    use super::searched_roots;
    use std::path::PathBuf;

    #[test]
    fn a_root_inside_or_equal_to_another_is_walked_once() {
        let base = std::env::temp_dir().join("data");
        let roots = [
            base.join("logs"),
            base.clone(),
            base.clone(),
            base.join("logs").join("old"),
            std::env::temp_dir().join("datum"),
        ];
        assert_eq!(
            searched_roots(&roots),
            [false, true, false, false, true],
            "only the widest tree and a sibling whose name merely starts alike"
        );
        if cfg!(windows) {
            let upper = PathBuf::from(base.to_string_lossy().to_uppercase());
            assert_eq!(searched_roots(&[upper, base.join("x")]), [true, false]);
        }
    }
}
