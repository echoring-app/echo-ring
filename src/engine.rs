//! Device I/O: opens the mic, the virtual-mic output and the monitor output
//! with cpal (WASAPI shared mode), wires them to the [`Mixer`], and keeps
//! them alive across device changes.
//!
//! Threads:
//! * the **mix output callback** is the real-time audio thread: it pulls the
//!   mic through a drift-corrected resampler, mixes the voices, limits, and
//!   writes the virtual-mic output; it also feeds the monitor FIFO.
//!   With noise reduction on, the mic goes through [`MicDenoiser`] in between (the model is
//!   built and freed by the engine thread), then through [`VoiceChain`] (auto level, studio voice)
//!   and [`VoiceFx`] (live voices).
//! * the **mic callback** only down-mixes to mono and pushes into a FIFO.
//! * the **monitor callback** pulls the monitor FIFO through its own drift
//!   corrector (headphones run on a different clock than the cable).
//! * the **engine thread** owns the streams, forwards commands, drops
//!   finished clips, and rebuilds everything when a device disappears.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};

use crate::denoise::{self, Denoiser, MicDenoiser};
use crate::fifo::{DriftResampler, audio_fifo};
use crate::mixer::{Command, Gains, Mixer, PlayParams};
use crate::sound::Sound;
use crate::voice::VoiceChain;
use crate::voicefx::{LiveVoice, VoiceFx};
use crate::{BLOCK_FRAMES, Error, SAMPLE_RATE, log};

// ---------------------------------------------------------------------------
// Settings, shared state and meters

/// Render buffer requested on output devices (WASAPI shared mode).
pub const OUTPUT_BUFFER_MS: f32 = 10.0;

#[derive(Debug, Clone)]
pub struct EngineSettings {
    /// Capture device name (exact or partial, case-insensitive) or "default".
    pub mic_input: String,
    /// Playback device for mic + sounds (the virtual cable). Required.
    pub mix_output: String,
    /// Playback device for sounds only (headphones). "default" or "none".
    pub monitor_output: String,
    pub max_voices: usize,
    pub mic_volume: f32,
    pub mic_muted: bool,
    pub sounds_volume: f32,
    pub monitor_volume: f32,
}

impl From<&crate::config::AudioConfig> for EngineSettings {
    fn from(a: &crate::config::AudioConfig) -> Self {
        Self {
            mic_input: a.mic_input.clone(),
            mix_output: a.mix_output.clone(),
            monitor_output: a.monitor_output.clone(),
            max_voices: a.max_voices,
            mic_volume: a.mic_volume,
            mic_muted: a.mic_muted,
            sounds_volume: a.sounds_volume,
            monitor_volume: a.monitor_volume,
        }
    }
}

#[derive(Default)]
struct AtomicF32(AtomicU32);

impl AtomicF32 {
    fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
    fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Ordering::Relaxed)
    }
}

