//! Sound clips: decoded to memory as interleaved stereo f32 at 48 kHz.

use std::fs::File;
use std::path::Path;

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymErr;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::{Error, SAMPLE_RATE};

/// Longest sound that is loaded, in seconds. Decoded sounds live in memory (23 MB per minute), and a
/// file of a few kB can unfold into gigabytes, so the limit holds while decoding, not after.
pub const MAX_SECS: f32 = 900.0;
/// Effects can double the length and need several copies while they are worked out.
const MAX_FX_SECS: f32 = 600.0;

/// Why a sound is not loaded although it may be a valid file: it would take too much memory.
#[derive(Debug)]
pub struct TooLarge(String);

impl std::fmt::Display for TooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TooLarge {}

/// A decoded sound clip: interleaved stereo at [`SAMPLE_RATE`].
pub struct Sound {
    pub name: String,
    pub samples: Box<[f32]>,
    /// Integrated loudness (EBU R128), measured once when the clip is created.
    pub loudness_lufs: Option<f32>,
}

impl Sound {
    pub fn from_stereo(name: impl Into<String>, samples: Vec<f32>) -> Self {
        debug_assert!(samples.len() % 2 == 0);
        let loudness_lufs = crate::loudness::integrated_lufs(&samples);
        Self { name: name.into(), samples: samples.into_boxed_slice(), loudness_lufs }
    }

    /// A copy cut to `[start_ms, end_ms)` (0 = to the end) with linear fades, for the
    /// non-destructive editor. Returns `None` when nothing is cut or faded.
    pub fn edited(&self, start_ms: u32, end_ms: u32, fade_in_ms: u32, fade_out_ms: u32) -> Option<Self> {
        if start_ms == 0 && end_ms == 0 && fade_in_ms == 0 && fade_out_ms == 0 {
            return None;
        }
        let ms = |v: u32| (v as u64 * SAMPLE_RATE as u64 / 1000) as usize;
        let total = self.frames();
        let a = ms(start_ms).min(total);
        let b = if end_ms == 0 { total } else { ms(end_ms).clamp(a, total) };
        let mut out: Vec<f32> = self.samples[a * 2..b * 2].to_vec();
        let n = b - a;
        let fi = ms(fade_in_ms).min(n);
        let fo = ms(fade_out_ms).min(n);
        for f in 0..fi {
            let g = f as f32 / fi as f32;
            out[f * 2] *= g;
            out[f * 2 + 1] *= g;
        }
        for f in 0..fo {
            let g = f as f32 / fo as f32;
            let i = n - 1 - f;
            out[i * 2] *= g;
            out[i * 2 + 1] *= g;
        }
        Some(Self::from_stereo(self.name.clone(), out))
    }

    /// Load a file and apply a sound's trim, effects and fades (in that order).
    pub fn load_for(path: &Path, e: &crate::config::SoundEntry) -> Result<Self, Error> {
        let s = Self::load(path)?;
        if e.fx.is_none() {
            return Ok(s.edited(e.trim_start_ms, e.trim_end_ms, e.fade_in_ms, e.fade_out_ms).unwrap_or(s));
        }
        let s = s.edited(e.trim_start_ms, e.trim_end_ms, 0, 0).unwrap_or(s);
        if s.duration_secs() > MAX_FX_SECS {
            return Err(TooLarge(format!("{} is too long for effects ({:.0} minutes at most)", s.name, MAX_FX_SECS / 60.0)).into());
        }
        let s = Self::from_stereo(s.name, e.fx.apply(s.samples.into_vec())?);
        Ok(s.edited(0, 0, e.fade_in_ms, e.fade_out_ms).unwrap_or(s))
    }

    pub fn frames(&self) -> usize {
        self.samples.len() / 2
    }

    pub fn duration_secs(&self) -> f32 {
        self.frames() as f32 / SAMPLE_RATE as f32
    }

    pub fn memory_bytes(&self) -> usize {
        self.samples.len() * std::mem::size_of::<f32>()
    }

