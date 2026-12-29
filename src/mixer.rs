//! The real-time mixer: mic + soundboard voices → virtual-mic mix, and
//! soundboard voices → monitor (headphones). Pure DSP, no I/O, so it can be
//! unit-tested without audio devices.
//!
//! Nothing here allocates after construction: voices live in a pre-sized Vec
//! and finished clips are handed back through a lock-free queue so their
//! memory is never freed on the audio thread.

use std::sync::Arc;

use ringbuf::HeapProd;
use ringbuf::traits::Producer;
use serde::{Deserialize, Serialize};

use crate::limiter::Limiter;
use crate::sound::Sound;

/// Length of the fade applied by stops and by voice stealing (5 ms).
const FADE_FRAMES: u32 = 240;

/// What pressing a sound's hotkey again does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayMode {
    /// Every press starts a new copy on top of the others.
    #[default]
    Overlap,
    /// A press stops this sound if it is playing, then starts it again.
    Restart,
    /// A press starts the sound; pressing again while it plays stops it.
    Toggle,
    /// Loops while the key is held, stops when it is released.
    Hold,
}

impl PlayMode {
    pub const ALL: [PlayMode; 4] = [PlayMode::Overlap, PlayMode::Restart, PlayMode::Toggle, PlayMode::Hold];
}

/// Where a sound goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Route {
    /// Virtual mic and headphones.
    #[default]
    Both,
    /// Virtual mic only: others hear it, you do not.
    Mic,
    /// Headphones only: a private cue.
    Monitor,
}

impl Route {
    pub const ALL: [Route; 3] = [Route::Both, Route::Mic, Route::Monitor];

    pub fn to_mic(self) -> bool {
        matches!(self, Route::Both | Route::Mic)
    }

