//! Metadata-only qualification shared by native Move and automatic drag intent.
use super::*;
use rustix::fs::{AtFlags, StatxFlags, statx};

/// `statfs` type of F2FS.
const F2FS: u64 = 0xf2f5_2010;

pub(super) fn local_filesystem(file: &File, path: &Path) -> Result<bool, FsError> {
    let stat = rustix::fs::fstatfs(file).map_err(|error| super::error(path, error.into()))?;
    // Remote failures can have committed on the server. Do not advertise native
    // rename semantics from a mount identifier alone on unknown filesystems.
    match stat.f_type as u64 {
        0xef53 | 0x5846_5342 | 0x9123_683e | 0x0102_1994 => Ok(true), // ext, XFS, Btrfs, tmpfs
        // F2FS qualifies only while its mount keeps fsync durable: its no-replace and
        // exchange renames, O_TMPFILE publication, read leases and folder flushes are
        // those of the others (docs/verification/2026-11-30-f2fs-move.md), but mount
        // options can turn flushes into no-ops.
        F2FS => Ok(mount(file, path)?.is_some_and(|id| {
            read_mountinfo().is_some_and(|mountinfo| {
                superblock_options(&mountinfo, id).is_some_and(|options| f2fs_durable(&options))
            })
        })),
        _ => Ok(false),
    }
}

fn read_mountinfo() -> Option<Vec<u8>> {
    use std::io::Read;
    const LIMIT: u64 = 4 * 1024 * 1024;
    let mut bytes = Vec::new();
    File::open("/proc/self/mountinfo")
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= LIMIT).then_some(bytes)
}

/// The superblock options (the field after the filesystem type and source) of mount `id`
/// in `mountinfo(5)` text.
fn superblock_options(mountinfo: &[u8], id: u64) -> Option<String> {
    let text = std::str::from_utf8(mountinfo).ok()?;
    text.lines().find_map(|line| {
        let (fields, tail) = line.split_once(" - ")?;
        if fields.split(' ').next()?.parse::<u64>().ok()? != id {
            return None;
        }
        let mut tail = tail.split(' ');
        let (_kind, _source) = (tail.next()?, tail.next()?);
        tail.next().map(str::to_owned)
    })
}

/// Whether an F2FS mount with these superblock options keeps fsync durable: not with
/// write barriers off (`nobarrier`, `fsync_mode=nobarrier`) or checkpoints disabled
/// (`checkpoint=disable`, with or without a threshold).
fn f2fs_durable(options: &str) -> bool {
    !options.split(',').any(|option| {
        option == "nobarrier"
            || option == "fsync_mode=nobarrier"
            || option == "checkpoint=disable"
            || option.starts_with("checkpoint=disable:")
    })
}

pub(super) fn mount(file: &File, path: &Path) -> Result<Option<u64>, FsError> {
    match statx(file, "", AtFlags::EMPTY_PATH, StatxFlags::MNT_ID) {
        Ok(stat) => Ok((stat.stx_mask & StatxFlags::MNT_ID.bits() != 0).then_some(stat.stx_mnt_id)),
        Err(rustix::io::Errno::NOSYS | rustix::io::Errno::OPNOTSUPP) => Ok(None),
        Err(failure) => Err(error(path, failure.into())),
    }
}

pub(super) fn drop_device(path: &Path, cancel: &Cancellation) -> Result<Option<u64>, FsError> {
    checked(cancel, path)?;
    let path = absolute(path)?;
    let file = File::from(
        openat(
            CWD,
            &path,
            OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|failure| error(&path, failure.into()))?,
    );
    let result = if local_filesystem(&file, &path)? {
        // Mount identity, not st_dev: bind mounts can share a device but reject
        // rename across their boundary. This hint never grants mutation rights.
        mount(&file, &path)?
    } else {
        None
    };
    checked(cancel, &path)?;
    Ok(result)
}

#[cfg(test)]
mod f2fs_tests {
    use super::*;

    const MOUNTINFO: &[u8] = b"22 1 8:2 / / rw,relatime shared:1 - ext4 /dev/sda2 rw\n\
        611 30 7:22 / /run/media/me/flash rw,nosuid,nodev,relatime shared:340 - f2fs /dev/loop22 \
        rw,lazytime,barrier,checkpoint_merge,fsync_mode=posix,errors=continue\n";

    #[test]
    fn an_f2fs_mount_qualifies_only_while_its_flushes_are_durable() {
        let options = superblock_options(MOUNTINFO, 611).unwrap();
        assert!(options.contains("fsync_mode=posix"));
        assert!(f2fs_durable(&options));
        assert_eq!(superblock_options(MOUNTINFO, 22).as_deref(), Some("rw"));
        assert!(superblock_options(MOUNTINFO, 7).is_none());
        for weakened in [
            "rw,nobarrier",
            "rw,fsync_mode=nobarrier",
            "rw,checkpoint=disable",
            "rw,checkpoint=disable:50%",
        ] {
            assert!(!f2fs_durable(weakened), "{weakened}");
        }
        assert!(f2fs_durable(
            "rw,barrier,fsync_mode=strict,checkpoint_merge"
        ));
    }
}
