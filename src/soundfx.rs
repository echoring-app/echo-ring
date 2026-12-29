//! Sound effects of one sound: speed, pitch, bass, fried (distortion), reverb and reverse. Worked out once, when the
//! sound is read into memory, so playing it costs nothing extra. The file is never changed.

use serde::{Deserialize, Serialize};

use crate::voice::Biquad;
use crate::{Error, SAMPLE_RATE};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundFx {
    /// 0.5 (half speed) to 2.0; the pitch stays.
    pub speed: f32,
    /// Semitones, -12 to 12; the length stays.
    pub pitch: f32,
    /// Extra bass in dB, 0 to 15.
    pub bass: f32,
    /// Distortion, 0.0 to 1.0: from a little crunchy to broken like in a meme.
    pub fried: f32,
    /// 0.0 to 1.0.
    pub reverb: f32,
    pub reverse: bool,
}

impl Default for SoundFx {
    fn default() -> Self {
        Self { speed: 1.0, pitch: 0.0, bass: 0.0, fried: 0.0, reverb: 0.0, reverse: false }
    }
}

impl SoundFx {
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }

    pub fn sanitize(&mut self) {
        let fix = |v: f32, lo: f32, hi: f32, or: f32| if v.is_finite() { v.clamp(lo, hi) } else { or };
        self.speed = fix(self.speed, 0.5, 2.0, 1.0);
        self.pitch = fix(self.pitch, -12.0, 12.0, 0.0);
        self.bass = fix(self.bass, 0.0, 15.0, 0.0);
        self.fried = fix(self.fried, 0.0, 1.0, 0.0);
        self.reverb = fix(self.reverb, 0.0, 1.0, 0.0);
    }

    /// Apply to an interleaved stereo clip.
    pub fn apply(mut self, mut x: Vec<f32>) -> Result<Vec<f32>, Error> {
        self.sanitize();
        let peak = |x: &[f32]| x.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let before = peak(&x).max(0.98);
        if self.reverse {
            for i in 0..x.len() / 4 {
                let j = x.len() / 2 - 1 - i;
                x.swap(2 * i, 2 * j);
                x.swap(2 * i + 1, 2 * j + 1);
            }
        }
        let ratio = 2.0f64.powf(self.pitch as f64 / 12.0);
        if self.pitch != 0.0 {
            // Faster and higher, like a tape; the stretch below gives the length back.
            x = crate::sound::resample_stereo(&x, (SAMPLE_RATE as f64 * ratio).round() as u32, SAMPLE_RATE)?;
        }
        let longer = ratio / self.speed as f64;
        if (longer - 1.0).abs() > 0.002 {
            x = stretch(&x, longer);
        }
        if self.bass > 0.0 {
            let mut f = [Biquad::low_shelf(140.0, self.bass); 2];
            for s in x.chunks_exact_mut(2) {
                s[0] = f[0].run(s[0]);
                s[1] = f[1].run(s[1]);
            }
        }
        if self.fried > 0.0 {
            // After the bass: boosted bass is what makes it break up.
            fry(&mut x, self.fried);
        }
        if self.reverb > 0.0 {
            x = reverb(&x, self.reverb);
        }
        // Bass and reverb add level: never past the original's own peak (or full scale).
        let after = peak(&x);
        if after > before {
            x.iter_mut().for_each(|s| *s *= before / after);
        }
        Ok(x)
    }
}

/// Make a stereo clip `longer` times as long without changing its pitch (WSOLA): overlapping
/// 40 ms pieces, each taken where it continues the last one best.
fn stretch(x: &[f32], longer: f64) -> Vec<f32> {
    const WIN: usize = 1920;
    const HOP: usize = WIN / 2;
    const SEEK: isize = 512;
    let frames = x.len() / 2;
    let out_frames = (frames as f64 * longer).round() as usize;
    if frames < WIN * 2 {
        // Too short to cut up: a tiny click or blip stays as it is.
        return x.to_vec();
    }
    let mono: Vec<f32> = x.chunks_exact(2).map(|s| s[0] + s[1]).collect();
    let last = (frames - WIN) as isize;
    let mut out = vec![0.0f32; (out_frames + WIN) * 2];
    let mut sum = vec![0.0f32; out_frames + WIN];
    let window: Vec<f32> = (0..WIN).map(|i| 0.5 - 0.5 * ((i as f32 + 0.5) * std::f32::consts::TAU / WIN as f32).cos()).collect();
    let mut prev: Option<isize> = None;
    let mut at = 0;
    while at < out_frames {
        let ideal = ((at as f64 / longer) as isize).min(last);
        let from = match prev.map(|p| p + HOP as isize) {
            Some(next) if next <= last => {
                let score = |c: isize| {
                    let (mut ab, mut bb) = (0.0f32, 1e-9f32);
                    for k in (0..HOP).step_by(4) {
                        let b = mono[c as usize + k];
                        ab += mono[next as usize + k] * b;
                        bb += b * b;
                    }
                    ab / bb.sqrt()
                };
                let best = |r: &mut dyn Iterator<Item = isize>| r.map(|c| (c, score(c))).fold((ideal, f32::MIN), |m, v| if v.1 > m.1 { v } else { m }).0;
                let (lo, hi) = ((ideal - SEEK).max(0), (ideal + SEEK).min(last));
                let c = best(&mut (lo..=hi).step_by(4));
                best(&mut ((c - 3).max(lo)..=(c + 3).min(hi)))
            }
            _ => ideal,
        };
        for (k, w) in window.iter().enumerate() {
            let (i, o) = (from as usize + k, at + k);
            out[2 * o] += x[2 * i] * w;
            out[2 * o + 1] += x[2 * i + 1] * w;
            sum[o] += w;
        }
        prev = Some(from);
        at += HOP;
    }
    out.truncate(out_frames * 2);
    for (s, w) in out.chunks_exact_mut(2).zip(&sum) {
        if *w > 1e-4 {
            s[0] /= w;
            s[1] /= w;
        }
    }
    out
}