/// Live levels, published by the audio thread about every 100 ms.
#[derive(Default)]
struct Meters {
    mic_peak: AtomicF32,
    mix_peak: AtomicF32,
    monitor_peak: AtomicF32,
    limiter_gain: AtomicF32,
    voices: AtomicU32,
    mic_voices: AtomicU32,
    mic_fifo_ms: AtomicF32,
    mic_input_ms: AtomicF32,
    mix_output_ms: AtomicF32,
    mic_underruns: AtomicU32,
    monitor_underruns: AtomicU32,
    mic_overflows: AtomicU32,
    noise_reduction_on: AtomicBool,
    noise_reduction_load: AtomicF32,
    callbacks: AtomicU32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MeterSnapshot {
    pub mic_peak: f32,
    pub mix_peak: f32,
    pub monitor_peak: f32,
    /// Lowest limiter gain over the last ~100 ms (1.0 = no limiting).
    pub limiter_gain: f32,
    pub voices: u32,
    /// Voices playing into the virtual mic.
    pub mic_voices: u32,
    /// Mic samples waiting in our FIFO + resampler + block buffering, in ms.
    pub mic_fifo_ms: f32,
    /// Capture-side device buffering (reported by WASAPI), in ms.
    pub mic_input_ms: f32,
    /// Total output latency WASAPI reports for the virtual-mic output: our queued
    /// frames plus the device's own latency (for VB-Cable, its driver buffer), in ms.
    pub mix_output_ms: f32,
    pub mic_underruns: u32,
    pub monitor_underruns: u32,
    pub mic_overflows: u32,
    /// Delay noise reduction adds to the mic, in ms: [`denoise::DELAY_MS`] while it is working,
    /// else 0.
    pub noise_reduction_ms: f32,
    /// Time noise reduction takes, as a share of one CPU core (0.02 = 2 %).
    pub noise_reduction_load: f32,
    /// Increments on every mix callback; lets callers check the audio thread is alive.
    pub callbacks: u32,
}

impl MeterSnapshot {
    /// Latency Echo Ring itself adds to the voice: mic FIFO + resampler + block
    /// buffering, plus the 10 ms render buffer it requests on the virtual-mic output, plus
    /// noise reduction while it is on.
    /// (The virtual cable driver adds its own latency on top; see `mix_output_ms`.)
    pub fn added_mic_latency_ms(&self) -> f32 {
        if self.mic_fifo_ms > 0.0 { self.mic_fifo_ms + OUTPUT_BUFFER_MS + self.noise_reduction_ms } else { 0.0 }
    }
}

/// What noise reduction is doing. In every state but `On` the mic passes through untouched.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NoiseReduction {
    #[default]
    Off,
    /// Switched on, but there is no mic to clean.
    NoMic,
    On,
    /// This PC is too slow for it: switched off until it is turned off and on again.
    TooSlow,
    /// The model could not be loaded.
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct Status {
    pub mic: Option<String>,
    pub mic_format: String,
    pub mix: Option<String>,
    pub mix_format: String,
    pub monitor: Option<String>,
    pub noise_reduction: NoiseReduction,
    pub warnings: Vec<String>,
    pub last_error: Option<String>,
    pub rebuilds: u32,
}

struct Params {
    mic_volume: AtomicF32,
    mic_muted: AtomicBool,
    sounds_volume: AtomicF32,
    monitor_volume: AtomicF32,
    hear_mic: AtomicBool,
    noise_reduction: AtomicBool,
    noise_strength: AtomicF32,
    auto_level: AtomicBool,
    studio: AtomicBool,
    studio_strength: AtomicF32,
    live_voice: AtomicU8,
}

impl Params {
    fn gains(&self) -> Gains {
        Gains {
            mic: if self.mic_muted.load(Ordering::Relaxed) { 0.0 } else { self.mic_volume.get() },
            sounds_mix: self.sounds_volume.get(),
            sounds_monitor: self.monitor_volume.get(),
            mic_monitor: if self.hear_mic.load(Ordering::Relaxed) && !self.mic_muted.load(Ordering::Relaxed) {
                self.mic_volume.get()
            } else {
                0.0
            },
        }
    }
}

struct Shared {
    params: Params,
    meters: Meters,
    status: Mutex<Status>,
    device_error: AtomicBool,
    /// Set by the audio thread when it had to give up on noise reduction.
    denoise_too_slow: AtomicBool,
}

enum Ctl {
    Play(Arc<Sound>, PlayParams),
    Release(u32),
    StopAll,
    Shutdown,
}

// ---------------------------------------------------------------------------
// Public API

pub struct Engine {
    tx: Sender<Ctl>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    /// Open the devices and start mixing. Fails only if the virtual-mic output
    /// cannot be opened; a missing mic or monitor is reported in [`Status::warnings`]
    /// and picked up automatically when it appears.
    pub fn start(settings: EngineSettings) -> Result<Self, Error> {
        let shared = Arc::new(Shared {
            params: Params {
                mic_volume: AtomicF32::new(settings.mic_volume),
                mic_muted: AtomicBool::new(settings.mic_muted),
                sounds_volume: AtomicF32::new(settings.sounds_volume),
                monitor_volume: AtomicF32::new(settings.monitor_volume),
                hear_mic: AtomicBool::new(false),
                noise_reduction: AtomicBool::new(false),
                noise_strength: AtomicF32::new(1.0),
                auto_level: AtomicBool::new(false),
                studio: AtomicBool::new(false),
                studio_strength: AtomicF32::new(0.8),
                live_voice: AtomicU8::new(0),
            },
            meters: Meters::default(),
            status: Mutex::new(Status::default()),
            device_error: AtomicBool::new(false),
            denoise_too_slow: AtomicBool::new(false),
        });
        let (tx, rx) = crossbeam_channel::unbounded();
        let (ready_tx, ready_rx) = crossbeam_channel::bounded(1);
        let sh = shared.clone();
        let thread = std::thread::Builder::new()
            .name("echo-ring-engine".into())
            .spawn(move || engine_thread(settings, sh, rx, ready_tx))
            .map_err(|e| format!("cannot start engine thread: {e}"))?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self { tx, shared, thread: Some(thread) }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e.into())
            }
            Err(_) => Err("engine thread exited unexpectedly".into()),
        }
    }

    /// Play a clip on both the virtual mic and the monitor. `gain` is the per-sound volume (0–2).
    pub fn play(&self, sound: Arc<Sound>, gain: f32) {
        self.play_with(sound, PlayParams::gain(gain));
    }

    /// Play with a playback mode, routing and tag (see [`PlayParams`]).
    pub fn play_with(&self, sound: Arc<Sound>, params: PlayParams) {
        let _ = self.tx.send(Ctl::Play(sound, params));
    }

    /// The hotkey of a `Hold` sound was released.
    pub fn release(&self, tag: u32) {
        let _ = self.tx.send(Ctl::Release(tag));
    }

    pub fn stop_all(&self) {
        let _ = self.tx.send(Ctl::StopAll);
    }

    pub fn set_mic_muted(&self, muted: bool) {
        self.shared.params.mic_muted.store(muted, Ordering::Relaxed);
    }

    pub fn mic_muted(&self) -> bool {
        self.shared.params.mic_muted.load(Ordering::Relaxed)
    }

    pub fn set_mic_volume(&self, v: f32) {
        self.shared.params.mic_volume.set(v.clamp(0.0, 2.0));
    }

    pub fn set_sounds_volume(&self, v: f32) {
        self.shared.params.sounds_volume.set(v.clamp(0.0, 2.0));
    }

    pub fn set_monitor_volume(&self, v: f32) {
        self.shared.params.monitor_volume.set(v.clamp(0.0, 2.0));
    }

    /// Also play the mic in the headphones (to hear how you sound).
    pub fn set_hear_mic(&self, on: bool) {
        self.shared.params.hear_mic.store(on, Ordering::Relaxed);
    }

    /// Remove background noise from the mic: in the virtual mic and in "hear my mic", never in
    /// the sounds. Works while running, without a click; the model is only in memory while this
    /// is on. `strength` goes from 0 (the original) to 1 (as clean as possible).
    pub fn set_noise_reduction(&self, enabled: bool, strength: f32) {
        let p = &self.shared.params;
        p.noise_strength.set(if strength.is_finite() { strength.clamp(0.0, 1.0) } else { 1.0 });
        p.noise_reduction.store(enabled, Ordering::Relaxed);
    }

    /// Auto level and studio voice for the mic (see `voice.rs`): no added delay, no click.
    pub fn set_voice(&self, voice: crate::config::VoiceConfig) {
        self.shared.params.auto_level.store(voice.auto_level, Ordering::Relaxed);
        self.shared.params.studio.store(voice.studio, Ordering::Relaxed);
        self.shared.params.studio_strength.set(voice.studio_strength);
    }

    /// Robot, radio, deep, high or echo voice (see `voicefx.rs`), without a click.
    pub fn set_live_voice(&self, voice: LiveVoice) {
        self.shared.params.live_voice.store(voice.index(), Ordering::Relaxed);
    }

    pub fn meters(&self) -> MeterSnapshot {
        let m = &self.shared.meters;
        MeterSnapshot {
            mic_peak: m.mic_peak.get(),
            mix_peak: m.mix_peak.get(),
            monitor_peak: m.monitor_peak.get(),
            limiter_gain: m.limiter_gain.get(),
            voices: m.voices.load(Ordering::Relaxed),
            mic_voices: m.mic_voices.load(Ordering::Relaxed),
            mic_fifo_ms: m.mic_fifo_ms.get(),
            mic_input_ms: m.mic_input_ms.get(),
            mix_output_ms: m.mix_output_ms.get(),
            mic_underruns: m.mic_underruns.load(Ordering::Relaxed),
            monitor_underruns: m.monitor_underruns.load(Ordering::Relaxed),
            mic_overflows: m.mic_overflows.load(Ordering::Relaxed),
            noise_reduction_ms: if m.noise_reduction_on.load(Ordering::Relaxed) { denoise::DELAY_MS } else { 0.0 },
            noise_reduction_load: m.noise_reduction_load.get(),
            callbacks: m.callbacks.load(Ordering::Relaxed),
        }
    }

    pub fn status(&self) -> Status {
        self.shared.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.tx.send(Ctl::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// ---------------------------------------------------------------------------
// Device lookup

pub struct DeviceList {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub default_input: Option<String>,
    pub default_output: Option<String>,
}

pub fn list_devices() -> Result<DeviceList, Error> {
    let host = cpal::default_host();
    let names = |it: Result<Box<dyn Iterator<Item = Device>>, cpal::Error>| -> Vec<String> {
        it.map(|i| i.map(|d| device_name(&d)).collect()).unwrap_or_default()
    };
    Ok(DeviceList {
        inputs: names(host.input_devices().map(|i| Box::new(i) as Box<dyn Iterator<Item = Device>>)),
        outputs: names(host.output_devices().map(|i| Box::new(i) as Box<dyn Iterator<Item = Device>>)),
        default_input: host.default_input_device().map(|d| device_name(&d)),
        default_output: host.default_output_device().map(|d| device_name(&d)),
    })
}

pub(crate) fn device_name(d: &Device) -> String {
    d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| "<unknown>".into())
}

/// Exact (case-insensitive) match first, then substring match.
pub fn match_device_name<'a>(names: &'a [String], wanted: &str) -> Option<&'a str> {
    let w = wanted.trim().to_lowercase();
    if w.is_empty() {
        return None;
    }
    names
        .iter()
        .find(|n| n.to_lowercase() == w)
        .or_else(|| names.iter().find(|n| n.to_lowercase().contains(&w)))
        .map(|s| s.as_str())
}