    /// Decode any supported file (MP3, WAV, OGG/Vorbis, FLAC) and convert it to
    /// stereo 48 kHz with a high-quality sinc resampler. At most [`MAX_SECS`] long.
    pub fn load(path: &Path) -> Result<Self, Error> {
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "sound".into());
        let d = decode_file(path, true)?;
        Ok(Self::from_stereo(name, d.at_48k()?))
    }

    /// The same for a file from the internet: it must decode well to its end, and last at most
    /// `max_secs`. Nothing is written to disk.
    pub fn load_untrusted(bytes: &[u8], ext: &str, max_secs: f32) -> Result<Self, Error> {
        let d = decode(in_memory(bytes), Some(ext), "this sound", Limits { max_secs, keep: true, strict: true })?;
        Ok(Self::from_stereo("sound", d.at_48k()?))
    }

    /// Only the check of [`Self::load_untrusted`], which keeps nothing in memory. Returns the length
    /// in seconds.
    pub fn check_untrusted(bytes: &[u8], ext: &str, max_secs: f32) -> Result<f32, Error> {
        Ok(decode(in_memory(bytes), Some(ext), "this sound", Limits { max_secs, keep: false, strict: true })?.secs())
    }

    /// Would [`Self::load`] take this file? The same limits, and nothing is kept in memory. Returns
    /// the length in seconds; the error is a [`TooLarge`] if the file is refused for its size.
    pub fn check_size(bytes: &[u8], ext: &str, max_secs: f32) -> Result<f32, Error> {
        Ok(decode(in_memory(bytes), Some(ext), "this sound", Limits { max_secs, keep: false, strict: false })?.secs())
    }

    /// Built-in two-note chime (about 0.9 s at -6 dBFS), used as a test sound.
    /// A very short, soft click for moving between wheel slots (headphones only).
    pub fn tick() -> Self {
        let sr = SAMPLE_RATE as f32;
        let total = (0.03 * sr) as usize;
        let mut out = Vec::with_capacity(total * 2);
        for i in 0..total {
            let t = i as f32 / sr;
            let env = (t * 2000.0).min(1.0) * (-t * 160.0).exp();
            let s = env * (std::f32::consts::TAU * 2200.0 * t).sin() * 0.25;
            out.push(s);
            out.push(s);
        }
        Self::from_stereo("tick", out)
    }

    pub fn test_chime() -> Self {
        let sr = SAMPLE_RATE as f32;
        let total = (0.9 * sr) as usize;
        let mut out = Vec::with_capacity(total * 2);
        let notes = [(0.0f32, 880.0f32), (0.25, 1318.5)];
        for i in 0..total {
            let t = i as f32 / sr;
            let mut s = 0.0;
            for &(start, freq) in &notes {
                if t >= start {
                    let tt = t - start;
                    let env = (tt * 400.0).min(1.0) * (-tt * 5.0).exp();
                    s += env
                        * ((std::f32::consts::TAU * freq * tt).sin()
                            + 0.3 * (std::f32::consts::TAU * 2.0 * freq * tt).sin());
                }
            }
            let s = s * 0.38; // peaks around -6 dBFS
            out.push(s);
            out.push(s);
        }
        Self::from_stereo("test-chime", out)
    }
}

/// Symphonia's codecs plus Opus (as found in .ogg / .opus files from Discord, WhatsApp...).
fn codecs() -> &'static symphonia::core::codecs::registry::CodecRegistry {
    static REG: std::sync::OnceLock<symphonia::core::codecs::registry::CodecRegistry> = std::sync::OnceLock::new();
    REG.get_or_init(|| {
        let mut r = symphonia::core::codecs::registry::CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut r);
        r.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(symphonia::core::common::Tier::Fallback);
        r
    })
}

/// Length of a sound file in ms. Read from its header when it says so, which takes well under a
/// millisecond; otherwise the file is decoded.
pub fn file_ms(path: &Path) -> Option<f32> {
    let said = || {
        let mss = MediaSourceStream::new(Box::new(File::open(path).ok()?), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let format = symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default()).ok()?;
        let track = format.default_track(TrackType::Audio)?;
        let rate = track.codec_params.as_ref()?.audio()?.sample_rate?;
        Some(track.num_frames.filter(|n| *n > 0)? as f32 * 1000.0 / rate as f32)
    };
    said().or_else(|| Some(decode_file(path, false).ok()?.secs() * 1000.0))
}

