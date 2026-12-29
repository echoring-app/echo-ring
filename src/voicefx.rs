//! Live voices: robot, radio, deep, high and echo, on the mic while you talk.
//!
//! Runs on the audio thread, after noise reduction, auto level and studio voice. Every buffer is
//! made at the start, so nothing is allocated while it runs. `Normal` is a plain wire.
//! Robot, radio and echo add no delay; deep and high add about 10 ms.

use crate::SAMPLE_RATE;
use crate::voice::{Biquad, coef};

/// Wheel slot / Quick Search id of a voice: "@voice:robot".
pub const VOICE_SLOT_PREFIX: &str = "@voice:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LiveVoice {
    #[default]
    Normal,
    Robot,
    Radio,
    Deep,
    High,
    Echo,
}

impl LiveVoice {
    /// Every voice except the normal one.
    pub const ALL: [LiveVoice; 5] = [Self::Robot, Self::Radio, Self::Deep, Self::High, Self::Echo];

    pub fn id(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Robot => "robot",
            Self::Radio => "radio",
            Self::Deep => "deep",
            Self::High => "high",
            Self::Echo => "echo",
        }
    }

    /// Name in English (a key for `tr`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal voice",
            Self::Robot => "Robot voice",
            Self::Radio => "Radio voice",
            Self::Deep => "Deep voice",
            Self::High => "High voice",
            Self::Echo => "Echo voice",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Normal => "om:1F642",
            Self::Robot => "om:1F916",
            Self::Radio => "om:1F4FB",
            Self::Deep => "om:1F479",
            Self::High => "om:1F42D",
            Self::Echo => "om:1F3D4",
        }
    }

    pub fn slot(self) -> String {
        format!("{VOICE_SLOT_PREFIX}{}", self.id())
    }

    /// The voice of a slot id ("@voice:robot").
    pub fn from_slot(slot: &str) -> Option<Self> {
        let id = slot.strip_prefix(VOICE_SLOT_PREFIX)?;
        std::iter::once(Self::Normal).chain(Self::ALL).find(|v| v.id() == id)
    }

    pub fn index(self) -> u8 {
        self as u8
    }

    pub fn from_index(i: u8) -> Self {
        Self::ALL.into_iter().find(|v| v.index() == i).unwrap_or_default()
    }
}

const SR: f32 = SAMPLE_RATE as f32;
/// About 0.7 s; a power of two.
const RING: usize = 1 << 15;
const BANDS: usize = 16;
/// Samples of the cross-fade when the pitch shifter jumps.
const XFADE: usize = 240;

/// Robot: the spectrum of the voice, played by a buzzer that always has the same pitch.
struct Vocoder {
    voice: [[Biquad; 2]; BANDS],
    buzz: [[Biquad; 2]; BANDS],
    env: [f32; BANDS],
    hiss: Biquad,
    phase: f32,
    seed: u32,
}

impl Vocoder {
    fn new() -> Self {
        let band = std::array::from_fn(|i| {
            let hz = 130.0 * (7000.0f32 / 130.0).powf(i as f32 / (BANDS - 1) as f32);
            [Biquad::band_pass(hz, 3.2), Biquad::band_pass(hz, 3.2)]
        });
        Self { voice: band, buzz: band, env: [0.0; BANDS], hiss: Biquad::high_pass(5500.0, 0.707), phase: 0.0, seed: 0x1234_5678 }
    }

    fn next(&mut self, x: f32) -> f32 {
        self.phase += 98.0 / SR;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        let noise = self.seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
        let saw = 1.0 - 2.0 * self.phase + noise * 0.12;
        let follow = coef(7.0);
        let mut y = 0.0;
        for b in 0..BANDS {
            let v = { let a = self.voice[b][0].run(x); self.voice[b][1].run(a) };
            self.env[b] += (v.abs() - self.env[b]) * follow;
            let c = { let a = self.buzz[b][0].run(saw); self.buzz[b][1].run(a) };
            // A saw has less energy in the high bands: even that out.
            y += c * self.env[b] * (1.0 + b as f32 * 0.45);
        }
        // The real "s" and "t": without them the words are hard to understand.
        y * 6.2 + self.hiss.run(x) * 0.6
    }
}