/// Far too much gain into a clipper, then fewer bits and samples. It stays about as loud as it was:
/// clipping alone would make it 10 dB louder, right into everybody's headphones.
fn fry(x: &mut [f32], amount: f32) {
    let rms = |x: &[f32]| (x.iter().map(|s| s * s).sum::<f32>() / x.len().max(1) as f32).sqrt();
    let level = |x: &[f32]| crate::loudness::integrated_lufs(x).map_or(rms(x), |l| 10.0f32.powf(l / 20.0));
    let peak = x.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak < 1e-4 {
        return;
    }
    let before = level(x);
    let drive = 10.0f32.powf((6.0 + 36.0 * amount) / 20.0) / peak;
    // The upper part of the slider also crushes: down to 8 kHz and 4 bits.
    let crush = ((amount - 0.3) / 0.7).max(0.0);
    let step = 1.0 / (1.0 + 5.0 * crush);
    let levels = 2.0f32.powf(9.0 - 6.0 * crush);
    let wet = (amount * 4.0).min(1.0);
    let (mut held, mut phase) = ([0.0f32; 2], 1.0f32);
    for s in x.chunks_exact_mut(2) {
        phase += step;
        let take = phase >= 1.0;
        if take {
            phase -= 1.0;
        }
        for (s, held) in s.iter_mut().zip(&mut held) {
            if take {
                let d = *s * drive;
                // Round shoulders first, a hard edge when it is fried.
                let y = d.tanh() * (1.0 - amount) + d.clamp(-1.0, 1.0) * amount;
                *held = if crush > 0.0 { (y * levels).round() / levels } else { y };
            }
            *s = *s / peak * (1.0 - wet) + *held * wet;
        }
    }
    let after = level(x);
    // A little louder all the same (up to 3 dB): that is part of the joke.
    let gain = if after > 1e-6 { before / after * 10.0f32.powf(3.0 * amount / 20.0) } else { 1.0 };
    x.iter_mut().for_each(|s| *s *= gain);
}