fn in_memory(bytes: &[u8]) -> MediaSourceStream<'static> {
    MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes.to_vec())), Default::default())
}

fn decode_file(path: &Path, keep: bool) -> Result<Decoded, Error> {
    let file = File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    decode(mss, path.extension().and_then(|e| e.to_str()), &path.display().to_string(), Limits { max_secs: MAX_SECS, keep, strict: false })
}

struct Limits {
    max_secs: f32,
    /// False: only count.
    keep: bool,
    /// For files that nobody vouches for: unusual formats and damaged files are refused as well.
    strict: bool,
}

/// What came out of a file: its first two channels, as stereo at its own rate.
struct Decoded {
    rate: u32,
    frames: usize,
    /// Empty if only counted.
    stereo: Vec<f32>,
}

impl Decoded {
    fn secs(&self) -> f32 {
        self.frames as f32 / self.rate as f32
    }

    fn at_48k(self) -> Result<Vec<f32>, Error> {
        if self.rate == SAMPLE_RATE { Ok(self.stereo) } else { resample_stereo(&self.stereo, self.rate, SAMPLE_RATE) }
    }
}

fn decode(mss: MediaSourceStream, ext: Option<&str>, name: &str, limits: Limits) -> Result<Decoded, Error> {
    let Limits { max_secs, keep, strict } = limits;
    // High sample rates take more memory per second: never more than `max_secs` at 48 kHz takes.
    let max_frames = (max_secs.max(0.0) as f64 * SAMPLE_RATE as f64) as usize;
    let mut hint = Hint::new();
    if let Some(ext) = ext {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| format!("unsupported or corrupt file {name}: {e}"))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| format!("no audio track in {name}"))?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| format!("no audio codec parameters in {name}"))?;
    let mut decoder = codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| format!("no decoder for {name}: {e}"))?;

    let mut out: Vec<f32> = Vec::new();
    let mut chunk: Vec<f32> = Vec::new();
    let mut rate = 0u32;
    let mut channels = 0usize;
    let (mut good, mut bad, mut frames) = (0usize, 0usize, 0usize);
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymErr::IoError(_)) => break, // truncated file: keep what we have
            Err(e) => return Err(format!("read error in {name}: {e}").into()),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                let (r, c) = (buf.spec().rate(), buf.spec().channels().count());
                if c == 0 || buf.samples_interleaved() == 0 {
                    continue;
                }
                if strict {
                    let first = rate == 0;
                    if !(8_000..=192_000).contains(&r) || c > 8 || (!first && (r, c) != (rate, channels)) {
                        return Err(format!("unusual sound format in {name}").into());
                    }
                } else if !(1_000..=768_000).contains(&r) {
                    // Converting from a few Hz to 48 kHz would make a huge sound out of a small one.
                    return Err(TooLarge(format!("unusual sound format in {name}: {r} Hz")).into());
                }
                frames += buf.samples_interleaved() / c;
                if frames > max_frames || frames as f32 / r as f32 > max_secs {
                    return Err(TooLarge(format!("{name} is too long")).into());
                }
                good += 1;
                rate = r;
                channels = c;
                if keep {
                    chunk.resize(buf.samples_interleaved(), 0.0);
                    buf.copy_to_slice_interleaved(&mut chunk);
                    // Grow by a quarter, not double: long sounds are large.
                    let more = chunk.len() / c * 2;
                    if out.capacity() - out.len() < more {
                        let step = more.max(out.len() / 4).max(1 << 16);
                        out.try_reserve_exact(step).map_err(|_| TooLarge(format!("not enough memory for {name}")))?;
                    }
                    push_stereo(&mut out, &chunk, c);
                }
            }
            Err(SymErr::DecodeError(_)) => bad += 1,
            Err(e) => return Err(format!("decode error in {name}: {e}").into()),
        }
    }
    if frames == 0 {
        return Err(format!("{name} contains no audio").into());
    }
    // The first frames of a cut MP3 may lean on frames that are gone: a few are no harm.
    if strict && bad > 4 + good / 20 {
        return Err(format!("{name} is damaged").into());
    }
    Ok(Decoded { rate, frames, stereo: out })
}