    pub fn to_monitor(self) -> bool {
        matches!(self, Route::Both | Route::Monitor)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayParams {
    /// Per-sound gain (volume × loudness normalisation).
    pub gain: f32,
    /// Identifies the sound for restart / toggle / hold (0 = none).
    pub tag: u32,
    pub mode: PlayMode,
    pub route: Route,
}

impl Default for PlayParams {
    fn default() -> Self {
        Self { gain: 1.0, tag: 0, mode: PlayMode::Overlap, route: Route::Both }
    }
}

impl PlayParams {
    pub fn gain(gain: f32) -> Self {
        Self { gain, ..Self::default() }
    }
}

pub enum Command {
    Play { sound: Arc<Sound>, params: PlayParams },
    /// The hotkey of a `Hold` sound was released.
    Release { tag: u32 },
    StopAll,
}

struct Voice {
    sound: Arc<Sound>,
    pos: usize,
    gain: f32,
    tag: u32,
    looping: bool,
    to_mic: bool,
    to_mon: bool,
    /// Remaining frames of a fade-out, if stopping.
    fade: Option<u32>,
}

impl Voice {
    fn stop(&mut self) {
        if self.fade.is_none() {
            self.fade = Some(FADE_FRAMES);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gains {
    /// Mic level into the mix (0 when muted).
    pub mic: f32,
    /// Global soundboard level into the virtual-mic mix.
    pub sounds_mix: f32,
    /// Global soundboard level into the monitor (headphones).
    pub sounds_monitor: f32,
    /// Mic level into the monitor ("test hearing output"; 0 normally).
    pub mic_monitor: f32,
}

impl Default for Gains {
    fn default() -> Self {
        Self { mic: 1.0, sounds_mix: 1.0, sounds_monitor: 1.0, mic_monitor: 0.0 }
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub struct BlockStats {
    pub mic_peak: f32,
    pub mix_peak: f32,
    pub monitor_peak: f32,
    /// Lowest limiter gain on the mix during this block (1.0 = untouched).
    pub mix_limiter_gain: f32,
}

pub struct Mixer {
    voices: Vec<Voice>,
    max_voices: usize,
    gains: Gains,
    applied: Gains,
    sfx_mix: Vec<f32>,
    sfx_mon: Vec<f32>,
    mix_limiter: Limiter,
    mon_limiter: Limiter,
    trash: Option<HeapProd<Arc<Sound>>>,
}

impl Mixer {
    /// `max_block` is the largest block (in frames) `process` will be called with.
    pub fn new(sample_rate: u32, max_voices: usize, max_block: usize) -> Self {
        let max_voices = max_voices.max(1);
        Self {
            voices: Vec::with_capacity(max_voices),
            max_voices,
            gains: Gains::default(),
            applied: Gains::default(),
            sfx_mix: vec![0.0; max_block * 2],
            sfx_mon: vec![0.0; max_block * 2],
            mix_limiter: Limiter::with_defaults(sample_rate),
            mon_limiter: Limiter::with_defaults(sample_rate),
            trash: None,
        }
    }

    /// Finished clips are pushed here so the owner can drop them off the audio thread.
    pub fn set_trash(&mut self, trash: HeapProd<Arc<Sound>>) {
        self.trash = Some(trash);
    }

    pub fn set_gains(&mut self, g: Gains) {
        self.gains = g;
    }

    pub fn active_voices(&self) -> usize {
        self.voices.len()
    }

    /// Voices currently audible on the virtual mic (used for push-to-talk).
    pub fn active_mic_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.to_mic).count()
    }

    fn playing(&self, tag: u32) -> bool {
        tag != 0 && self.voices.iter().any(|v| v.tag == tag && v.fade.is_none())
    }

    fn stop_tag(&mut self, tag: u32) {
        if tag == 0 {
            return;
        }
        for v in self.voices.iter_mut().filter(|v| v.tag == tag) {
            v.stop();
        }
    }

    pub fn command(&mut self, cmd: Command) {
        match cmd {
            Command::Play { sound, params } => {
                let tag = params.tag;
                match params.mode {
                    PlayMode::Overlap => {}
                    PlayMode::Restart => self.stop_tag(tag),
                    PlayMode::Toggle | PlayMode::Hold => {
                        if self.playing(tag) {
                            if params.mode == PlayMode::Toggle {
                                self.stop_tag(tag);
                            }
                            discard(&mut self.trash, sound);
                            return;
                        }
                    }
                }
                if sound.frames() == 0 {
                    discard(&mut self.trash, sound);
                    return;
                }
                if self.voices.len() >= self.max_voices {
                    // Steal a voice that is already fading, else the one playing longest.
                    let victim = self
                        .voices
                        .iter()
                        .enumerate()
                        .max_by_key(|(_, v)| (v.fade.is_some(), v.pos))
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    let old = self.voices.swap_remove(victim);
                    discard(&mut self.trash, old.sound);
                }
                self.voices.push(Voice {
                    sound,
                    pos: 0,
                    gain: params.gain.clamp(0.0, 8.0),
                    tag,
                    looping: params.mode == PlayMode::Hold,
                    to_mic: params.route.to_mic(),
                    to_mon: params.route.to_monitor(),
                    fade: None,
                });
            }
            Command::Release { tag } => {
                for v in self.voices.iter_mut().filter(|v| v.tag == tag && v.looping) {
                    v.stop();
                }
            }
            Command::StopAll => {
                for v in &mut self.voices {
                    v.stop();
                }
            }
        }
    }

    /// Mix one block.
    /// * `mic` – mono, `frames` samples (pass silence if there is no mic).
    /// * `mix_out`, `mon_out` – interleaved stereo, `frames * 2` samples.
    pub fn process(&mut self, mic: &[f32], mix_out: &mut [f32], mon_out: &mut [f32]) -> BlockStats {
        let frames = mic.len();
        debug_assert!(mix_out.len() == frames * 2 && mon_out.len() == frames * 2);
        debug_assert!(frames * 2 <= self.sfx_mix.len());
        let sfx_mix = &mut self.sfx_mix[..frames * 2];
        let sfx_mon = &mut self.sfx_mon[..frames * 2];
        sfx_mix.fill(0.0);
        sfx_mon.fill(0.0);

        // 1. Soundboard buses: one for the virtual mic, one for the headphones.
        let mut i = 0;
        while i < self.voices.len() {
            let v = &mut self.voices[i];
            let data = &v.sound.samples;
            let total = data.len() / 2;
            let gm = if v.to_mic { 1.0 } else { 0.0 };
            let gn = if v.to_mon { 1.0 } else { 0.0 };
            let mut done = false;
            for f in 0..frames {
                if v.pos >= total {
                    if v.looping && v.fade.is_none() && total > 0 {
                        v.pos = 0;
                    } else {
                        done = true;
                        break;
                    }
                }
                let mut g = v.gain;
                if let Some(rem) = v.fade.as_mut() {
                    if *rem == 0 {
                        done = true;
                        break;
                    }
                    g *= *rem as f32 / FADE_FRAMES as f32;
                    *rem -= 1;
                }
                let (l, r) = (data[v.pos * 2] * g, data[v.pos * 2 + 1] * g);
                sfx_mix[f * 2] += l * gm;
                sfx_mix[f * 2 + 1] += r * gm;
                sfx_mon[f * 2] += l * gn;
                sfx_mon[f * 2 + 1] += r * gn;
                v.pos += 1;
            }
            if done || (v.pos >= total && !v.looping) {
                let v = self.voices.swap_remove(i);
                discard(&mut self.trash, v.sound);
            } else {
                i += 1;
            }
        }

        // 2. Gains, ramped linearly across the block to avoid zipper noise / clicks.
        let from = self.applied;
        let to = self.gains;
        self.applied = to;
        let inv = 1.0 / frames.max(1) as f32;
        let mut mic_peak = 0.0f32;
        for f in 0..frames {
            let t = (f + 1) as f32 * inv;
            let g_mic = from.mic + (to.mic - from.mic) * t;
            let g_mix = from.sounds_mix + (to.sounds_mix - from.sounds_mix) * t;
            let g_mon = from.sounds_monitor + (to.sounds_monitor - from.sounds_monitor) * t;
            let g_mic_mon = from.mic_monitor + (to.mic_monitor - from.mic_monitor) * t;
            let m = mic[f];
            mic_peak = mic_peak.max(m.abs());
            mix_out[f * 2] = m * g_mic + sfx_mix[f * 2] * g_mix;
            mix_out[f * 2 + 1] = m * g_mic + sfx_mix[f * 2 + 1] * g_mix;
            mon_out[f * 2] = sfx_mon[f * 2] * g_mon + m * g_mic_mon;
            mon_out[f * 2 + 1] = sfx_mon[f * 2 + 1] * g_mon + m * g_mic_mon;
        }

        // 3. Soft limiters.
        self.mix_limiter.process_stereo(mix_out);
        self.mon_limiter.process_stereo(mon_out);

        BlockStats {
            mic_peak,
            mix_peak: peak(mix_out),
            monitor_peak: peak(mon_out),
            mix_limiter_gain: self.mix_limiter.take_min_gain(),
        }
    }
}

/// Hand a finished clip back to the control thread so it is freed there.
fn discard(trash: &mut Option<HeapProd<Arc<Sound>>>, sound: Arc<Sound>) {
    if let Some(t) = trash.as_mut() {
        // If the queue is full the Arc is dropped here; the library still holds a
        // reference in practice, so this only decrements a counter.
        let _ = t.try_push(sound);
    }
}

fn peak(buf: &[f32]) -> f32 {
    buf.iter().fold(0.0f32, |m, x| m.max(x.abs()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limiter::DEFAULT_CEILING;
    use ringbuf::traits::{Consumer, Split};

    fn clip(value: f32, frames: usize) -> Arc<Sound> {
        Arc::new(Sound::from_stereo("t", vec![value; frames * 2]))
    }

    fn play(m: &mut Mixer, sound: Arc<Sound>, gain: f32) {
        m.command(Command::Play { sound, params: PlayParams::gain(gain) });
    }

    fn play_with(m: &mut Mixer, sound: Arc<Sound>, tag: u32, mode: PlayMode, route: Route) {
        m.command(Command::Play { sound, params: PlayParams { gain: 1.0, tag, mode, route } });
    }

    fn run(m: &mut Mixer, mic: f32, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let mic = vec![mic; frames];
        let mut mix = vec![0.0; frames * 2];
        let mut mon = vec![0.0; frames * 2];
        m.process(&mic, &mut mix, &mut mon);
        (mix, mon)
    }

    #[test]
    fn mix_is_mic_plus_sounds_and_monitor_is_sounds_only() {
        let mut m = Mixer::new(48_000, 8, 128);
        play(&mut m, clip(0.2, 1000), 1.0);
        let (mix, mon) = run(&mut m, 0.1, 128);
        assert!(mix.iter().all(|&x| (x - 0.3).abs() < 1e-6), "{:?}", &mix[..4]);
        assert!(mon.iter().all(|&x| (x - 0.2).abs() < 1e-6));
    }

    #[test]
    fn per_sound_and_global_gains_apply() {
        let mut m = Mixer::new(48_000, 8, 128);
        m.set_gains(Gains { mic: 0.0, sounds_mix: 0.5, sounds_monitor: 0.25, mic_monitor: 0.0 });
        run(&mut m, 0.0, 128); // let the gain ramp settle
        play(&mut m, clip(0.4, 1000), 2.0);
        let (mix, mon) = run(&mut m, 0.7, 128);
        assert!((mix[10] - 0.4).abs() < 1e-6, "mix {}", mix[10]); // 0.4*2*0.5, mic muted
        assert!((mon[10] - 0.2).abs() < 1e-6, "mon {}", mon[10]); // 0.4*2*0.25
    }

    #[test]
    fn routing_sends_each_sound_where_asked() {
        let mut m = Mixer::new(48_000, 8, 128);
        play_with(&mut m, clip(0.1, 1000), 1, PlayMode::Overlap, Route::Mic);
        play_with(&mut m, clip(0.2, 1000), 2, PlayMode::Overlap, Route::Monitor);
        let (mix, mon) = run(&mut m, 0.0, 128);
        assert!((mix[0] - 0.1).abs() < 1e-6, "mic-only sound in the mix, private cue not");
        assert!((mon[0] - 0.2).abs() < 1e-6, "monitor-only cue in the headphones, mic sound not");
        assert_eq!(m.active_mic_voices(), 1);
    }

    #[test]
    fn restart_mode_replaces_the_running_copy() {
        let mut m = Mixer::new(48_000, 8, 512);
        play_with(&mut m, clip(0.1, 10_000), 7, PlayMode::Restart, Route::Both);
        run(&mut m, 0.0, 128);
        play_with(&mut m, clip(0.1, 10_000), 7, PlayMode::Restart, Route::Both);
        let (mix, _) = run(&mut m, 0.0, 512);
        assert!((mix[2 * 400] - 0.1).abs() < 1e-6, "only one copy left after the fade");
        assert_eq!(m.active_voices(), 1);
    }

    #[test]
    fn toggle_mode_stops_on_second_press() {
        let mut m = Mixer::new(48_000, 8, 512);
        play_with(&mut m, clip(0.1, 10_000), 3, PlayMode::Toggle, Route::Both);
        run(&mut m, 0.0, 128);
        play_with(&mut m, clip(0.1, 10_000), 3, PlayMode::Toggle, Route::Both);
        run(&mut m, 0.0, 512);
        assert_eq!(m.active_voices(), 0);
        play_with(&mut m, clip(0.1, 10_000), 3, PlayMode::Toggle, Route::Both);
        assert_eq!(m.active_voices(), 1, "third press starts it again");
    }

    #[test]
    fn overlap_mode_stacks_copies() {
        let mut m = Mixer::new(48_000, 8, 128);
        play_with(&mut m, clip(0.1, 10_000), 4, PlayMode::Overlap, Route::Both);
        play_with(&mut m, clip(0.1, 10_000), 4, PlayMode::Overlap, Route::Both);
        let (mix, _) = run(&mut m, 0.0, 128);
        assert!((mix[0] - 0.2).abs() < 1e-6);
    }

    #[test]
    fn hold_mode_loops_until_released() {
        let mut m = Mixer::new(48_000, 8, 512);
        play_with(&mut m, clip(0.1, 100), 5, PlayMode::Hold, Route::Both);
        play_with(&mut m, clip(0.1, 100), 5, PlayMode::Hold, Route::Both); // key repeat: ignored
        let (mix, _) = run(&mut m, 0.0, 512);
        assert!((mix[2 * 450] - 0.1).abs() < 1e-6, "keeps looping past the clip's end");
        assert_eq!(m.active_voices(), 1);
        m.command(Command::Release { tag: 5 });
        run(&mut m, 0.0, 512);
        assert_eq!(m.active_voices(), 0);
    }

    #[test]
    fn voices_end_and_are_returned_off_thread() {
        let (prod, mut cons) = ringbuf::HeapRb::<Arc<Sound>>::new(8).split();
        let mut m = Mixer::new(48_000, 8, 128);
        m.set_trash(prod);
        play(&mut m, clip(0.1, 100), 1.0);
        let (mix, _) = run(&mut m, 0.0, 128);
        assert!((mix[2 * 99] - 0.1).abs() < 1e-6);
        assert_eq!(mix[2 * 100], 0.0, "clip must stop at its end");
        assert_eq!(m.active_voices(), 0);
        assert!(cons.try_pop().is_some(), "finished clip must go to the trash queue");
    }

    #[test]
    fn voice_limit_steals_oldest() {
        let mut m = Mixer::new(48_000, 2, 128);
        play(&mut m, clip(0.1, 10_000), 1.0);
        run(&mut m, 0.0, 128);
        play(&mut m, clip(0.1, 10_000), 1.0);
        run(&mut m, 0.0, 128);
        play(&mut m, clip(0.1, 10_000), 1.0);
        assert_eq!(m.active_voices(), 2);
    }

    #[test]
    fn stop_all_fades_out_without_click() {
        let mut m = Mixer::new(48_000, 8, 512);
        play(&mut m, clip(0.5, 48_000), 1.0);
        run(&mut m, 0.0, 128);
        m.command(Command::StopAll);
        let (mix, _) = run(&mut m, 0.0, 512);
        // Monotonic decay, no jump larger than one fade step.
        for f in 1..FADE_FRAMES as usize {
            assert!(mix[f * 2] <= mix[(f - 1) * 2] + 1e-7);
            assert!(mix[(f - 1) * 2] - mix[f * 2] < 0.5 / FADE_FRAMES as f32 + 1e-6);
        }
        assert_eq!(mix[2 * 300], 0.0);
        assert_eq!(m.active_voices(), 0);
    }

    #[test]
    fn loud_mix_is_limited_below_minus_1_dbfs() {
        let mut m = Mixer::new(48_000, 8, 128);
        for _ in 0..8 {
            play(&mut m, clip(0.9, 10_000), 2.0);
        }
        for _ in 0..20 {
            let (mix, mon) = run(&mut m, 0.9, 128);
            assert!(mix.iter().all(|x| x.abs() <= DEFAULT_CEILING + 1e-6));
            assert!(mon.iter().all(|x| x.abs() <= DEFAULT_CEILING + 1e-6));
        }
    }

    #[test]
    fn mute_ramps_instead_of_clicking() {
        let mut m = Mixer::new(48_000, 8, 128);
        run(&mut m, 0.5, 128);
        m.set_gains(Gains { mic: 0.0, ..Gains::default() });
        let (mix, _) = run(&mut m, 0.5, 128);
        assert!(mix[0] > 0.45, "first sample still near full level");
        assert!(mix[2 * 127].abs() < 1e-6, "muted by end of block");
    }
}

#[cfg(test)]
mod hear_mic_tests {
    use super::*;

    /// "Test hearing output": the mic reaches the headphones only when asked.
    #[test]
    fn mic_goes_to_monitor_only_when_enabled() {
        let mut m = Mixer::new(48_000, 8, 128);
        let mic = vec![0.5f32; 64];
        let (mut mix, mut mon) = (vec![0.0f32; 128], vec![0.0f32; 128]);
        m.set_gains(Gains { mic: 1.0, sounds_mix: 1.0, sounds_monitor: 1.0, mic_monitor: 0.0 });
        m.process(&mic, &mut mix, &mut mon);
        m.process(&mic, &mut mix, &mut mon);
        assert!(mon.iter().all(|v| v.abs() < 1e-6), "no mic in the headphones by default");
        m.set_gains(Gains { mic: 1.0, sounds_mix: 1.0, sounds_monitor: 1.0, mic_monitor: 1.0 });
        m.process(&mic, &mut mix, &mut mon);
        m.process(&mic, &mut mix, &mut mon);
        assert!(mon.iter().all(|v| (v - 0.5).abs() < 0.05), "mic heard: {}", mon[0]);
    }
}
