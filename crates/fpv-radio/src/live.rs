//! The live receiver: a radio thread (adapter bring-up, streaming, restarts) and a DSP thread (carrier search,
//! demodulation, decoding), joined by a bounded queue of banks that drops rather than stalls the stream.
//!
//! The stream callback must never block: the chip ships a bank every 205 us at 40 MS/s, and a late host makes it
//! drop banks or end the run. So banks go into a bounded queue; when the DSP falls behind, the newest is dropped and
//! counted.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use fpv_dsp::Cf32;
use fpv_dsp::decoder::{Decoder, DecoderOpts, DecoderStats, Frame, Lines};
use fpv_dsp::diversity::{Antennas, Combiner, DiversityStats};
use fpv_dsp::frontend::{FrontEnd, FrontEndOpts};
use fpv_dsp::spectrum::{Psd, find_humps};
use fpv_dsp::two_core::TwoCore;
use wsdr::{BANK_BYTES, BANK_SAMPLES, LaRingCfg, StreamCfg, la_i, la_q};

use crate::scan::{self, ScanResult};

/// Banks queued between the radio and the DSP (~52 ms at 40 MS/s; normally almost empty).
const QUEUE_BANKS: usize = 256;
/// Bulk-IN reads kept queued with the adapter. 256 (16 KiB each: ~12.8 ms of signal at 40 MS/s) is upstream's
/// default and is plenty on a Mac. Windows can leave the thread that hands the reads back for up to a scheduler
/// tick (15.6 ms) at a time; with less queued than that, the reads run dry and the chip's ring overruns ("started
/// ... after due", "stray"). 1024 is ~51 ms of slack (upstream allows up to 4096); it costs 16 MiB, no latency.
/// Banks a run may lose within the last 64 (~13 ms) and go on. Windows' USB stack pauses now and then, each pause
/// costing a few banks, sometimes a few dozen; upstream's 4 then ends the run, and the restart (and the decoder
/// finding its way back) costs far more picture than the banks: lost banks are stood in for (MAX_FILL_BANKS) and
/// the stream catches up by itself. 56 ends a run only when nearly all of the last 64 were lost; a lost link
/// still times out.
const MAX_DROP_BURST: u32 = if cfg!(windows) { 56 } else { 4 };
/// Past MAX_DROP_BURST, a stall is ridden out as long as a usable bank came within this many (1 s at 40 MS/s):
/// on the Windows test PC each restart this replaced cost ~0.15 s of picture for a stall of a few milliseconds.
const RIDE_OUT_BANKS: u32 = 4883;
const TRANSFER_DEPTH: usize = if cfg!(windows) { 1024 } else { 256 };
/// Stream failures allowed within FAIL_WINDOW before streaming stops and waits for the user.
const FAIL_LIMIT: usize = 8;
/// The signal watchdog looks this often (in banks, ~0.4 s).
const WATCH_BANKS: u64 = 2048;
/// The chip's thermal meter is read this often while streaming.
const THERMAL_EVERY: Duration = Duration::from_secs(15);
const FAIL_WINDOW: Duration = Duration::from_secs(30);
/// The chip is tuned this far below the transmitter: its DC filter eats FM video near its centre.
const OFFSET_BELOW_MHZ: i32 = 6;
/// Carrier search: the first 25 ms after each (re)start.
const SCAN_SAMPLES: usize = 1 << 20;
/// The repeated search while no carrier is found: 6.5 ms, short enough not to hold the decoder up.
const RESCAN_SAMPLES: usize = 1 << 18;
/// Band scan, per step: banks skipped after the retune, then banks measured (8192 samples each, 0.2 ms).
const SCAN_SETTLE_BANKS: usize = 2;
const SCAN_BANKS: usize = 24;

pub type FrameCallback = Arc<dyn Fn(&Frame) + Send + Sync>;
/// Rows of the picture as they are finished (low-latency display).
pub type LinesCallback = Arc<dyn Fn(&Lines) + Send + Sync>;

#[derive(Clone)]
pub struct LiveConfig {
    /// The transmitter's frequency.
    pub tx_mhz: u32,
    pub gain_db: u32,
    pub decoder: DecoderOpts,
    pub frontend: FrontEndOpts,
    /// Which antenna (receive path), or both combined (`fpv_dsp::diversity`).
    pub antennas: Antennas,
    /// Rows as they are finished, besides whole pictures (field mode).
    pub on_lines: Option<LinesCallback>,
}

fn antennas_code(a: Antennas) -> u8 {
    match a {
        Antennas::A => 0,
        Antennas::B => 1,
        Antennas::Both => 2,
    }
}

fn antennas_of(c: u8) -> Antennas {
    match c {
        0 => Antennas::A,
        1 => Antennas::B,
        _ => Antennas::Both,
    }
}

/// The spectrum the adapter sees (its whole 40 MHz, or 20), averaged over about a third of a second.
#[derive(Debug, Clone)]
pub struct LiveSpectrum {
    /// The chip's centre frequency.
    pub centre_mhz: i32,
    /// Its width (the sample rate).
    pub fs: f64,
    /// Power in dB (full scale: 0), lowest frequency first.
    pub db: Vec<f32>,
    /// The video carrier, Hz from the centre, if found.
    pub carrier_hz: Option<f64>,
}

/// Live spectrum: FFT size, how often a bank is measured, and how often the result is published.
const SPECTRUM_FFT: usize = 512;
const SPECTRUM_EVERY: Duration = Duration::from_millis(40);
const SPECTRUM_PUBLISH: Duration = Duration::from_millis(100);

/// The decoder's switches that can change while it runs (`Live::set_decode_opts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeOpts {
    /// Sparkle repair: FM clicks patched over.
    pub repair: bool,
    /// Adaptive comb: cleaner OSD text and horizons.
    pub adaptive_comb: bool,
    /// Smooth lines: the lines between each field's interpolated along edges.
    pub smooth_lines: bool,
    /// Noise reduction: still parts of the picture blended with the last picture.
    pub denoise: bool,
    /// Clean OSD colour: the colour fringes beside sharp brightness steps faded out.
    pub edge_colour: bool,
    /// Still weave: where nothing moved, the line between is the other field's real line.
    pub still_weave: bool,
}