/// Deep and high: reads the voice slower or faster than it arrives and, when it runs out of room,
/// jumps by whole periods of the voice, to where the waveform looks the same.
#[derive(Default)]
struct Shifter {
    delay: f32,
    old: f32,
    fade: usize,
}

impl Shifter {
    fn next(&mut self, ring: &[f32], pos: usize, ratio: f32) -> f32 {
        let drift = 1.0 - ratio;
        self.delay = (self.delay + drift).max(3.0);
        if self.fade == 0 {
            // The old reading place still moves during the cross-fade, and must not catch up.
            let low = 4.0 + XFADE as f32 * (ratio - 1.0).max(0.0) + 2.0;
            if ratio > 1.0 && self.delay < low {
                self.jump(ring, pos, 1.0, 900);
            } else if ratio < 1.0 && self.delay > 1100.0 {
                self.jump(ring, pos, -1.0, self.delay as usize - 8);
            }
        }
        let new = read(ring, pos, self.delay);
        if self.fade == 0 {
            return new;
        }
        self.old = (self.old + drift).max(3.0);
        self.fade -= 1;
        let t = self.fade as f32 / XFADE as f32;
        new + (read(ring, pos, self.old) - new) * t
    }

    fn jump(&mut self, ring: &[f32], pos: usize, way: f32, longest: usize) {
        let at = |d: usize, k: usize| ring[pos.wrapping_sub(d + k * 4) & (RING - 1)];
        let here = self.delay as usize;
        let score = |lag: usize| {
            let there = if way > 0.0 { here + lag } else { here - lag };
            let (mut ab, mut bb) = (0.0f32, 1e-9f32);
            for k in 0..160 {
                let b = at(there, k);
                ab += at(here, k) * b;
                bb += b * b;
            }
            // Slightly rather far: fewer jumps.
            ab / bb.sqrt() * (1.0 + 0.05 * lag as f32 / longest as f32)
        };
        let best = |lags: &mut dyn Iterator<Item = usize>| lags.map(|l| (l, score(l))).fold((longest, f32::MIN), |m, x| if x.1 > m.1 { x } else { m }).0;
        let coarse = best(&mut (160..=longest).step_by(4));
        let lag = best(&mut (coarse.saturating_sub(3).max(160)..=(coarse + 3).min(longest)));
        self.old = self.delay;
        self.delay += way * lag as f32;
        self.fade = XFADE;
    }
}

/// The ring `delay` samples before `pos` (the newest sample), between samples too.
fn read(ring: &[f32], pos: usize, delay: f32) -> f32 {
    let whole = delay.ceil();
    let t = whole - delay;
    let i = pos.wrapping_sub(whole as usize);
    let s = |k: usize| ring[i.wrapping_add(k).wrapping_sub(1) & (RING - 1)];
    let (a, b, c, d) = (s(0), s(1), s(2), s(3));
    b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
}

pub struct VoiceFx {
    want: LiveVoice,
    now: LiveVoice,
    /// Fades out before a change and in after it, so a change never clicks.
    gain: f32,
    /// Samples to stay silent after a change, until the pitch shifter has enough to read.
    wait: usize,
    ring: Box<[f32]>,
    pos: usize,
    vocoder: Vocoder,
    shifter: Shifter,
    radio: [Biquad; 4],
    radio_env: f32,
    damp: f32,
}

impl Default for VoiceFx {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceFx {
    pub fn new() -> Self {
        Self {
            want: LiveVoice::Normal,
            now: LiveVoice::Normal,
            gain: 1.0,
            wait: 0,
            ring: vec![0.0; RING].into_boxed_slice(),
            pos: 0,
            vocoder: Vocoder::new(),
            shifter: Shifter::default(),
            radio: Self::radio(),
            radio_env: 0.0,
            damp: 0.0,
        }
    }

