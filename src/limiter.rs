//! Stereo-linked soft limiter.
//!
//! Instant attack (so the output can never exceed the ceiling) and a smooth
//! exponential release (so gain changes are inaudible on speech and clips).
//! No lookahead, so it adds zero latency to the mic path.

/// -1 dBFS.
pub const DEFAULT_CEILING: f32 = 0.891_250_9;

pub struct Limiter {
    ceiling: f32,
    gain: f32,
    release_coef: f32,
    /// Lowest gain applied since the last call to `take_min_gain`.
    min_gain: f32,
}

impl Limiter {
    pub fn new(sample_rate: u32, ceiling: f32, release_ms: f32) -> Self {
        let release_samples = (release_ms / 1000.0 * sample_rate as f32).max(1.0);
        Self {
            ceiling,
            gain: 1.0,
            // One-pole coefficient: reach ~63% of the way back to unity in `release_ms`.
            release_coef: 1.0 - (-1.0 / release_samples).exp(),
            min_gain: 1.0,
        }
    }

    pub fn with_defaults(sample_rate: u32) -> Self {
        Self::new(sample_rate, DEFAULT_CEILING, 80.0)
    }

    pub fn ceiling(&self) -> f32 {
        self.ceiling
    }

    /// Process interleaved stereo in place.
    pub fn process_stereo(&mut self, buf: &mut [f32]) {
        for frame in buf.chunks_exact_mut(2) {
            let (mut l, mut r) = (frame[0], frame[1]);
            if !l.is_finite() {
                l = 0.0;
            }
            if !r.is_finite() {
                r = 0.0;
            }
            let peak = l.abs().max(r.abs());
            let target = if peak > self.ceiling { self.ceiling / peak } else { 1.0 };
            if target < self.gain {
                self.gain = target; // instant attack
            } else {
                self.gain += (target - self.gain) * self.release_coef;
                if self.gain > target {
                    self.gain = target;
                }
            }
            if self.gain < self.min_gain {
                self.min_gain = self.gain;
            }
            frame[0] = l * self.gain;
            frame[1] = r * self.gain;
        }
    }

    /// Returns the lowest gain since the last call (1.0 = no reduction) and resets it.
    pub fn take_min_gain(&mut self) -> f32 {
        let g = self.min_gain;
        self.min_gain = self.gain;
        g
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_signal_is_untouched() {
        let mut lim = Limiter::with_defaults(48_000);
        let mut buf: Vec<f32> = (0..960).map(|i| 0.5 * ((i as f32) * 0.05).sin()).collect();
        let orig = buf.clone();
        lim.process_stereo(&mut buf);
        assert_eq!(buf, orig);
    }

    #[test]
    fn hot_signal_never_exceeds_ceiling() {
        let mut lim = Limiter::with_defaults(48_000);
        // 4x over full scale, plus spikes.
        let mut buf: Vec<f32> = (0..48_000)
            .map(|i| {
                let s = 4.0 * ((i as f32) * 0.03).sin();
                if i % 997 == 0 { 20.0 } else { s }
            })
            .collect();
        lim.process_stereo(&mut buf);
        let peak = buf.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak <= DEFAULT_CEILING + 1e-6, "peak {peak}");
        assert!(lim.take_min_gain() < 0.25);
    }

    #[test]
    fn gain_recovers_after_a_peak() {
        let mut lim = Limiter::with_defaults(48_000);
        let mut spike = vec![2.0f32, 2.0];
        lim.process_stereo(&mut spike);
        // 1 s of quiet signal afterwards: gain must be back to ~unity.
        let mut quiet = vec![0.1f32; 96_000];
        lim.process_stereo(&mut quiet);
        assert!((quiet[quiet.len() - 1] - 0.1).abs() < 1e-3);
    }

    #[test]
    fn nan_is_silenced() {
        let mut lim = Limiter::with_defaults(48_000);
        let mut buf = vec![f32::NAN, f32::INFINITY, 0.2, 0.2];
        lim.process_stereo(&mut buf);
        assert!(buf.iter().all(|x| x.is_finite()));
    }
}
