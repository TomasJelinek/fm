use super::*;
use std::os::unix::fs::symlink;

struct Folders {
    _root: tempfile::TempDir,
    data_home: PathBuf,
    system: PathBuf,
    bin: PathBuf,
}

fn folders() -> Folders {
    let root = tempfile::tempdir().unwrap();
    let data_home = root.path().join("home/.local/share");
    let system = root.path().join("usr/share");
    let bin = root.path().join("opt/my apps");
    fs::create_dir_all(&bin).unwrap();
    Folders {
        data_home,
        system,
        bin,
        _root: root,
    }
}

impl Folders {
    fn environment(&self, path: Option<&Path>) -> Environment {
        Environment {
            data_home: Some(self.data_home.clone()),
            data_dirs: vec![self.system.clone()],
            path: path.map(|path| path.as_os_str().to_owned()),
            disabled: false,
        }
    }
    fn executable(&self, name: &str) -> PathBuf {
        let path = self.bin.join(name);
        fs::write(&path, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
    fn entry(&self) -> PathBuf {
        self.data_home
            .join(format!("applications/{APP_ID}.desktop"))
    }
    fn icon(&self) -> PathBuf {
        self.data_home
            .join(format!("icons/hicolor/256x256/apps/{APP_ID}.png"))
    }
}

/// A start with no entry writes one that names this executable by its absolute path,
/// and the icon; the next start finds both and writes nothing.
#[test]
fn a_first_start_registers_the_executable_and_a_second_finds_it() {
    let folders = folders();
    let executable = folders.executable("midnight-explorer");
    let environment = folders.environment(None);
    assert_eq!(
        register(&environment, &executable).unwrap(),
        Registration::Written(folders.entry())
    );
    let text = fs::read_to_string(folders.entry()).unwrap();
    let path = executable.to_str().unwrap();
    assert!(text.contains(&format!("\nExec=\"{path}\"\n")), "{text}");
    assert!(text.contains(&format!("\nTryExec={path}\n")), "{text}");
    assert!(text.contains(&format!("\nIcon={APP_ID}\n")), "{text}");
    assert!(
        text.contains(&format!("\nStartupWMClass={APP_ID}\n")),
        "{text}"
    );
    assert_eq!(fs::read(folders.icon()).unwrap(), ICON);
    assert_eq!(
        fs::metadata(folders.entry()).unwrap().permissions().mode() & 0o777,
        0o644
    );
    assert_eq!(
        register(&environment, &executable).unwrap(),
        Registration::Present
    );
    let leftovers: Vec<_> = fs::read_dir(folders.entry().parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(leftovers.len(), 1, "{leftovers:?}");
}

/// An entry that starts another existing copy, by path or by name on `PATH`, is kept;
/// one whose executable is gone, or whose name `PATH` does not hold (a launcher the
/// desktop hides), is replaced by this executable's.
#[test]
fn an_entry_is_replaced_only_when_it_starts_nothing() {
    let folders = folders();
    let executable = folders.executable("midnight-explorer");
    let other = folders.executable("other-copy");
    let environment = folders.environment(None);
    let entry = |exec: &str, try_exec: &str| {
        fs::create_dir_all(folders.entry().parent().unwrap()).unwrap();
        fs::write(
            folders.entry(),
            TEMPLATE
                .replace(
                    "\nTryExec=midnight-explorer",
                    &format!("\nTryExec={try_exec}"),
                )
                .replace("\nExec=midnight-explorer", &format!("\nExec={exec}")),
        )
        .unwrap();
    };
    let other = other.to_str().unwrap();
    entry(&format!("\"{other}\""), other);
    assert_eq!(
        register(&environment, &executable).unwrap(),
        Registration::Written(folders.entry()),
        "only the icon was missing"
    );
    assert!(fs::read_to_string(folders.entry()).unwrap().contains(other));

    // The README's entry: a name the session's PATH holds is kept, else replaced.
    entry("midnight-explorer", "midnight-explorer");
    assert_eq!(
        register(&folders.environment(Some(&folders.bin)), &executable).unwrap(),
        Registration::Present
    );
    assert_eq!(
        register(&environment, &executable).unwrap(),
        Registration::Written(folders.entry())
    );
    assert!(
        fs::read_to_string(folders.entry())
            .unwrap()
            .contains(&format!("TryExec={}", executable.display()))
    );

    let gone = folders.bin.join("removed");
    entry(&format!("\"{}\"", gone.display()), &gone.to_string_lossy());
    assert_eq!(
        register(&environment, &executable).unwrap(),
        Registration::Written(folders.entry())
    );
    assert!(
        fs::read_to_string(folders.entry())
            .unwrap()
            .contains(&format!("TryExec={}", executable.display()))
    );
}

/// Another program's file, a link at the entry's name, a system-wide entry or the
/// opt-out leave everything as it is.
#[test]
fn unrelated_files_system_entries_and_the_opt_out_are_left_alone() {
    let folders = folders();
    let executable = folders.executable("midnight-explorer");
    let environment = folders.environment(None);
    fs::create_dir_all(folders.entry().parent().unwrap()).unwrap();
    fs::write(
        folders.entry(),
        "[Desktop Entry]\nType=Application\nName=Other\n",
    )
    .unwrap();
    assert!(matches!(
        register(&environment, &executable).unwrap(),
        Registration::Skipped(_)
    ));
    assert!(!folders.icon().exists());

    fs::remove_file(folders.entry()).unwrap();
    let target = folders.bin.join("target.desktop");
    fs::write(&target, TEMPLATE).unwrap();
    symlink(&target, folders.entry()).unwrap();
    assert!(matches!(
        register(&environment, &executable).unwrap(),
        Registration::Skipped(_)
    ));
    assert_eq!(fs::read_to_string(&target).unwrap(), TEMPLATE);
    fs::remove_file(folders.entry()).unwrap();

    let system = folders.system.join("applications");
    fs::create_dir_all(&system).unwrap();
    fs::write(system.join(format!("{APP_ID}.desktop")), TEMPLATE).unwrap();
    assert!(matches!(
        register(&environment, &executable).unwrap(),
        Registration::Skipped(_)
    ));
    fs::remove_dir_all(&system).unwrap();

    let disabled = Environment {
        disabled: true,
        ..environment
    };
    assert!(matches!(
        register(&disabled, &executable).unwrap(),
        Registration::Skipped(_)
    ));
    assert!(!folders.entry().exists());
}

/// A changed icon is written again; a link at the icon's name is replaced, not followed.
#[test]
fn the_icon_is_rewritten_when_it_differs() {
    let folders = folders();
    let executable = folders.executable("midnight-explorer");
    let environment = folders.environment(None);
    register(&environment, &executable).unwrap();
    fs::write(folders.icon(), b"old").unwrap();
    assert_eq!(
        register(&environment, &executable).unwrap(),
        Registration::Written(folders.entry())
    );
    assert_eq!(fs::read(folders.icon()).unwrap(), ICON);
    let target = folders.bin.join("elsewhere.png");
    fs::write(&target, b"keep").unwrap();
    fs::remove_file(folders.icon()).unwrap();
    symlink(&target, folders.icon()).unwrap();
    register(&environment, &executable).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"keep");
    assert!(!fs::symlink_metadata(folders.icon()).unwrap().is_symlink());
}

/// Paths with spaces, quotes, `$`, backslashes and `%` are quoted for `Exec` and read
/// back as the same program; `=` and control characters cannot be named.
#[test]
fn exec_quoting_round_trips() {
    for path in [
        "/opt/my apps/midnight-explorer",
        "/opt/a\"b`c$d\\e/midnight-explorer",
        "/opt/100%/midnight-explorer",
    ] {
        let text = entry_text(Path::new(path)).unwrap();
        let exec = unescape(value(&text, "Exec").unwrap());
        let exec = exec.strip_prefix("/usr/bin/env -- ").unwrap_or(&exec);
        assert_eq!(first_argument(exec).unwrap().replace("%%", "%"), path);
        assert_eq!(unescape(value(&text, "TryExec").unwrap()), path);
        assert_eq!(path.contains('%'), text.contains("/usr/bin/env -- "));
    }
    assert!(entry_text(Path::new("/opt/a=b/midnight-explorer")).is_none());
    assert!(entry_text(Path::new("/opt/a\nb/midnight-explorer")).is_none());
    assert!(entry_text(Path::new("relative/midnight-explorer")).is_none());
}