pub(crate) fn find_device(host: &cpal::Host, wanted: &str, input: bool) -> Option<Device> {
    if wanted.eq_ignore_ascii_case("default") {
        if !input {
            return host.default_output_device();
        }
        // Many users set "CABLE Output" as the Windows default mic for other apps;
        // that would loop our own output back in. Fall back to a real mic,
        // preferring NVIDIA Broadcast (it already denoises).
        let def = host.default_input_device();
        if def.as_ref().is_some_and(|d| !is_virtual_cable(&device_name(d))) {
            return def;
        }
        let devices: Vec<Device> = host.input_devices().ok()?.collect();
        let names: Vec<String> = devices.iter().map(device_name).collect();
        let idx = names
            .iter()
            .position(|n| n.to_lowercase().contains("nvidia broadcast"))
            .or_else(|| names.iter().position(|n| !is_virtual_cable(n)))?;
        return devices.into_iter().nth(idx);
    }
    let devices: Vec<Device> = if input {
        host.input_devices().ok()?.collect()
    } else {
        host.output_devices().ok()?.collect()
    };
    let names: Vec<String> = devices.iter().map(device_name).collect();
    let hit = match_device_name(&names, wanted)?;
    let idx = names.iter().position(|n| n == hit)?;
    devices.into_iter().nth(idx)
}