    fn radio() -> [Biquad; 4] {
        [Biquad::high_pass(480.0, 0.8), Biquad::high_pass(480.0, 0.8), Biquad::low_pass(2700.0, 0.9), Biquad::low_pass(2700.0, 0.9)]
    }

    pub fn set(&mut self, voice: LiveVoice) {
        self.want = voice;
    }

    /// Process a mono block in place.
    pub fn process(&mut self, block: &mut [f32]) {
        if self.now == LiveVoice::Normal && self.want == LiveVoice::Normal && self.gain >= 1.0 {
            return;
        }
        let step = 1.0 / (0.012 * SR);
        for s in block {
            let x = if s.is_finite() { s.clamp(-4.0, 4.0) } else { 0.0 };
            if self.now != self.want {
                self.gain -= step;
                if self.gain <= 0.0 {
                    self.gain = 0.0;
                    self.start(self.want);
                }
            } else if self.wait > 0 {
                self.wait -= 1;
            } else {
                self.gain = (self.gain + step).min(1.0);
            }
            *s = self.next(x) * self.gain;
        }
    }

    fn start(&mut self, voice: LiveVoice) {
        self.now = voice;
        self.wait = if matches!(voice, LiveVoice::Deep | LiveVoice::High) { 1400 } else { 0 };
        self.ring.fill(0.0);
        self.vocoder = Vocoder::new();
        self.shifter = Shifter { delay: 400.0, ..Default::default() };
        self.radio = Self::radio();
        self.radio_env = 0.0;
        self.damp = 0.0;
    }

