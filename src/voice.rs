//! What makes the mic sound better after noise reduction, without adding any delay:
//!
//! * **auto level**: follows how loud the voice is (only while someone talks) and turns it up or
//!   down to the same loudness as the sounds. A quiet mic can need 20 dB, the volume slider
//!   stops at +6 dB.
//! * **studio voice**: what a sound engineer would do to a voice: cut the rumble and the boxy
//!   mud, more warmth, presence and air, new overtones where a cheap mic has none, softer "s",
//!   and a firm compressor so that every word is close. How much of all that is one strength.
//!
//! Runs on the audio thread: plain arithmetic, never allocates.

use crate::SAMPLE_RATE;

/// Loudness the voice is brought to: average level (RMS) while talking, in dBFS. About -16 LUFS
/// once it is in both channels, like the sounds.
const TARGET_DB: f32 = -20.0;
const MAX_BOOST_DB: f32 = 30.0;
const MAX_CUT_DB: f32 = -12.0;
/// Level given back after the full studio treatment.
const MAKEUP_DB: f32 = 11.0;
/// 10 ms.
const FRAME: usize = SAMPLE_RATE as usize / 100;
/// The voice alone never goes above this (-3 dBFS), so a shout does not duck the sounds.
const CEILING: f32 = 0.708;

fn db(power: f32) -> f32 {
    10.0 * power.max(1e-12).log10()
}