fn is_virtual_cable(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("cable output") || n.contains("cable out ") || n.contains("vb-audio")
}

pub(crate) fn is_none(s: &str) -> bool {
    s.trim().is_empty() || s.eq_ignore_ascii_case("none")
}

// ---------------------------------------------------------------------------
// Engine thread

struct Running {
    _mic: Option<Stream>,
    _mix: Stream,
    _monitor: Option<Stream>,
    cmd: HeapProd<Command>,
    trash: HeapCons<Arc<Sound>>,
    denoiser: DenoiserLink,
    missing_mic: bool,
    missing_monitor: bool,
}

/// The engine thread's side of noise reduction: it builds the model, hands it to the audio
/// thread, and frees it when it comes back.
struct DenoiserLink {
    to_audio: HeapProd<Box<Denoiser>>,
    from_audio: HeapCons<Box<Denoiser>>,
    has_mic: bool,
    /// The audio thread has a model (or one is on its way there or back).
    lent: bool,
    /// Do not try again until it is switched off.
    gave_up: Option<NoiseReduction>,
}

impl DenoiserLink {
    fn update(&mut self, shared: &Shared) {
        while self.from_audio.try_pop().is_some() {
            self.lent = false;
        }
        if shared.denoise_too_slow.swap(false, Ordering::AcqRel) {
            log!("noise reduction: this PC is too slow for it, mic passed through untouched");
            self.gave_up = Some(NoiseReduction::TooSlow);
        }
        let state = if !shared.params.noise_reduction.load(Ordering::Relaxed) {
            self.gave_up = None;
            NoiseReduction::Off
        } else if !self.has_mic {
            NoiseReduction::NoMic
        } else if let Some(why) = &self.gave_up {
            why.clone()
        } else {
            if !self.lent {
                match Denoiser::new() {
                    Ok(mut d) => {
                        d.set_strength(shared.params.noise_strength.get());
                        self.lent = self.to_audio.try_push(Box::new(d)).is_ok();
                    }
                    Err(e) => {
                        log!("noise reduction not available, mic passed through untouched: {e}");
                        self.gave_up = Some(NoiseReduction::Failed(e.to_string()));
                    }
                }
            }
            self.gave_up.clone().unwrap_or(NoiseReduction::On)
        };
        if let Ok(mut s) = shared.status.lock() {
            if s.noise_reduction != state {
                s.noise_reduction = state;
            }
        }
    }
}

fn engine_thread(
    settings: EngineSettings,
    shared: Arc<Shared>,
    rx: Receiver<Ctl>,
    ready: Sender<Result<(), String>>,
) {
    let mut running: Option<Running> = None;
    let mut first = true;
    let mut next_build = Instant::now();
    let mut next_probe = Instant::now() + Duration::from_secs(3);

    loop {
        if running.is_none() && Instant::now() >= next_build {
            match build(&settings, &shared) {
                Ok(r) => {
                    running = Some(r);
                    if first {
                        let _ = ready.send(Ok(()));
                    }
                }
                Err(e) => {
                    if first {
                        let _ = ready.send(Err(e.to_string()));
                        return;
                    }
                    if let Ok(mut s) = shared.status.lock() {
                        s.last_error = Some(e.to_string());
                    }
                    next_build = Instant::now() + Duration::from_secs(2);
                }
            }
            first = false;
        }

        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Ctl::Play(sound, params)) => {
                if let Some(r) = running.as_mut() {
                    let _ = r.cmd.try_push(Command::Play { sound, params });
                }
            }
            Ok(Ctl::Release(tag)) => {
                if let Some(r) = running.as_mut() {
                    let _ = r.cmd.try_push(Command::Release { tag });
                }
            }
            Ok(Ctl::StopAll) => {
                if let Some(r) = running.as_mut() {
                    let _ = r.cmd.try_push(Command::StopAll);
                }
            }
            Ok(Ctl::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }

        if let Some(r) = running.as_mut() {
            // Free finished clips here, never on the audio thread.
            while r.trash.try_pop().is_some() {}
            r.denoiser.update(&shared);

            let mut rebuild = shared.device_error.swap(false, Ordering::AcqRel);
            // A wanted device that was missing: rebuild once it shows up.
            if !rebuild && (r.missing_mic || r.missing_monitor) && Instant::now() >= next_probe {
                next_probe = Instant::now() + Duration::from_secs(3);
                let host = cpal::default_host();
                rebuild = (r.missing_mic && find_device(&host, &settings.mic_input, true).is_some())
                    || (r.missing_monitor && find_device(&host, &settings.monitor_output, false).is_some());
            }
            if rebuild {
                running = None; // drops the streams
                next_build = Instant::now() + Duration::from_millis(500);
                if let Ok(mut s) = shared.status.lock() {
                    s.rebuilds += 1;
                }
            }
        }
    }
}

