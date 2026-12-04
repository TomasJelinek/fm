//! Pace a worker-owned video stream against the native audio or monotonic clock.
use crate::{
    AudioSink, AudioVolume, MAX_HOST_FRAMES, MAX_PCM_BLOCK_FRAMES, PCM_RATE, PcmAdmission,
    Playback, PlaybackEpoch, PlaybackSnapshot, PlaybackState, SeekRequest,
    video_transport::{
        AudioDemand, AudioTrack, PullCredit, PullResult, VideoFrame, VideoIdentity, VideoMetadata,
    },
};
use std::{
    collections::VecDeque,
    io,
    num::NonZeroU16,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const VIDEO_QUEUE: usize = 4;
/// Sound buffered (in the host and on the device) below which a playing session asks the
/// decoder for PCM alone: 500 ms. The helper sends a pull's PCM after its video frames, so
/// a pull for frames that take longer to decode than the sound buffered would leave the
/// device without sound. A PCM-only pull takes the helper's audio decoder a few
/// milliseconds, so sound is refilled first and frames are asked for with this much ahead.
const SOUND_AHEAD: usize = PCM_RATE as usize / 2;
// The host queue alone can hold it, so frames are asked for again once it is full.
const _: () = assert!(SOUND_AHEAD <= MAX_HOST_FRAMES);
/// The furthest frames are presented ahead of the audio clock.
const MAX_LEAD: Duration = Duration::from_millis(40);
/// Times the default output is opened again after losing it without playing a frame
/// on the reopened one in between; then the video continues without sound.
const AUDIO_REOPENS: u8 = 3;

/// Opens the native output for a qualified audio track, on the playback thread.
pub type OpenAudio = Box<dyn FnMut() -> io::Result<Box<dyn AudioSink>>>;

pub enum DecoderRequest {
    Pull(PullCredit),
    Seek(Duration),
}

pub enum DecoderReply {
    Pulled(PullResult),
    Sought(VideoIdentity),
}

pub struct VideoTick {
    pub identity: VideoIdentity,
    pub epoch: PlaybackEpoch,
    pub playback: PlaybackSnapshot,
    pub frame: Option<VideoFrame>,
    /// While playing, how far the next queued frame lies ahead of the clock: the worker can
    /// sleep until it is due instead of polling.
    pub next_frame: Option<Duration>,
    pub buffering: bool,
    pub finished: bool,
}

/// The clock frames are presented by. The audio clock advances only when the device takes a
/// period of samples (10 ms for shared Windows output), so a frame due between two advances
/// would wait up to a period for the next one, and frames of a 60 fps video would come
/// unevenly. While playing, this clock runs on monotonic time from its previous reading, never
/// behind the audio clock and never further ahead of it than the audio clock's last advance
/// (at most `MAX_LEAD`): a stalled device holds the picture within one period of the sound.
#[derive(Default)]
struct PresentationClock {
    /// The previous reading and when it was taken.
    reading: Option<(Duration, Instant)>,
    /// The audio clock as last seen, and how far its last advance moved it.
    audio: Duration,
    advance: Duration,
}

impl PresentationClock {
    fn read(&mut self, playback: &PlaybackSnapshot, now: Instant) -> Duration {
        let position = playback.position;
        if playback.state != PlaybackState::Playing {
            *self = Self::default();
            return position;
        }
        let Some((reading, at)) = self.reading else {
            *self = Self {
                reading: Some((position, now)),
                audio: position,
                advance: Duration::ZERO,
            };
            return position;
        };
        if position != self.audio {
            self.advance = position.saturating_sub(self.audio).min(MAX_LEAD);
            self.audio = position;
        }
        let presented = reading
            .saturating_add(now.saturating_duration_since(at))
            .clamp(position, position.saturating_add(self.advance));
        self.reading = Some((presented, now));
        presented
    }
}

enum Active {
    Pull {
        epoch: PlaybackEpoch,
        expected_pcm: bool,
    },
    Seek(SeekRequest),
}

pub struct VideoSession {
    identity: VideoIdentity,
    metadata: VideoMetadata,
    player: Playback,
    open_audio: OpenAudio,
    /// Reopens since the last one that played.
    reopens: u8,
    audio_notice: Option<String>,
    pending_seek: Option<SeekRequest>,
    active: Option<Active>,
    queued: VecDeque<VideoFrame>,
    clock: PresentationClock,
    preview: bool,
    ever_presented_frame: bool,
    eof: bool,
    audio_ended: bool,
    finished: bool,
}

impl VideoSession {
    /// Open audio output for a qualified track, played at the level `volume` holds.
    /// `open_audio` opens it again if the device goes away during playback.
    pub fn new(
        identity: VideoIdentity,
        metadata: VideoMetadata,
        volume: Arc<AudioVolume>,
        open_audio: impl FnMut() -> io::Result<Box<dyn AudioSink>> + 'static,
    ) -> Self {
        let mut open_audio: OpenAudio = Box::new(open_audio);
        let (player, audio_notice) = match metadata.audio {
            AudioTrack::Qualified => {
                match open_audio()
                    .and_then(|sink| Playback::with_audio_volume(Duration::ZERO, sink, volume))
                {
                    Ok(player) => (player, None),
                    Err(error) => (
                        Playback::video_only(Duration::ZERO),
                        Some(format!("Audio output unavailable: {error}")),
                    ),
                }
            }
            AudioTrack::Unqualified => (
                Playback::video_only(Duration::ZERO),
                Some("This video’s audio codec is unavailable.".into()),
            ),
            AudioTrack::Absent => (Playback::video_only(Duration::ZERO), None),
        };
        Self {
            identity,
            metadata,
            player,
            open_audio,
            reopens: 0,
            audio_notice,
            pending_seek: None,
            active: None,
            queued: VecDeque::with_capacity(VIDEO_QUEUE),
            clock: PresentationClock::default(),
            preview: true,
            ever_presented_frame: false,
            eof: false,
            audio_ended: false,
            finished: false,
        }
    }

    /// Why the video plays without sound, once: when it opened, or since the session
    /// lost its output.
    pub fn take_audio_notice(&mut self) -> Option<String> {
        self.audio_notice.take()
    }

    /// Whether the session has an audio output, so a volume change can be heard.
    pub fn plays_audio(&self) -> bool {
        self.player.snapshot().audio.is_some()
    }

    pub fn play(&mut self, now: Instant) -> io::Result<()> {
        if self.finished {
            self.seek(Duration::ZERO)?;
        }
        if let Err(error) = self.player.play(now) {
            self.recover(error)?;
            // The replacement is seeking: play once its seek is acknowledged.
            self.player.play(now)?;
        }
        Ok(())
    }

    pub fn pause(&mut self, now: Instant) -> io::Result<()> {
        let seek = match self.player.pause(now) {
            Ok(seek) => seek,
            Err(error) => {
                self.recover(error)?;
                self.player.pause(now)?
            }
        };
        if let Some(seek) = seek {
            self.queue_seek(seek);
        }
        Ok(())
    }

    pub fn seek(&mut self, position: Duration) -> io::Result<PlaybackEpoch> {
        let position = self
            .metadata
            .duration
            .map_or(position, |end| position.min(end));
        let seek = match self.player.seek(position) {
            Ok(seek) => seek,
            Err(error) => {
                self.recover(error)?;
                self.player.seek(position)?
            }
        };
        self.queue_seek(seek);
        Ok(seek.epoch)
    }

    /// Keep the video going when its audio device goes away (unplugged headphones, a
    /// removed USB headset): open the default output again and continue from the last
    /// confirmed position, or continue without sound if none opens or the output was
    /// lost [`AUDIO_REOPENS`] times without playing in between. Any other failure, and
    /// any failure of video-only playback, is returned.
    fn recover(&mut self, error: io::Error) -> io::Result<()> {
        let playback = self.player.snapshot();
        if error.kind() != io::ErrorKind::NotConnected
            || playback.state != PlaybackState::Faulted
            || playback.audio.is_none()
        {
            return Err(error);
        }
        let reopened = if self.reopens < AUDIO_REOPENS {
            self.reopens += 1;
            (self.open_audio)().and_then(|sink| self.player.replace_output(Some(sink)))
        } else {
            Err(error)
        };
        let seek = match reopened {
            Ok(seek) => seek,
            Err(failure) => {
                let seek = self.player.replace_output(None)?;
                self.audio_notice = Some(format!("Audio output unavailable: {failure}"));
                seek
            }
        };
        self.queue_seek(seek);
        Ok(())
    }

    fn queue_seek(&mut self, seek: SeekRequest) {
        self.pending_seek = Some(seek);
        self.queued.clear();
        self.preview = true;
        self.eof = false;
        self.audio_ended = false;
        self.finished = false;
    }

    /// The transport owner services the one active request, including all source
    /// reads, before sending the next. Rapid seeks replace the queued intent. The first
    /// picture since opening or a seek is asked for alone; after it, a playing session
    /// asks for frames only with `SOUND_AHEAD` of sound buffered, and for PCM alone below.
    /// A pull asks for one frame: the helper answers only after all of a pull's frames, so
    /// the first frames of a larger pull came late on a busy machine and were skipped.
    pub fn next_request(&mut self) -> Option<DecoderRequest> {
        if self.active.is_some() {
            return None;
        }
        if let Some(seek) = self.pending_seek.take() {
            self.active = Some(Active::Seek(seek));
            return Some(DecoderRequest::Seek(seek.position));
        }
        let state = self.player.snapshot();
        if self.eof || state.state == PlaybackState::Seeking {
            return None;
        }
        let playing = state.state == PlaybackState::Playing;
        if !(playing || self.preview && self.queued.is_empty()) {
            return None;
        }
        let audio = if state.audio.is_some() && !self.audio_ended {
            let count = (MAX_HOST_FRAMES - state.host_queued_frames).min(MAX_PCM_BLOCK_FRAMES);
            // Zero PCM credit selects explicit discard at the worker. Wait for
            // space here so audio media is never skipped under backpressure.
            AudioDemand::Frames(NonZeroU16::new(count as u16)?)
        } else {
            AudioDemand::Discard
        };
        let buffered =
            state.host_queued_frames + state.audio.map_or(0, |device| device.queued_frames);
        let video_frames = if self.preview {
            u8::from(self.queued.is_empty())
        } else if matches!(audio, AudioDemand::Frames(_)) && buffered < SOUND_AHEAD {
            0
        } else {
            u8::from(self.queued.len() < VIDEO_QUEUE)
        };
        if video_frames == 0 && matches!(audio, AudioDemand::Discard) {
            return None;
        }
        self.active = Some(Active::Pull {
            epoch: state.epoch,
            expected_pcm: matches!(audio, AudioDemand::Frames(_)),
        });
        Some(DecoderRequest::Pull(PullCredit {
            video_frames,
            audio,
        }))
    }

    pub fn accept(&mut self, reply: DecoderReply, now: Instant) -> io::Result<()> {
        let session = match &reply {
            DecoderReply::Pulled(result) => result.identity.session,
            DecoderReply::Sought(identity) => identity.session,
        };
        if session != self.identity.session {
            return Ok(());
        }
        match (self.active.take(), reply) {
            (Some(Active::Seek(seek)), DecoderReply::Sought(identity)) => {
                if identity.epoch == self.identity.epoch {
                    return Err(invalid("decoder did not advance its seek epoch"));
                }
                self.identity = identity;
                if let Err(error) = self.player.acknowledge_seek(seek.epoch, now) {
                    self.recover(error)?;
                }
            }
            (
                Some(Active::Pull {
                    epoch,
                    expected_pcm,
                }),
                DecoderReply::Pulled(result),
            ) => {
                if result.identity != self.identity {
                    return Err(invalid("decoder replied to a different seek epoch"));
                }
                if self.player.snapshot().epoch != epoch {
                    return Ok(());
                }
                if self.queued.len() + result.frames.len() > VIDEO_QUEUE {
                    return Err(invalid("decoder exceeded the reserved video queue"));
                }
                if let Some(pcm) = result.pcm {
                    match self
                        .player
                        .enqueue_pcm(epoch, pcm.first_frame, pcm.samples)?
                    {
                        PcmAdmission::Queued => {}
                        _ => return Err(invalid("decoder exceeded the reserved PCM queue")),
                    }
                } else if expected_pcm {
                    // An accepted positive credit returns one complete block
                    // until this epoch's audio track reaches EOF.
                    self.audio_ended = true;
                }
                self.queued.extend(result.frames);
                self.eof = result.end_of_media;
            }
            _ => return Err(invalid("unexpected decoder reply")),
        }
        Ok(())
    }

    pub fn tick(&mut self, now: Instant, cancelled: &AtomicBool) -> io::Result<VideoTick> {
        match self.step(now, cancelled) {
            // A cancelled session closes its output, which can fail the same way.
            Err(error) if !cancelled.load(Ordering::Acquire) => {
                self.recover(error)?;
                self.step(now, cancelled)
            }
            result => result,
        }
    }

    fn step(&mut self, now: Instant, cancelled: &AtomicBool) -> io::Result<VideoTick> {
        let mut playback = self.player.pump(now, cancelled)?;
        if self.reopens != 0 && playback.audio.is_some_and(|clock| clock.played_frames != 0) {
            self.reopens = 0;
        }
        let presented = self.clock.read(&playback, now);
        let mut frame = None;
        if playback.state != PlaybackState::Seeking && !self.finished {
            if self.preview {
                frame = self.queued.pop_front();
                self.preview = frame.is_none();
            }
            while self
                .queued
                .front()
                .is_some_and(|front| front.presentation <= presented)
            {
                frame = self.queued.pop_front();
            }
            self.ever_presented_frame |= frame.is_some();
            if self.eof && self.preview {
                if !self.ever_presented_frame {
                    return Err(invalid("Video contains no decodable frames"));
                }
                // An empty seek preview has no frame interval to retain. Stop
                // and discard final PCM even while paused; replay still seeks
                // through the decoder before admitting another generation.
                self.player.finish_at_eof()?;
                playback = self.player.snapshot();
                self.finished = true;
            } else {
                let audio_drained = playback.host_queued_frames == 0
                    && playback.audio.is_none_or(|audio| audio.queued_frames == 0);
                // EOF may accompany the final PCM block. Drain it, then let the
                // monotonic clock retain the last video frame for its full interval.
                if (self.audio_ended || self.eof) && audio_drained {
                    self.player.begin_video_tail(now)?;
                }
                if self.eof
                    && self.queued.is_empty()
                    && audio_drained
                    && playback.state == PlaybackState::Playing
                    && self
                        .metadata
                        .duration
                        .is_none_or(|end| playback.position >= end)
                {
                    self.pause(now)?;
                    playback = self.player.snapshot();
                    self.finished = playback.state == PlaybackState::Paused;
                }
            }
        }
        let next_frame = self
            .queued
            .front()
            .filter(|_| playback.state == PlaybackState::Playing && !self.finished)
            .map(|front| front.presentation.saturating_sub(presented));
        Ok(VideoTick {
            identity: self.identity,
            epoch: playback.epoch,
            playback,
            frame,
            next_frame,
            buffering: !self.finished && self.preview && playback.state == PlaybackState::Playing,
            finished: self.finished,
        })
    }

    pub fn close(&mut self) -> io::Result<()> {
        self.queued.clear();
        self.player.close()
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
#[path = "video_session_tests.rs"]
mod tests;
