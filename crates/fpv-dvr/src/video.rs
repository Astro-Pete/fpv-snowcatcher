//! Video recording: the decoded picture, H.264 encoded on its own thread, into crash-safe fragmented MP4 files.
//!
//! The live picture never waits for the recorder: pictures are handed over through a short queue and dropped (and
//! counted) if the encoder falls behind. A fragment is written about once a second, so a crash, a pulled card or a
//! flat battery loses at most about a second. Files are split before 4 GB (FAT32 cards) and the recording stops
//! cleanly, with a message, when the disk is nearly full or goes away.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use openh264::OpenH264API;
use openh264::encoder::{
    BitRate, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, RateControlMode,
};
use openh264::formats::{RgbaSliceU8, YUVBuffer};

use crate::mp4::{Geometry, Mp4Writer, Sample};

/// Recording quality: the H.264 bitrate, and so the file size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Quality {
    #[default]
    High,
    Medium,
    Low,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::High, Quality::Medium, Quality::Low];

    pub fn bits_per_second(self) -> u32 {
        match self {
            Quality::High => 8_000_000,
            Quality::Medium => 4_000_000,
            Quality::Low => 2_000_000,
        }
    }

    /// Approximate file size per hour of recording.
    pub fn gb_per_hour(self) -> f64 {
        f64::from(self.bits_per_second()) / 8.0 * 3600.0 / 1e9
    }

    pub fn name(self) -> &'static str {
        match self {
            Quality::High => "High",
            Quality::Medium => "Medium",
            Quality::Low => "Low",
        }
    }
}

/// Start a new file before this size (FAT32 allows 4 GiB - 1).
const SPLIT_BYTES: u64 = 3_900_000_000;
/// Refuse to start, or stop, below this much free space.
pub const MIN_FREE_BYTES: u64 = 300_000_000;
/// The MP4 clock: 60000 ticks a second fits 59.94 (1001) and 50 (1200) exactly.
const TIMESCALE: u32 = 60_000;
/// Pictures waiting for the encoder (~130 ms at 60 a second).
const QUEUE: usize = 8;

#[derive(Clone, Debug, Default)]
pub struct RecorderStats {
    /// Pictures written / dropped because the encoder was behind.
    pub frames: u64,
    pub dropped: u64,
    /// Bytes written, all files.
    pub bytes: u64,
    /// The file being written.
    pub file: Option<PathBuf>,
    pub files: u32,
    /// Set when the recording stopped by itself (disk full, card removed, ...).
    pub error: Option<String>,
    pub running: bool,
}

struct Pic {
    rgba: Vec<u8>,
    width: usize,
    height: usize,
    at: Instant,
}

pub struct Recorder {
    tx: Option<Sender<Pic>>,
    pool: Receiver<Vec<u8>>,
    stats: Arc<Mutex<RecorderStats>>,
    thread: Option<JoinHandle<()>>,
    started: Instant,
    dropped: u64,
}

/// Free space on the disk holding `dir`.
pub fn free_space(dir: &Path) -> Option<u64> {
    fs4::available_space(dir).ok()
}

/// `FPV_2026-12-10_14-03-22_R8`: the file name stem for a recording starting now.
pub fn file_stem(label: &str) -> String {
    let t = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S");
    let label: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if label.is_empty() {
        format!("FPV_{t}")
    } else {
        format!("FPV_{t}_{label}")
    }
}

impl Recorder {
    /// Starts recording into `dir` (created if missing). `label`: goes into the file name (the channel).
    pub fn start(dir: &Path, label: &str, quality: Quality) -> Result<Recorder, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot use {}: {e}", dir.display()))?;
        if let Some(free) = free_space(dir)
            && free < MIN_FREE_BYTES
        {
            return Err(format!(
                "only {:.0} MB free on the recording disk",
                free as f64 / 1e6
            ));
        }
        // the first file is created here, so a folder that cannot be written fails at once
        let stem = file_stem(label);
        let first = unique(dir, &stem, 1);
        File::create(&first).map_err(|e| format!("cannot write to {}: {e}", dir.display()))?;
        let (tx, rx) = bounded::<Pic>(QUEUE);
        let (pool_tx, pool) = bounded::<Vec<u8>>(QUEUE + 2);
        let stats = Arc::new(Mutex::new(RecorderStats {
            running: true,
            ..Default::default()
        }));
        let st = stats.clone();
        let dir = dir.to_path_buf();
        let thread = std::thread::Builder::new()
            .name("dvr-encode".into())
            .spawn(move || {
                let r = encode_loop(&rx, &pool_tx, &st, &dir, &stem, first, quality);
                let mut s = st.lock().unwrap();
                s.running = false;
                if let Err(e) = r {
                    log::warn!("recording stopped: {e}");
                    s.error = Some(e);
                }
            })
            .map_err(|e| e.to_string())?;
        log::info!("recording started ({} quality)", quality.name());
        Ok(Recorder {
            tx: Some(tx),
            pool,
            stats,
            thread: Some(thread),
            started: Instant::now(),
            dropped: 0,
        })
    }

    /// Hands a picture (RGBA) to the encoder; never waits. False once the recording has stopped by itself.
    pub fn push(&mut self, rgba: &[u8], width: usize, height: usize) -> bool {
        let Some(tx) = &self.tx else { return false };
        let mut buf = self.pool.try_recv().unwrap_or_default();
        buf.clear();
        buf.extend_from_slice(rgba);
        match tx.try_send(Pic {
            rgba: buf,
            width,
            height,
            at: Instant::now(),
        }) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                self.dropped += 1;
                self.stats.lock().unwrap().dropped = self.dropped;
                true
            }
            Err(TrySendError::Disconnected(_)) => {
                self.tx = None;
                false
            }
        }
    }

    pub fn stats(&self) -> RecorderStats {
        self.stats.lock().unwrap().clone()
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Finishes the file (the last fragment is written) and waits for the encoder.
    pub fn stop(mut self) -> RecorderStats {
        self.finish();
        self.stats()
    }

    fn finish(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
            let s = self.stats();
            log::info!(
                "recording stopped after {:.1} s: {} pictures written, {} dropped (encoder behind), {:.1} MB",
                self.started.elapsed().as_secs_f64(),
                s.frames,
                s.dropped,
                s.bytes as f64 / 1e6
            );
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.finish();
    }
}

