//! Replay recorder: keeps the last N seconds of what the PC plays in RAM
//! (WASAPI loopback of an output device) and, on request, writes them to an MP3.
//!
//! One thread owns the capture streams. The capture callbacks write into a ring
//! buffer behind a mutex (this is not the mixing thread, so a short lock is fine);
//! saving copies the ring out and encodes on its own thread.
//!
//! WASAPI loopback delivers nothing while the device is silent, so the recorder
//! thread fills those gaps with silence; otherwise a replay taken after a quiet
//! moment would contain older audio.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use crossbeam_channel::{Receiver, Sender};

use crate::Error;
use crate::engine::{device_name, find_device, is_none};
use crate::log;
use crate::voicefx::LiveVoice;

#[derive(Debug, Clone, PartialEq)]
pub struct ReplaySettings {
    /// Output device to record ("default" follows the Windows default output).
    pub source: String,
    /// Microphone to keep alongside, or None.
    pub mic: Option<String>,
    pub seconds: u32,
}

/// Fixed-size ring of interleaved frames; always holds the most recent audio.
pub struct Ring {
    buf: Vec<f32>,
    channels: usize,
    rate: u32,
    /// Next frame to write.
    pos: usize,
    /// Frames written so far, capped at the capacity.
    filled: usize,
    last_write: Instant,
}

impl Ring {
    pub fn new(rate: u32, channels: usize, seconds: u32) -> Self {
        let frames = (rate as usize * seconds as usize).max(1);
        Self { buf: vec![0.0; frames * channels], channels, rate, pos: 0, filled: 0, last_write: Instant::now() }
    }

    fn capacity(&self) -> usize {
        self.buf.len() / self.channels
    }

    /// Append interleaved frames with this ring's channel count.
    pub fn push(&mut self, data: &[f32]) {
        let cap = self.capacity();
        let mut frames = data.len() / self.channels;
        let mut data = data;
        if frames > cap {
            data = &data[(frames - cap) * self.channels..];
            frames = cap;
        }
        let first = frames.min(cap - self.pos);
        let ch = self.channels;
        self.buf[self.pos * ch..(self.pos + first) * ch].copy_from_slice(&data[..first * ch]);
        self.buf[..(frames - first) * ch].copy_from_slice(&data[first * ch..frames * ch]);
        self.pos = (self.pos + frames) % cap;
        self.filled = (self.filled + frames).min(cap);
        self.last_write = Instant::now();
    }

    pub fn push_silence(&mut self, frames: usize) {
        let cap = self.capacity();
        let frames = frames.min(cap);
        let ch = self.channels;
        for i in 0..frames {
            let f = (self.pos + i) % cap;
            self.buf[f * ch..(f + 1) * ch].fill(0.0);
        }
        self.pos = (self.pos + frames) % cap;
        self.filled = (self.filled + frames).min(cap);
        self.last_write = Instant::now();
    }

    /// The most recent `frames` frames (fewer if not that much was recorded yet), oldest first.
    pub fn last(&self, frames: usize) -> Vec<f32> {
        let cap = self.capacity();
        let n = frames.min(self.filled);
        let start = (self.pos + cap - n) % cap;
        let ch = self.channels;
        let mut out = Vec::with_capacity(n * ch);
        let first = n.min(cap - start);
        out.extend_from_slice(&self.buf[start * ch..(start + first) * ch]);
        out.extend_from_slice(&self.buf[..(n - first) * ch]);
        out
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn memory_bytes(&self) -> usize {
        self.buf.len() * 4
    }
}

/// A replay, ready to encode: stereo interleaved at `rate`.
pub struct Clip {
    pub samples: Vec<f32>,
    pub rate: u32,
}

#[derive(Default)]
struct Shared {
    pc: Mutex<Option<Ring>>,
    mic: Mutex<Option<Ring>>,
    /// While set, silence is kept instead of the mic.
    mic_muted: AtomicBool,
    device_error: AtomicBool,
    source_name: Mutex<Option<String>>,
}

impl Shared {
    /// Recorded audio, as it comes from a device.
    fn keep(&self, which: RingSel, data: &[f32]) {
        let ring = match which {
            RingSel::Pc => &self.pc,
            RingSel::Mic => &self.mic,
        };
        if let Ok(mut g) = ring.lock() {
            if let Some(r) = g.as_mut() {
                match which {
                    // The same length of silence, so that the rest stays in time with the PC's sound.
                    RingSel::Mic if self.mic_muted.load(Ordering::Acquire) => r.push_silence(data.len() / r.channels),
                    _ => r.push(data),
                }
            }
        }
    }
}

enum Ctl {
    Shutdown,
}

pub struct Recorder {
    shared: Arc<Shared>,
    settings: ReplaySettings,
    ctl: Sender<Ctl>,
    thread: Option<JoinHandle<()>>,
}

impl Recorder {
    pub fn start(settings: ReplaySettings, mic_muted: bool) -> Self {
        let shared = Arc::new(Shared { mic_muted: AtomicBool::new(mic_muted), ..Default::default() });
        let (ctl, rx) = crossbeam_channel::unbounded();
        let sh = shared.clone();
        let st = settings.clone();
        let thread = std::thread::Builder::new()
            .name("echo-ring-replay".into())
            .spawn(move || recorder_thread(st, sh, rx))
            .ok();
        Self { shared, settings, ctl, thread }
    }

