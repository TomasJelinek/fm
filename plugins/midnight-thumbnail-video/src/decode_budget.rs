//! The work one playback pull may do before it fails: demuxed bytes and decoded frames, as
//! the GStreamer graph budgets pushed bytes, not loop steps. A seek far into a long group of
//! pictures decodes every frame from the key frame before the target, so a step count would
//! fail a valid seek; bytes and frames bound the work by what it costs instead. PCM pulls use
//! the bytes and steps alike: after an audio track ends, or across a stretch without audio,
//! the audio demuxer reads past every packet of the other streams. Media Foundation demuxes on
//! its own threads, so its video pulls count reads and dropped frames, not bytes.
use std::io;

/// Source bytes one pull may demux, including skipped preroll (the GStreamer graph's
/// push budget).
#[cfg_attr(
    all(windows, not(feature = "bundled"), not(test)),
    expect(dead_code, reason = "Media Foundation counts no bytes")
)]
pub(crate) const READ_BYTES: u64 = 256 * 1024 * 1024;
/// Frames before the seek target one pull may decode and drop: 18 minutes at 60 frames per
/// second, a group of pictures longer than any encoder's default.
pub(crate) const SKIPPED_FRAMES: u32 = 64 * 1024;
/// Loop steps (packet reads, sends and receives) one pull may take: a last guard against a
/// demuxer or decoder that makes no progress, well above what the two budgets above allow.
pub(crate) const STEPS: u32 = 1024 * 1024;

#[derive(Default)]
pub(crate) struct DecodeBudget {
    #[cfg_attr(
        all(windows, not(feature = "bundled"), not(test)),
        expect(dead_code, reason = "Media Foundation counts no bytes")
    )]
    bytes: u64,
    skipped: u32,
    steps: u32,
}

impl DecodeBudget {
    /// Count one loop step.
    pub(crate) fn step(&mut self) -> io::Result<()> {
        self.steps += 1;
        check(self.steps > STEPS)
    }

    /// Count `bytes` of demuxed source.
    #[cfg_attr(
        all(windows, not(feature = "bundled"), not(test)),
        expect(dead_code, reason = "Media Foundation counts no bytes")
    )]
    pub(crate) fn read(&mut self, bytes: u64) -> io::Result<()> {
        self.bytes = self.bytes.saturating_add(bytes);
        check(self.bytes > READ_BYTES)
    }

    /// Count one decoded frame dropped before the seek target.
    pub(crate) fn skip(&mut self) -> io::Result<()> {
        self.skipped += 1;
        check(self.skipped > SKIPPED_FRAMES)
    }
}

fn check(exhausted: bool) -> io::Result<()> {
    if exhausted {
        Err(io::Error::other("Video decode work budget exhausted"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_group_of_pictures_fits_where_4096_steps_did_not() {
        // A seek ten minutes into a 30 fps stream with one key frame: 18,000 frames, each
        // a read, a send and a receive, with an audio packet between them.
        let mut budget = DecodeBudget::default();
        for _ in 0..18_000 {
            for _ in 0..4 {
                budget.step().unwrap();
            }
            budget.read(2_000).unwrap();
            budget.skip().unwrap();
        }
    }

    #[test]
    fn each_budget_ends_the_pull() {
        let mut budget = DecodeBudget::default();
        budget.read(READ_BYTES).unwrap();
        assert!(budget.read(1).is_err());

        let mut budget = DecodeBudget::default();
        for _ in 0..SKIPPED_FRAMES {
            budget.skip().unwrap();
        }
        assert!(budget.skip().is_err());

        let mut budget = DecodeBudget::default();
        for _ in 0..STEPS {
            budget.step().unwrap();
        }
        let error = budget.step().unwrap_err();
        assert_eq!(error.to_string(), "Video decode work budget exhausted");
    }
}