fn gain(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

/// One second-order filter (Audio EQ Cookbook).
#[derive(Clone, Copy)]
pub(crate) struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    fn new(b: [f32; 3], a: [f32; 3]) -> Self {
        Self { b: b.map(|x| x / a[0]), a: [a[1] / a[0], a[2] / a[0]], z: [0.0; 2] }
    }

    fn angles(hz: f32, q: f32) -> (f32, f32) {
        let w = std::f32::consts::TAU * hz / SAMPLE_RATE as f32;
        (w.cos(), w.sin() / (2.0 * q))
    }

    pub(crate) fn high_pass(hz: f32, q: f32) -> Self {
        let (c, al) = Self::angles(hz, q);
        Self::new([(1.0 + c) / 2.0, -1.0 - c, (1.0 + c) / 2.0], [1.0 + al, -2.0 * c, 1.0 - al])
    }

    fn peak(hz: f32, q: f32, db: f32) -> Self {
        let (c, al) = Self::angles(hz, q);
        let a = gain(db / 2.0);
        Self::new([1.0 + al * a, -2.0 * c, 1.0 - al * a], [1.0 + al / a, -2.0 * c, 1.0 - al / a])
    }

    pub(crate) fn low_pass(hz: f32, q: f32) -> Self {
        let (c, al) = Self::angles(hz, q);
        Self::new([(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0], [1.0 + al, -2.0 * c, 1.0 - al])
    }

    /// Change the filter without losing what it is playing.
    fn retune(&mut self, to: Self) {
        (self.b, self.a) = (to.b, to.a);
    }

    /// Unity gain at the centre.
    pub(crate) fn band_pass(hz: f32, q: f32) -> Self {
        let (c, al) = Self::angles(hz, q);
        Self::new([al, 0.0, -al], [1.0 + al, -2.0 * c, 1.0 - al])
    }

    pub(crate) fn low_shelf(hz: f32, db: f32) -> Self {
        let (c, al) = Self::angles(hz, 0.707);
        let a = gain(db / 2.0);
        let s = 2.0 * a.sqrt() * al;
        Self::new(
            [a * (a + 1.0 - (a - 1.0) * c + s), 2.0 * a * (a - 1.0 - (a + 1.0) * c), a * (a + 1.0 - (a - 1.0) * c - s)],
            [a + 1.0 + (a - 1.0) * c + s, -2.0 * (a - 1.0 + (a + 1.0) * c), a + 1.0 + (a - 1.0) * c - s],
        )
    }

    fn high_shelf(hz: f32, db: f32) -> Self {
        let (c, al) = Self::angles(hz, 0.707);
        let a = gain(db / 2.0);
        let s = 2.0 * a.sqrt() * al;
        Self::new(
            [a * (a + 1.0 + (a - 1.0) * c + s), -2.0 * a * (a - 1.0 + (a + 1.0) * c), a * (a + 1.0 + (a - 1.0) * c - s)],
            [a + 1.0 - (a - 1.0) * c + s, 2.0 * (a - 1.0 - (a + 1.0) * c), a + 1.0 - (a - 1.0) * c - s],
        )
    }

    pub(crate) fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    /// Tiny leftovers would make the CPU slow in silence.
    fn flush(&mut self) {
        for z in &mut self.z {
            if z.abs() < 1e-15 {
                *z = 0.0;
            }
        }
    }
}

/// One-pole smoothing coefficient per sample.
pub(crate) fn coef(ms: f32) -> f32 {
    1.0 - (-1000.0 / (ms * SAMPLE_RATE as f32)).exp()
}

/// How loud the voice is, measured only while someone talks.
struct Level {
    env: f32,
    floor: f32,
    /// Average power while talking.
    voice: f32,
    /// Frames of voice heard so far (stops counting at the averaging length).
    heard: u32,
    run: u32,
    too_quiet: u32,
}

impl Level {
    /// Frames averaged: 1.5 s of voice.
    const LENGTH: u32 = 150;

    fn new() -> Self {
        Self { env: 0.0, floor: 1e-6, voice: 0.0, heard: 0, run: 0, too_quiet: 0 }
    }

    /// Give it the power of one frame. True if that was voice.
    fn next(&mut self, power: f32) -> bool {
        self.env += (power - self.env) * 0.35;
        // The background: drops quickly to the quietest moments, creeps up by 1 dB/s.
        self.floor = if self.env < self.floor { self.floor + (self.env - self.floor) * 0.3 } else { self.floor * 1.0023 };
        self.floor = self.floor.clamp(1e-9, 1e-2);
        // 10 dB over the background, above -60 dBFS, and for 50 ms (a key click is shorter).
        let loud = self.env > self.floor * 10.0 && self.env > 1e-6;
        self.run = if loud { self.run + 1 } else { 0 };
        if self.run < 5 {
            return false;
        }
        // Far below the voice heard so far: breath, a chair, someone else in the room. Unless it
        // goes on: then the voice itself became quieter (after a shout, or a move away).
        if self.heard > 0 && self.env < self.voice * 0.01 {
            self.too_quiet += 1;
            if self.too_quiet < 200 {
                return false;
            }
            self.heard = 0;
        }
        self.too_quiet = 0;
        self.heard = (self.heard + 1).min(Self::LENGTH);
        self.voice += (power - self.voice) / self.heard as f32;
        true
    }

    fn known(&self) -> bool {
        self.heard >= 10
    }
}

/// The voice stage of the mic. With both options off (and faded out) it is a plain wire.
pub struct VoiceChain {
    auto_level: bool,
    studio: bool,
    strength: f32,

    weight: Biquad,
    sum: f32,
    n: usize,
    level: Level,
    /// Auto level, in dB, and as a gain that moves a little with every sample.
    boost_db: f32,
    boost: f32,
    boost_step: f32,
    learned: u32,

    /// Share of the studio sound, 0 to 1.
    wet: f32,
    low_cut: [Biquad; 2],
    tone: [Biquad; 4],
    /// The part of the voice the new overtones are made from, and the filter that keeps only them.
    harm_in: [Biquad; 2],
    harm_out: Biquad,
    s_band: Biquad,
    s_env: f32,
    all_env: f32,
    comp_env: f32,
    makeup: f32,
    /// Level (power) where the compressor starts.
    comp_from: f32,

    limit: f32,
}

impl Default for VoiceChain {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceChain {
    pub fn new() -> Self {
        Self {
            auto_level: false,
            studio: false,
            strength: 0.0,
            weight: Biquad::high_pass(100.0, 0.707),
            sum: 0.0,
            n: 0,
            level: Level::new(),
            boost_db: 0.0,
            boost: 1.0,
            boost_step: 0.0,
            learned: 0,
            wet: 0.0,
            low_cut: [Biquad::high_pass(75.0, 0.54), Biquad::high_pass(75.0, 1.31)],
            tone: Self::tone(0.0),
            harm_in: [Biquad::high_pass(2000.0, 0.707), Biquad::low_pass(6000.0, 0.707)],
            harm_out: Biquad::high_pass(5000.0, 0.707),
            s_band: Biquad::high_pass(5500.0, 0.707),
            s_env: 0.0,
            all_env: 0.0,
            comp_env: 0.0,
            makeup: 1.0,
            comp_from: 1.0,
            limit: 1.0,
        }
    }

    /// Warmth, mud, presence, air.
    fn tone(strength: f32) -> [Biquad; 4] {
        [
            Biquad::peak(140.0, 0.8, 6.5 * strength),
            Biquad::peak(400.0, 0.8, -9.0 * strength),
            Biquad::peak(3800.0, 0.7, 9.0 * strength),
            Biquad::high_shelf(9000.0, 10.0 * strength),
        ]
    }

    pub fn set(&mut self, auto_level: bool, studio: bool, strength: f32) {
        (self.auto_level, self.studio) = (auto_level, studio);
        let strength = if strength.is_finite() { strength.clamp(0.0, 1.0) } else { 0.0 };
        if strength != self.strength {
            self.strength = strength;
            self.makeup = gain(MAKEUP_DB * strength);
            for (f, to) in self.tone.iter_mut().zip(Self::tone(strength)) {
                f.retune(to);
            }
        }
    }

    /// What auto level adds right now, in dB.
    pub fn boost_db(&self) -> f32 {
        self.boost_db
    }

    fn idle(&self) -> bool {
        !self.auto_level && !self.studio && self.wet == 0.0 && self.boost_db == 0.0 && self.boost_step == 0.0
    }

    /// Every 10 ms: measure, then decide where the gain goes.
    fn frame(&mut self) {
        let voice = self.level.next(self.sum / FRAME as f32);
        self.sum = 0.0;
        self.n = 0;
        // The end of the last ramp, exactly.
        self.boost = gain(self.boost_db);
        let wanted = if !self.auto_level {
            self.learned = 0;
            Some((0.0, 0.4, 0.4))
        } else if voice && self.level.known() {
            // Quick for the first second of voice, then slow enough not to be heard.
            self.learned = self.learned.saturating_add(1);
            let to = (TARGET_DB - db(self.level.voice)).clamp(MAX_CUT_DB, MAX_BOOST_DB);
            Some(if self.learned < 100 { (to, 0.4, 0.4) } else { (to, 0.04, 0.12) })
        } else {
            None // hold in pauses, so the background is not turned up
        };
        if let Some((to, up, down)) = wanted {
            self.boost_db += (to - self.boost_db).clamp(-down, up);
        }
        self.boost_step = (gain(self.boost_db) - self.boost) / FRAME as f32;
        if self.level.known() {
            self.comp_from = self.level.voice * 0.2;
        }
        for f in self.low_cut.iter_mut().chain(&mut self.tone).chain(&mut self.harm_in).chain([&mut self.harm_out, &mut self.s_band, &mut self.weight]) {
            f.flush();
        }
    }

    /// Process a mono block in place.
    pub fn process(&mut self, block: &mut [f32]) {
        if self.idle() {
            return;
        }
        let fade = 1.0 / (0.03 * SAMPLE_RATE as f32);
        let (fast, slow, attack, release) = (coef(2.0), coef(40.0), coef(4.0), coef(90.0));
        let limit_release = coef(80.0);
        for s in block {
            // One bad sample would stay in the filters for good.
            let x = if s.is_finite() { s.clamp(-4.0, 4.0) } else { 0.0 };
            let m = self.weight.run(x);
            self.sum += m * m;
            self.n += 1;

            self.wet = if self.studio { (self.wet + fade).min(1.0) } else { (self.wet - fade).max(0.0) };
            let mut y = x;
            if self.wet > 0.0 {
                let w = self.studio_sample(x, fast, slow, attack, release);
                y += (w - x) * self.wet;
            }

            self.boost += self.boost_step;
            y *= self.boost;

            let peak = y.abs();
            let to = if peak > CEILING { CEILING / peak } else { 1.0 };
            self.limit = if to < self.limit { to } else { self.limit + (to - self.limit) * limit_release };
            *s = y * self.limit;

            if self.n == FRAME {
                self.frame();
            }
        }
    }

    fn studio_sample(&mut self, x: f32, fast: f32, slow: f32, attack: f32, release: f32) -> f32 {
        let mut w = x;
        for f in self.low_cut.iter_mut().chain(&mut self.tone) {
            w = f.run(w);
        }
        // New overtones above 5 kHz, made from the 2-6 kHz part: brightness the mic did not catch.
        let mut h = x;
        for f in &mut self.harm_in {
            h = f.run(h);
        }
        let size = self.comp_from.sqrt() * 0.47 + 1e-6;
        let h = h / size;
        w += self.harm_out.run((h + 0.4 * h.abs()).clamp(-1.0, 1.0)) * size * 0.8 * self.strength;
        // Softer "s": when the top end is louder than the rest of the voice, turn only it down.
        let s = self.s_band.run(w);
        self.s_env += (s * s - self.s_env) * fast;
        self.all_env += (w * w - self.all_env) * slow;
        let over = self.s_env / (self.all_env * 0.5 + 1e-12);
        if over > 1.0 {
            w -= s * (1.0 - (1.0 / over).sqrt().max(0.5));
        }
        // Compressor, up to 6:1 from 7 dB under the usual level of this voice, then as much back
        // as it (and the tone) takes from a normal voice.
        let p = w * w;
        self.comp_env += (p - self.comp_env) * if p > self.comp_env { attack } else { release };
        let over = self.comp_env / self.comp_from;
        if over > 1.0 {
            w *= over.powf(-0.42 * self.strength);
        }
        w * self.makeup
    }
}

/// Process a whole mono 48 kHz recording. It is heard once first, so the level is right from the
/// start.
pub fn enhance(sound: &mut [f32], voice: crate::config::VoiceConfig) {
    let mut v = VoiceChain::new();
    v.set(voice.auto_level, voice.studio, voice.studio_strength);
    if voice.auto_level || voice.studio {
        let mut copy = sound.to_vec();
        v.process(&mut copy);
        v.process(sound);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: usize = SAMPLE_RATE as usize;

    /// Syllables of a harmonic tone, with a pause of a second every three seconds.
    fn talk(secs: usize, level: f32) -> Vec<f32> {
        let mut phase = 0.0f32;
        (0..secs * SR)
            .map(|i| {
                let t = i as f32 / SR as f32;
                phase = (phase + (140.0 + 30.0 * (t * 5.0).sin()) / SR as f32).fract();
                let s: f32 = (1..24).map(|h| (phase * h as f32 * std::f32::consts::TAU).sin() / h as f32).sum();
                let on = if t % 4.0 < 3.0 { (t * 4.0 * std::f32::consts::PI).sin().abs() } else { 0.0 };
                s * level * on
            })
            .collect()
    }

    fn hiss(n: usize, level: f32) -> Vec<f32> {
        let mut s = 0x1234_5678_9abc_def1u64;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                ((s >> 40) as f32 / (1u64 << 23) as f32 - 1.0) * level
            })
            .collect()
    }

    fn rms_db(x: &[f32]) -> f32 {
        db(x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32)
    }

    fn run(v: &mut VoiceChain, x: &[f32]) -> Vec<f32> {
        let mut out = x.to_vec();
        for b in out.chunks_mut(crate::BLOCK_FRAMES) {
            v.process(b);
        }
        out
    }

    #[test]
    fn off_is_a_wire() {
        let x = talk(1, 0.1);
        assert_eq!(run(&mut VoiceChain::new(), &x), x);
    }

    #[test]
    fn quiet_and_loud_voices_end_at_the_same_level() {
        // About -44, -30 and -12 dBFS while talking.
        let ends: Vec<f32> = [0.006, 0.03, 0.25]
            .iter()
            .map(|&l| {
                let mut v = VoiceChain::new();
                v.set(true, false, 1.0);
                let y = run(&mut v, &talk(11, l));
                assert!(y.iter().all(|x| x.abs() <= CEILING + 1e-4));
                rms_db(&y[8 * SR..11 * SR])
            })
            .collect();
        for e in &ends {
            assert!((e - TARGET_DB).abs() < 2.0, "{ends:?}");
        }
    }

    #[test]
    fn a_quiet_voice_is_up_within_two_seconds() {
        let mut v = VoiceChain::new();
        v.set(true, false, 1.0);
        let y = run(&mut v, &talk(3, 0.012));
        assert!((rms_db(&y[SR * 3 / 2..SR * 5 / 2]) - TARGET_DB).abs() < 3.0);
    }

    #[test]
    fn background_alone_is_not_turned_up() {
        let mut v = VoiceChain::new();
        v.set(true, false, 1.0);
        run(&mut v, &hiss(20 * SR, 0.004));
        assert_eq!(v.boost_db(), 0.0);
        // And after a voice, a long pause does not change the level.
        run(&mut v, &talk(7, 0.03));
        let before = v.boost_db();
        run(&mut v, &hiss(20 * SR, 0.001));
        assert!((v.boost_db() - before).abs() < 0.5);
    }

    #[test]
    fn recovers_after_a_shout() {
        let mut v = VoiceChain::new();
        v.set(true, false, 1.0);
        run(&mut v, &talk(4, 0.5));
        let y = run(&mut v, &talk(15, 0.02));
        assert!((rms_db(&y[12 * SR..15 * SR]) - TARGET_DB).abs() < 3.0);
    }

    #[test]
    fn switching_does_not_click() {
        let x: Vec<f32> = (0..2 * SR).map(|i| 0.1 * (i as f32 * 440.0 * std::f32::consts::TAU / SR as f32).sin()).collect();
        let mut v = VoiceChain::new();
        let mut y = Vec::new();
        for (i, part) in x.chunks(SR / 4).enumerate() {
            v.set(i % 2 == 1, i % 3 == 1, 1.0);
            y.extend(run(&mut v, part));
        }
        // A 440 Hz tone at full scale moves by 0.058 per sample.
        let jump = y.windows(2).fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()));
        assert!(jump < 0.06, "{jump}");
    }

    #[test]
    fn studio_evens_out_a_voice_and_keeps_its_level() {
        let mut x = talk(12, 0.05);
        // Every other phrase is 12 dB quieter.
        for (i, s) in x.iter_mut().enumerate() {
            if (i / SR / 4) % 2 == 1 {
                *s *= 0.25;
            }
        }
        let mut v = VoiceChain::new();
        v.set(false, true, 1.0);
        let y = run(&mut v, &x);
        let diff = |z: &[f32]| rms_db(&z[8 * SR..11 * SR]) - rms_db(&z[4 * SR..7 * SR]);
        assert!(diff(&y) < diff(&x) - 2.0, "{} {}", diff(&x), diff(&y));
        assert!((rms_db(&y[8 * SR..11 * SR]) - rms_db(&x[8 * SR..11 * SR])).abs() < 4.0);
    }

    #[test]
    fn bad_samples_do_not_stay() {
        let mut v = VoiceChain::new();
        v.set(true, true, 1.0);
        run(&mut v, &[f32::NAN, f32::INFINITY, 1e30, -1e30]);
        let y = run(&mut v, &talk(3, 0.05));
        assert!(y.iter().all(|x| x.is_finite()) && rms_db(&y[SR..2 * SR]) > -40.0);
    }
}
