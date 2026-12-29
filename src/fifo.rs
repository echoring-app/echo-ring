//! Lock-free audio FIFOs between device clocks, with drift correction.
//!
//! Each audio device runs on its own clock. A [`DriftResampler`] sits on the
//! reading side of a single-producer/single-consumer ring buffer and pulls
//! fixed-size blocks through a sinc resampler whose ratio is nudged (±0.4 %)
//! to keep the ring's fill level at a small target. This both converts sample
//! rates (e.g. a 44.1 kHz mic into the 48 kHz mix) and absorbs clock drift so
//! long sessions never crackle or slowly build up latency.

use ringbuf::traits::{Consumer, Observer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Adjustable, Async, FixedAsync, Indexing, Resampler, SincInterpolationParameters,
    SincInterpolationType, WindowFunction,
};

use crate::Error;

/// Create an SPSC ring buffer of `f32` samples.
pub fn audio_fifo(capacity_samples: usize) -> (HeapProd<f32>, HeapCons<f32>) {
    HeapRb::<f32>::new(capacity_samples.max(1)).split()
}

/// Max relative ratio deviation used for drift correction.
const MAX_ADJUST: f64 = 0.004;

pub struct DriftResampler {
    cons: HeapCons<f32>,
    channels: usize,
    block: usize,
    resampler: Async<f32>,
    inbuf: Vec<f32>,
    target: usize,
    max_target: usize,
    fill_avg: f64,
    min_avg: Option<f64>,
    win_min: usize,
    win_blocks: u32,
    primed: bool,
    underruns: u32,
    /// Extra fill required before (re)starting: one 10 ms device period, since the
    /// reader usually pulls a whole period of blocks back to back.
    prime_extra: usize,
    blocks_done: u64,
}

/// About one second of 96-frame blocks.
const STARTUP_BLOCKS: u64 = 500;

impl DriftResampler {
    /// * `block` – frames produced per call to [`produce`](Self::produce).
    /// * `target_frames` – safety margin (input frames) kept in the ring at its
    ///   lowest point; grows automatically after an underrun, up to `max_target_frames`.
    pub fn new(
        cons: HeapCons<f32>,
        channels: usize,
        in_rate: u32,
        out_rate: u32,
        block: usize,
        target_frames: usize,
        max_target_frames: usize,
    ) -> Result<Self, Error> {
        // Short filter: this is on the real-time path. 64 taps with a Blackman-Harris
        // window keeps aliasing well below audibility for voice at ~0.7 ms of delay.
        let params = SincInterpolationParameters::new(64, WindowFunction::BlackmanHarris2)
            .oversampling_factor(128)
            .interpolation(SincInterpolationType::Linear);
        let resampler = Async::<f32>::new_sinc(
            out_rate as f64 / in_rate as f64,
            1.0 + 2.0 * MAX_ADJUST,
            &params,
            block,
            channels,
            FixedAsync::Output,
        )
        .map_err(|e| format!("resampler: {e}"))?;
        let inbuf = vec![0.0; resampler.input_frames_max() * channels];
        Ok(Self {
            cons,
            channels,
            block,
            resampler,
            inbuf,
            target: target_frames.max(1),
            max_target: max_target_frames.max(target_frames),
            fill_avg: 0.0,
            min_avg: None,
            win_min: usize::MAX,
            win_blocks: 0,
            primed: false,
            underruns: 0,
            prime_extra: (in_rate / 100) as usize,
            blocks_done: 0,
        })
    }

    pub fn block_frames(&self) -> usize {
        self.block
    }

    pub fn target_frames(&self) -> usize {
        self.target
    }

    /// Smoothed fill level of the ring, in input frames.
    pub fn avg_fill_frames(&self) -> f64 {
        if self.primed { self.fill_avg } else { 0.0 }
    }

    /// Resampler group delay in output frames.
    pub fn resampler_delay_frames(&self) -> usize {
        self.resampler.output_delay()
    }