fn build(settings: &EngineSettings, shared: &Arc<Shared>) -> Result<Running, Error> {
    let host = cpal::default_host();
    let mut warnings = Vec::new();

    let mix_dev = find_device(&host, &settings.mix_output, false).ok_or_else(|| {
        format!(
            "virtual-mic output \"{}\" not found. Install VB-Audio Virtual Cable \
             (https://vb-audio.com/Cable/) or pick another output with --out (see `echo-ring-cli devices`).",
            settings.mix_output
        )
    })?;
    let mix_name = device_name(&mix_dev);

    let mut mic_dev = if is_none(&settings.mic_input) {
        None
    } else {
        let d = find_device(&host, &settings.mic_input, true);
        if d.is_none() {
            warnings.push(format!("mic \"{}\" not found; running without mic", settings.mic_input));
        }
        d
    };
    if let Some(d) = &mic_dev {
        if is_virtual_cable(&device_name(d)) {
            warnings.push(format!(
                "mic \"{}\" is the virtual cable itself (would loop back); pick your real mic with --mic",
                device_name(d)
            ));
            mic_dev = None;
        }
    }
    let missing_mic = mic_dev.is_none() && !is_none(&settings.mic_input);

    let mut mon_dev = if is_none(&settings.monitor_output) {
        None
    } else {
        let d = find_device(&host, &settings.monitor_output, false);
        if d.is_none() {
            warnings.push(format!("monitor \"{}\" not found; sounds won't play in your headphones", settings.monitor_output));
        }
        d
    };
    if mon_dev.as_ref().is_some_and(|d| device_name(d) == mix_name) {
        warnings.push(format!(
            "monitor device is the same as the virtual-mic output ({mix_name}); monitor disabled. \
             Set your Windows default output to your headphones or use --monitor"
        ));
        mon_dev = None;
    }
    let missing_monitor = mon_dev.is_none() && !is_none(&settings.monitor_output);

    // Queues between threads.
    let (cmd_prod, mut cmd_cons) = HeapRb::<Command>::new(128).split();
    let (trash_prod, trash_cons) = HeapRb::<Arc<Sound>>::new(128).split();
    let (model_prod, mut model_cons) = HeapRb::<Box<Denoiser>>::new(2).split();
    let (mut used_model_prod, used_model_cons) = HeapRb::<Box<Denoiser>>::new(4).split();

    // Mic capture → mono FIFO → drift resampler (runs inside the mix callback).
    let mut mic_stream = None;
    let mut mic_dr = None;
    let mut mic_format = String::new();
    let mut mic_rate = SAMPLE_RATE;
    if let Some(dev) = &mic_dev {
        match open_mic(dev, shared) {
            Ok((stream, cons, rate, desc)) => {
                let ms = |m: u32| (rate * m / 1000) as usize;
                mic_dr = Some(DriftResampler::new(cons, 1, rate, SAMPLE_RATE, BLOCK_FRAMES, ms(2), ms(40))?);
                mic_stream = Some(stream);
                mic_format = desc;
                mic_rate = rate;
            }
            Err(e) => warnings.push(format!("cannot open mic \"{}\": {e}", device_name(dev))),
        }
    }

    // Monitor FIFO (fed by the mix callback).
    let mut mon_stream = None;
    let mut mon_prod = None;
    if let Some(dev) = &mon_dev {
        let (prod, cons) = audio_fifo(SAMPLE_RATE as usize); // 0.5 s stereo
        let mut dr = DriftResampler::new(cons, 2, SAMPLE_RATE, SAMPLE_RATE, BLOCK_FRAMES, 480, 4800)?;
        let sh = shared.clone();
        let mut generate = move |out: &mut [f32]| {
            dr.produce(out);
            sh.meters.monitor_underruns.store(dr.underruns(), Ordering::Relaxed);
        };
        match open_output(dev, shared, move |block, _| generate(block)) {
            Ok((s, _)) => {
                mon_stream = Some(s);
                mon_prod = Some(prod);
            }
            Err(e) => warnings.push(format!("cannot open monitor \"{}\": {e}", device_name(dev))),
        }
    }

    // The mix: the real-time heart of the app.
    let mut mixer = Mixer::new(SAMPLE_RATE, settings.max_voices, BLOCK_FRAMES);
    mixer.set_trash(trash_prod);
    let mut mic_block = vec![0.0f32; BLOCK_FRAMES];
    let mut denoiser = MicDenoiser::new();
    let mut voice = VoiceChain::new();
    let mut live_voice = VoiceFx::new();
    let has_mic = mic_dr.is_some();
    let mut mon_block = vec![0.0f32; BLOCK_FRAMES * 2];
    let sh = shared.clone();
    let mut acc = MeterAcc::default();
    let mix_gen = move |out: &mut [f32], out_latency_ms: f32| {
        while let Some(cmd) = cmd_cons.try_pop() {
            mixer.command(cmd);
        }
        mixer.set_gains(sh.params.gains());
        let (fifo_ms, mic_underruns) = match mic_dr.as_mut() {
            Some(dr) => {
                dr.produce(&mut mic_block);
                let ms = (dr.avg_fill_frames() / mic_rate as f64 * 1000.0) as f32
                    + dr.resampler_delay_frames() as f32 * 1000.0 / SAMPLE_RATE as f32;
                (ms, dr.underruns())
            }
            None => {
                mic_block.fill(0.0);
                (0.0, 0)
            }
        };
        if has_mic {
            denoiser.set(sh.params.noise_reduction.load(Ordering::Relaxed), sh.params.noise_strength.get());
            // At most one model is ever lent, so the queue back always has room.
            if let Some(unused) = model_cons.try_pop().and_then(|m| denoiser.install(m)) {
                let _ = used_model_prod.try_push(unused);
            }
            denoiser.process(&mut mic_block);
            if let Some(unused) = denoiser.take_unused() {
                if denoiser.too_slow() {
                    sh.denoise_too_slow.store(true, Ordering::Release);
                }
                let _ = used_model_prod.try_push(unused);
            }
            voice.set(sh.params.auto_level.load(Ordering::Relaxed), sh.params.studio.load(Ordering::Relaxed), sh.params.studio_strength.get());
            voice.process(&mut mic_block);
            live_voice.set(LiveVoice::from_index(sh.params.live_voice.load(Ordering::Relaxed)));
            live_voice.process(&mut mic_block);
        }
        let stats = mixer.process(&mic_block, out, &mut mon_block);
        if let Some(p) = mon_prod.as_mut() {
            p.push_slice(&mon_block);
        }
        acc.add(&stats, mixer.active_voices());
        // Published every block (cheap) so push-to-talk can release promptly.
        sh.meters.mic_voices.store(mixer.active_mic_voices() as u32, Ordering::Relaxed);
        if acc.blocks as usize >= SAMPLE_RATE as usize / 10 / BLOCK_FRAMES {
            // ~100 ms
            let m = &sh.meters;
            m.mic_peak.set(acc.mic_peak);
            m.mix_peak.set(acc.mix_peak);
            m.monitor_peak.set(acc.mon_peak);
            m.limiter_gain.set(acc.lim_gain);
            m.voices.store(acc.voices as u32, Ordering::Relaxed);
            m.mic_fifo_ms.set(fifo_ms);
            m.mix_output_ms.set(out_latency_ms);
            m.mic_underruns.store(mic_underruns, Ordering::Relaxed);
            m.noise_reduction_on.store(denoiser.active(), Ordering::Relaxed);
            m.noise_reduction_load.set(denoiser.load());
            acc = MeterAcc::default();
        }
        sh.meters.callbacks.fetch_add(1, Ordering::Relaxed);
    };
    let (mix_stream, mix_format) = open_output(&mix_dev, shared, mix_gen)?;

    if let Some(s) = &mic_stream {
        s.play().map_err(|e| format!("cannot start mic: {e}"))?;
    }
    mix_stream.play().map_err(|e| format!("cannot start {mix_name}: {e}"))?;
    if let Some(s) = &mon_stream {
        s.play().map_err(|e| format!("cannot start monitor: {e}"))?;
    }

    if let Ok(mut st) = shared.status.lock() {
        st.mic = mic_stream.as_ref().and(mic_dev.as_ref()).map(device_name);
        st.mic_format = mic_format;
        st.mix = Some(mix_name);
        st.mix_format = mix_format;
        st.monitor = mon_stream.as_ref().and(mon_dev.as_ref()).map(device_name);
        st.warnings = warnings;
        st.last_error = None;
    }

    Ok(Running {
        _mic: mic_stream,
        _mix: mix_stream,
        _monitor: mon_stream,
        cmd: cmd_prod,
        trash: trash_cons,
        denoiser: DenoiserLink { to_audio: model_prod, from_audio: used_model_cons, has_mic, lent: false, gave_up: None },
        missing_mic,
        missing_monitor,
    })
}