/// Mono → both channels; stereo as is; more channels → first two.
fn push_stereo(out: &mut Vec<f32>, interleaved: &[f32], channels: usize) {
    match channels {
        0 => {}
        1 => out.extend(interleaved.iter().flat_map(|&s| [s, s])),
        2 => out.extend_from_slice(interleaved),
        n => out.extend(interleaved.chunks_exact(n).flat_map(|f| [f[0], f[1]])),
    }
}

/// Offline high-quality sinc resampling of an interleaved stereo clip.
pub fn resample_stereo(stereo: &[f32], from: u32, to: u32) -> Result<Vec<f32>, Error> {
    if from == to {
        return Ok(stereo.to_vec());
    }
    let frames = stereo.len() / 2;
    let params = SincInterpolationParameters::new(128, WindowFunction::Blackman2)
        .oversampling_factor(256)
        .interpolation(SincInterpolationType::Quadratic);
    let mut rs = Async::<f32>::new_sinc(
        to as f64 / from as f64,
        1.0,
        &params,
        1024,
        2,
        FixedAsync::Input,
    )
    .map_err(|e| format!("resampler: {e}"))?;
    let input = InterleavedSlice::new(stereo, 2, frames).map_err(|e| format!("resampler: {e}"))?;
    let out = rs.process_all(&input, frames, None).map_err(|e| format!("resample: {e}"))?;
    Ok(out.take_data())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_stereo(interleaved: &[f32], channels: usize) -> Vec<f32> {
        let mut out = Vec::new();
        push_stereo(&mut out, interleaved, channels);
        out
    }

    #[test]
    fn mono_is_duplicated() {
        assert_eq!(to_stereo(&[0.1, 0.2], 1), vec![0.1, 0.1, 0.2, 0.2]);
    }

    #[test]
    fn surround_keeps_front_pair() {
        let six = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        assert_eq!(to_stereo(&six, 6), vec![1.0, 2.0]);
    }

    #[test]
    fn resample_44k_to_48k_keeps_duration() {
        let frames = 44_100;
        let input: Vec<f32> = (0..frames)
            .flat_map(|i| {
                let s = (i as f32 * 440.0 * std::f32::consts::TAU / 44_100.0).sin() * 0.5;
                [s, s]
            })
            .collect();
        let out = resample_stereo(&input, 44_100, 48_000).unwrap();
        let out_frames = out.len() / 2;
        assert!((out_frames as i64 - 48_000).abs() <= 2, "{out_frames}");
        let peak = out.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!((peak - 0.5).abs() < 0.02, "peak {peak}");
    }

    #[test]
    fn chime_is_below_full_scale() {
        let c = Sound::test_chime();
        let peak = c.samples.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak > 0.3 && peak < 0.6, "peak {peak}");
    }
}

#[cfg(test)]
mod edit_tests {
    use super::*;

    #[test]
    fn length_without_decoding() {
        let ms = file_ms(Path::new("assets/test-chime.wav")).unwrap();
        let real = Sound::load(Path::new("assets/test-chime.wav")).unwrap().duration_secs() * 1000.0;
        assert!((ms - real).abs() < 2.0, "{ms} {real}");
        assert_eq!(file_ms(Path::new("Cargo.toml")), None);
    }

    #[test]
    fn trim_and_fades() {
        let s = Sound::from_stereo("t", vec![1.0; 48_000 * 2]); // 1 s of 1.0
        assert!(s.edited(0, 0, 0, 0).is_none(), "nothing to do");
        let e = s.edited(250, 750, 100, 100).unwrap();
        assert_eq!(e.frames(), 24_000, "0.25 s to 0.75 s");
        assert_eq!(e.samples[0], 0.0, "fade in starts silent");
        assert!((e.samples[2 * 12_000] - 1.0).abs() < 1e-6, "full level in the middle");
        assert!(e.samples[e.samples.len() - 1] < 0.01, "fade out ends silent");
        // End 0 = to the end; a too-large end is clamped.
        assert_eq!(s.edited(500, 0, 0, 0).unwrap().frames(), 24_000);
        assert_eq!(s.edited(500, 99_999, 0, 0).unwrap().frames(), 24_000);
    }
}