impl DecodeOpts {
    fn of(o: &DecoderOpts) -> Self {
        DecodeOpts {
            repair: o.repair,
            adaptive_comb: o.adaptive_comb,
            smooth_lines: o.smooth_lines,
            denoise: o.denoise,
            edge_colour: o.edge_colour,
            still_weave: o.still_weave,
        }
    }
}

/// The chip's initial gain index for a gain in dB (IGI = 0x50 - dB / 0.95).
fn igi_for(gain_db: u32) -> u8 {
    (0x50 - (gain_db as i32 * 100 + 47) / 95).clamp(0x1c, 0x50) as u8
}

#[derive(Debug, Clone, PartialEq)]
pub enum RadioState {
    /// Looking for the adapter, or bringing it up.
    Starting(String),
    Streaming,
    /// The stream stopped on a fault and is being started again.
    Restarting(String),
    /// Waiting before trying again (for example: no adapter, or it is on USB 2).
    Error(String),
    /// Scanning the band: progress 0..1.
    Scanning(f32),
}

#[derive(Debug, Clone)]
pub struct LiveStatus {
    pub state: RadioState,
    pub tx_mhz: u32,
    pub centre_mhz: i32,
    /// Where the carrier was found, from the chip's centre.
    pub offset_hz: f64,
    /// Whether the carrier search found a hump near the expected place.
    pub carrier_found: bool,
    pub banks: u64,
    /// Banks the DSP was too slow for (dropped at the queue).
    pub queue_drops: u64,
    /// Lost banks stood in for (`MAX_FILL_BANKS`).
    pub filled: u64,
    /// Banks the stream itself dropped or the chip skipped, over the current run.
    pub stream_drops: u64,
    pub restarts: u32,
    /// The busier of the two DSP stages: its time per second of signal over the last second (1.0 = only just
    /// keeping up).
    pub dsp_load: f32,
    /// The two stages apart: demodulation (filters, FM discriminator) and the video decoder, each on its own core.
    pub demod_load: f32,
    pub decode_load: f32,
    /// Mean power of the last second, dBFS.
    pub power_dbfs: f32,
    /// The chip's thermal meter (raw 0..63, higher is hotter), now and at bring-up.
    pub thermal: Option<(u8, u8)>,
    /// Times the signal vanished and the adapter was retuned or brought up again to get it back.
    pub recoveries: u32,
    pub decoder: DecoderStats,
    /// With both antennas: how each is contributing.
    pub diversity: Option<DiversityStats>,
    /// What the adapter sees now (about 10 updates a second).
    pub spectrum: Option<std::sync::Arc<LiveSpectrum>>,
    /// The video carrier's signal to noise (dB), once the carrier is found.
    pub snr_db: Option<f32>,
    pub std_name: &'static str,
    /// The last band scan.
    pub scan: Option<ScanResult>,
}

impl LiveStatus {
    fn new(tx_mhz: u32) -> Self {
        LiveStatus {
            state: RadioState::Starting("starting".into()),
            tx_mhz,
            centre_mhz: centre_for(tx_mhz),
            offset_hz: 0.0,
            carrier_found: false,
            banks: 0,
            dsp_load: 0.0,
            demod_load: 0.0,
            decode_load: 0.0,
            queue_drops: 0,
            filled: 0,
            stream_drops: 0,
            restarts: 0,
            power_dbfs: f32::NEG_INFINITY,
            thermal: None,
            recoveries: 0,
            decoder: DecoderStats::default(),
            diversity: None,
            spectrum: None,
            snr_db: None,
            std_name: "",
            scan: None,
        }
    }
}

/// The chip's centre (a 5 MHz grid point, the central channel of 40 MHz) for a transmitter.
pub fn centre_for(tx_mhz: u32) -> i32 {
    5000 + 5 * ((tx_mhz as i32 - 5000 - OFFSET_BELOW_MHZ + 2) / 5)
}

enum Msg {
    /// A new run: the DSP starts afresh (carrier search, new decoder).
    Reset { fs: f64, expect_hz: f64 },
    /// A bank and its number in the run (BankInfo::seq): a jump means banks were lost on the way.
    Bank(Box<[u8]>, u32),
}

/// Lost banks up to this many in a row (3.3 ms at 40 MS/s) are stood in for, so the decoder's line and field
/// timing carries on through the hole; a longer hole is a break, and the decoder finds its way back as usual.
const MAX_FILL_BANKS: u32 = 16;

struct Shared {
    stop: AtomicBool,
    /// 0: none, else the transmitter MHz to retune to.
    retune: AtomicU32,
    /// 0: none, 1: scan the band, 2: scan and tune to the strongest channel.
    scan: AtomicU8,
    /// 0: none, else a new gain in dB + 1.
    gain: AtomicU32,
    /// Close the adapter and look for one again (the user chose another).
    reopen: AtomicBool,
    /// The decoder's switches, and a count of changes the decode thread compares with what it applied.
    opts: Mutex<DecodeOpts>,
    opts_ver: AtomicU32,
    /// Sparkle repair's click marks (made by the demodulator).
    repair: AtomicBool,
    /// The antennas in use (`antennas_code`).
    antennas: AtomicU8,
    status: Mutex<LiveStatus>,
}

pub struct Live {
    shared: Arc<Shared>,
    radio: Option<JoinHandle<()>>,
    dsp: Option<JoinHandle<()>>,
}