#[derive(Default)]
struct MeterAcc {
    blocks: u32,
    mic_peak: f32,
    mix_peak: f32,
    mon_peak: f32,
    lim_gain: f32,
    voices: usize,
}

impl MeterAcc {
    fn add(&mut self, s: &crate::mixer::BlockStats, voices: usize) {
        if self.blocks == 0 {
            self.lim_gain = 1.0;
        }
        self.blocks += 1;
        self.mic_peak = self.mic_peak.max(s.mic_peak);
        self.mix_peak = self.mix_peak.max(s.mix_peak);
        self.mon_peak = self.mon_peak.max(s.monitor_peak);
        self.lim_gain = self.lim_gain.min(s.mix_limiter_gain);
        self.voices = voices;
    }
}

fn error_callback(shared: &Arc<Shared>, what: &'static str) -> impl FnMut(cpal::Error) + Send + 'static {
    let sh = shared.clone();
    move |e: cpal::Error| match e.kind() {
        ErrorKind::Xrun | ErrorKind::RealtimeDenied => {}
        _ => {
            if let Ok(mut s) = sh.status.lock() {
                s.last_error = Some(format!("{what}: {e}"));
            }
            sh.device_error.store(true, Ordering::Release);
        }
    }
}

fn open_mic(dev: &Device, shared: &Arc<Shared>) -> Result<(Stream, HeapCons<f32>, u32, String), Error> {
    let sc = dev.default_input_config().map_err(|e| e.to_string())?;
    let rate = sc.sample_rate();
    let channels = sc.channels() as usize;
    let fmt = sc.sample_format();
    let config = sc.config();
    let (prod, cons) = audio_fifo(rate as usize); // 1 s of mono
    let stream = match fmt {
        SampleFormat::F32 => build_mic::<f32>(dev, config, channels, prod, shared),
        SampleFormat::I16 => build_mic::<i16>(dev, config, channels, prod, shared),
        SampleFormat::I32 => build_mic::<i32>(dev, config, channels, prod, shared),
        SampleFormat::U16 => build_mic::<u16>(dev, config, channels, prod, shared),
        other => return Err(format!("unsupported mic sample format {other}").into()),
    }?;
    Ok((stream, cons, rate, format!("{rate} Hz, {channels} ch, {fmt}")))
}

fn build_mic<T>(
    dev: &Device,
    config: StreamConfig,
    channels: usize,
    mut prod: HeapProd<f32>,
    shared: &Arc<Shared>,
) -> Result<Stream, Error>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let sh = shared.clone();
    let mut scratch = vec![0.0f32; 4096];
    let channels = channels.max(1);
    let inv = 1.0 / channels as f32;
    let data_cb = move |data: &[T], info: &cpal::InputCallbackInfo| {
        for chunk in data.chunks(scratch.len() * channels) {
            let n = chunk.len() / channels;
            for (f, frame) in chunk.chunks_exact(channels).enumerate() {
                let mut s = 0.0f32;
                for &x in frame {
                    s += x.to_sample::<f32>();
                }
                scratch[f] = s * inv;
            }
            if prod.push_slice(&scratch[..n]) < n {
                sh.meters.mic_overflows.fetch_add(1, Ordering::Relaxed);
            }
        }
        let ts = info.timestamp();
        let ms = ts.callback.saturating_duration_since(ts.capture).as_secs_f32() * 1000.0;
        sh.meters.mic_input_ms.set(ms);
    };
    dev.build_input_stream::<T, _, _>(config, data_cb, error_callback(shared, "mic"), None)
        .map_err(|e| e.to_string().into())
}

