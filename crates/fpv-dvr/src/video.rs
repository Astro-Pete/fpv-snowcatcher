//! Video recording: the decoded picture, H.264 encoded on its own thread, into crash-safe fragmented MP4 files.
//!
//! The live picture never waits for the recorder: pictures are handed over through a short queue and dropped (and
//! counted) if the encoder falls behind. A fragment is written about once a second, so a crash, a pulled card or a
//! flat battery loses at most about a second. Files are split before 4 GB (FAT32 cards) and the recording stops
//! cleanly, with a message, when the disk is nearly full or goes away.
//!
//! Pre-record: with a buffer of N seconds the encoder runs all the time, keeping the last N seconds of encoded
//! picture in memory (from a key picture: one a second), and a recording starts with them. 8 Mb/s for 30 s is
//! about 30 MB; the cost is the encoder's processor time while not recording.

use std::collections::VecDeque;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Orders for the encoder thread.
enum Ctl {
    /// Start writing to `first` (already created), with the pre-record buffer first.
    Start {
        dir: PathBuf,
        stem: String,
        first: PathBuf,
    },
    /// Finish the file; the stats go back once it is closed.
    Stop(Sender<RecorderStats>),
}

/// The DVR: an encoder thread that records on request, and with a pre-record buffer also encodes all the time,
/// keeping the last few seconds so a recording can start from before the button was pressed.
///
/// The live picture never waits for it: pictures are handed over through a short queue and dropped (and counted)
/// if the encoder falls behind. Without a pre-record buffer, pictures are only encoded while recording.
pub struct Recorder {
    tx: Option<Sender<Pic>>,
    ctl: Sender<Ctl>,
    pool: Receiver<Vec<u8>>,
    stats: Arc<Mutex<RecorderStats>>,
    recording: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    started: Option<Instant>,
    quality: Quality,
    preroll: Duration,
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
    /// The DVR at `quality`, keeping the last `preroll` of picture (zero: no pre-record buffer, and no encoding
    /// until a recording starts).
    pub fn new(quality: Quality, preroll: Duration) -> Result<Recorder, String> {
        let (tx, rx) = bounded::<Pic>(QUEUE);
        let (ctl, ctl_rx) = bounded::<Ctl>(4);
        let (pool_tx, pool) = bounded::<Vec<u8>>(QUEUE + 2);
        let stats = Arc::new(Mutex::new(RecorderStats {
            running: true,
            ..Default::default()
        }));
        let recording = Arc::new(AtomicBool::new(false));
        let (st, rec) = (stats.clone(), recording.clone());
        let thread = std::thread::Builder::new()
            .name("dvr-encode".into())
            .spawn(move || {
                let r = encode_loop(&rx, &ctl_rx, &pool_tx, &st, &rec, quality, preroll);
                rec.store(false, Ordering::Relaxed);
                let mut s = st.lock().unwrap();
                s.running = false;
                if let Err(e) = r {
                    log::warn!("DVR stopped: {e}");
                    s.error = Some(e);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Recorder {
            tx: Some(tx),
            ctl,
            pool,
            stats,
            recording,
            thread: Some(thread),
            started: None,
            quality,
            preroll,
        })
    }

    /// Starts a recording into `dir` (created if missing). `label`: goes into the file name (the channel).
    pub fn start(&mut self, dir: &Path, label: &str) -> Result<(), String> {
        if self.recording() {
            return Ok(());
        }
        if !self.stats().running {
            return Err("the recorder has stopped".into());
        }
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
        {
            let mut s = self.stats.lock().unwrap();
            *s = RecorderStats {
                running: true,
                ..Default::default()
            };
        }
        self.recording.store(true, Ordering::Relaxed);
        if self
            .ctl
            .send(Ctl::Start {
                dir: dir.to_path_buf(),
                stem,
                first: first.clone(),
            })
            .is_err()
        {
            self.recording.store(false, Ordering::Relaxed);
            let _ = std::fs::remove_file(first);
            return Err("the recorder has stopped".into());
        }
        self.started = Some(Instant::now());
        log::info!(
            "recording started ({} quality, pre-record {} s)",
            self.quality.name(),
            self.preroll.as_secs()
        );
        Ok(())
    }

    /// Ends the recording: the last fragment is written and the file closed before this returns.
    pub fn stop(&mut self) -> RecorderStats {
        let started = self.started.take();
        if self.recording() || started.is_some() {
            let (tx, rx) = bounded(1);
            if self.ctl.send(Ctl::Stop(tx)).is_ok() {
                let _ = rx.recv_timeout(Duration::from_secs(10));
            }
            self.recording.store(false, Ordering::Relaxed);
            let s = self.stats();
            log::info!(
                "recording stopped after {:.1} s: {} pictures written, {} dropped (encoder behind), {:.1} MB",
                started.map_or(0.0, |t| t.elapsed().as_secs_f64()),
                s.frames,
                s.dropped,
                s.bytes as f64 / 1e6
            );
        }
        self.stats()
    }

    /// A recording is on (false again if it stopped by itself: `stats().error` says why).
    pub fn recording(&self) -> bool {
        self.recording.load(Ordering::Relaxed)
    }

    /// Hands a picture (RGBA) to the encoder, if it wants it (recording, or keeping a pre-record buffer); never
    /// waits.
    pub fn push(&mut self, rgba: &[u8], width: usize, height: usize) {
        self.push_with(rgba, width, height, |_| {});
    }

    /// As `push`, `adjust` then changing the copy handed over (the live picture adjustments).
    pub fn push_with(
        &mut self,
        rgba: &[u8],
        width: usize,
        height: usize,
        adjust: impl FnOnce(&mut [u8]),
    ) {
        if self.preroll.is_zero() && !self.recording() {
            return;
        }
        let Some(tx) = &self.tx else { return };
        let mut buf = self.pool.try_recv().unwrap_or_default();
        buf.clear();
        buf.extend_from_slice(rgba);
        adjust(&mut buf);
        match tx.try_send(Pic {
            rgba: buf,
            width,
            height,
            at: Instant::now(),
        }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                if self.recording() {
                    self.stats.lock().unwrap().dropped += 1;
                }
            }
            Err(TrySendError::Disconnected(_)) => self.tx = None,
        }
    }

    /// This recording's figures; `running` false once the DVR itself has stopped (encoder failure).
    pub fn stats(&self) -> RecorderStats {
        self.stats.lock().unwrap().clone()
    }

    /// How long the current recording has run.
    pub fn elapsed(&self) -> Duration {
        self.started.map_or(Duration::ZERO, |t| t.elapsed())
    }

    pub fn quality(&self) -> Quality {
        self.quality
    }

    pub fn preroll(&self) -> Duration {
        self.preroll
    }

    /// The error a recording stopped by itself on, once (it is then cleared).
    pub fn take_error(&mut self) -> Option<String> {
        if self.recording() {
            return None;
        }
        let e = self.stats.lock().unwrap().error.take();
        if e.is_some() {
            self.started = None;
        }
        e
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.stop();
        self.tx = None;
        let (gone, _) = bounded(1);
        drop(std::mem::replace(&mut self.ctl, gone));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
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

/// One encoded picture.
struct Enc {
    nals: Vec<Vec<u8>>,
    key: bool,
    at: Instant,
}

/// The encoder for one picture size, with its parameter sets.
struct Coder {
    e: Encoder,
    yuv: YUVBuffer,
    width: usize,
    height: usize,
    tick: u64,
    sps: Vec<u8>,
    pps: Vec<u8>,
}

struct Open {
    w: Mp4Writer<BufWriter<File>>,
    path: PathBuf,
    t0: Instant,
    last: u64,
    tick: u64,
    last_sync: Instant,
}

/// The recording in progress: its files, and the one open now (None between a split and the next key picture).
struct Session {
    dir: PathBuf,
    stem: String,
    first: Option<PathBuf>,
    part: u32,
    written_before: u64,
    open: Option<Open>,
    t_free: Instant,
}

impl Session {
    /// Writes one picture; a file is opened at a key picture when none is.
    fn write(&mut self, c: &Coder, s: Enc, stats: &Mutex<RecorderStats>) -> Result<(), String> {
        if self.open.is_none() {
            if !s.key {
                return Ok(()); // (waiting for a key picture to start the file with)
            }
            let path = self
                .first
                .take()
                .unwrap_or_else(|| unique(&self.dir, &self.stem, self.part));
            let f =
                File::create(&path).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            let w = Mp4Writer::new(
                BufWriter::with_capacity(1 << 20, f),
                TIMESCALE,
                Geometry::analog_4_3(c.width as u16, c.height as u16),
                &c.sps,
                &c.pps,
            )
            .map_err(|e| format!("writing {}: {e}", path.display()))?;
            log::info!("recording to {}", path.display());
            {
                let mut st = stats.lock().unwrap();
                st.file = Some(path.clone());
                st.files += 1;
            }
            self.open = Some(Open {
                w,
                path,
                t0: s.at,
                last: 0,
                tick: c.tick,
                last_sync: Instant::now(),
            });
            let o = self.open.as_mut().unwrap();
            o.w.push(Sample {
                nals: s.nals,
                time: 0,
                key: true,
            })
            .map_err(|e| format!("writing {}: {e}", o.path.display()))?;
            let mut st = stats.lock().unwrap();
            st.frames += 1;
            st.bytes = self.written_before + o.w.bytes;
            return Ok(());
        }
        let o = self.open.as_mut().unwrap();
        // time from when the picture arrived, on the frame grid: dropped pictures and signal gaps keep the timing
        // true (the picture before is simply shown longer)
        let since = s.at.saturating_duration_since(o.t0).as_secs_f64();
        let slot = (since * f64::from(TIMESCALE) / o.tick as f64).round() as u64 * o.tick;
        let time = slot.max(o.last + o.tick);
        o.w.push(Sample {
            nals: s.nals,
            time,
            key: s.key,
        })
        .map_err(|e| format!("writing {}: {e}", o.path.display()))?;
        o.last = time;
        // a fragment has just been written at a key picture: push it to the card now and then
        if s.key && o.last_sync.elapsed() >= Duration::from_secs(5) {
            o.last_sync = Instant::now();
            let _ = o.w.get_ref().get_ref().sync_data();
        }
        {
            let mut st = stats.lock().unwrap();
            st.frames += 1;
            st.bytes = self.written_before + o.w.bytes;
        }
        if self.t_free.elapsed() >= Duration::from_secs(3) {
            self.t_free = Instant::now();
            if let Some(free) = free_space(&self.dir)
                && free < MIN_FREE_BYTES / 2
            {
                return Err(format!(
                    "the recording disk is nearly full ({:.0} MB left)",
                    free as f64 / 1e6
                ));
            }
        }
        Ok(())
    }

    /// Closes the open file (a split, a new picture size, or the end).
    fn close(&mut self, stats: &Mutex<RecorderStats>) -> Result<(), String> {
        let Some(o) = self.open.take() else {
            return Ok(());
        };
        let end = o.last + o.tick;
        self.written_before += o.w.bytes;
        self.part += 1;
        stats.lock().unwrap().bytes = self.written_before;
        let mut b =
            o.w.finish(end)
                .map_err(|e| format!("finishing {}: {e}", o.path.display()))?;
        use std::io::Write;
        let _ = b.flush();
        let _ = b.get_ref().sync_all();
        Ok(())
    }

    /// The end of the recording, also after an error: what is held is written out, and a first file that never
    /// got a picture is removed.
    fn end(mut self, stats: &Mutex<RecorderStats>) {
        if let Err(e) = self.close(stats) {
            log::warn!("{e}");
        }
        if let Some(f) = self.first.take() {
            let _ = std::fs::remove_file(f);
        }
    }
}

fn new_coder(quality: Quality, rgba: &[u8], w: usize, h: usize) -> Result<(Coder, Enc), String> {
    let fps = if h >= 576 { 50.0 } else { 60_000.0 / 1001.0 };
    let tick = if h >= 576 { 1200 } else { 1001 };
    let mut e = new_encoder(quality, fps)?;
    let mut yuv = YUVBuffer::new(w, h);
    yuv.read_rgba8(RgbaSliceU8::new(rgba, (w, h)));
    let bs = e.encode(&yuv).map_err(|e| format!("H.264 encoder: {e}"))?;
    let nals = nal_units(&bs);
    let sps = nals.iter().find(|n| n[0] & 0x1f == 7).cloned();
    let pps = nals.iter().find(|n| n[0] & 0x1f == 8).cloned();
    let (Some(sps), Some(pps)) = (sps, pps) else {
        return Err("H.264 encoder gave no parameter sets".into());
    };
    let first = Enc {
        nals: nals
            .into_iter()
            .filter(|n| !matches!(n[0] & 0x1f, 7 | 8))
            .collect(),
        key: true,
        at: Instant::now(),
    };
    Ok((
        Coder {
            e,
            yuv,
            width: w,
            height: h,
            tick,
            sps,
            pps,
        },
        first,
    ))
}

/// Drops buffered pictures older than `keep`, but always keeps the buffer starting at a key picture.
fn trim(ring: &mut VecDeque<Enc>, keep: Duration) {
    let Some(newest) = ring.back().map(|e| e.at) else {
        return;
    };
    let cut = newest.checked_sub(keep).unwrap_or(newest);
    // the last key picture at or before the cut: everything before it can go
    if let Some(k) = ring.iter().rposition(|e| e.key && e.at <= cut) {
        ring.drain(..k);
    }
}

fn encode_loop(
    rx: &Receiver<Pic>,
    ctl: &Receiver<Ctl>,
    pool: &Sender<Vec<u8>>,
    stats: &Mutex<RecorderStats>,
    recording: &AtomicBool,
    quality: Quality,
    preroll: Duration,
) -> Result<(), String> {
    let mut coder: Option<Coder> = None;
    let mut ring: VecDeque<Enc> = VecDeque::new();
    let mut session: Option<Session> = None;
    // a recording that fails (a full disk) ends, but the DVR goes on
    let fail = |session: &mut Option<Session>, e: String| {
        log::warn!("recording stopped: {e}");
        if let Some(s) = session.take() {
            s.end(stats);
        }
        recording.store(false, Ordering::Relaxed);
        stats.lock().unwrap().error = Some(e);
    };
    loop {
        crossbeam_channel::select! {
            recv(ctl) -> m => match m {
                Ok(Ctl::Start { dir, stem, first }) => {
                    let mut s = Session {
                        dir,
                        stem,
                        first: Some(first),
                        part: 1,
                        written_before: 0,
                        open: None,
                        t_free: Instant::now(),
                    };
                    // the pre-record buffer first (it starts at a key picture); without one, a new encoder so the
                    // file starts at once with a key picture
                    match &coder {
                        Some(c) if !ring.is_empty() => {
                            let mut r = Ok(());
                            for e in ring.drain(..) {
                                r = s.write(c, e, stats);
                                if r.is_err() {
                                    break;
                                }
                            }
                            session = Some(s);
                            if let Err(e) = r {
                                fail(&mut session, e);
                            }
                        }
                        _ => {
                            coder = None;
                            session = Some(s);
                        }
                    }
                }
                Ok(Ctl::Stop(reply)) => {
                    if let Some(s) = session.take() {
                        s.end(stats);
                    }
                    recording.store(false, Ordering::Relaxed);
                    let _ = reply.send(stats.lock().unwrap().clone());
                }
                Err(_) => break,
            },
            recv(rx) -> m => {
                let Ok(pic) = m else { break };
                let (w, h) = (pic.width, pic.height);
                if session.is_none() && preroll.is_zero() {
                    let _ = pool.try_send(pic.rgba);
                    continue;
                }
                // a new picture size (PAL <-> NTSC) or a full file: a new encoder, so the next file starts with a
                // key picture
                let size_change = coder.as_ref().is_some_and(|c| c.width != w || c.height != h);
                let full = session
                    .as_ref()
                    .and_then(|s| s.open.as_ref())
                    .is_some_and(|o| o.w.bytes >= SPLIT_BYTES);
                if size_change || full {
                    coder = None;
                    ring.clear();
                    if let Some(s) = session.as_mut()
                        && let Err(e) = s.close(stats)
                    {
                        fail(&mut session, e);
                    }
                }
                let enc = match coder.as_mut() {
                    None => {
                        let (c, mut first) = new_coder(quality, &pic.rgba, w, h)?;
                        first.at = pic.at;
                        coder = Some(c);
                        first
                    }
                    Some(c) => {
                        c.yuv.read_rgba8(RgbaSliceU8::new(&pic.rgba, (w, h)));
                        let bs = c.e.encode(&c.yuv).map_err(|e| format!("H.264 encoder: {e}"))?;
                        if matches!(bs.frame_type(), FrameType::Skip | FrameType::Invalid) {
                            let _ = pool.try_send(pic.rgba);
                            continue;
                        }
                        Enc {
                            nals: nal_units(&bs)
                                .into_iter()
                                .filter(|n| !matches!(n[0] & 0x1f, 7 | 8))
                                .collect(),
                            key: matches!(bs.frame_type(), FrameType::IDR | FrameType::I),
                            at: pic.at,
                        }
                    }
                };
                let _ = pool.try_send(pic.rgba);
                match session.as_mut() {
                    Some(s) => {
                        if let Err(e) = s.write(coder.as_ref().unwrap(), enc, stats) {
                            fail(&mut session, e);
                        }
                    }
                    None => {
                        ring.push_back(enc);
                        trim(&mut ring, preroll);
                    }
                }
            }
        }
    }
    if let Some(s) = session.take() {
        s.end(stats);
    }
    Ok(())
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

    /// Pictures pushed before the recording starts are in the file (from a key picture), and without a buffer
    /// they are not.
    #[test]
    fn preroll() {
        let dir = std::env::temp_dir().join(format!("fpv-dvr-test-{}", std::process::id()));
        let (w, h) = (320, 240);
        let pic = |n: usize| -> Vec<u8> {
            (0..w * h * 4)
                .map(|i| ((i / 4 + n * 7) % 251) as u8)
                .collect()
        };
        let run = |pre: Duration| -> RecorderStats {
            let mut r = Recorder::new(Quality::Low, pre).unwrap();
            for n in 0..90 {
                r.push(&pic(n), w, h);
                std::thread::sleep(Duration::from_millis(12));
            }
            r.start(&dir, "test").unwrap();
            for n in 90..120 {
                r.push(&pic(n), w, h);
                std::thread::sleep(Duration::from_millis(12));
            }
            r.stop()
        };
        let with = run(Duration::from_secs(10));
        let without = run(Duration::ZERO);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            with.frames >= 110,
            "with a buffer: {} pictures",
            with.frames
        );
        assert!(
            without.frames <= 31 && without.frames >= 20,
            "without: {} pictures",
            without.frames
        );
        assert!(with.bytes > without.bytes && with.files == 1 && without.files == 1);
    }

    #[test]
    fn sizes() {
        assert!((Quality::High.gb_per_hour() - 3.6).abs() < 0.01);
        assert!((Quality::Low.gb_per_hour() - 0.9).abs() < 0.01);
    }
}