impl Live {
    pub fn start(cfg: LiveConfig, on_frame: FrameCallback) -> Live {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            retune: AtomicU32::new(0),
            scan: AtomicU8::new(0),
            gain: AtomicU32::new(0),
            reopen: AtomicBool::new(false),
            opts: Mutex::new(DecodeOpts::of(&cfg.decoder)),
            opts_ver: AtomicU32::new(0),
            repair: AtomicBool::new(cfg.decoder.repair),
            antennas: AtomicU8::new(antennas_code(cfg.antennas)),
            status: Mutex::new(LiveStatus::new(cfg.tx_mhz)),
        });
        let (tx, rx) = bounded::<Msg>(QUEUE_BANKS);
        let (pool_tx, pool_rx) = bounded::<Box<[u8]>>(QUEUE_BANKS + 8);
        let radio = {
            let (shared, cfg) = (shared.clone(), cfg.clone());
            std::thread::Builder::new()
                .name("fpv-radio".into())
                .spawn(move || {
                    realtime_thread(true);
                    radio_thread(&shared, cfg, &tx, &pool_rx)
                })
                .expect("radio thread")
        };
        let dsp = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("fpv-dsp".into())
                .spawn(move || {
                    realtime_thread(false);
                    dsp_thread(&shared, cfg, &rx, &pool_tx, on_frame)
                })
                .expect("dsp thread")
        };
        Live {
            shared,
            radio: Some(radio),
            dsp: Some(dsp),
        }
    }

    pub fn status(&self) -> LiveStatus {
        self.shared.status.lock().unwrap().clone()
    }

    /// Tune to another transmitter frequency (a quick retune, ~150 ms to a picture).
    pub fn retune(&self, tx_mhz: u32) {
        self.shared.retune.store(tx_mhz, Ordering::Relaxed);
    }

    /// Scans the band (~1-2 s, no picture meanwhile); the result appears in [`LiveStatus::scan`]. `auto`: then tunes
    /// to the strongest channel, if there is one.
    pub fn scan(&self, auto: bool) {
        self.shared
            .scan
            .store(if auto { 2 } else { 1 }, Ordering::Relaxed);
    }

    /// A new fixed gain (the stream restarts with it: a picture again in ~0.1 s).
    pub fn set_gain(&self, gain_db: u32) {
        self.shared.gain.store(gain_db + 1, Ordering::Relaxed);
    }

    /// Closes the adapter and opens one again: the first choice may have changed (`rtl8822b::set_user_ids`).
    pub fn reopen(&self) {
        self.shared.reopen.store(true, Ordering::Relaxed);
    }

    /// Which antenna, or both combined, from the next block on.
    pub fn set_antennas(&self, a: Antennas) {
        self.shared
            .antennas
            .store(antennas_code(a), Ordering::Relaxed);
    }

    /// The decoder's switches, applied from the next block on.
    pub fn set_decode_opts(&self, o: DecodeOpts) {
        *self.shared.opts.lock().unwrap() = o;
        self.shared.repair.store(o.repair, Ordering::Relaxed);
        self.shared.opts_ver.fetch_add(1, Ordering::Relaxed);
    }

    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.radio.take() {
            let _ = h.join();
        }
        if let Some(h) = self.dsp.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Windows: 1 ms timer resolution (sleeps and USB waits otherwise round up to ~15.6 ms) and a higher thread
/// priority, so the USB reads keep up with the chip at 40 MS/s. Only the radio thread, which mostly waits on USB,
/// goes one step above normal; nothing goes higher, so the desktop can never stall behind the app.
#[cfg(windows)]
fn realtime_thread(radio: bool) {
    use windows_sys::Win32::Media::timeBeginPeriod;
    use windows_sys::Win32::System::Threading::{
        AvSetMmThreadCharacteristicsW, GetCurrentProcess, GetCurrentThread,
        PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation,
        SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };
    unsafe {
        timeBeginPeriod(1);
        // Windows 11 may run a process it judges in the background on slower clocks ("efficiency mode", EcoQoS):
        // this one has deadlines, so opt out (ControlMask set, StateMask clear: never throttled).
        let off = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const off).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
        // PlayRX: the radio thread in Windows' "Pro Audio" multimedia class (MMCSS), which schedules it ahead of
        // ordinary threads while still leaving the rest of the machine its share.
        if radio {
            let name: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
            let mut idx = 0u32;
            if !AvSetMmThreadCharacteristicsW(name.as_ptr(), &mut idx).is_null() {
                log::info!("radio thread: MMCSS Pro Audio");
                return;
            }
            log::warn!("radio thread: MMCSS not available, using above-normal priority");
        }
        // the demodulator and decoder above normal too (PlayRX raises them to highest): they must keep up, and an
        // ordinary program busy on the same cores should not hold them up
        if SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) == 0 {
            log::warn!(
                "could not raise the {} thread's priority",
                if radio { "radio" } else { "DSP" }
            );
        }
    }
}

#[cfg(not(windows))]
fn realtime_thread(_radio: bool) {}

/// For a thread that streams from the adapter outside the live engine (`record`): the same scheduling.
pub fn radio_thread_priority() {
    realtime_thread(true);
}

/// The stream settings the live engine uses on this OS (queued reads, tolerated drop bursts, stall ride-out).
pub fn stream_tuning() -> (usize, u32, u32) {
    (TRANSFER_DEPTH, MAX_DROP_BURST, RIDE_OUT_BANKS)
}

fn set_state(shared: &Shared, s: RadioState) {
    shared.status.lock().unwrap().state = s;
}