    pub fn underruns(&self) -> u32 {
        self.underruns
    }

    /// Fill `out` (exactly `block * channels` interleaved samples). Never
    /// allocates or blocks; outputs silence while (re)buffering.
    ///
    /// The controller regulates the *lowest* fill level seen in each ~170 ms
    /// window (the moment just before the producer's next burst arrives) to
    /// `need + target`, i.e. it keeps just `target` frames of safety margin.
    /// Regulating the minimum rather than the average keeps latency as low as
    /// the two devices' callback timing allows.
    pub fn produce(&mut self, out: &mut [f32]) {
        let ch = self.channels;
        self.blocks_done += 1;
        debug_assert_eq!(out.len(), self.block * ch);
        let mut fill = self.cons.occupied_len() / ch;
        let need = self.resampler.input_frames_next();
        let desired = need + self.target;

        if !self.primed {
            if fill >= desired + self.prime_extra {
                self.primed = true;
                self.fill_avg = fill as f64;
                self.min_avg = None;
                self.win_min = usize::MAX;
                self.win_blocks = 0;
            } else {
                out.fill(0.0);
                return;
            }
        }

        // After a stall (e.g. the reader was paused) drop the backlog instead of
        // carrying the extra latency forever.
        let stall_limit = (desired + self.block) * 4 + self.max_target;
        if fill > stall_limit {
            let keep = desired + self.block;
            self.cons.skip((fill - keep) * ch);
            fill = keep;
            self.min_avg = None;
        }

        self.fill_avg += (fill as f64 - self.fill_avg) * 0.05;
        self.win_min = self.win_min.min(fill);
        self.win_blocks += 1;
        if self.win_blocks >= 64 {
            let m = self.win_min as f64;
            let excess = self.win_min.saturating_sub(desired);
            if self.min_avg.is_none() && excess > self.block {
                // First measurement after (re)starting: we primed with a full device
                // period of headroom. Drop what turned out not to be needed at once,
                // instead of draining it slowly through the ±0.4 % ratio adjustment.
                let drop = excess.min(self.cons.occupied_len() / ch);
                self.cons.skip(drop * ch);
                fill -= drop.min(fill);
                self.min_avg = Some(desired as f64);
            } else {
                self.min_avg = Some(match self.min_avg {
                    None => m,
                    Some(a) => a + (m - a) * 0.3,
                });
            }
            self.win_min = usize::MAX;
            self.win_blocks = 0;
        }
        if let Some(min_avg) = self.min_avg {
            let scale = desired.max(self.block) as f64;
            let err = ((min_avg - desired as f64) / scale).clamp(-1.0, 1.0);
            // More data than wanted → consume faster → fewer output frames per input frame.
            let _ = self.resampler.set_resample_ratio_relative(1.0 - MAX_ADJUST * err, true);
        }

        let got = if fill >= need {
            self.cons.pop_slice(&mut self.inbuf[..need * ch]) / ch
        } else {
            let n = self.cons.pop_slice(&mut self.inbuf[..fill * ch]) / ch;
            self.underruns = self.underruns.wrapping_add(1);
            self.primed = false;
            // Start-up hiccups (first callbacks, initial buffer fills) do not count:
            // only grow the safety margin for underruns once running.
            if self.blocks_done > STARTUP_BLOCKS {
                self.target = (self.target + self.block / 2).min(self.max_target);
            }
            n
        };

        let frames_in = self.inbuf.len() / ch;
        let (Ok(input), Ok(mut output)) = (
            InterleavedSlice::new(&self.inbuf[..], ch, frames_in),
            InterleavedSlice::new_mut(out, ch, self.block),
        ) else {
            return;
        };
        let indexing = Indexing::new().partial_len(got);
        let idx = if got < need { Some(&indexing) } else { None };
        if self.resampler.process_into_buffer(&input, &mut output, idx).is_err() {
            out.fill(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ringbuf::traits::Producer;

    /// Simulate a producer on one clock and a consumer on another and check
    /// that the fill level stays bounded with no underruns once primed.
    fn simulate(in_rate: f64, out_rate: u32, seconds: usize) -> (u32, f64, usize) {
        let (mut prod, cons) = audio_fifo(48_000);
        let block = 128;
        let mut dr = DriftResampler::new(cons, 1, in_rate.round() as u32, out_rate, block, 96, 4800)
            .unwrap();
        let tick_in = in_rate / 100.0; // 10 ms of producer audio per tick (fractional)
        let tick_out = out_rate as f64 / 100.0;
        let mut acc_in = 0.0;
        let mut owed_out = 0.0;
        let mut out = vec![0.0f32; block];
        let mut phase = 0.0f32;
        let mut max_fill = 0usize;
        let chunk = vec![0.0f32; 2048];
        for _ in 0..seconds * 100 {
            acc_in += tick_in;
            let n = acc_in.floor() as usize;
            acc_in -= n as f64;
            let mut c = chunk[..n].to_vec();
            for s in c.iter_mut() {
                *s = phase.sin() * 0.5;
                phase += 0.05;
            }
            prod.push_slice(&c);
            owed_out += tick_out;
            while owed_out >= block as f64 {
                dr.produce(&mut out);
                owed_out -= block as f64;
            }
            max_fill = max_fill.max(prod.occupied_len());
        }
        (dr.underruns(), dr.avg_fill_frames(), max_fill)
    }

    #[test]
    fn same_rate_with_clock_drift_is_stable() {
        // Producer clock 0.1 % fast (1000 ppm, far worse than real hardware).
        let (underruns, avg, max_fill) = simulate(48_048.0, 48_000, 120);
        assert!(underruns <= 1, "underruns {underruns}");
        assert!(avg < 1500.0, "avg fill {avg}");
        assert!(max_fill < 4000, "max fill {max_fill}");
    }

    #[test]
    fn slow_producer_clock_is_stable() {
        let (underruns, avg, _) = simulate(47_952.0, 48_000, 120);
        assert!(underruns <= 1, "underruns {underruns}");
        assert!(avg > 100.0 && avg < 1500.0, "avg fill {avg}");
    }

    #[test]
    fn converts_44k1_mic_to_48k() {
        let (underruns, avg, _) = simulate(44_100.0, 48_000, 60);
        assert!(underruns <= 1, "underruns {underruns}");
        assert!(avg < 1500.0, "avg fill {avg}");
    }

    #[test]
    fn silence_until_primed_and_after_underrun() {
        let (mut prod, cons) = audio_fifo(4800);
        let mut dr = DriftResampler::new(cons, 2, 48_000, 48_000, 128, 96, 4800).unwrap();
        let mut out = vec![1.0f32; 256];
        dr.produce(&mut out);
        assert!(out.iter().all(|&x| x == 0.0), "must be silent before priming");
        for _ in 0..STARTUP_BLOCKS {
            dr.produce(&mut out); // get past the start-up grace period
        }
        prod.push_slice(&vec![0.25f32; 800 * 2]);
        // Drain past the end: must not panic, must count the underrun, must raise the target.
        for _ in 0..10 {
            dr.produce(&mut out);
        }
        assert!(dr.underruns() >= 1);
        assert!(dr.target_frames() > 96);
    }

    #[test]
    fn ring_buffer_is_fifo_and_bounded() {
        let (mut prod, mut cons) = audio_fifo(8);
        assert_eq!(prod.push_slice(&[1.0, 2.0, 3.0]), 3);
        assert_eq!(prod.push_slice(&[4.0; 10]), 5, "capacity must bound the writes");
        let mut out = [0.0f32; 4];
        assert_eq!(cons.pop_slice(&mut out), 4);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(cons.occupied_len(), 4);
    }
}
