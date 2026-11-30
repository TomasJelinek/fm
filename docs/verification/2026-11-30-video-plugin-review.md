# Video thumbnail and playback plugin review — 30 November 2026

A review of `plugins/midnight-thumbnail-video` (the bundled FFmpeg helpers and the Linux
platform helpers with the distribution's FFmpeg and GStreamer) for panics and overflow on
crafted containers, unbounded decode work against the stated budgets, seek, cursor and
end-of-stream errors, audio bookkeeping, FFI ownership, threading inside the sandbox,
protocol misuse and dead code. It found and fixed four defects and removed one piece of
dead code; this record gives each defect's failing scenario, its regression test and the
validation that followed.

## Method

- Machine: Linux 7.0 (x86-64); toolchain 1.99.1; GStreamer 1.28 with its base and good
  plugins (no bad, ugly or gst-libav plugins) and its command-line tools; no distribution
  FFmpeg and no `ffmpeg`
  command, so the tests that encode fixtures with it skipped their parts. The pinned
  FFmpeg 9.0.2 build served the bundled profile and, loaded as a private build
  (`MIDNIGHT_TEST_FFMPEG_DIRS`), the platform helpers' FFmpeg family.
- Source reading of every module against the plugin README, the MMV2 and MTH1 contracts
  and the host's checks in `crates/midnight-media-host/src/video_transport.rs`, including
  the recent `queue.rs`, `decode_budget.rs` and the GStreamer graph's frame drop before a
  seek target.
- Probes, not kept in the tree: VP8, VP9, Theora and MJPEG video with Opus, MP3 and
  ticking audio in WebM, Matroska, MOV, AVI and Ogg, made with GStreamer's encoders
  (including one key frame for 200 s, and audio ending after 2 s of 200 s); and 35 crafted
  variants of an authored Matroska file (timestamp scale 0, 1 and 2^63, durations NaN,
  infinite, negative and 1e300, cluster times 2^62 and 2^64 - 1 and jumps, negative block
  times, zero and 65535 sizes, broken Opus headers, zero sample rates, truncations). Each
  ran six thumbnails and a playback session with seeks to 2 s, 0 and beyond the end
  through the bundled profile, the FFmpeg family and the GStreamer family, the last also
  inside the real worker sandbox. Apart from the defects below, no run panicked,
  crashed or hung, and the families agreed on frames, PCM counts and audio onsets after a
  seek (within the codecs' own delay).

## Defects fixed

| Family | Defect | Fix | Regression test |
| --- | --- | --- | --- |
| Bundled and distribution FFmpeg | A PCM pull failed ("audio packet traversal exceeded its decode-step budget") once the audio cursor had to read more than 4,096 packets of other streams without finding audio: audio ending more than about 4,096 video packets before the end of the file, or a seek past the end of the audio. The session then ended with a failure instead of playing the rest as silence up to the duration. | A PCM pull is bounded like a video pull, by `decode_budget` (256 MiB of demuxed bytes and 1,048,576 steps per pull), not by a packet count. | `audio_that_ends_long_before_the_video_continues_as_silence_to_the_duration` (`tests/playback.rs`); `audio_ending_long_before_the_video_continues_as_silence_to_the_duration` (`src/system/linux/tests.rs`) |
| GStreamer | A seek far into a long group of pictures failed the whole session ("audio preroll exceeded its decode-step budget"): the audio graph's key-unit seek moved its segment back to the video's key frame, so every audio clip from there reached the PCM timeline, which drops at most 4,096 clips per pull. | The audio graph seeks without snapping to a key unit; its decoder clips what precedes the segment. The video graph is unchanged. | `a_seek_far_into_a_long_group_of_pictures_keeps_the_audio` (`src/system/linux/tests.rs`) |
| GStreamer | Any Ogg source aborted the platform helper inside the sandbox (SIGTRAP): `oggdemux`, fed in push mode, starts a seek thread of its own when its input activates, the sandbox refuses it and GLib aborts. Outside the sandbox the same thread called the graph's single-threaded source handler. | The Ogg plugin is no longer loaded; GStreamer reports Ogg as a missing decoder, and Ogg reaches only FFmpeg. | `gstreamer_refuses_ogg_inside_the_sandbox_instead_of_aborting`, with `every_routed_extension_has_its_demuxer_in_both_families` updated (`src/system/linux/tests.rs`) |
| Bundled | A file whose Opus track's decoder cannot open (for example a channel mapping without its table) did not play at all: the open failed with cause 4, while both platform families play the video with the audio notice, as the README promises for unavailable audio. | When the audio cursor fails before the session starts, the video plays with an unqualified audio track. A failed source read stays latched in the broker and still ends the session as a source failure. | `an_opus_track_whose_decoder_cannot_open_plays_the_video_without_audio` (`tests/playback.rs`) |

Each regression test failed before its fix and passes after it: the PCM pulls failed with
the budget errors quoted above (the FFmpeg family's case with the pinned build as a private
build), the Ogg test's child ended by signal 5, and the bundled open failed with "Invalid
data found when processing input". The new tests use an authored Matroska file with raw
I420 video and silent 20 ms Opus frames (`tests/fixtures/matroska.rs`), so they need no
encoder; with neither FFmpeg family installed they cover GStreamer only.

Dead code removed: the GStreamer playback cursor kept its own copy of the seek target and
skipped frames before it in a 4,096-step loop, but the graph already drops those frames
before they are copied, so the check and its loop never ran.

## Validation

`bash scripts/validate.sh --offline --only thumbnail-video` (the bundled build's tests,
then the platform helpers' build one test at a time). The step refuses a `_build`
folder reached through a link, so the pinned FFmpeg build of another checkout was given
read-only through `MIDNIGHT_FFMPEG_PREFIX`, `MIDNIGHT_FFMPEG_SOURCE_ARCHIVE` and
`LIBCLANG_PATH`.

| Step | Before the fixes | After the fixes |
| --- | --- | --- |
| thumbnail-video | PASS, 123 passed | PASS, 128 passed |

The platform helpers' tests also pass with the pinned build as a private FFmpeg build
(`MIDNIGHT_TEST_FFMPEG_DIRS`): 66 unit tests and 8 helper tests. `cargo fmt --all --
--check` and `cargo clippy --all-targets -- -D warnings`, for the default features and for
`--no-default-features --features system,playback-worker`, reported nothing;
`scripts/check-source-size.sh` passed.

## Not changed

- Media Foundation (Windows, not built here): a video pull still allows 4,096 decoded
  samples (`BUDGET` in `src/system/media_foundation/video.rs`), so a seek more than 4,096
  frames past its key frame fails there, which the other families now decode.
- The PCM timeline fills any gap between clips with silence, however long: a crafted
  timestamp jump (a cluster at 10^12 ms) gives silence for decades after the video ends,
  so the session never reaches the end of the media. Each pull stays bounded.
- GStreamer refuses a seek beyond the data of a truncated file ("The demuxer cannot seek
  this source"), which ends the session as failed where FFmpeg reports the end of the
  media. Thumbnails whose sample lies beyond the data fail in every family, because the
  seek lands past the last decodable frame.
- Crafted timestamps that run backwards are forwarded in decode order; the contract asks
  for nondecreasing times until a seek.
- The bundled profile creates a scaling context for every frame (and FFmpeg logs a line
  for each); the platform FFmpeg family caches its scaler. A cost, not a fault.
- Not exercised: the GStreamer ASF path inside the sandbox (no Windows Media encoder
  here). An MP3 track in AVI plays through GStreamer 129 ms later than its ticks, before
  and after these changes alike; MOV and WebM were aligned.
