//! Trusted broker in a bounded cgroup. Chromium retains its namespace/seccomp renderer sandbox.
use super::Browser;
#[path = "browser_cgroup_linux.rs"]
mod cgroup;
#[path = "browser_libraries_linux.rs"]
mod libraries;
#[path = "browser_sandbox_linux.rs"]
mod sandbox;
#[path = "browser_temporary_linux.rs"]
mod temporary;
#[cfg(test)]
#[path = "browser_linux_tests.rs"]
mod tests;
use std::{
    fs::File,
    io,
    os::{fd::OwnedFd, unix::process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

pub struct Process {
    child: Child,
    cgroup: cgroup::Session,
    temporary: temporary::Directory,
    /// Tells the browser's profile that the tree no longer uses it (`Profile`).
    profile: super::profile::TreeReaped,
    executable: PathBuf,
}
impl Process {
    /// The broker's process ID, for diagnostics.
    pub fn id(&self) -> u32 {
        self.child.id()
    }
    pub fn kill(&mut self) -> io::Result<()> {
        self.cgroup.kill()
    }
    pub fn wait(&mut self) -> io::Result<bool> {
        let status = self.child.wait()?;
        // A broker may exit before descendants, including children with independent groups.
        self.cgroup.kill()?;
        self.cgroup.wait_empty()?;
        self.temporary.tree_reaped();
        self.profile.set();
        Ok(status.success())
    }
    /// Why a browser that ended before its first message could not start, once `wait`
    /// returned: when the dynamic loader stopped it (exit status 127), the shared libraries
    /// that the system lacks, as a [`LibrariesMissing`](super::LibrariesMissing) that names
    /// them and how to install them. `None` for any other end, and while the browser runs.
    /// Reads the executable's and its libraries' dynamic sections; runs nothing.
    pub fn startup_failure(&mut self) -> Option<io::Error> {
        let status = self.child.try_wait().ok().flatten()?;
        libraries::diagnose(status, &self.executable)
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.kill();
        let _ = self.wait();
    }
}
/// Whether a session's recording process may still run. Only a definitely missing process
/// counts as ended; a process owned by another user or any other failure keeps its session.
pub(super) fn process_alive(pid: u32) -> bool {
    let Some(pid) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        return true;
    };
    rustix::process::test_kill_process(pid) != Err(rustix::io::Errno::SRCH)
}
pub(super) fn profile_parent() -> io::Result<PathBuf> {
    profile_parent_from(
        |name| std::env::var_os(name),
        |path| std::fs::canonicalize(path).ok(),
    )
}
/// The folder of web viewer sessions below the cache base: `$XDG_CACHE_HOME`, or
/// `$HOME/.cache` when that is unset, empty or relative (as for the archive spool). Links
/// in the base are resolved first (`resolve_base`), such as a linked `~/.cache` or `/home`
/// linked to `/var/home`: the private walk below it (`PrivateStore::open`) follows no link.
fn profile_parent_from(
    variable: impl Fn(&str) -> Option<std::ffi::OsString>,
    canonical: impl Fn(&Path) -> Option<PathBuf>,
) -> io::Result<PathBuf> {
    let absolute = |name: &str| {
        variable(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let base = absolute("XDG_CACHE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".cache")))
        .ok_or_else(|| io::Error::other("Private cache directory unavailable"))?;
    Ok(crate::spool::resolve_base(&base, canonical)
        .join("midnight-explorer")
        .join("web-viewer-sessions"))
}
pub(super) fn spawn(
    executable: &Path,
    mut profile: super::profile::Profile,
    extensions: super::Extensions,
) -> io::Result<Browser> {
    let namespaces = sandbox::namespaces(executable);
    let cgroup = cgroup::Session::new()?;
    let mut temporary = temporary::Directory::new()?;
    let mut command = Command::new(executable);
    command
        .env_clear()
        .current_dir("/")
        .process_group(0)
        .env("MIDNIGHT_WEB_VIEWER_PROFILE", profile.path())
        .env("TMPDIR", temporary.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (key, value) in extensions.environment() {
        command.env(key, value);
    }
    for key in [
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "XAUTHORITY",
        "LANG",
        "LC_ALL",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    cgroup.prepare_command(&mut command)?;
    let child = command.spawn().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("Cannot start bounded Chromium broker: {error}"),
        )
    })?;
    temporary.retain_until_reaped();
    let mut process = Process {
        child,
        cgroup,
        temporary,
        profile: profile.retain_until_reaped(),
        executable: executable.to_path_buf(),
    };
    // Checked as soon as Chromium has executed, when its AppArmor label is final and long
    // before it tries its sandbox. Dropping the process stops and reaps its tree.
    if let Some(refused) = sandbox::refusal(process.child.id(), namespaces, executable) {
        drop(process);
        return Err(refused);
    }
    let input = process
        .child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("Missing browser input"))?;
    let output = process
        .child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("Missing browser output"))?;
    Ok(Browser {
        input: File::from(OwnedFd::from(input)),
        output: File::from(OwnedFd::from(output)),
        process,
        _profile: profile,
    })
}
