//! Content of files that this process may not open itself but a live authorization covers
//! (**Retry with authorization**, Linux): the authorization helper opens the file as root and
//! hands this process a read-only descriptor (`midnight_engine::ElevatedReads`). This host
//! reads through it and serves plugins the content through the ordinary bounded reader
//! (`CapturedFile::from_source`, as archive members are served); no plugin receives the
//! descriptor, a path or root permission.
use midnight_engine::ElevatedReads;
use midnight_plugin_host::{CapturedFile, ContentSource, Error};
use std::{
    fs::File,
    os::unix::fs::{FileExt, MetadataExt},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// The file behind one authorized descriptor. Its revision is the file's identity, length
/// and modification time, so a later read of a file that was changed fails as a native read
/// does; a change of the change time alone is accepted, as for viewers (VIEW-05).
#[derive(Debug)]
struct AuthorizedFile {
    file: File,
    name: String,
    /// Set once a read or validation saw another revision than the capture's.
    changed: AtomicBool,
}

impl AuthorizedFile {
    fn revision(&self) -> Option<(u64, u64, u64, i64, i64)> {
        let metadata = self.file.metadata().ok()?;
        metadata.is_file().then(|| {
            (
                metadata.dev(),
                metadata.ino(),
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            )
        })
    }
}

impl ContentSource for AuthorizedFile {
    fn length(&self) -> u64 {
        self.revision().map_or(0, |revision| revision.2)
    }

    fn display_name(&self) -> String {
        self.name.clone()
    }

    fn version(&self) -> Vec<u8> {
        let Some((device, inode, length, seconds, nanos)) = self.revision() else {
            return Vec::new();
        };
        let mut version = b"authorized-linux-1".to_vec();
        for value in [device, inode, length] {
            version.extend_from_slice(&value.to_le_bytes());
        }
        version.extend_from_slice(&seconds.to_le_bytes());
        version.extend_from_slice(&nanos.to_le_bytes());
        version
    }

    fn validate(&self) -> Result<(), Error> {
        self.revision()
            .map(drop)
            .ok_or_else(|| Error("The authorized file can no longer be read".into()))
    }

    fn read_at(&self, offset: u64, length: u32) -> Result<Vec<u8>, Error> {
        let mut bytes = vec![0; length as usize];
        self.file
            .read_exact_at(&mut bytes, offset)
            .map_err(|error| Error(format!("Authorized read failed: {error}")))?;
        Ok(bytes)
    }

    fn read_checked(
        &self,
        offset: u64,
        length: u32,
        expected_length: u64,
        expected_version: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let unchanged = || {
            self.validate()?;
            if self.length() != expected_length || self.version() != expected_version {
                self.changed.store(true, Ordering::Release);
                return Err(Error(
                    "Source changed since capture (LiveValidated revision)".into(),
                ));
            }
            Ok(())
        };
        unchanged()?;
        let bytes = self.read_at(offset, length)?;
        unchanged()?;
        Ok(bytes)
    }

    fn changed_since_capture(&self) -> bool {
        self.changed.load(Ordering::Acquire)
    }

    /// Thumbnails of such a file stay in memory: they must not outlive the authorization.
    fn persistable(&self) -> bool {
        false
    }

    /// Closing a regular file's descriptor needs no confirmation.
    fn release_on_worker(self: Arc<Self>) -> Result<(), Error> {
        drop(self);
        Ok(())
    }
}

/// The content of `path` through a live authorization, after this process's own capture
/// failed with `denied`; `denied` again when no authorization covers the file or the
/// authorized open fails too (its reason is added).
pub(crate) fn capture(
    reads: &ElevatedReads,
    path: &Path,
    cancel: &midnight_core::Cancellation,
    denied: String,
) -> Result<CapturedFile, String> {
    let file = match reads.open_file(path, cancel) {
        None => return Err(denied),
        Some(Err(error)) => return Err(format!("{denied}\nWith authorization: {error}")),
        Some(Ok(file)) => file,
    };
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned();
    CapturedFile::from_source(Arc::new(AuthorizedFile {
        file,
        name,
        changed: AtomicBool::new(false),
    }))
    .map_err(|error| format!("{denied}\nWith authorization: {}", error.0))
}

#[cfg(test)]
#[path = "elevated_content_linux_tests.rs"]
mod tests;