/// `stem.mp4`, or `stem_2.mp4` and on for the later parts, never overwriting a file.
fn unique(dir: &Path, stem: &str, part: u32) -> PathBuf {
    let base = if part <= 1 {
        stem.to_string()
    } else {
        format!("{stem}_part{part}")
    };
    let mut p = dir.join(format!("{base}.mp4"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{base}-{n}.mp4"));
        n += 1;
    }
    p
}

fn new_encoder(quality: Quality, fps: f32) -> Result<Encoder, String> {
    let cfg = EncoderConfig::new()
        .bitrate(BitRate::from_bps(quality.bits_per_second()))
        .rate_control_mode(RateControlMode::Bitrate)
        .max_frame_rate(FrameRate::from_hz(fps))
        .skip_frames(false)
        .intra_frame_period(IntraFramePeriod::from_num_frames(fps.round() as u32)) // a key picture a second
        .num_threads(2);
    Encoder::with_api_config(OpenH264API::from_source(), cfg)
        .map_err(|e| format!("H.264 encoder: {e}"))
}

/// NAL units of an encoded picture, without start codes.
fn nal_units(bs: &openh264::encoder::EncodedBitStream) -> Vec<Vec<u8>> {
    let mut v = Vec::new();
    for l in 0..bs.num_layers() {
        let layer = bs.layer(l).unwrap();
        for n in 0..layer.nal_count() {
            let nal = layer.nal_unit(n).unwrap();
            let body = if nal.starts_with(&[0, 0, 0, 1]) {
                &nal[4..]
            } else if nal.starts_with(&[0, 0, 1]) {
                &nal[3..]
            } else {
                nal
            };
            if !body.is_empty() {
                v.push(body.to_vec());
            }
        }
    }
    v
}

struct Open {
    w: Mp4Writer<BufWriter<File>>,
    path: PathBuf,
    width: usize,
    height: usize,
    tick: u64,
    t0: Instant,
    last: u64,
    last_sync: Instant,
}

#[allow(clippy::too_many_arguments)]
fn encode_loop(
    rx: &Receiver<Pic>,
    pool: &Sender<Vec<u8>>,
    stats: &Mutex<RecorderStats>,
    dir: &Path,
    stem: &str,
    first: PathBuf,
    quality: Quality,
) -> Result<(), String> {
    let mut enc: Option<Encoder> = None;
    let mut yuv: Option<YUVBuffer> = None;
    let mut cur: Option<Open> = None;
    let mut first = Some(first);
    let mut part = 1u32;
    let mut written_before = 0u64;
    let mut t_free = Instant::now();
    let result = (|| -> Result<(), String> {
        while let Ok(pic) = rx.recv() {
            let (w, h) = (pic.width, pic.height);
            // a new picture size (PAL <-> NTSC) or a full file: finish this one, start the next
            let split = cur
                .as_ref()
                .is_some_and(|c| c.width != w || c.height != h || c.w.bytes >= SPLIT_BYTES);
            if split {
                let c = cur.take().unwrap();
                written_before += c.w.bytes;
                let end = c.last + c.tick;
                c.w.finish(end)
                    .map_err(|e| format!("writing {}: {e}", c.path.display()))?;
                part += 1;
            }
            if cur.is_none() {
                let fps = if h >= 576 { 50.0 } else { 60_000.0 / 1001.0 };
                let tick = if h >= 576 { 1200 } else { 1001 };
                let mut e = new_encoder(quality, fps)?;
                let mut buf = YUVBuffer::new(w, h);
                buf.read_rgba8(RgbaSliceU8::new(&pic.rgba, (w, h)));
                let bs = e.encode(&buf).map_err(|e| format!("H.264 encoder: {e}"))?;
                let nals = nal_units(&bs);
                let sps = nals.iter().find(|n| n[0] & 0x1f == 7).cloned();
                let pps = nals.iter().find(|n| n[0] & 0x1f == 8).cloned();
                let (Some(sps), Some(pps)) = (sps, pps) else {
                    return Err("H.264 encoder gave no parameter sets".into());
                };
                let path = first.take().unwrap_or_else(|| unique(dir, stem, part));
                let f = File::create(&path)
                    .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
                let mut wtr = Mp4Writer::new(
                    BufWriter::with_capacity(1 << 20, f),
                    TIMESCALE,
                    Geometry::analog_4_3(w as u16, h as u16),
                    &sps,
                    &pps,
                )
                .map_err(|e| format!("writing {}: {e}", path.display()))?;
                let pic_nals: Vec<Vec<u8>> = nals
                    .into_iter()
                    .filter(|n| !matches!(n[0] & 0x1f, 7 | 8))
                    .collect();
                wtr.push(Sample {
                    nals: pic_nals,
                    time: 0,
                    key: true,
                })
                .map_err(|e| format!("writing {}: {e}", path.display()))?;
                log::info!("recording to {}", path.display());
                {
                    let mut s = stats.lock().unwrap();
                    s.file = Some(path.clone());
                    s.files += 1;
                    s.frames += 1;
                }
                cur = Some(Open {
                    w: wtr,
                    path,
                    width: w,
                    height: h,
                    tick,
                    t0: pic.at,
                    last: 0,
                    last_sync: Instant::now(),
                });
                enc = Some(e);
                yuv = Some(buf);
                let _ = pool.try_send(pic.rgba);
                continue;
            }
            let c = cur.as_mut().unwrap();
            let e = enc.as_mut().unwrap();
            let buf = yuv.as_mut().unwrap();
            buf.read_rgba8(RgbaSliceU8::new(&pic.rgba, (w, h)));
            let _ = pool.try_send(pic.rgba);
            // time from when the picture arrived, on the frame grid: dropped pictures and signal gaps keep the
            // timing true (the picture before is simply shown longer)
            let since = pic.at.duration_since(c.t0).as_secs_f64();
            let slot = (since * f64::from(TIMESCALE) / c.tick as f64).round() as u64 * c.tick;
            let time = slot.max(c.last + c.tick);
            let bs = e.encode(buf).map_err(|e| format!("H.264 encoder: {e}"))?;
            let key = matches!(bs.frame_type(), FrameType::IDR | FrameType::I);
            if matches!(bs.frame_type(), FrameType::Skip | FrameType::Invalid) {
                continue;
            }
            let nals: Vec<Vec<u8>> = nal_units(&bs)
                .into_iter()
                .filter(|n| !matches!(n[0] & 0x1f, 7 | 8))
                .collect();
            c.w.push(Sample { nals, time, key })
                .map_err(|e| format!("writing {}: {e}", c.path.display()))?;
            c.last = time;
            // a fragment has just been written at a key picture: push it to the card now and then
            if key && c.last_sync.elapsed() >= Duration::from_secs(5) {
                c.last_sync = Instant::now();
                let _ = c.w.get_ref().get_ref().sync_data();
            }
            {
                let mut s = stats.lock().unwrap();
                s.frames += 1;
                s.bytes = written_before + c.w.bytes;
            }
            if t_free.elapsed() >= Duration::from_secs(3) {
                t_free = Instant::now();
                if let Some(free) = free_space(dir)
                    && free < MIN_FREE_BYTES / 2
                {
                    return Err(format!(
                        "the recording disk is nearly full ({:.0} MB left)",
                        free as f64 / 1e6
                    ));
                }
            }
        }
        Ok(())
    })();
    // a start that failed before the first picture: no empty file left behind
    if let Some(f) = first {
        let _ = std::fs::remove_file(f);
    }
    // whatever happened, write out what is held
    if let Some(c) = cur {
        let end = c.last + c.tick;
        let total = written_before + c.w.bytes;
        match c.w.finish(end) {
            Ok(mut b) => {
                use std::io::Write;
                let _ = b.flush();
                let _ = b.get_ref().sync_all();
            }
            Err(e) => log::warn!("finishing {}: {e}", c.path.display()),
        }
        stats.lock().unwrap().bytes = total;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems() {
        let s = file_stem("R8");
        assert!(s.starts_with("FPV_20") && s.ends_with("_R8"), "{s}");
        assert!(file_stem("A/B 1").ends_with("_A_B_1"));
    }

    #[test]
    fn sizes() {
        assert!((Quality::High.gb_per_hour() - 3.6).abs() < 0.01);
        assert!((Quality::Low.gb_per_hour() - 0.9).abs() < 0.01);
    }
}