/// Open a playback device at 48 kHz float (WASAPI converts to the device's own
/// format if needed). `generate` is called with stereo blocks of `BLOCK_FRAMES`
/// frames and the device's current output latency in ms.
fn open_output<G>(dev: &Device, shared: &Arc<Shared>, mut generate: G) -> Result<(Stream, String), Error>
where
    G: FnMut(&mut [f32], f32) + Send + 'static,
{
    let channels = dev
        .default_output_config()
        .map(|c| c.channels())
        .unwrap_or(2)
        .max(1);
    let config = StreamConfig {
        channels,
        sample_rate: SAMPLE_RATE,
        // 10 ms: keeps the render-side latency on the cable low.
        buffer_size: cpal::BufferSize::Fixed((SAMPLE_RATE as f32 * OUTPUT_BUFFER_MS / 1000.0) as u32),
    };
    let ch = channels as usize;
    let mut block = vec![0.0f32; BLOCK_FRAMES * 2];
    let mut pos = BLOCK_FRAMES; // empty: generate on first use
    let data_cb = move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
        let ts = info.timestamp();
        let lat_ms = ts.playback.saturating_duration_since(ts.callback).as_secs_f32() * 1000.0;
        for frame in data.chunks_exact_mut(ch) {
            if pos >= BLOCK_FRAMES {
                generate(&mut block, lat_ms);
                pos = 0;
            }
            let (l, r) = (block[pos * 2], block[pos * 2 + 1]);
            match ch {
                1 => frame[0] = 0.5 * (l + r),
                _ => {
                    frame[0] = l;
                    frame[1] = r;
                    for x in &mut frame[2..] {
                        *x = 0.0;
                    }
                }
            }
            pos += 1;
        }
    };
    let stream = dev
        .build_output_stream::<f32, _, _>(config, data_cb, error_callback(shared, "output"), None)
        .map_err(|e| format!("cannot open \"{}\": {e}", device_name(dev)))?;
    Ok((stream, format!("{SAMPLE_RATE} Hz, {channels} ch, f32")))
}

