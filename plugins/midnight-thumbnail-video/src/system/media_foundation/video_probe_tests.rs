//! Stage costs of Media Foundation playback per frame: an ignored probe for the release
//! profile, `cargo test --release --no-default-features --features system --lib
//! measure_media_foundation_stages -- --ignored --nocapture`, with the clip in
//! `MIDNIGHT_VIDEO_PROBE_CLIP`, output bounds in `MIDNIGHT_VIDEO_PROBE_BOUNDS` (for example
//! `1920x1080,1280x720`) and at most `MIDNIGHT_VIDEO_PROBE_FRAMES` frames (300). With
//! `MIDNIGHT_VIDEO_PROBE_RATE` (frames per second) each read waits for its frame's due time, as
//! playback does, instead of decoding as fast as the decoder can. `MIDNIGHT_VIDEO_PROBE_THREADS`
//! replaces the decoder's worker threads that the reader chose (`-1` lets the decoder choose).
//! Decoding is the process CPU time around each `ReadSample`, because Media Foundation decodes
//! on its own threads; conversion is the thread CPU time around each conversion. No clip is
//! kept in the tree. Measurements: docs/verification/2026-12-04-video-playback-speed.md.
use super::{
    super::{Answer, Command, Platform, remote::Remote},
    DecodeBudget, OutputBounds, VideoReader,
};
use std::{
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::FILETIME,
    System::Threading::{GetCurrentProcess, GetCurrentThread, GetProcessTimes, GetThreadTimes},
};

fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// User plus kernel time of this process.
fn process_time() -> Duration {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: valid output pointers and the current process's pseudo handle.
    unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) }.unwrap();
    Duration::from_nanos((ticks(*kernel) + ticks(*user)) * 100)
}

/// User plus kernel time of the calling thread.
fn thread_time() -> Duration {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: valid output pointers and the current thread's pseudo handle.
    unsafe { GetThreadTimes(GetCurrentThread(), created, exited, kernel, user) }.unwrap();
    Duration::from_nanos((ticks(*kernel) + ticks(*user)) * 100)
}