/// Sleeps up to `d`, waking early on stop or retune.
fn pause(shared: &Shared, d: Duration) {
    let t0 = Instant::now();
    while t0.elapsed() < d
        && !shared.stop.load(Ordering::Relaxed)
        && shared.retune.load(Ordering::Relaxed) == 0
    {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What to do when a picture that was there vanishes: the adapter's receiver can go deaf after a minute or so of
/// streaming (on the Windows mini PC, in PlayRX too) while its data keeps coming, and a fresh bring-up has brought
/// the picture straight back. So: a quick retune first, then a full bring-up, then a bring-up now and then.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Recover {
    Retune,
    BringUp,
}

/// The signal watchdog's state (it lives across retunes and bring-ups on one channel).
struct Watch {
    /// A locked picture was seen on this channel; its best power.
    seen: bool,
    best_dbfs: f32,
    /// When the picture went.
    lost_at: Option<Instant>,
    /// Recovery steps taken in this loss.
    step: u32,
    /// No judging until then (just after a step, the DSP starts over).
    hold_until: Instant,
    /// The chip's thermal meter at bring-up.
    thermal0: Option<u8>,
    thermal_t: Instant,
}

impl Watch {
    fn new() -> Self {
        Watch {
            seen: false,
            best_dbfs: f32::NEG_INFINITY,
            lost_at: None,
            step: 0,
            hold_until: Instant::now(),
            thermal0: None,
            thermal_t: Instant::now(),
        }
    }

    /// Looked at every `WATCH_BANKS` while streaming: the step to take now, if any.
    fn check(&mut self, s: &LiveStatus) -> Option<Recover> {
        let now = Instant::now();
        if now < self.hold_until || !s.power_dbfs.is_finite() {
            return None;
        }
        let lock = s.decoder.lock_recent;
        if lock > 0.5 {
            if let Some(t) = self.lost_at.take() {
                log::info!(
                    "signal back after {:.1} s ({} recovery step{})",
                    t.elapsed().as_secs_f64(),
                    self.step,
                    if self.step == 1 { "" } else { "s" }
                );
            }
            self.step = 0;
            self.seen = true;
            self.best_dbfs = self.best_dbfs.max(s.power_dbfs);
            return None;
        }
        // gone, not just weak: no lock and the power ~at the noise floor (a picture is 20-30 dB above it)
        if !self.seen || lock > 0.2 || s.power_dbfs > self.best_dbfs - 12.0 {
            return None;
        }
        let since = *self.lost_at.get_or_insert(now);
        let due = match self.step {
            0 => Duration::from_millis(1500),
            1 => Duration::from_secs(4),
            n if n <= 6 => Duration::from_secs(4 + 30 * u64::from(n - 1)),
            _ => return None,
        };
        if now - since < due {
            return None;
        }
        self.step += 1;
        self.hold_until = now + Duration::from_secs(3);
        let what = if self.step == 1 {
            Recover::Retune
        } else {
            Recover::BringUp
        };
        log::warn!(
            "signal lost for {:.1} s ({:.1} dBFS, was {:.1}; chip thermal {} at start {}): {}",
            (now - since).as_secs_f64(),
            s.power_dbfs,
            self.best_dbfs,
            s.thermal.map_or("?".into(), |t| t.0.to_string()),
            self.thermal0.map_or("?".into(), |t| t.to_string()),
            if what == Recover::Retune {
                "retuning the adapter"
            } else {
                "bringing the adapter up again"
            }
        );
        if self.step == 7 {
            log::warn!("no signal after 6 tries: the transmitter seems to be off; waiting for it");
        }
        Some(what)
    }
}

fn radio_thread(shared: &Shared, cfg: LiveConfig, tx: &Sender<Msg>, pool: &Receiver<Box<[u8]>>) {
    let mut tx_mhz = cfg.tx_mhz;
    let prologue = match rtl8822b::fw::find_firmware()
        .ok_or_else(|| "rtw8822b_fw.bin not found".to_string())
        .and_then(|p| std::fs::read(&p).map_err(|e| e.to_string()))
        .and_then(|fw| wsdr::cpu::vendor_prologue(&fw).map_err(|e| e.to_string()))
    {
        Ok(p) => p,
        Err(e) => {
            set_state(shared, RadioState::Error(format!("firmware: {e}")));
            return;
        }
    };
    let igi = igi_for(cfg.gain_db);
    let mut scfg = StreamCfg {
        la: LaRingCfg {
            rate_sel: 1,
            dma_type: wsdr::la::DMA_BOTH_PATHS,
            igi: Some(igi),
            no_cca: true,
            dfir: 40,
            ..Default::default()
        },
        depth: TRANSFER_DEPTH,
        max_drop_burst: MAX_DROP_BURST,
        ride_out_banks: RIDE_OUT_BANKS,
        ..Default::default()
    };
    // stream failures over the last FAIL_WINDOW: too many and the USB link cannot carry the stream (port, hub,
    // cable, controller); restarting over and over then only churns the USB stack, which on Windows can make
    // the whole PC unresponsive. So stop and wait for the user instead.
    let mut fails: std::collections::VecDeque<Instant> = std::collections::VecDeque::new();
    let mut watch = Watch::new();
    while !shared.stop.load(Ordering::Relaxed) {
        let r = shared.retune.swap(0, Ordering::Relaxed);
        if r != 0 {
            tx_mhz = r;
            watch = Watch::new();
        }
        if shared.reopen.swap(false, Ordering::Relaxed) {
            watch = Watch::new();
        }
        let mut centre = centre_for(tx_mhz);
        {
            let mut s = shared.status.lock().unwrap();
            s.tx_mhz = tx_mhz;
            s.centre_mhz = centre;
            s.state = RadioState::Starting(format!("bringing the adapter up on {tx_mhz} MHz"));
        }
        let mut dev = match rtl8822b::Device::open(None) {
            Ok(d) => d,
            Err(e) => {
                set_state(shared, RadioState::Error(format!("adapter: {e}")));
                pause(shared, Duration::from_secs(1));
                continue;
            }
        };
        if !dev.chip.usb.superspeed {
            set_state(
                shared,
                RadioState::Error(
                    "the adapter is on USB 2 and did not switch to USB 3: unplug it, wait 10 seconds and plug it \
                     straight into a USB 3 port (user guide, section 6.2)"
                        .into(),
                ),
            );
            drop(dev);
            pause(shared, Duration::from_secs(2));
            continue;
        }
        let primary = ((centre - 5000) / 5 - 2) as u8;
        if let Err(e) = dev.bring_up(rtl8822b::Stage::Full, primary, 40) {
            set_state(shared, RadioState::Error(format!("bring-up: {e}")));
            drop(dev);
            pause(shared, Duration::from_secs(1));
            continue;
        }
        match dev.thermal() {
            Ok(t) => {
                log::info!("chip thermal meter at bring-up: {t}");
                watch.thermal0.get_or_insert(t);
                shared.status.lock().unwrap().thermal = Some((t, watch.thermal0.unwrap_or(t)));
            }
            Err(e) => log::warn!("chip thermal meter: {e}"),
        }
        watch.thermal_t = Instant::now();
        // stream runs on this device until a stop, a retune, or repeated faults (then the adapter is opened again)
        let mut quick_fails = 0;
        loop {
            let expect_hz = f64::from(tx_mhz as i32 - centre) * 1e6;
            if tx
                .send(Msg::Reset {
                    fs: scfg.fs(),
                    expect_hz,
                })
                .is_err()
            {
                return;
            }
            let t_run = Instant::now();
            let mut first = true;
            let mut recover: Option<Recover> = None;
            let mut n_cb = 0u64;
            let st = wsdr::stream::run(
                &dev.chip.usb,
                &scfg,
                &prologue,
                |bank, bi| {
                    if shared.stop.load(Ordering::Relaxed)
                        || shared.retune.load(Ordering::Relaxed) != 0
                        || shared.scan.load(Ordering::Relaxed) != 0
                        || shared.gain.load(Ordering::Relaxed) != 0
                        || shared.reopen.load(Ordering::Relaxed)
                    {
                        return false;
                    }
                    if first {
                        first = false;
                        set_state(shared, RadioState::Streaming);
                    }
                    n_cb += 1;
                    if n_cb.is_multiple_of(WATCH_BANKS) {
                        if watch.thermal_t.elapsed() >= THERMAL_EVERY {
                            watch.thermal_t = Instant::now();
                            if let Ok(t) = dev.thermal() {
                                let t0 = *watch.thermal0.get_or_insert(t);
                                shared.status.lock().unwrap().thermal = Some((t, t0));
                            }
                        }
                        let r = watch.check(&shared.status.lock().unwrap());
                        if r.is_some() {
                            recover = r;
                            return false;
                        }
                    }
                    let mut b = pool
                        .try_recv()
                        .unwrap_or_else(|_| vec![0u8; BANK_BYTES].into_boxed_slice());
                    b.copy_from_slice(bank);
                    match tx.try_send(Msg::Bank(b, bi.seq)) {
                        Ok(()) => {}
                        Err(TrySendError::Full(_)) => {
                            shared.status.lock().unwrap().queue_drops += 1
                        }
                        Err(TrySendError::Disconnected(_)) => return false,
                    }
                    true
                },
                Some(&shared.stop),
            );
            {
                let mut s = shared.status.lock().unwrap();
                s.stream_drops = u64::from(st.mid_drops + st.start_late_skips);
            }
            if shared.stop.load(Ordering::Relaxed) {
                // the capture is halted (stream::run); switch the receiver off too, so an adapter left plugged in
                // sits idle until the next bring-up resets it (MACRXEN, REG_CR bit 7)
                let quiet = dev
                    .chip
                    .r8(0x0100)
                    .map(|cr| dev.chip.w8(0x0100, cr & !0x80))
                    .and_then(|()| dev.chip.r8(0x0100));
                log::info!(
                    "closing: capture stopped, receiver {}",
                    if matches!(quiet, Ok(cr) if cr & 0x80 == 0) {
                        "off"
                    } else {
                        "not reachable"
                    }
                );
                break;
            }
            if shared.reopen.load(Ordering::Relaxed) {
                log::info!("opening the adapter again (another was chosen)");
                set_state(shared, RadioState::Restarting("changing adapter".into()));
                break;
            }
            if let Some(r) = recover {
                shared.status.lock().unwrap().recoveries += 1;
                if r == Recover::Retune {
                    let t = Instant::now();
                    match dev.retune(((centre - 5000) / 5 - 2) as u8, 40) {
                        Ok(()) => {
                            log::info!(
                                "recovery retune took {:.0} ms",
                                t.elapsed().as_secs_f64() * 1e3
                            );
                            continue;
                        }
                        Err(e) => log::warn!("recovery retune failed ({e})"),
                    }
                }
                // a full bring-up on the same channel: the adapter is opened again from scratch
                set_state(
                    shared,
                    RadioState::Restarting("no signal: bringing the adapter up again".into()),
                );
                break;
            }
            let g = shared.gain.swap(0, Ordering::Relaxed);
            if g != 0 {
                // the stream applies the gain as it starts (LaRingCfg::igi)
                scfg.la.igi = Some(igi_for(g - 1));
                log::info!("gain {} dB (IGI 0x{:02x})", g - 1, igi_for(g - 1));
                continue;
            }
            let mode = shared.scan.swap(0, Ordering::Relaxed);
            if mode != 0 {
                let auto = mode == 2;
                let mut r = run_scan(shared, &mut dev, &scfg, &prologue, auto);
                if let Some(c) = r.best.filter(|_| auto) {
                    r.tuned = Some(c);
                    tx_mhz = u32::from(c.mhz());
                }
                log::info!(
                    "scan in {} ms: best {}{}",
                    r.millis,
                    r.best
                        .map_or("none".into(), |c| format!("{c} ({} MHz)", c.mhz())),
                    if auto { ", auto tune" } else { "" }
                );
                shared.status.lock().unwrap().scan = Some(r);
                // back to the channel (the old one, or the one found)
                if shared.retune.load(Ordering::Relaxed) == 0 {
                    shared.retune.store(tx_mhz, Ordering::Relaxed);
                }
            }
            let r = shared.retune.swap(0, Ordering::Relaxed);
            if r != 0 {
                // a quick retune on the running adapter; a full bring-up only if that fails
                let t = Instant::now();
                tx_mhz = r;
                centre = centre_for(tx_mhz);
                let primary = ((centre - 5000) / 5 - 2) as u8;
                {
                    let mut s = shared.status.lock().unwrap();
                    s.tx_mhz = tx_mhz;
                    s.centre_mhz = centre;
                    s.state = RadioState::Starting(format!("tuning to {tx_mhz} MHz"));
                }
                watch = Watch::new();
                match dev.retune(primary, 40) {
                    Ok(()) => {
                        log::info!(
                            "retune to {tx_mhz} MHz took {:.0} ms",
                            t.elapsed().as_secs_f64() * 1e3
                        );
                        quick_fails = 0;
                        continue;
                    }
                    Err(e) => {
                        log::warn!("quick retune failed ({e}): bringing the adapter up again");
                        shared.retune.store(tx_mhz, Ordering::Relaxed);
                        break;
                    }
                }
            }
            if st.error.is_empty() {
                continue;
            }
            log::warn!(
                "stream stopped after {:.1} s: {}",
                t_run.elapsed().as_secs_f64(),
                st.error
            );
            {
                let mut s = shared.status.lock().unwrap();
                s.restarts += 1;
                s.state = RadioState::Restarting(st.error.clone());
            }
            let now = Instant::now();
            fails.push_back(now);
            while fails.front().is_some_and(|t| now - *t > FAIL_WINDOW) {
                fails.pop_front();
            }
            if fails.len() >= FAIL_LIMIT {
                fails.clear();
                log::warn!(
                    "{FAIL_LIMIT} stream failures in {} s: stopped (the USB link cannot keep up)",
                    FAIL_WINDOW.as_secs()
                );
                set_state(
                    shared,
                    RadioState::Error(
                        "the USB link keeps failing, so streaming stopped to keep the PC responsive. Try another \
                         USB 3 port or a powered USB 3 hub, then press a channel key or S to try again"
                            .into(),
                    ),
                );
                while !shared.stop.load(Ordering::Relaxed)
                    && shared.retune.load(Ordering::Relaxed) == 0
                    && shared.scan.load(Ordering::Relaxed) == 0
                    && !shared.reopen.load(Ordering::Relaxed)
                {
                    std::thread::sleep(Duration::from_millis(50));
                }
                break;
            }
            quick_fails = if t_run.elapsed() < Duration::from_secs(2) {
                quick_fails + 1
            } else {
                0
            };
            if quick_fails >= 3 || !matches!(dev.chip.r8(0x00F0), Ok(v) if v != 0 && v != 0xff) {
                // the adapter no longer streams (or was unplugged): open it again from scratch
                break;
            }
        }
    }
}

/// One band scan on the running adapter (stream stopped): a quick retune and a few milliseconds of samples per step.
fn run_scan(
    shared: &Shared,
    dev: &mut rtl8822b::Device,
    scfg: &StreamCfg,
    prologue: &[u8],
    auto: bool,
) -> ScanResult {
    let t = Instant::now();
    let plan = scan::plan();
    let mut levels = Vec::new();
    let mut band = scan::empty_band();
    let mut m = scan::Measure::default();
    let mut iq = vec![Cf32::new(0.0, 0.0); BANK_SAMPLES];
    for (i, &centre) in plan.iter().enumerate() {
        set_state(shared, RadioState::Scanning(i as f32 / plan.len() as f32));
        if shared.stop.load(Ordering::Relaxed) {
            break;
        }
        let primary = ((centre - 5000) / 5 - 2) as u8;
        if let Err(e) = dev.retune(primary, 40) {
            log::warn!("scan: retune to {centre} MHz failed: {e}");
            continue;
        }
        m.reset();
        let mut n = 0;
        let st = wsdr::stream::run(
            &dev.chip.usb,
            scfg,
            prologue,
            |bank, _| {
                n += 1;
                if n <= SCAN_SETTLE_BANKS {
                    return true; // the synthesizer settles
                }
                for (s, w) in iq.iter_mut().zip(bank.as_chunks::<8>().0) {
                    let w = u64::from_le_bytes(*w);
                    *s = Cf32::new(la_i(w) as f32, la_q(w) as f32);
                }
                m.add(&iq);
                n < SCAN_SETTLE_BANKS + SCAN_BANKS
            },
            Some(&shared.stop),
        );
        if !st.error.is_empty() && m.frames() == 0 {
            log::warn!("scan: no samples at {centre} MHz: {}", st.error);
            continue;
        }
        levels.extend(m.levels(centre, scfg.fs()));
        m.add_to_band(centre, scfg.fs(), &mut band);
    }
    let seq = shared
        .status
        .lock()
        .unwrap()
        .scan
        .as_ref()
        .map_or(0, |r| r.seq)
        + 1;
    scan::result(&levels, band, auto, seq, t.elapsed().as_millis() as u32)
}

fn dsp_thread(
    shared: &Shared,
    cfg: LiveConfig,
    rx: &Receiver<Msg>,
    pool: &Sender<Box<[u8]>>,
    on_frame: FrameCallback,
) {
    // The video decoder runs on a thread of its own, fed the discriminator output: demodulation and decoding
    // take about the same time, so two cores keep up where one could not (a laptop or mini PC core).
    let (dec_tx, dec_rx) = bounded::<DecMsg>(DEC_QUEUE);
    let (back_tx, back_rx) = bounded::<(Vec<f32>, Vec<u8>)>(DEC_QUEUE + 4);
    std::thread::scope(|sc| {
        std::thread::Builder::new()
            .name("fpv-decode".into())
            .spawn_scoped(sc, || {
                realtime_thread(false);
                decode_thread(shared, &cfg, &dec_rx, &back_tx, &on_frame);
            })
            .expect("decode thread");
        demod_loop(shared, &cfg, rx, pool, &dec_tx, &back_rx);
        drop(dec_tx); // ends the decode thread
    });
}

/// Messages to the decode thread.
enum DecMsg {
    /// A new carrier: a fresh decoder at this discriminator rate.
    New(f64),
    /// Discriminator output (MHz) and, with sparkle repair, its click marks.
    Data(Vec<f32>, Vec<u8>),
}

/// Discriminator blocks queued for the decoder (one per bank: ~0.2 ms each).
const DEC_QUEUE: usize = 64;

/// The decoder, on this thread alone or (`TwoCore`) with its track half on a second one.
enum Dec {
    One(Box<Decoder>),
    Two(TwoCore),
}

/// Two-core decoding where there are cores to spare: with the radio, demodulation and the window, a computer
/// needs at least four.
fn two_core_decoding() -> bool {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get) >= 4
}

