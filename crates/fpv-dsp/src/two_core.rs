//! Two-core decoding (PlayRX's `kepyur-0008-two-core-decode.patch`, done per block): the decoder's filter half
//! (sync, brightness and comb filters) on the caller's thread, its track half (colour, the line grid, drawing the
//! lines, building the pictures) on a thread of its own. One feed then uses two cores, for computers whose one
//! core can't keep up.
//!
//! The filter half needs a few of the track half's values (line period, sync depth, comb on, the standard). Here
//! it uses them as they were after the track half finished the block `LAG` blocks earlier: always that block, so
//! the pictures are the same from run to run and don't depend on how the threads happen to be scheduled. Those
//! values change only slowly (an acquisition: the first ~1 ms after it filtered with the previous standard's
//! settings), so the pictures are the same as one-thread decoding's but for the lines just after an acquisition.

use crate::decoder::{Decoder, DecoderStats, FilterHalf, Filtered, Published};
use std::sync::mpsc::{Receiver, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Blocks in flight between the two halves (the filter half at most this many ahead).
const LAG: usize = 4;

struct Block {
    y: Vec<Filtered>,
    bad: Vec<u8>,
    /// The track half's values after it tracked this block.
    publ: Published,
    /// New live switches for the track half, applied before this block (`TwoCore::set_live_opts`).
    opts: Option<(bool, bool, bool, bool)>,
}

#[derive(Default)]
struct Shared {
    stats: DecoderStats,
    track_busy: Duration,
}

pub struct TwoCore {
    filt: Box<FilterHalf>,
    tx: Option<SyncSender<Block>>,
    back: Receiver<Block>,
    shared: Arc<Mutex<Shared>>,
    worker: Option<JoinHandle<()>>,
    /// Blocks sent so far.
    k: usize,
    first: Published,
    filter_busy: Duration,
    /// Switches to send with the next block.
    pending: Option<(bool, bool, bool, bool)>,
}

impl Decoder {
    /// This decoder on two cores. Its frame and line sinks are then called on the second thread.
    pub fn two_core(self) -> TwoCore {
        self.two_core_with(|| {})
    }

    /// As `two_core`; `on_start` runs first on the second thread (to give it the caller's priority, say).
    pub fn two_core_with<F: FnOnce() + Send + 'static>(mut self, on_start: F) -> TwoCore {
        let filt = self
            .take_filter()
            .expect("the decoder's filter half is here");
        let first = self.published();
        let (tx, rx) = sync_channel::<Block>(LAG);
        let (back_tx, back) = channel::<Block>();
        let shared = Arc::new(Mutex::new(Shared {
            stats: self.stats(),
            track_busy: Duration::ZERO,
        }));
        let sh = shared.clone();
        let worker = std::thread::Builder::new()
            .name("fpv-decode-2".into())
            .spawn(move || {
                on_start();
                let mut dec = self;
                while let Ok(mut b) = rx.recv() {
                    if let Some((r, a, s, c)) = b.opts.take() {
                        dec.set_live_opts(r, a, s, c);
                    }
                    let t0 = Instant::now();
                    if b.bad.is_empty() {
                        for &y in &b.y {
                            dec.track(y, 0);
                        }
                    } else {
                        for (&y, &bd) in b.y.iter().zip(&b.bad) {
                            dec.track(y, bd);
                        }
                    }
                    b.publ = dec.published();
                    {
                        let mut s = sh.lock().unwrap();
                        s.stats = dec.stats();
                        s.track_busy += t0.elapsed();
                    }
                    if back_tx.send(b).is_err() {
                        break;
                    }
                }
            })
            .expect("second decode thread");
        TwoCore {
            filt,
            tx: Some(tx),
            back,
            shared,
            worker: Some(worker),
            k: 0,
            first,
            filter_busy: Duration::ZERO,
            pending: None,
        }
    }
}

impl TwoCore {
    /// As `Decoder::set_live_opts`: the filter half's switch now, the track half's with the next block.
    pub fn set_live_opts(
        &mut self,
        repair: bool,
        adaptive_comb: bool,
        smooth_lines: bool,
        colour: bool,
    ) {
        self.filt.adaptive = adaptive_comb;
        self.pending = Some((repair, adaptive_comb, smooth_lines, colour));
    }

    /// Discriminator output (MHz) -> pictures, as `Decoder::decode`.
    pub fn decode(&mut self, d: &[f32], bad: Option<&[u8]>) {
        if d.is_empty() {
            return;
        }
        // the filter half's values: from the block LAG back (the track half returns blocks in order)
        let (mut b, p) = if self.k < LAG {
            (
                Block {
                    y: Vec::new(),
                    bad: Vec::new(),
                    publ: self.first,
                    opts: None,
                },
                self.first,
            )
        } else {
            match self.back.recv() {
                Ok(b) => {
                    let p = b.publ;
                    (b, p)
                }
                Err(_) => return, // (the second thread has gone)
            }
        };
        let t0 = Instant::now();
        b.y.clear();
        b.y.extend(d.iter().map(|&x| self.filt.sample(x, p)));
        b.bad.clear();
        if let Some(bd) = bad {
            b.bad.extend_from_slice(&bd[..d.len().min(bd.len())]);
            b.bad.resize(d.len(), 0);
        }
        b.opts = self.pending.take();
        self.filter_busy += t0.elapsed();
        if let Some(tx) = &self.tx
            && tx.send(b).is_ok()
        {
            self.k += 1;
        }
    }

    /// The track half's figures, as of the last block it finished.
    pub fn stats(&self) -> DecoderStats {
        self.shared.lock().unwrap().stats
    }

    /// Time spent so far in the filter half (this thread) and the track half (the second thread).
    pub fn busy(&self) -> (Duration, Duration) {
        (self.filter_busy, self.shared.lock().unwrap().track_busy)
    }

    /// Waits for everything sent to be decoded (and stops the second thread); the final figures.
    pub fn finish(&mut self) -> DecoderStats {
        self.stop();
        self.stats()
    }

    fn stop(&mut self) {
        drop(self.tx.take());
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

impl Drop for TwoCore {
    fn drop(&mut self) {
        self.stop();
    }
}