/// Conversion alone, on a synthetic limited-range BT.709 NV12 frame, without a decoder
/// competing for the core: thread CPU time per frame for each source size and bound, the output
/// allocation reused as in playback.
#[test]
#[ignore = "probe: run with --release"]
fn measure_conversion() {
    use super::super::convert::{Format, Layout, Matrix, convert_into};
    let cases = [
        ((1920, 1080, 1088), (1920, 1080)),
        ((1920, 1080, 1088), (1600, 900)),
        ((1920, 1080, 1088), (1280, 720)),
        ((3840, 2160, 2160), (1920, 1080)),
        ((3840, 2160, 2160), (1280, 720)),
    ];
    for ((width, height, rows), bound) in cases {
        let format = Format {
            layout: Layout::Nv12,
            rows,
            stride: width,
            left: 0,
            top: 0,
            width,
            height,
            matrix: Matrix::Bt709,
            full_range: false,
            transfer_709: true,
            rotation: 0,
        };
        let length = (width * rows + width * rows.div_ceil(2)) as usize;
        let buffer: Vec<u8> = (0..length)
            .map(|index| (index.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let mut rgba = Vec::new();
        convert_into(&buffer, &format, bound, &mut rgba).unwrap();
        let frames = 60;
        let start = thread_time();
        for _ in 0..frames {
            convert_into(&buffer, &format, bound, &mut rgba).unwrap();
        }
        println!(
            "convert {width}x{height} within {}x{}: {:.2} ms CPU per frame",
            bound.0,
            bound.1,
            per_frame(thread_time() - start, frames)
        );
    }
}

#[derive(Default)]
struct Totals {
    frames: u32,
    decode_cpu: Duration,
    decode_wall: Duration,
    /// Per bound: (output size, conversion CPU, conversion wall).
    convert: Vec<((u32, u32), Duration, Duration)>,
}

fn per_frame(total: Duration, frames: u32) -> f64 {
    total.as_secs_f64() * 1000.0 / f64::from(frames.max(1))
}

#[test]
#[ignore = "probe: needs a clip in MIDNIGHT_VIDEO_PROBE_CLIP; run with --release"]
fn measure_media_foundation_stages() {
    let Ok(clip) = std::env::var("MIDNIGHT_VIDEO_PROBE_CLIP") else {
        eprintln!("MIDNIGHT_VIDEO_PROBE_CLIP is not set");
        return;
    };
    let bounds: Vec<OutputBounds> = std::env::var("MIDNIGHT_VIDEO_PROBE_BOUNDS")
        .unwrap_or_else(|_| "1920x1080".into())
        .split(',')
        .map(|bound| {
            let (width, height) = bound.split_once('x').expect("WIDTHxHEIGHT");
            OutputBounds {
                width: width.parse().unwrap(),
                height: height.parse().unwrap(),
            }
        })
        .collect();
    let limit: u32 = std::env::var("MIDNIGHT_VIDEO_PROBE_FRAMES")
        .ok()
        .and_then(|frames| frames.parse().ok())
        .unwrap_or(300);
    let rate: Option<f64> = std::env::var("MIDNIGHT_VIDEO_PROBE_RATE")
        .ok()
        .and_then(|rate| rate.parse().ok());
    let threads: Option<i32> = std::env::var("MIDNIGHT_VIDEO_PROBE_THREADS")
        .ok()
        .and_then(|threads| threads.parse().ok());
    let bytes = std::fs::read(&clip).unwrap();
    let totals = Arc::new(Mutex::new(Totals::default()));
    let shared = totals.clone();
    let mut remote = Remote::spawn(bytes.len() as u64, move |reads, commands, replies| {
        let platform = Platform::start();
        while let Ok(command) = commands.recv() {
            let answer = match (&platform, command) {
                (Ok(_), Command::Next(_)) => (|| {
                    let mut reader = VideoReader::open(&reads, bounds[0])?;
                    if let Some(threads) = threads {
                        super::limit_threads(&reader.reader, threads);
                    }
                    let mut totals = shared.lock().unwrap();
                    totals.convert = bounds
                        .iter()
                        .map(|_| ((0, 0), Duration::ZERO, Duration::ZERO))
                        .collect();
                    // Media Foundation keeps decoding on its own threads while this thread
                    // converts, so decoding is the process time minus the conversions'.
                    let start = process_time();
                    let mut converting = Duration::ZERO;
                    // One allocation per bound, handed back as playback does.
                    let mut spares: Vec<Vec<u8>> = bounds.iter().map(|_| Vec::new()).collect();
                    let started = Instant::now();
                    while totals.frames < limit {
                        if let Some(rate) = rate {
                            let due =
                                started + Duration::from_secs_f64(f64::from(totals.frames) / rate);
                            std::thread::sleep(due.saturating_duration_since(Instant::now()));
                        }
                        let wall = Instant::now();
                        let Some((sample, time)) = reader.read(&mut DecodeBudget::default())?
                        else {
                            break;
                        };
                        totals.decode_wall += wall.elapsed();
                        let stages = bounds.iter().zip(totals.convert.iter_mut());
                        for ((bound, stage), spare) in stages.zip(spares.iter_mut()) {
                            reader.output = (bound.width, bound.height);
                            let rgba = std::mem::take(spare);
                            let (cpu, wall) = (thread_time(), Instant::now());
                            let frame = reader.frame(&sample, time, rgba)?;
                            let spent = thread_time() - cpu;
                            stage.1 += spent;
                            converting += spent;
                            stage.2 += wall.elapsed();
                            stage.0 = (frame.width, frame.height);
                            *spare = frame.rgba;
                        }
                        totals.frames += 1;
                    }
                    totals.decode_cpu = (process_time() - start).saturating_sub(converting);
                    Ok(Answer::Closed)
                })(),
                (_, Command::Close) => Ok(Answer::Closed),
                (Err(error), _) => Err(io::Error::new(error.kind(), error.to_string())),
                _ => Err(io::Error::other("unexpected probe command")),
            };
            if !replies.send(answer) {
                break;
            }
        }
        drop(platform);
    })
    .unwrap();
    let mut source = io::Cursor::new(bytes);
    remote.call(&mut source, Command::Next(Vec::new())).unwrap();
    let _ = remote.call(&mut source, Command::Close);
    let totals = totals.lock().unwrap();
    println!("clip: {clip}");
    println!(
        "frames {}: decode {:.2} ms CPU, waiting for a sample {:.2} ms wall per frame",
        totals.frames,
        per_frame(totals.decode_cpu, totals.frames),
        per_frame(totals.decode_wall, totals.frames)
    );
    for ((width, height), cpu, wall) in &totals.convert {
        println!(
            "convert to {width}x{height}: {:.2} ms CPU, {:.2} ms wall per frame",
            per_frame(*cpu, totals.frames),
            per_frame(*wall, totals.frames)
        );
    }
}