fn decode_thread(
    shared: &Shared,
    cfg: &LiveConfig,
    rx: &Receiver<DecMsg>,
    back: &Sender<(Vec<f32>, Vec<u8>)>,
    on_frame: &FrameCallback,
) {
    let two = two_core_decoding();
    log::info!(
        "decoding on {} ({} cores)",
        if two { "two threads" } else { "one thread" },
        std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
    );
    let mut dec: Option<Dec> = None;
    let mut fs = 20e6;
    // the decoder's options, with the switches as last set (Live::set_decode_opts)
    let mut opts = cfg.decoder;
    let mut opts_ver = 0u32;
    // busy time per stage: one thread, or the filter half (here) and the track half (the second thread)
    let (mut busy, mut busy2, mut signal, mut t_report) =
        (Duration::ZERO, Duration::ZERO, 0f64, Instant::now());
    while let Ok(m) = rx.recv() {
        match m {
            DecMsg::New(f) => {
                fs = f;
                let cb = on_frame.clone();
                let mut d = Decoder::new(f, Some(Box::new(move |fr: &Frame| cb(fr))), opts);
                if let Some(cb) = cfg.on_lines.clone() {
                    d.set_line_sink(Some(Box::new(move |l: &Lines| cb(l))));
                }
                // (the old decoder, two-core, finishes its blocks and stops its thread here)
                dec = Some(if two {
                    Dec::Two(d.two_core_with(|| realtime_thread(false)))
                } else {
                    Dec::One(Box::new(d))
                });
                (busy, busy2, signal) = (Duration::ZERO, Duration::ZERO, 0.0);
            }
            DecMsg::Data(disc, bad) => {
                let v = shared.opts_ver.load(Ordering::Relaxed);
                if v != opts_ver {
                    opts_ver = v;
                    let o = *shared.opts.lock().unwrap();
                    (
                        opts.repair,
                        opts.adaptive_comb,
                        opts.smooth_lines,
                        opts.denoise,
                        opts.edge_colour,
                        opts.still_weave,
                    ) = (
                        o.repair,
                        o.adaptive_comb,
                        o.smooth_lines,
                        o.denoise,
                        o.edge_colour,
                        o.still_weave,
                    );
                    log::info!(
                        "decoding: sparkle repair {}, adaptive comb {}, smooth lines {}, noise reduction {}, clean OSD colour {}, still weave {}",
                        o.repair,
                        o.adaptive_comb,
                        o.smooth_lines,
                        o.denoise,
                        o.edge_colour,
                        o.still_weave
                    );
                    let sw = fpv_dsp::decoder::Switches {
                        repair: o.repair,
                        adaptive_comb: o.adaptive_comb,
                        smooth_lines: o.smooth_lines,
                        colour: opts.colour,
                        denoise: o.denoise,
                        edge_colour: o.edge_colour,
                        still_weave: o.still_weave,
                    };
                    match &mut dec {
                        Some(Dec::One(d)) => d.set_live_opts(sw),
                        Some(Dec::Two(t)) => t.set_live_opts(sw),
                        None => {}
                    }
                }
                if let Some(d) = &mut dec {
                    let marks = Some(bad.as_slice()).filter(|b| !b.is_empty());
                    let stats = match d {
                        Dec::One(d) => {
                            let t0 = Instant::now();
                            d.decode(&disc, marks);
                            busy += t0.elapsed();
                            d.stats()
                        }
                        Dec::Two(t) => {
                            t.decode(&disc, marks);
                            t.stats()
                        }
                    };
                    signal += disc.len() as f64 / fs;
                    let mut s = shared.status.lock().unwrap();
                    s.decoder = stats;
                    s.std_name = s.decoder.std_name;
                    if t_report.elapsed() >= Duration::from_secs(1) {
                        let load = |b: Duration| (b.as_secs_f64() / signal.max(1e-9)) as f32;
                        s.decode_load = match d {
                            Dec::One(_) => load(busy),
                            Dec::Two(t) => {
                                // the busier half sets the pace
                                let (f, k) = t.busy();
                                let l = load(f - busy).max(load(k - busy2));
                                (busy, busy2) = (f, k);
                                l
                            }
                        };
                        if matches!(d, Dec::One(_)) {
                            busy = Duration::ZERO;
                        }
                        s.dsp_load = s.demod_load.max(s.decode_load);
                        (signal, t_report) = (0.0, Instant::now());
                    }
                }
                let _ = back.try_send((disc, bad));
            }
        }
    }
}

