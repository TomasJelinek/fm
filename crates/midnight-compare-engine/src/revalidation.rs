//! The comparison's view of a captured source, which survives change-time drift.
//!
//! A captured revision includes the file's change time (NTFS ChangeTime, Linux ctime),
//! which also moves on metadata-only updates: endpoint data loss prevention, for example,
//! adds an alternate data stream to some freshly written files 0.1–2 s after creation.
//! Every byte that a comparison reads (text, byte-scan blocks, visible byte rows, whole-input
//! identity blocks and the image decoders' reads) is recorded as a witness: its range and
//! the SHA-256 of what was read. When a read or revalidation then fails and a fresh capture
//! of the same path differs from the current one only in that change time, every witnessed
//! range is read again from the fresh capture; the fresh capture replaces the current one
//! only when each range holds exactly the bytes the comparison already used. Any other
//! revision difference, content that differs or cannot be read, a source without a
//! re-capture (a provider source) and a source past its recovery or witness limits still
//! report the file as changed (COMPARE-02).
//!
//! The source keeps reporting the length, revision bytes and revision ID of its first
//! capture, so that work keyed to them (the byte scan, whole-input verification and the
//! image sessions' version check) continues: everything it derived from was proven
//! unchanged.
use crate::check_cancel;
use midnight_plugin_host::{CapturedFile, Error};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

/// Native revision layouts: prefix, payload bytes and the trailing change-time bytes.
/// Windows: volume, file ID, length, LastWriteTime and ChangeTime. Linux: device, inode,
/// length, mtime and ctime, each time as seconds and nanoseconds. Each layout has a
/// filesystem-plugin prefix and an in-process capture prefix. No other format qualifies.
const LAYOUTS: [(&[u8], usize, usize); 4] = [
    (b"native.windows.read.v1", 48, 8),
    (b"windows-file-v1", 48, 8),
    (b"native.linux.read.v1", 56, 16),
    (b"linux-file-v1", 56, 16),
];

/// Fresh captures one source may adopt in a comparison. A file whose change time keeps
/// moving is then reported as changed rather than read again and again.
const MAX_RECOVERIES: u32 = 4;

/// Distinct witnessed ranges per source, about 64 GiB of 256 KiB scan blocks or 16 GiB of
/// 64 KiB identity blocks (each entry holds a range and a digest). Past it the source no
/// longer adopts a fresh capture: what it read can no longer be checked.
const MAX_WITNESSED: usize = 262_144;

/// Whether `current` is the revision `captured` with only a different change time: the
/// same known layout with equal identity, length and write time.
pub(crate) fn change_time_only(captured: &[u8], current: &[u8]) -> bool {
    LAYOUTS.iter().any(|&(prefix, payload, change)| {
        let kept = prefix.len() + payload - change;
        captured.len() == prefix.len() + payload
            && current.len() == captured.len()
            && captured.starts_with(prefix)
            && captured[..kept] == current[..kept]
            && captured[kept..] != current[kept..]
    })
}

/// A fresh capture of the comparison's path for one side.
pub(crate) type Recapture = Arc<dyn Fn() -> Result<CapturedFile, String> + Send + Sync>;

/// One side's captured file as the comparison reads it. Clones share the current capture
/// and the witness, so the image decoder's source and the worker see the same file.
#[derive(Clone)]
pub(crate) struct ComparedSource(Arc<Shared>);

struct Shared {
    /// `None` for a source that never adopts a fresh capture.
    recapture: Option<Recapture>,
    cancel: Arc<AtomicBool>,
    confirmed_ssd: bool,
    length: u64,
    version: Vec<u8>,
    revision: u64,
    state: Mutex<State>,
}

struct State {
    file: CapturedFile,
    /// Bumped whenever `file` is replaced, so a failure seen on an older capture retries.
    generation: u64,
    witness: BTreeMap<(u64, u32), [u8; 32]>,
    /// Too many ranges, or one range read twice with different bytes: no recovery.
    unverifiable: bool,
    recoveries: u32,
}

impl ComparedSource {
    /// `file`, recovering from change-time drift through `recapture` (see the module).
    /// `confirmed_ssd` admits the recovery's reads like the source's other reads.
    pub fn new(
        file: CapturedFile,
        recapture: Option<Recapture>,
        cancel: Arc<AtomicBool>,
        confirmed_ssd: bool,
    ) -> Self {
        Self(Arc::new(Shared {
            recapture,
            cancel,
            confirmed_ssd,
            length: file.length(),
            version: file.stable_version(),
            revision: file.revision(),
            state: Mutex::new(State {
                file,
                generation: 0,
                witness: BTreeMap::new(),
                unverifiable: false,
                recoveries: 0,
            }),
        }))
    }