    pub fn settings(&self) -> &ReplaySettings {
        &self.settings
    }

    /// What is said while the mic is muted is never kept, so no replay can contain it, even one that
    /// is saved after the mic is back on.
    pub fn set_mic_muted(&self, muted: bool) {
        self.shared.mic_muted.store(muted, Ordering::Release);
    }

    /// Name of the device being recorded, once it is open.
    pub fn source_name(&self) -> Option<String> {
        self.shared.source_name.lock().ok().and_then(|s| s.clone())
    }

    /// Copy the last `seconds` of PC audio, and of the mic if asked (see [`MicTake::add_to`]).
    pub fn snapshot(&self, seconds: u32, include_mic: bool) -> Option<(Clip, Option<MicTake>)> {
        let seconds = seconds as usize;
        let (pc, rate) = {
            let g = self.shared.pc.lock().ok()?;
            let r = g.as_ref()?;
            (r.last(r.rate() as usize * seconds), r.rate())
        };
        if pc.is_empty() {
            return None;
        }
        let mic = if include_mic {
            self.shared.mic.lock().ok().and_then(|g| g.as_ref().map(|r| MicTake { samples: r.last(r.rate() as usize * seconds), rate: r.rate() }))
        } else {
            None
        };
        Some((Clip { samples: pc, rate }, mic))
    }
}

/// The mic part of a replay, as recorded (mono).
pub struct MicTake {
    pub samples: Vec<f32>,
    pub rate: u32,
}

impl MicTake {
    /// Mix it into the clip, sounding like the virtual mic: noise reduction, auto level, studio
    /// voice, live voice, then the volume. Takes a moment (about 0.2 s for 8 s): not for the main thread.
    pub fn add_to(self, clip: &mut Clip, noise: &crate::config::NoiseReductionConfig, voice: crate::config::VoiceConfig, live: LiveVoice, volume: f32) {
        let (mut mic, mut rate) = (self.samples, self.rate);
        if noise.enabled || voice.auto_level || voice.studio || live != LiveVoice::Normal {
            if rate != crate::SAMPLE_RATE {
                let stereo: Vec<f32> = mic.iter().flat_map(|&x| [x, x]).collect();
                match crate::sound::resample_stereo(&stereo, rate, crate::SAMPLE_RATE) {
                    Ok(s) => {
                        mic = s.chunks_exact(2).map(|f| f[0]).collect();
                        rate = crate::SAMPLE_RATE;
                    }
                    Err(e) => log!("replay: mic kept as recorded: {e}"),
                }
            }
            if rate == crate::SAMPLE_RATE {
                if noise.enabled {
                    match crate::denoise::clean(&mic, noise.strength) {
                        Ok(c) => mic = c,
                        Err(e) => log!("replay: noise reduction not available: {e}"),
                    }
                }
                crate::voice::enhance(&mut mic, voice);
                crate::voicefx::apply(&mut mic, live);
            }
        }
        mix_mic(&mut clip.samples, clip.rate, &mic, rate, volume);
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.ctl.send(Ctl::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Add a mono mic recording to the end of a stereo clip (both end "now"), then
/// keep the peak under 0 dBFS.
pub fn mix_mic(stereo: &mut [f32], rate: u32, mic: &[f32], mic_rate: u32, gain: f32) {
    let frames = stereo.len() / 2;
    if mic.is_empty() || frames == 0 {
        return;
    }
    let step = mic_rate as f64 / rate as f64;
    // Walk backwards from the newest frame so the two recordings end together.
    let last = mic.len() as f64 - 1.0;
    for f in 0..frames {
        let back = (frames - 1 - f) as f64 * step;
        let x = last - back;
        if x < 0.0 {
            continue;
        }
        let i = x.floor() as usize;
        let t = (x - i as f64) as f32;
        let a = mic[i];
        let b = mic.get(i + 1).copied().unwrap_or(a);
        let v = (a + (b - a) * t) * gain;
        stereo[2 * f] += v;
        stereo[2 * f + 1] += v;
    }
    let peak = stereo.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
    if peak > 0.999 {
        let k = 0.999 / peak;
        stereo.iter_mut().for_each(|x| *x *= k);
    }
}

/// Encode a clip to MP3 (CBR).
pub fn encode_mp3(clip: &Clip, bitrate_kbps: u32) -> Result<Vec<u8>, Error> {
    use mp3lame_encoder::{Bitrate, Builder, FlushNoGap, InterleavedPcm, Quality};
    let brate = match bitrate_kbps {
        0..=143 => Bitrate::Kbps128,
        144..=175 => Bitrate::Kbps160,
        176..=207 => Bitrate::Kbps192,
        208..=239 => Bitrate::Kbps224,
        240..=287 => Bitrate::Kbps256,
        _ => Bitrate::Kbps320,
    };
    let mut b = Builder::new().ok_or("cannot create the MP3 encoder")?;
    b.set_num_channels(2).map_err(|e| format!("mp3: {e}"))?;
    b.set_sample_rate(clip.rate).map_err(|e| format!("mp3: {e}"))?;
    if clip.rate > 48_000 {
        b.set_output_sample_rate(std::num::NonZeroU32::new(48_000)).map_err(|e| format!("mp3: {e}"))?;
    }
    b.set_brate(brate).map_err(|e| format!("mp3: {e}"))?;
    b.set_quality(Quality::Good).map_err(|e| format!("mp3: {e}"))?;
    let mut enc = b.build().map_err(|e| format!("mp3: {e}"))?;
    let frames = clip.samples.len() / 2;
    let mut out: Vec<u8> = Vec::with_capacity(mp3lame_encoder::max_required_buffer_size(frames) + 7200);
    // Encode in chunks so the output buffer bound stays small and exact.
    for chunk in clip.samples.chunks(2 * 48_000) {
        out.reserve(mp3lame_encoder::max_required_buffer_size(chunk.len() / 2));
        enc.encode_to_vec(InterleavedPcm(chunk), &mut out).map_err(|e| format!("mp3: {e}"))?;
    }
    out.reserve(7200);
    enc.flush_to_vec::<FlushNoGap>(&mut out).map_err(|e| format!("mp3: {e}"))?;
    Ok(out)
}

/// `EchoRing_YYYY-MM-DD_HH-mm-ss.mp3` in `folder` (with -2, -3... if it exists).
pub fn replay_path(folder: &Path) -> PathBuf {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let base = format!(
        "EchoRing_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    let mut p = folder.join(format!("{base}.mp3"));
    let mut n = 2;
    while p.exists() {
        p = folder.join(format!("{base}-{n}.mp3"));
        n += 1;
    }
    p
}

/// Encode and write a clip; returns the file path.
pub fn save_clip(clip: &Clip, folder: &Path, bitrate_kbps: u32) -> Result<PathBuf, Error> {
    std::fs::create_dir_all(folder).map_err(|e| format!("cannot create {}: {e}", folder.display()))?;
    let mp3 = encode_mp3(clip, bitrate_kbps)?;
    let path = replay_path(folder);
    let tmp = path.with_extension("mp3.part");
    std::fs::write(&tmp, &mp3)?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

// ---------------------------------------------------------------------------
// Capture thread

/// Supervises recording sessions. Each session (open the devices, record until the device goes
/// away or the Windows default output changes) runs on a fresh thread: after some device changes
/// a thread that already used WASAPI can no longer open a new stream (RPC_E_CHANGED_MODE, seen in
/// an 8 h test when monitors and a Bluetooth headset came and went), while a new thread can.
fn recorder_thread(settings: ReplaySettings, shared: Arc<Shared>, rx: Receiver<Ctl>) {
    let mut session: Option<(JoinHandle<bool>, Arc<AtomicBool>)> = None;
    let mut next_try = Instant::now();
    let mut failures = 0u32;
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Ctl::Shutdown) | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
        }
        if session.as_ref().is_some_and(|(h, _)| h.is_finished()) {
            let (h, _) = session.take().unwrap();
            // true: it recorded and then had to reopen (try again now); false: could not open.
            if h.join().unwrap_or(false) {
                failures = 0;
                next_try = Instant::now();
            } else {
                failures += 1;
                // 5 s, then up to 30 s between tries, so a missing device does not flood the log.
                next_try = Instant::now() + Duration::from_secs((5 * failures as u64).min(30));
            }
        }
        if session.is_none() && Instant::now() >= next_try {
            let stop = Arc::new(AtomicBool::new(false));
            let (st, sh, sp) = (settings.clone(), shared.clone(), stop.clone());
            let quiet = failures >= 3;
            match std::thread::Builder::new().name("echo-ring-replay-rec".into()).spawn(move || record_session(&st, &sh, &sp, quiet)) {
                Ok(h) => session = Some((h, stop)),
                Err(e) => {
                    log!("replay: cannot start the recording thread: {e}");
                    next_try = Instant::now() + Duration::from_secs(30);
                }
            }
        }
        // Loopback is silent when nothing plays (and nothing is recorded between sessions):
        // keep the timeline moving.
        for ring in [&shared.pc, &shared.mic] {
            if let Ok(mut g) = ring.lock() {
                if let Some(r) = g.as_mut() {
                    let gap = r.last_write.elapsed();
                    if gap > Duration::from_millis(120) {
                        let frames = (gap.as_secs_f64() * r.rate() as f64) as usize;
                        r.push_silence(frames);
                    }
                }
            }
        }
    }
    if let Some((h, stop)) = session {
        stop.store(true, Ordering::Release);
        let _ = h.join();
    }
}

/// One recording session on its own thread. Returns true if it recorded (and stopped because the
/// device changed), false if the device could not be opened.
fn record_session(settings: &ReplaySettings, shared: &Arc<Shared>, stop: &AtomicBool, quiet: bool) -> bool {
    // Multithreaded COM before cpal touches this thread (cpal accepts it): audio activation
    // completes on a worker thread, which is the safe set-up for it.
    let com = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
    let ok = record_session_inner(settings, shared, stop, quiet);
    if com.is_ok() {
        unsafe { windows::Win32::System::Com::CoUninitialize() };
    }
    ok
}

fn record_session_inner(settings: &ReplaySettings, shared: &Arc<Shared>, stop: &AtomicBool, quiet: bool) -> bool {
    let follow_default = settings.source.trim().eq_ignore_ascii_case("default");
    shared.device_error.store(false, Ordering::Release);
    let streams = match open_streams(settings, shared) {
        Ok((s, name)) => {
            let mem: usize = [&shared.pc, &shared.mic]
                .iter()
                .filter_map(|m| m.lock().ok().and_then(|g| g.as_ref().map(Ring::memory_bytes)))
                .sum();
            log!("replay: recording {name} ({} s, {:.1} MB)", settings.seconds, mem as f32 / 1_048_576.0);
            if let Ok(mut n) = shared.source_name.lock() {
                *n = Some(name);
            }
            s
        }
        Err(e) => {
            if !quiet {
                log!("replay: cannot record: {e}; trying again soon");
            }
            return false;
        }
    };
    let opened_default = cpal::default_host().default_output_device().map(|d| device_name(&d));
    let mut next_default_check = Instant::now() + Duration::from_secs(2);
    while !stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(100));
        // Device gone or the Windows default output changed: reopen (on a new thread).
        let mut rebuild = shared.device_error.swap(false, Ordering::AcqRel);
        if follow_default && Instant::now() >= next_default_check {
            next_default_check = Instant::now() + Duration::from_secs(2);
            if cpal::default_host().default_output_device().map(|d| device_name(&d)) != opened_default {
                rebuild = true;
            }
        }
        if rebuild {
            log!("replay: reopening the recording device");
            break;
        }
    }
    drop(streams);
    true
}

fn open_streams(settings: &ReplaySettings, shared: &Arc<Shared>) -> Result<((Stream, Option<Stream>), String), Error> {
    let host = cpal::default_host();
    let dev = find_device(&host, &settings.source, false).ok_or_else(|| format!("output device \"{}\" not found", settings.source))?;
    let name = device_name(&dev);
    let pc = open_capture(&dev, false, settings.seconds, &shared.pc, shared)?;
    let mic = match settings.mic.as_deref() {
        Some(m) if !is_none(m) => match find_device(&host, m, true) {
            Some(d) => match open_capture(&d, true, settings.seconds, &shared.mic, shared) {
                Ok(s) => Some(s),
                Err(e) => {
                    log!("replay: mic not recorded: {e}");
                    None
                }
            },
            None => None,
        },
        _ => None,
    };
    if mic.is_none() {
        if let Ok(mut g) = shared.mic.lock() {
            *g = None;
        }
    }
    Ok(((pc, mic), name))
}

/// Open a capture stream (loopback for an output device). Output devices are
/// kept as stereo, microphones as mono.
fn open_capture(dev: &Device, mic: bool, seconds: u32, ring: &Mutex<Option<Ring>>, shared: &Arc<Shared>) -> Result<Stream, Error> {
    let sc = if mic { dev.default_input_config() } else { dev.default_output_config() }.map_err(|e| e.to_string())?;
    let rate = sc.sample_rate();
    let channels = sc.channels() as usize;
    let out_ch = if mic { 1 } else { 2 };
    if let Ok(mut g) = ring.lock() {
        *g = Some(Ring::new(rate, out_ch, seconds));
    }
    let ring_ptr = if mic { RingSel::Mic } else { RingSel::Pc };
    let config = sc.config();
    let stream = match sc.sample_format() {
        SampleFormat::F32 => build::<f32>(dev, config, channels, out_ch, ring_ptr, shared),
        SampleFormat::I16 => build::<i16>(dev, config, channels, out_ch, ring_ptr, shared),
        SampleFormat::I32 => build::<i32>(dev, config, channels, out_ch, ring_ptr, shared),
        SampleFormat::U16 => build::<u16>(dev, config, channels, out_ch, ring_ptr, shared),
        other => return Err(format!("unsupported sample format {other}").into()),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

#[derive(Clone, Copy)]
enum RingSel {
    Pc,
    Mic,
}

fn build<T>(dev: &Device, config: StreamConfig, channels: usize, out_ch: usize, which: RingSel, shared: &Arc<Shared>) -> Result<Stream, Error>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let sh = shared.clone();
    let channels = channels.max(1);
    let mut scratch: Vec<f32> = Vec::with_capacity(8192);
    let data_cb = move |data: &[T], _: &cpal::InputCallbackInfo| {
        scratch.clear();
        for frame in data.chunks_exact(channels) {
            let s = |i: usize| frame.get(i).map(|x| x.to_sample::<f32>()).unwrap_or(0.0);
            if out_ch == 1 {
                let sum: f32 = (0..channels).map(s).sum();
                scratch.push(sum / channels as f32);
            } else if channels == 1 {
                scratch.push(s(0));
                scratch.push(s(0));
            } else {
                // Front left/right, plus the centre channel of surround layouts.
                let c = if channels >= 3 { s(2) * 0.707 } else { 0.0 };
                scratch.push(s(0) + c);
                scratch.push(s(1) + c);
            }
        }
        sh.keep(which, &scratch);
    };
    let sh = shared.clone();
    let err_cb = move |e: cpal::Error| match e.kind() {
        cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied => {}
        _ => {
            log!("replay: device error: {e}");
            sh.device_error.store(true, Ordering::Release);
        }
    };
    dev.build_input_stream::<T, _, _>(config, data_cb, err_cb, None).map_err(|e| e.to_string().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_the_newest_frames_in_order() {
        let mut r = Ring::new(4, 2, 1); // 4 frames
        r.push(&[1.0, 1.0, 2.0, 2.0, 3.0, 3.0]);
        assert_eq!(r.last(10), vec![1.0, 1.0, 2.0, 2.0, 3.0, 3.0]);
        r.push(&[4.0, 4.0, 5.0, 5.0]);
        assert_eq!(r.last(10), vec![2.0, 2.0, 3.0, 3.0, 4.0, 4.0, 5.0, 5.0]);
        assert_eq!(r.last(2), vec![4.0, 4.0, 5.0, 5.0]);
        r.push_silence(1);
        assert_eq!(r.last(2), vec![5.0, 5.0, 0.0, 0.0]);
        // More than the capacity at once keeps only the end.
        r.push(&(0..20).map(|x| x as f32).collect::<Vec<_>>());
        assert_eq!(r.last(4), (12..20).map(|x| x as f32).collect::<Vec<_>>());
    }

    #[test]
    fn what_is_said_while_muted_is_not_kept() {
        let sh = Shared::default();
        *sh.pc.lock().unwrap() = Some(Ring::new(4, 2, 2));
        *sh.mic.lock().unwrap() = Some(Ring::new(4, 1, 2));
        sh.keep(RingSel::Mic, &[0.1, 0.2]);
        sh.mic_muted.store(true, Ordering::Release);
        sh.keep(RingSel::Mic, &[0.7, 0.8, 0.9]);
        sh.keep(RingSel::Pc, &[0.5, 0.5]);
        sh.mic_muted.store(false, Ordering::Release);
        sh.keep(RingSel::Mic, &[0.3]);
        let last = |r: &Mutex<Option<Ring>>| r.lock().unwrap().as_ref().unwrap().last(8);
        assert_eq!(last(&sh.mic), vec![0.1, 0.2, 0.0, 0.0, 0.0, 0.3], "before and after are kept, at their own time");
        assert_eq!(last(&sh.pc), vec![0.5, 0.5], "the PC's sound is not muted");
    }

    #[test]
    fn mic_is_aligned_to_the_end_and_resampled() {
        let mut stereo = vec![0.0f32; 8]; // 4 frames at 48 kHz
        let mic = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8]; // 8 samples at 96 kHz
        mix_mic(&mut stereo, 48_000, &mic, 96_000, 1.0);
        // Newest frame = newest mic sample, then every other one going back.
        assert!((stereo[6] - 0.8).abs() < 1e-6 && (stereo[7] - 0.8).abs() < 1e-6);
        assert!((stereo[4] - 0.6).abs() < 1e-6);
        assert!((stereo[0] - 0.2).abs() < 1e-6);
    }

    #[test]
    fn mixing_never_clips() {
        let mut stereo = vec![0.9f32; 20];
        mix_mic(&mut stereo, 48_000, &[0.9; 10], 48_000, 1.0);
        assert!(stereo.iter().all(|x| x.abs() <= 0.999 + 1e-6));
    }

    #[test]
    fn encodes_a_playable_mp3_of_the_right_length() {
        let rate = 48_000;
        let secs = 2.0;
        let n = (rate as f32 * secs) as usize;
        let samples: Vec<f32> = (0..n)
            .flat_map(|i| {
                let v = (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 0.5;
                [v, v]
            })
            .collect();
        let mp3 = encode_mp3(&Clip { samples, rate }, 192).unwrap();
        // 192 kbps CBR for 2 s is about 48 kB.
        assert!((44_000..54_000).contains(&mp3.len()), "{} bytes", mp3.len());
        // Decode it back with the app's own decoder and check the duration.
        let dir = std::env::temp_dir().join(format!("er-replay-test-{}", std::process::id()));
        let path = save_clip(&Clip { samples: vec![0.0; 2 * rate as usize], rate }, &dir, 192).unwrap();
        assert!(path.file_name().unwrap().to_string_lossy().starts_with("EchoRing_"));
        let tmp = dir.join("tone.mp3");
        std::fs::write(&tmp, &mp3).unwrap();
        let s = crate::sound::Sound::load(&tmp).unwrap();
        let dur = s.samples.len() as f32 / 2.0 / crate::SAMPLE_RATE as f32;
        assert!((dur - secs).abs() < 0.08, "decoded {dur} s");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mic_of_a_replay_is_levelled_like_the_virtual_mic() {
        // A quiet voice-like tone in syllables, recorded at 44.1 kHz.
        let mic: Vec<f32> = (0..44_100 * 4)
            .map(|i| {
                let t = i as f32 / 44_100.0;
                0.01 * (t * 200.0 * std::f32::consts::TAU).sin() * (t * 12.0).sin().max(0.0)
            })
            .collect();
        let level = |auto_level| {
            let mut clip = Clip { samples: vec![0.0; 48_000 * 2 * 4], rate: 48_000 };
            let voice = crate::config::VoiceConfig { auto_level, ..Default::default() };
            MicTake { samples: mic.clone(), rate: 44_100 }.add_to(&mut clip, &Default::default(), voice, LiveVoice::Normal, 1.0);
            (clip.samples.iter().map(|x| x * x).sum::<f32>() / clip.samples.len() as f32).sqrt()
        };
        assert!(level(true) > level(false) * 8.0, "{} {}", level(true), level(false));
    }
}