/// A room around the sound (the classic network of Schroeder and Moorer: parallel combs, then
/// all-passes), with its tail.
fn reverb(x: &[f32], amount: f32) -> Vec<f32> {
    const COMBS: [usize; 8] = [1213, 1291, 1391, 1471, 1553, 1619, 1693, 1759];
    const PASSES: [usize; 4] = [601, 479, 373, 241];
    let feedback = 0.76 + 0.17 * amount;
    let wet = 0.10 + 0.25 * amount;
    let tail = ((0.8 + 2.2 * amount) * SAMPLE_RATE as f32) as usize;
    let frames = x.len() / 2 + tail;
    let mut out = x.to_vec();
    out.resize(frames * 2, 0.0);
    for ch in 0..2 {
        let wider = ch * 23;
        let mut combs: Vec<(Vec<f32>, usize, f32)> = COMBS.iter().map(|n| (vec![0.0; n + wider], 0, 0.0)).collect();
        let mut passes: Vec<(Vec<f32>, usize)> = PASSES.iter().map(|n| (vec![0.0; n + wider], 0)).collect();
        for f in 0..frames {
            let dry = out[2 * f + ch];
            let mut y = 0.0;
            for (buf, i, low) in &mut combs {
                let back = buf[*i];
                *low += (back - *low) * 0.75;
                buf[*i] = dry * 0.12 + *low * feedback + 1e-18;
                *i = (*i + 1) % buf.len();
                y += back;
            }
            for (buf, i) in &mut passes {
                let back = buf[*i];
                buf[*i] = y + back * 0.5;
                *i = (*i + 1) % buf.len();
                y = back - y;
            }
            // The tail ends in silence, not in a cut.
            let end = ((frames - f) as f32 / (tail as f32 * 0.5)).min(1.0);
            out[2 * f + ch] = dry * (1.0 - 0.35 * amount) + y * wet * end;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: usize = SAMPLE_RATE as usize;

    fn tone(hz: f32, secs: f32) -> Vec<f32> {
        (0..(secs * SR as f32) as usize)
            .flat_map(|i| {
                let s = 0.4 * (i as f32 * hz * std::f32::consts::TAU / SR as f32).sin();
                [s, s]
            })
            .collect()
    }

    /// Frequency from the zero crossings of the left channel's middle part.
    fn hz(x: &[f32]) -> f32 {
        let left: Vec<f32> = x.chunks_exact(2).map(|s| s[0]).collect();
        let mid = &left[left.len() / 4..left.len() * 3 / 4];
        mid.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32 * SR as f32 / mid.len() as f32
    }

    #[test]
    fn speed_keeps_the_pitch() {
        for speed in [0.5, 0.8, 1.5, 2.0] {
            let y = SoundFx { speed, ..Default::default() }.apply(tone(300.0, 2.0)).unwrap();
            let secs = y.len() as f32 / 2.0 / SR as f32;
            assert!((secs - 2.0 / speed).abs() < 0.01, "{speed}: {secs} s");
            assert!((hz(&y) - 300.0).abs() < 6.0, "{speed}: {} Hz", hz(&y));
        }
    }

    #[test]
    fn pitch_keeps_the_length() {
        for (pitch, want) in [(12.0, 600.0), (-12.0, 150.0), (4.0, 378.0)] {
            let y = SoundFx { pitch, ..Default::default() }.apply(tone(300.0, 2.0)).unwrap();
            assert!((y.len() as f32 / 2.0 / SR as f32 - 2.0).abs() < 0.02);
            assert!((hz(&y) - want).abs() < want * 0.02, "{pitch}: {} Hz", hz(&y));
        }
    }

    #[test]
    fn reverse_is_exact() {
        let x: Vec<f32> = (0..9).map(|i| i as f32 / 10.0).flat_map(|v| [v, -v]).collect();
        let y = SoundFx { reverse: true, ..Default::default() }.apply(x.clone()).unwrap();
        let back: Vec<f32> = x.chunks_exact(2).rev().flatten().copied().collect();
        assert_eq!(y, back);
    }

    #[test]
    fn bass_and_reverb() {
        let rms = |x: &[f32]| (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt();
        let quiet = |hz| tone(hz, 1.0).iter().map(|s| s * 0.2).collect::<Vec<f32>>();
        let low = SoundFx { bass: 12.0, ..Default::default() }.apply(quiet(50.0)).unwrap();
        let high = SoundFx { bass: 12.0, ..Default::default() }.apply(quiet(3000.0)).unwrap();
        assert!(rms(&low) > 3.0 * rms(&quiet(50.0)) && (rms(&high) / rms(&quiet(3000.0)) - 1.0).abs() < 0.05);
        let y = SoundFx { reverb: 1.0, ..Default::default() }.apply(tone(400.0, 0.5)).unwrap();
        assert!(y.len() > tone(400.0, 2.0).len());
        assert!(rms(&y[SR * 12 / 10..SR * 14 / 10]) > 0.003, "there is a tail");
        assert!(y[y.len() - 2].abs() < 1e-3, "that ends quietly");
    }

    #[test]
    fn fried_is_dirty_but_not_much_louder() {
        let lufs = |x: &[f32]| crate::loudness::integrated_lufs(x).unwrap();
        // How much of it is not the 300 Hz tone any more.
        let dirt = |x: &[f32]| {
            let (mut a, mut b, mut all) = (0.0f64, 0.0f64, 0.0f64);
            for (i, s) in x.chunks_exact(2).enumerate() {
                let (sin, cos) = (i as f64 * 300.0 * std::f64::consts::TAU / SR as f64).sin_cos();
                (a, b, all) = (a + s[0] as f64 * sin, b + s[0] as f64 * cos, all + (s[0] as f64).powi(2));
            }
            1.0 - 2.0 * (a * a + b * b) / (x.len() as f64 / 2.0) / all
        };
        let mut last = dirt(&tone(300.0, 2.0));
        for volume in [1.0, 0.05] {
            let x: Vec<f32> = tone(300.0, 2.0).iter().map(|s| s * volume).collect();
            for fried in [0.1, 0.4, 1.0] {
                let y = SoundFx { fried, ..Default::default() }.apply(x.clone()).unwrap();
                assert_eq!(y.len(), x.len());
                let louder = lufs(&y) - lufs(&x);
                assert!((-1.0..=3.5).contains(&louder), "{fried}: {louder:+.1} dB");
                assert!(dirt(&y) > last, "{fried}: {} after {last}", dirt(&y));
                last = dirt(&y);
            }
            last = 0.0;
        }
    }

    #[test]
    fn nothing_breaks_it() {
        let all = SoundFx { speed: f32::NAN, pitch: 99.0, bass: 1e9, fried: 7.0, reverb: -3.0, reverse: true };
        for x in [vec![], vec![0.5; 2], vec![0.9; 9000], vec![0.0; 9000], tone(80.0, 0.7)] {
            let y = all.apply(x).unwrap();
            assert!(y.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        }
    }
}