    fn next(&mut self, x: f32) -> f32 {
        self.pos = (self.pos + 1) & (RING - 1);
        match self.now {
            LiveVoice::Normal => x,
            // The tiny constant keeps the filters out of the slow range of the CPU in silence.
            LiveVoice::Robot => self.vocoder.next(x + 1e-18),
            LiveVoice::Radio => {
                let mut y = x + 1e-18;
                for f in &mut self.radio {
                    y = f.run(y);
                }
                self.radio_env += (y.abs() - self.radio_env) * coef(60.0);
                // Overdriven by the same amount whether you talk softly or loudly.
                let size = self.radio_env * 1.6 + 1e-5;
                (y / size * 2.2).tanh() * size * 2.0
            }
            LiveVoice::Deep | LiveVoice::High => {
                self.ring[self.pos] = x;
                let (ratio, level) = if self.now == LiveVoice::Deep { (0.74, 1.1) } else { (1.45, 1.0) };
                self.shifter.next(&self.ring, self.pos, ratio) * level
            }
            LiveVoice::Echo => {
                let back = self.ring[self.pos.wrapping_sub((0.27 * SR) as usize) & (RING - 1)];
                // Each repeat is a bit duller, like in a valley.
                self.damp += (back - self.damp) * 0.35 + 1e-18;
                self.ring[self.pos] = x * self.gain + self.damp * 0.45;
                x + self.damp * 0.6
            }
        }
    }
}

/// Process a whole mono 48 kHz recording.
pub fn apply(sound: &mut [f32], voice: LiveVoice) {
    let mut v = VoiceFx::new();
    v.start(voice);
    v.set(voice);
    v.process(sound);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A voice-like buzz at `hz`, one second on, half a second off.
    fn talk(hz: f32, secs: f32) -> Vec<f32> {
        (0..(secs * SR) as usize)
            .map(|i| {
                let t = i as f32 / SR;
                let on = if t % 1.5 < 1.0 { 1.0 } else { 0.0 };
                (1..20).map(|h| (t * hz * h as f32 * std::f32::consts::TAU).sin() / h as f32).sum::<f32>() * 0.08 * on
            })
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// Strongest period between 60 and 500 Hz, as a frequency.
    fn pitch(x: &[f32]) -> f32 {
        let n = 4800;
        let lag = (96..800)
            .map(|l| (l, (0..n).map(|i| x[i] * x[i + l]).sum::<f32>()))
            .fold((0, f32::MIN), |m, v| if v.1 > m.1 * 1.02 { v } else { m })
            .0;
        SR / lag as f32
    }

    #[test]
    fn normal_is_a_wire() {
        let x = talk(130.0, 1.0);
        let mut y = x.clone();
        VoiceFx::new().process(&mut y);
        assert_eq!(x, y);
    }

    #[test]
    fn voices_keep_the_level_and_stay_finite() {
        for v in LiveVoice::ALL {
            for hz in [95.0, 210.0] {
                for level in [0.05, 1.0] {
                    let x: Vec<f32> = talk(hz, 3.0).iter().map(|s| s * level).collect();
                    let mut y = x.clone();
                    apply(&mut y, v);
                    let db = 20.0 * (rms(&y) / rms(&x)).log10();
                    assert!(y.iter().all(|s| s.is_finite() && s.abs() < 1.5), "{v:?}");
                    // The test voice is mostly bass, which a radio cuts and the robot has little of. The
                    // levels were set on real voices (examples/voice_fx.rs).
                    let low = match v {
                        LiveVoice::Radio => -16.0,
                        LiveVoice::Robot => -8.0,
                        _ => -4.0,
                    };
                    assert!((low..4.0).contains(&db), "{v:?} {hz} Hz: {db:.1} dB");
                }
            }
        }
    }

    #[test]
    fn deep_and_high_move_the_pitch() {
        for (v, ratio) in [(LiveVoice::Deep, 0.74), (LiveVoice::High, 1.45)] {
            for hz in [110.0f32, 200.0] {
                let mut y = talk(hz, 1.0);
                apply(&mut y, v);
                let p = pitch(&y[14_400..]);
                assert!((p / (hz * ratio) - 1.0).abs() < 0.04, "{v:?}: {hz} -> {p}");
            }
        }
    }

    #[test]
    fn the_robot_has_one_pitch() {
        for hz in [120.0, 230.0] {
            let mut y = talk(hz, 1.0);
            apply(&mut y, LiveVoice::Robot);
            let p = pitch(&y[14_400..]);
            assert!((p / 98.0 - 1.0).abs() < 0.04, "{hz} -> {p}");
        }
    }

    #[test]
    fn changing_does_not_click_and_bad_samples_do_not_stay() {
        let mut v = VoiceFx::new();
        let x: Vec<f32> = (0..96_000).map(|i| 0.1 * (i as f32 * 220.0 * std::f32::consts::TAU / SR).sin()).collect();
        let mut out = Vec::new();
        for (i, part) in x.chunks(9_600).enumerate() {
            v.set([LiveVoice::Deep, LiveVoice::Echo, LiveVoice::High, LiveVoice::Normal][i % 4]);
            let mut p = part.to_vec();
            p.chunks_mut(96).for_each(|b| v.process(b));
            out.extend(p);
        }
        let jump = out.windows(2).fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()));
        assert!(jump < 0.02, "{jump}");
        for voice in LiveVoice::ALL {
            let mut v = VoiceFx::new();
            v.set(voice);
            v.process(&mut [0.0; 2000]);
            v.process(&mut [f32::NAN, f32::INFINITY, -1e30]);
            let mut y = talk(120.0, 1.0);
            v.process(&mut y);
            assert!(y.iter().all(|s| s.is_finite()) && rms(&y[24_000..]) > 0.01);
        }
    }

    #[test]
    fn ids_go_both_ways() {
        for v in LiveVoice::ALL.into_iter().chain([LiveVoice::Normal]) {
            assert_eq!(LiveVoice::from_slot(&v.slot()), Some(v));
            assert_eq!(LiveVoice::from_index(v.index()), v);
        }
        assert_eq!(LiveVoice::from_slot("robot"), None);
    }
}