/// Live peak level of a device, for the meters in the settings window.
/// Output devices are measured by loopback (what is being played into them).
pub struct LevelMeter {
    _stream: Stream,
    peak: Arc<AtomicU32>,
    pub device: String,
}

impl LevelMeter {
    pub fn open(name: &str, input: bool) -> Result<Self, Error> {
        let host = cpal::default_host();
        let dev = find_device(&host, name, input).ok_or_else(|| format!("device \"{name}\" not found"))?;
        let sc = if input { dev.default_input_config() } else { dev.default_output_config() }.map_err(|e| e.to_string())?;
        let peak = Arc::new(AtomicU32::new(0));
        let config = sc.config();
        let stream = match sc.sample_format() {
            SampleFormat::F32 => meter_stream::<f32>(&dev, config, peak.clone()),
            SampleFormat::I16 => meter_stream::<i16>(&dev, config, peak.clone()),
            SampleFormat::I32 => meter_stream::<i32>(&dev, config, peak.clone()),
            SampleFormat::U16 => meter_stream::<u16>(&dev, config, peak.clone()),
            other => return Err(format!("unsupported sample format {other}").into()),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Self { _stream: stream, peak, device: device_name(&dev) })
    }

    /// Highest absolute sample since the last call (0..1+).
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Ordering::AcqRel))
    }
}

fn meter_stream<T>(dev: &Device, config: StreamConfig, peak: Arc<AtomicU32>) -> Result<Stream, Error>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let cb = move |data: &[T], _: &cpal::InputCallbackInfo| {
        let p = data.iter().fold(0.0f32, |m, x| m.max(x.to_sample::<f32>().abs()));
        let _ = peak.try_update(Ordering::AcqRel, Ordering::Acquire, |old| (p > f32::from_bits(old)).then_some(p.to_bits()));
    };
    dev.build_input_stream::<T, _, _>(config, cb, |_| {}, None).map_err(|e| e.to_string().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_matching_prefers_exact_then_substring() {
        let names = vec![
            "CABLE Input (VB-Audio Virtual Cable)".to_string(),
            "Speakers (Realtek USB Audio)".to_string(),
            "CABLE In 16 Ch (VB-Audio Virtual Cable)".to_string(),
        ];
        assert_eq!(match_device_name(&names, "cable input"), Some(names[0].as_str()));
        assert_eq!(match_device_name(&names, "CABLE In 16 Ch (VB-Audio Virtual Cable)"), Some(names[2].as_str()));
        assert_eq!(match_device_name(&names, "realtek"), Some(names[1].as_str()));
        assert_eq!(match_device_name(&names, "nope"), None);
        assert_eq!(match_device_name(&names, "  "), None);
    }

    #[test]
    fn noise_reduction_model_is_lent_and_freed() {
        let shared = Shared {
            params: Params {
                mic_volume: AtomicF32::new(1.0),
                mic_muted: AtomicBool::new(false),
                sounds_volume: AtomicF32::new(1.0),
                monitor_volume: AtomicF32::new(1.0),
                hear_mic: AtomicBool::new(false),
                noise_reduction: AtomicBool::new(false),
                noise_strength: AtomicF32::new(1.0),
                auto_level: AtomicBool::new(false),
                studio: AtomicBool::new(false),
                studio_strength: AtomicF32::new(0.8),
                live_voice: AtomicU8::new(0),
            },
            meters: Meters::default(),
            status: Mutex::new(Status::default()),
            device_error: AtomicBool::new(false),
            denoise_too_slow: AtomicBool::new(false),
        };
        let (to_audio, mut models) = HeapRb::<Box<Denoiser>>::new(2).split();
        let (mut used, from_audio) = HeapRb::<Box<Denoiser>>::new(4).split();
        let mut link = DenoiserLink { to_audio, from_audio, has_mic: true, lent: false, gave_up: None };
        let state = || shared.status.lock().unwrap().noise_reduction.clone();

        link.update(&shared);
        assert_eq!(state(), NoiseReduction::Off);
        assert!(models.try_pop().is_none(), "nothing in memory while off");

        shared.params.noise_reduction.store(true, Ordering::Relaxed);
        link.update(&shared);
        link.update(&shared);
        assert_eq!(state(), NoiseReduction::On);
        let model = models.try_pop().expect("a model");
        assert!(models.try_pop().is_none(), "only one");

        // Too slow: it comes back and is not lent again until switched off and on.
        shared.denoise_too_slow.store(true, Ordering::Relaxed);
        assert!(used.try_push(model).is_ok());
        link.update(&shared);
        link.update(&shared);
        assert_eq!(state(), NoiseReduction::TooSlow);
        assert!(models.try_pop().is_none() && !link.lent);
        shared.params.noise_reduction.store(false, Ordering::Relaxed);
        link.update(&shared);
        shared.params.noise_reduction.store(true, Ordering::Relaxed);
        link.update(&shared);
        assert!(state() == NoiseReduction::On && models.try_pop().is_some());

        link.has_mic = false;
        link.update(&shared);
        assert_eq!(state(), NoiseReduction::NoMic);
    }
}