    /// `file` without recovery: any revision change is reported.
    #[cfg(test)]
    pub fn fixed(file: CapturedFile) -> Self {
        Self::new(file, None, Arc::default(), false)
    }

    /// The first capture's length; a recovery never changes it.
    pub fn length(&self) -> u64 {
        self.0.length
    }

    /// The first capture's revision ID, which keys the byte scan and identity verification.
    pub fn revision(&self) -> u64 {
        self.0.revision
    }

    /// The first capture's revision bytes, which the image sessions pin.
    pub fn stable_version(&self) -> Vec<u8> {
        self.0.version.clone()
    }

    /// The revision bytes of the capture now in use. Diagnostic only.
    #[cfg(test)]
    pub fn current_version(&self) -> Vec<u8> {
        self.state().file.stable_version()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A revision-checked read, witnessed. Callers hold their own I/O admission, so a
    /// recovery during the read takes none (a nested permit could wait on itself).
    pub fn read_at(&self, offset: u64, length: u32) -> Result<Vec<u8>, Error> {
        let mut last = None;
        for _ in 0..2 {
            let (file, generation) = {
                let state = self.state();
                (state.file.clone(), state.generation)
            };
            match file.read_at(offset, length) {
                Ok(bytes) => {
                    self.state().witness(offset, length, &bytes);
                    return Ok(bytes);
                }
                Err(error) => {
                    self.recover(error.clone(), generation, false)?;
                    last = Some(error);
                }
            }
        }
        Err(last.unwrap_or_else(|| Error("Compared file changed".into())))
    }

    /// Validate the current capture, recovering from change-time drift. For callers that
    /// hold an I/O admission; the recovery's reads take none.
    pub fn revalidate(&self) -> Result<(), Error> {
        self.check(false)
    }

    /// `revalidate` for callers without an I/O admission: each read of a recovery is
    /// admitted by the storage policy, as other comparison reads are.
    pub fn revalidate_admitted(&self) -> Result<(), Error> {
        self.check(true)
    }

    fn check(&self, admit: bool) -> Result<(), Error> {
        let mut last = None;
        for _ in 0..2 {
            let (file, generation) = {
                let state = self.state();
                (state.file.clone(), state.generation)
            };
            match file.revalidate() {
                Ok(()) => return Ok(()),
                Err(error) => {
                    self.recover(error.clone(), generation, admit)?;
                    last = Some(error);
                }
            }
        }
        Err(last.unwrap_or_else(|| Error("Compared file changed".into())))
    }

    /// Replace the capture of `generation`, which failed with `error`, by a fresh capture
    /// whose revision differs only in its change time and whose witnessed ranges hold the
    /// bytes read before. `Ok` also when another reader already replaced it: the caller
    /// tries the new capture. Every refusal returns `error`; a cancellation says so.
    fn recover(&self, error: Error, generation: u64, admit: bool) -> Result<(), Error> {
        let mut state = self.state();
        if state.generation != generation {
            return Ok(());
        }
        let Some(recapture) = &self.0.recapture else {
            return Err(error);
        };
        if state.unverifiable || state.recoveries >= MAX_RECOVERIES {
            return Err(error);
        }
        let cancelled = || Error("Comparison cancelled.".into());
        let Ok(fresh) = recapture() else {
            return Err(error);
        };
        if !change_time_only(&state.file.stable_version(), &fresh.stable_version()) {
            return Err(error);
        }
        for (&(offset, length), digest) in &state.witness {
            check_cancel(&self.0.cancel).map_err(|_| cancelled())?;
            let budget = midnight_work_budget::shared_io();
            let _permit = if admit {
                Some(
                    budget
                        .acquire(
                            midnight_work_budget::storage_admission(self.0.confirmed_ssd),
                            || self.0.cancel.load(Ordering::Acquire),
                        )
                        .ok_or_else(cancelled)?,
                )
            } else {
                None
            };
            match fresh.read_at(offset, length) {
                Ok(bytes) if bytes.len() == length as usize && sha256(&bytes) == *digest => {}
                _ => return Err(error),
            }
        }
        if fresh.revalidate().is_err() {
            return Err(error);
        }
        state.file = fresh;
        state.generation += 1;
        state.recoveries += 1;
        Ok(())
    }
}

impl State {
    fn witness(&mut self, offset: u64, length: u32, bytes: &[u8]) {
        if self.unverifiable {
            return;
        }
        let digest = sha256(bytes);
        match self.witness.get(&(offset, length)) {
            Some(known) if *known == digest => {}
            // Equal revisions returned different bytes: nothing read can vouch for a file.
            Some(_) => self.unverifiable = true,
            None if self.witness.len() >= MAX_WITNESSED => self.unverifiable = true,
            None => {
                self.witness.insert((offset, length), digest);
            }
        }
    }
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

#[cfg(test)]
#[path = "revalidation_tests.rs"]
mod tests;