fn demod_loop(
    shared: &Shared,
    cfg: &LiveConfig,
    rx: &Receiver<Msg>,
    pool: &Sender<Box<[u8]>>,
    dec_tx: &Sender<DecMsg>,
    back: &Receiver<(Vec<f32>, Vec<u8>)>,
) {
    // demodulate one block and hand it to the decoder (blocks when the decoder is behind: the bank queue in
    // front of this thread then drops, never the radio)
    let send = |fe: &mut FrontEnd, xs: &[Cf32]| -> bool {
        let (mut disc, mut bad) = back.try_recv().unwrap_or_default();
        bad.clear();
        let repair = shared.repair.load(Ordering::Relaxed);
        fe.demod(xs, &mut disc, repair.then_some(&mut bad));
        dec_tx.send(DecMsg::Data(disc, bad)).is_ok()
    };
    let mut fe: Option<FrontEnd> = None;
    let mut fs = 40e6;
    let mut expect_hz = 0.0;
    let mut scan: Vec<Cf32> = Vec::new();
    let mut last_seq: Option<u32> = None;
    let mut last_iq = Cf32::new(0.0, 0.0);
    let mut fill = vec![Cf32::new(0.0, 0.0); BANK_SAMPLES];
    let mut iq = vec![Cf32::new(0.0, 0.0); BANK_SAMPLES];
    // the two antennas, before they are combined
    let mut comb = Combiner::new(Antennas::Both);
    let mut iq_a = vec![Cf32::new(0.0, 0.0); BANK_SAMPLES];
    let mut iq_b = vec![Cf32::new(0.0, 0.0); BANK_SAMPLES];
    // the live spectrum, averaged in power
    let mut psd = Psd::new(SPECTRUM_FFT);
    let mut spec_avg: Vec<f64> = Vec::new();
    let (mut t_spec, mut t_spec_pub) = (Instant::now(), Instant::now());
    let (mut e2, mut n_e2) = (0f64, 0u64);
    let mut t_report = Instant::now();
    let (mut found, mut t_rescan) = (false, Instant::now());
    let (mut busy, mut n_banks) = (Duration::ZERO, 0u64);
    loop {
        let msg = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(m) => m,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                if shared.stop.load(Ordering::Relaxed) {
                    return;
                }
                continue;
            }
            Err(_) => return,
        };
        match msg {
            Msg::Reset {
                fs: f,
                expect_hz: x,
            } => {
                fs = f;
                expect_hz = x;
                spec_avg.clear();
                {
                    let mut s = shared.status.lock().unwrap();
                    s.spectrum = None;
                    s.snr_db = None;
                }
                fe = None;
                found = false;
                scan.clear();
                last_seq = None;
            }
            Msg::Bank(b, seq) => {
                let t_bank = Instant::now();
                // Banks lost on the way (the stream dropped them, or this queue was full) leave a hole in time:
                // fed straight on, every line after it is 3.2 lines early and the field torn until the decoder
                // re-phases (a frame in eight shifted ~20 lines on a PC losing ~20 banks a second). Stood in for by
                // the carrier at its own frequency, the timing runs on through it; marked lost, the decoder keeps
                // the previous picture's rows there instead of drawing a few flat lines.
                let lost = last_seq.map_or(0, |l| seq.wrapping_sub(l).wrapping_sub(1));
                last_seq = Some(seq);
                // ... but not while the DSP is behind (banks waiting in its queue): stood-in banks are as much work
                // as real ones, so it would never catch up; the decoder re-phases over the gap instead
                if (1..=MAX_FILL_BANKS).contains(&lost)
                    && rx.len() < QUEUE_BANKS / 4
                    && let Some(fe) = &mut fe
                {
                    for _ in 0..lost {
                        fe.stand_in(last_iq, &mut fill);
                        last_iq = fill[BANK_SAMPLES - 1];
                        if !send(fe, &fill) {
                            return;
                        }
                    }
                    shared.status.lock().unwrap().filled += u64::from(lost);
                    n_banks += u64::from(lost); // (demodulated too: they count in its load)
                }
                let mode = antennas_of(shared.antennas.load(Ordering::Relaxed));
                if mode == Antennas::A {
                    for (s, w) in iq.iter_mut().zip(b.as_chunks::<8>().0) {
                        let w = u64::from_le_bytes(*w);
                        *s = Cf32::new(la_i(w) as f32, la_q(w) as f32);
                    }
                } else {
                    // path B sits above path A in each word (DMA_BOTH_PATHS)
                    for ((sa, sb), w) in iq_a.iter_mut().zip(&mut iq_b).zip(b.as_chunks::<8>().0) {
                        let w = u64::from_le_bytes(*w);
                        *sa = Cf32::new(la_i(w) as f32, la_q(w) as f32);
                        *sb = Cf32::new(la_i(w >> 24) as f32, la_q(w >> 24) as f32);
                    }
                    comb.mode = mode;
                    comb.combine(&iq_a, &iq_b, &mut iq);
                }
                let _ = pool.try_send(b);
                last_iq = iq[BANK_SAMPLES - 1];
                if t_spec.elapsed() >= SPECTRUM_EVERY {
                    t_spec = Instant::now();
                    psd.reset();
                    psd.add(&iq);
                    let db = psd.db();
                    if spec_avg.len() != db.len() {
                        spec_avg = vec![0.0; db.len()];
                    }
                    let first = spec_avg.iter().all(|&x| x == 0.0);
                    // full scale: a full-scale tone in one bin (12-bit I and Q, Hann window: gain n/2)
                    let fsc = 2048.0 * 2048.0 * (SPECTRUM_FFT as f64 / 2.0).powi(2);
                    for (a, &d) in spec_avg.iter_mut().zip(&db) {
                        let l = 10f64.powf(f64::from(d) / 10.0) / fsc;
                        *a = if first { l } else { 0.75 * *a + 0.25 * l };
                    }
                    if t_spec_pub.elapsed() >= SPECTRUM_PUBLISH {
                        t_spec_pub = Instant::now();
                        let db: Vec<f32> = spec_avg
                            .iter()
                            .map(|&p| (10.0 * (p + 1e-20).log10()) as f32)
                            .collect();
                        let mut s = shared.status.lock().unwrap();
                        let carrier = s.carrier_found.then_some(s.offset_hz);
                        s.snr_db = carrier.map(|c| fpv_dsp::spectrum::snr_db(&db, fs, c, 5e6));
                        s.spectrum = Some(std::sync::Arc::new(LiveSpectrum {
                            centre_mhz: s.centre_mhz,
                            fs,
                            db,
                            carrier_hz: carrier,
                        }));
                    }
                }
                for s in &iq {
                    e2 += f64::from(s.norm_sqr());
                }
                n_e2 += iq.len() as u64;
                // no carrier at the start (transmitter off?): keep looking, once a second
                if fe.is_some() && !found && t_rescan.elapsed() >= Duration::from_secs(1) {
                    scan.extend_from_slice(&iq);
                    if scan.len() >= RESCAN_SAMPLES {
                        let (shift, ok) = find_carrier(&scan, fs, expect_hz);
                        scan.clear();
                        t_rescan = Instant::now();
                        if ok {
                            found = true;
                            if let Some(fe) = &mut fe {
                                fe.set_shift(shift);
                            }
                            let mut s = shared.status.lock().unwrap();
                            s.offset_hz = shift;
                            s.carrier_found = true;
                            log::info!("carrier found at {:+.2} MHz", shift / 1e6);
                        }
                    }
                }
                match &mut fe {
                    Some(fe) => {
                        if !send(fe, &iq) {
                            return;
                        }
                    }
                    None => {
                        scan.extend_from_slice(&iq);
                        if scan.len() >= SCAN_SAMPLES {
                            let (shift, ok) = find_carrier(&scan, fs, expect_hz);
                            // demodulation only here (its own decoder stays idle); decoding is on the decode thread
                            let mut f = FrontEnd::new(fs, shift, None, cfg.decoder, cfg.frontend);
                            if dec_tx.send(DecMsg::New(f.fs_demod())).is_err()
                                || !send(&mut f, &scan)
                            {
                                return;
                            }
                            scan.clear();
                            fe = Some(f);
                            (found, t_rescan) = (ok, Instant::now());
                            let mut s = shared.status.lock().unwrap();
                            s.offset_hz = shift;
                            s.carrier_found = ok;
                        }
                    }
                }
                busy += t_bank.elapsed();
                n_banks += 1;
                let mut s = shared.status.lock().unwrap();
                s.banks += 1;
                if t_report.elapsed() >= Duration::from_secs(1) && n_e2 > 0 {
                    let signal = n_banks as f64 * BANK_SAMPLES as f64 / fs;
                    s.demod_load = (busy.as_secs_f64() / signal.max(1e-9)) as f32;
                    s.dsp_load = s.demod_load.max(s.decode_load);
                    (busy, n_banks) = (Duration::ZERO, 0);
                    // full scale is the 12-bit LA value (2048) on each of I and Q
                    s.power_dbfs =
                        (10.0 * (e2 / n_e2 as f64 / (2.0 * 2048.0 * 2048.0)).log10()) as f32;
                    s.diversity = (antennas_of(shared.antennas.load(Ordering::Relaxed))
                        == Antennas::Both)
                        .then(|| comb.stats());
                    (e2, n_e2) = (0.0, 0);
                    t_report = Instant::now();
                }
            }
        }
    }
}

/// The carrier's offset from the chip's centre: the spectral hump nearest the expected offset, within 4 MHz.
fn find_carrier(x: &[Cf32], fs: f64, expect_hz: f64) -> (f64, bool) {
    let mut psd = Psd::new(1024);
    psd.add(x);
    find_humps(&psd.db(), fs, 0.42 * fs)
        .iter()
        .filter(|h| (h.offset_hz - expect_hz).abs() < 4e6)
        .min_by(|a, b| {
            (a.offset_hz - expect_hz)
                .abs()
                .total_cmp(&(b.offset_hz - expect_hz).abs())
        })
        .map_or((expect_hz, false), |h| (h.offset_hz, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centres() {
        // R8 5917 -> 5910 (as fpv-snowcatcher record and the capture script tune it)
        assert_eq!(centre_for(5917), 5910);
        assert_eq!(centre_for(5658), 5650);
    }
}
