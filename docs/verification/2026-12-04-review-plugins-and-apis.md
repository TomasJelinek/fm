# Review of the plugins, the public APIs and the audio output — 2026-12-04

## Scope

The [3 December review](2026-12-03-review-since-nov-30.md) covered the changes since
30 November. This pass read whole crates that no review record covered before. Each
was read line by line for:

- correctness and error-prone code;
- thread safety and lock order;
- memory ownership, `unsafe` code and bounds on untrusted input;
- data-structure fit and hot paths;
- obsolete code and tests;
- documentation that no longer matches the code.

| Area | Crates |
| --- | --- |
| Filesystem plugins | `plugins/midnight-filesystem-network`, `plugins/midnight-filesystem-native-linux`, `plugins/midnight-filesystem-native-windows`, `plugins/midnight-fs-archive` |
| Audio output | `crates/midnight-media-output` (WASAPI and ALSA) |
| Public APIs and SDKs | `api/`, `filesystem-api/`, `worker-api/`, `thumbnail-api/`, `image-viewer-api/`, `web-viewer-api/` |

Every finding below was checked against the code before it was fixed. The host copies
of shared Linux code (`crates/midnight-platform-linux`) and the five host sites of one
Windows pattern were fixed with their plugin counterparts. The public API and SDK
folders were reviewed but not changed: their findings wait for the owner (see
[Open items](#open-items)).

## What was sound

- **Audio output:** COM initialisation is balanced, `S_FALSE` included, and interfaces
  are released in order. The sinks are `!Send`, and render-packet sizes stay within the
  padding and `MAX_DEVICE_FRAMES`. The ALSA signatures match the C ABI. Every native
  allocation has one owner and is freed on every failure path. The playout counters
  cannot underflow.
- **Filesystem plugins:** the `unsafe` blocks, descriptor and handle ownership, rename
  protocols, listing and read paths, variable-length rename buffers and directory-record
  parsing. The network plugin's GIO and MPR buffers and its lock order are sound. In
  the archive worker, the decoding window, TAR walk, 7z header and dictionary limits,
  ZIP duplicates, names, timestamps and cancellation are sound.
- **Public APIs:**
  - The C headers match the Rust structs, which hold no `bool` or enum.
  - Every FFI entry is under `catch_unwind`, and lease and buffer charges are released
    exactly once.
  - Every wire length is checked before allocation, in the MWS1/MWS2, MIV1, MWV1 and
    thumbnail codecs.
  - On Windows the worker sandbox checks its AppContainer and job limits; on Linux the
    seccomp filter checks the architecture first.
  - No use-after-free, double free or unbounded allocation was found.

## Findings

Severity is that of the defect before the fix.

### Archive worker

| Severity | Where | Finding | State |
| --- | --- | --- | --- |
| Medium | `sevenzip.rs` `probe` | 7-Zip AES has no password verifier, and the unlock check accepted any password whose decoded first bytes came out. A wrong password unlocked an AES block stored without compression (`7z -mx0 -p`) every time, and LZMA blocks sometimes. Reads then failed their CRC after staging had begun, as a damaged archive, without asking again. | Fixed (`1aec4542`): unlock decodes up to 1 MiB of the first member of each checked block and needs its CRC-32 when the member fits. Encrypted data that fails its checks later says that the password is wrong or the archive is damaged. |
| Medium | `sevenzip.rs` `retention` | The retention window was refilled with members the host had already received. Reading a solid block from its end decoded the whole block for almost every member. | Fixed (`1aec4542`): delivered members are passed over. |
| Low | `streams.rs` | A `.gz` or `.tar.gz` with zero bytes after its last member (a tape's or a blocked device write's padding) did not open. `flate2`'s `MultiGzDecoder` took the zeros for another member's header. | Fixed (`16cf7459`): members are read one at a time. Zeros after the last one end the stream; any other trailing byte is corrupt. |
| Low | `tree.rs` `compression` | Unreadable members' method names were found by a linear scan per member, and a name past the `u16` index was still kept. | Fixed (`16cf7459`): a map finds them, and names past the index are not kept. |
| Low | `SECURITY.md`, `filesystem-api.md` | The documents said the 7z decoder keeps one unwiped copy of the password for the mount. It gets one per unlock check and block decode, and `sevenz-rust2` caches the last derived AES key until the worker exits. | Fixed (`16cf7459`): both documents say so. |

### Network Neighborhood plugin

| Severity | Where | Finding | State |
| --- | --- | --- | --- |
| Medium | `wsd.rs` `post` | The metadata request set a timeout per read, so a responder that sent a byte just inside each timeout held a discovery thread for hours. That held one of the two discovery permits, and two such listings made Network listing and activation busy. | Fixed (`22199dd5`): one deadline covers the whole reply. |
| Low-medium | `windows.rs` | Windows reports error 6118 only after its provider has waited about ten seconds, the request's whole budget. The WS-Discovery fallback then failed at once as timed out. | Fixed (`22199dd5`): the fallback renews the deadline by 5 seconds (`Context::renew`, which never shortens one). |
| Low | `wsd.rs` | Answers are not authenticated. One host could name all 64 computers a discovery reads, and could point metadata requests at any address, this computer's loopback included. | Fixed (`421dbcf7`): answers from one address name at most 4 computers, and only the answering address is asked for its metadata. |
| Low | `catalog/listing.rs` | A live listing that reported a target twice failed as a whole with SourceChanged. | Fixed (`421dbcf7`): the repeat is passed over. Only 4096 repeats in a row still fail. |

### Native filesystem plugins and the host

| Severity | Where | Finding | State |
| --- | --- | --- | --- |
| Medium | `volume_information.rs` (plugin and host) | Volume Information matched the mount line by mount ID and device. A Btrfs or bcachefs subvolume's objects report the subvolume's anonymous device, not the superblock's, so Fedora's and openSUSE's default root showed no mount, filesystem or source. | Fixed (`8191bbcd`): the held descriptor pins the mount, whose ID is not reused while it is held, so the ID alone identifies it. |
| Low (soundness) | `rename_native.rs` (plugin); five host sites | `FileStandardInfo` was read into windows-sys's `FILE_STANDARD_INFO`, whose BOOLEAN members are Rust `bool`. A driver or SMB server byte other than 0 or 1 there would be undefined behaviour. | Fixed (`5f78732f`): a layout with byte members, checked against the SDK struct by const asserts (host: `file_standard.rs`). |
| Low-medium | native Windows plugin | Stat, list, open, read and rename could raise the system's modal "no disk" dialog on a worker thread, for example for an empty card reader. Only volume details and the storage kind suppressed it. | Fixed (`5f78732f`): each call suppresses it on its own thread (`quiet_media`). The process error mode stays the default, because programs the application starts inherit it. |
| Low | `rename_native.rs` `local_fixed_ntfs` | A recoverable replace took the drive type of the drive letter, so a removable volume mounted at a folder of `C:` counted as fixed. | Fixed (`5f78732f`): the drive type of the volume holding the folder (`GetVolumePathNameW`). |
| Low (perf) | `system.rs` `open_path` (Linux plugin) | Every validation, run around each read, walked the path one `openat` per component. | Fixed (`ea740691`): a path shorter than `PATH_MAX` opens in one call, which the kernel resolves the same way; longer paths are still walked. |
| Low (perf) | `drive_names.rs` (plugin and host) | Drives that share a name took one more folder per round, down to the whole path, each round renaming every crowded drive. | Fixed (`ea740691`): after 8 folders a still-shared name shows the whole path. |

### Audio output

| Severity | Where | Finding | State |
| --- | --- | --- | --- |
| Behaviour gap | `midnight-media-output`, `playback.rs` | When a video's audio device goes away, playback ends with the device's error. On Windows a new default output does not move the sound. Neither was documented. | Documented (`5f78732f`) in the [viewer presentation](../developer/viewer-presentation.md#losing-the-audio-device) and the user guide. Following the device is not implemented (see [Open items](#open-items)). |

### Tests

| Severity | Where | Finding | State |
| --- | --- | --- | --- |
| Low | `options_support.rs` | The acceptance settings store kept a delay that no test set. | Removed (`0fe929ab`). |
| Low | `tests/streams.rs` (archive) | The stream tests covered XZ, BZIP2 and Zstandard but not GZIP. | Fixed (`16cf7459`): GZIP is in each of them, with the padding test. |

## Open items

- **Public API and SDK folders.** These findings change `api/`, `filesystem-api/`,
  `worker-api/`, `thumbnail-api/`, `image-viewer-api/` or `web-viewer-api/`, which wait
  for the owner's approval:
  - **W4, Medium (perf):** the SDK validates a native reader before and after every
    256 KiB chunk. On Windows each validation reopens the file by name, so a read
    costs two path opens and four metadata queries per chunk. The pre-read
    validation only fails earlier.
  - **AP1, Medium (latent):** a viewer that keeps a `Content` or `Context` in itself
    never becomes destroyable, since `Viewer` has no shutdown hook and the host
    retries every 10 ms. No shipped viewer does this.
  - **WK1, Low (Linux):** the worker sandbox sets the hard resource limits. In a
    session whose inherited hard limit is lower, every worker fails to start.
  - Lows: FS2–FS10, AP2–AP5, WK2, TH1, WV1/IV1 (extra writes per message), and
    `filesystem-api/PROTOCOL.md`, whose unlock text omits the 7z block check.
- **Following the audio device.** Reopening the default output and continuing at the
  current position, or continuing without sound, is a behaviour change for the owner
  to decide.
- **Btrfs labels.** A Btrfs subvolume's device has no udev record, so Volume
  Information and the drive bar show no label for it.
- **Snap licence.** `packaging/linux/snap.yaml` still says `GPL-3.0-only`, as in the
  previous record.

## Validation

Windows commands ran from the worktree root, with `TEMP` and `TMP` under `_build\tmp`.
Linux commands ran in WSL (Ubuntu 24.04) on a clone of the same tree.

| Suite | Result |
| --- | --- |
| Archive worker, all tests | 32 unit and 70 integration tests passed, 7 ignored |
| Network Neighborhood plugin, all tests (Windows) | 51 unit, 18 paging and 6 other tests passed, 3 ignored |
| Native Windows plugin, all tests | 51 passed, 4 ignored |
| `midnight-platform-windows --lib -- file_standard finalization_removes hardlink_alias classic_disposition actual_hard_link_aliases` | 7 passed |
| Linux: `midnight-platform-linux --lib -- volume_information drive_names` | 15 passed |
| Linux: native Linux plugin, all tests | 127 passed, 1 ignored |
| Linux: Network Neighborhood plugin, all tests | 77 passed, 2 ignored |

Clippy with `-D warnings` was clean for each changed crate and plugin workspace on its
platform, and formatting was clean.

**Fails without the fix:** the GZIP padding test was run against the old code and
failed. The other new tests were not run against the old code; what they assert shows
what the old code did differently.

**Test run time:** the new tests are fast. The slowest is the byte-at-a-time metadata
reply test, which ends at its 150 ms deadline. Each changed suite ran in under 1.1 s
of test time, excluding the build. The 37 new tests of the 3 December record whose
binaries were not built here were read instead: none sleeps for a fixed time, the
longest deliberate wait is 40 ms, and their clocks are virtual or simulated.
