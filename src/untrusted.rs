//! Sounds that leave for, or come from, other people (published boards, private links and files).
//!
//! Coming in: everything is decoded to the end, within limits, before it may be kept. A small FLAC or
//! Opus file can unfold into gigabytes, so the limits hold while decoding, not after.
//! Going out: only the sound itself, as you hear it. No artist tags, comments or cover pictures, and
//! nothing of what was trimmed away.

use std::path::Path;

use crate::Error;
use crate::config::SoundEntry;
use crate::sound::{MAX_SECS, Sound, TooLarge};

/// Longest sound of a published board, and longest board, in seconds.
pub const MAX_SOUND_SECS: f32 = 600.0;
pub const MAX_BOARD_SECS: f32 = 1800.0;

/// Decode a whole board from the internet. One bad sound refuses all of it.
pub fn check_board<'a>(files: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> Result<Vec<f32>, Error> {
    let mut left = MAX_BOARD_SECS;
    let mut lengths = Vec::new();
    for (ext, bytes) in files {
        let secs = Sound::check_untrusted(bytes, ext, left.min(MAX_SOUND_SECS))?;
        left -= secs;
        lengths.push(secs);
    }
    Ok(lengths)
}

/// Longest board of a private link or a file, in seconds: 10 hours, more than 512 MB of ordinary
/// sounds hold. It only keeps a made-up file from keeping the PC busy.
const MAX_PRIVATE_SECS: f32 = 36_000.0;

/// Decode a board from a private link or a file, before it is shown. Refused if one of its sounds is
/// too large to load. A sound that cannot be read at all does no harm: it only gives a message when
/// it is played.
pub fn check_private(board: &crate::board::Board) -> Result<(), Error> {
    let mut left = MAX_PRIVATE_SECS;
    for (name, bytes) in &board.files {
        let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or_default();
        match Sound::check_size(bytes, ext, left.min(MAX_SECS)) {
            Ok(secs) => left -= secs,
            Err(e) if e.is::<TooLarge>() => return Err(e),
            Err(_) => {}
        }
    }
    Ok(())
}

/// What to publish for a sound of the user: (extension, file).
pub fn for_publishing(path: &Path, e: &SoundEntry) -> Result<(&'static str, Vec<u8>), Error> {
    let untouched = e.trim_start_ms == 0 && e.trim_end_ms == 0 && e.fade_in_ms == 0 && e.fade_out_ms == 0 && e.fx.is_none();
    let is_mp3 = path.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp3"));
    if untouched && is_mp3 {
        // Same audio, byte for byte, without anything around it.
        if let Some(clean) = mp3_frames_only(&std::fs::read(path)?) {
            if Sound::check_untrusted(&clean, "mp3", MAX_SOUND_SECS).is_ok() {
                return Ok(("mp3", clean));
            }
        }
    }
    let s = Sound::load_for(path, e)?;
    if s.duration_secs() > MAX_SOUND_SECS {
        return Err("longer than 10 minutes".into());
    }
    let clip = crate::replay::Clip { samples: s.samples.into_vec(), rate: crate::SAMPLE_RATE };
    Ok(("mp3", mp3_frames_only(&crate::replay::encode_mp3(&clip, 192)?).ok_or("cannot prepare this sound")?))
}

/// Length of the MP3 (layer III) frame at the start of `b`, with what must stay the same from one
/// frame to the next. None if there is no frame.
fn mp3_frame(b: &[u8]) -> Option<(usize, (u8, u8))> {
    let h = b.get(..4)?;
    if h[0] != 0xFF || h[1] & 0xE0 != 0xE0 || (h[1] >> 1) & 3 != 1 {
        return None;
    }
    let version = (h[1] >> 3) & 3;
    let rates: [usize; 3] = match version {
        3 => [44_100, 48_000, 32_000],
        2 => [22_050, 24_000, 16_000],
        0 => [11_025, 12_000, 8_000],
        _ => return None,
    };
    let rate = *rates.get(((h[2] >> 2) & 3) as usize)?;
    let kbps = match (version, (h[2] >> 4) as usize) {
        (_, 0 | 15) => return None,
        (3, i) => [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320][i - 1],
        (_, i) => [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160][i - 1],
    };
    let slots = if version == 3 { 144_000 } else { 72_000 };
    Some((slots * kbps / rate + ((h[2] >> 1) & 1) as usize, (version, (h[2] >> 2) & 3)))
}

/// Three matching frames in a row: no accident, even inside a picture.
fn mp3_starts(b: &[u8]) -> bool {
    let (mut at, mut kind) = (0, None);
    for _ in 0..3 {
        match b.get(at..).and_then(mp3_frame) {
            Some((len, k)) if kind.is_none_or(|x| x == k) => {
                at += len;
                kind = Some(k);
            }
            _ => return false,
        }
    }
    true
}

/// Only the audio frames: ID3, APE and Lyrics3 tags, pictures and any other passenger stay behind.
fn mp3_frames_only(b: &[u8]) -> Option<Vec<u8>> {
    let mut at = 0;
    // ID3v2 says how long it is: jump over it instead of searching in it.
    while b.get(at..at + 3) == Some(b"ID3") {
        let h = b.get(at..at + 10)?;
        let size = h[6..10].iter().fold(0usize, |n, x| n << 7 | (x & 0x7F) as usize);
        at += 10 + size + if h[5] & 0x10 != 0 { 10 } else { 0 };
    }
    let mut out = Vec::with_capacity(b.len());
    let mut kind = None;
    while at < b.len() {
        if out.is_empty() || kind.is_none() {
            if !mp3_starts(&b[at..]) {
                at += 1;
                continue;
            }
        }
        match mp3_frame(&b[at..]) {
            Some((len, k)) if kind.is_none_or(|x| x == k) && at + len <= b.len() => {
                out.extend_from_slice(&b[at..at + len]);
                kind = Some(k);
                at += len;
            }
            // Something else, or a cut frame: look for the next real start.
            _ => {
                kind = None;
                at += 1;
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(secs: f32) -> Vec<f32> {
        (0..(secs * 48_000.0) as usize).flat_map(|i| [(i as f32 * 0.0576).sin() * 0.3; 2]).collect()
    }

    fn mp3(secs: f32) -> Vec<u8> {
        crate::replay::encode_mp3(&crate::replay::Clip { samples: tone(secs), rate: 48_000 }, 192).unwrap()
    }

    fn wav(rate: u32, channels: u16, frames: usize) -> Vec<u8> {
        let data = vec![1u8; frames * channels as usize * 2];
        let mut w = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0".to_vec();
        w.extend(channels.to_le_bytes());
        w.extend(rate.to_le_bytes());
        w.extend((rate * channels as u32 * 2).to_le_bytes());
        w.extend((channels * 2).to_le_bytes());
        w.extend(16u16.to_le_bytes());
        w.extend(b"data");
        w.extend((data.len() as u32).to_le_bytes());
        w.extend(data);
        let n = w.len() as u32 - 8;
        w[4..8].copy_from_slice(&n.to_le_bytes());
        w
    }

    fn has(b: &[u8], word: &[u8]) -> bool {
        b.windows(word.len()).any(|w| w == word)
    }

    #[test]
    fn tags_and_pictures_stay_behind() {
        let clean = mp3_frames_only(&mp3(1.0)).unwrap();
        let mut id3 = b"ID3\x04\0\0\0\0\x02\x58".to_vec(); // 344 bytes
        let mut inside = b"TPE1 Artist Secret ".to_vec();
        inside.extend([0xFF, 0xFB, 0x90, 0x00].repeat(20)); // looks like frames
        inside.resize(344, 7);
        id3.extend(inside);
        let mut dirty = id3;
        dirty.extend(&clean);
        dirty.extend(b"APETAGEX Secret cover \xFF\xD8\xFF\xE0\xFF\xFB\x90\x00 more");
        let mut v1 = b"TAGSecret".to_vec();
        v1.resize(128, 0);
        dirty.extend(v1);
        assert!(has(&dirty, b"Secret"));
        assert!(mp3_frames_only(&dirty).unwrap() == clean);
        assert!(mp3_frames_only(b"MZ this is a program").is_none());
        assert!(mp3_frames_only(b"ID3\x04\0\0\x7F\x7F\x7F\x7F").is_none());
        for cut in 0..600 {
            let _ = mp3_frames_only(&dirty[..cut]); // must not panic
        }
    }

    #[test]
    fn only_what_is_heard_is_published() {
        let dir = std::env::temp_dir().join(format!("echo-ring-publish-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (m, w) = (dir.join("a.mp3"), dir.join("b.wav"));
        let mut tagged = b"ID3\x04\0\0\0\0\0\x06Secret".to_vec();
        tagged.extend(mp3(3.0));
        std::fs::write(&m, tagged).unwrap();
        let mut noted = wav(44_100, 1, 44_100);
        noted.extend(b"LIST\x06\0\0\0Secret");
        std::fs::write(&w, noted).unwrap();
        let whole = SoundEntry::default();
        let cut = SoundEntry { trim_start_ms: 1000, trim_end_ms: 1500, ..Default::default() };
        for (path, e, secs) in [(&m, &whole, 3.0), (&m, &cut, 0.5), (&w, &whole, 1.0)] {
            let (ext, b) = for_publishing(path, e).unwrap();
            assert!(!has(&b, b"Secret"));
            let got = Sound::load_untrusted(&b, ext, 10.0).unwrap().duration_secs();
            assert!((got - secs).abs() < 0.1, "{got} for {secs}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A valid FLAC file of silence, 48 kHz stereo: 16 bytes for every 65,535 samples (1.4 s), which
    /// take 524 kB once decoded.
    fn silent_flac(blocks: u32) -> Vec<u8> {
        let crc = |b: &[u8], poly: u16, bits: u32| {
            b.iter().fold(0u16, |mut c, x| {
                c ^= (*x as u16) << (bits - 8);
                for _ in 0..8 {
                    c = if c >> (bits - 1) & 1 == 1 { (c << 1) ^ poly } else { c << 1 };
                }
                if bits == 8 { c & 0xFF } else { c }
            })
        };
        let mut out = b"fLaC\x80\0\0\x22\xFF\xFF\xFF\xFF\0\0\0\0\0\0".to_vec();
        out.extend(((48_000u64 << 44) | (1 << 41) | (15 << 36) | (blocks as u64 * 65_535)).to_be_bytes());
        out.extend([0; 16]);
        for i in 0..blocks {
            let mut f = vec![0xFF, 0xF8, 0x7A, 0x18];
            f.extend(char::from_u32(i).unwrap().to_string().as_bytes()); // the number is written like UTF-8
            f.extend([0xFF, 0xFE]);
            f.push(crc(&f, 0x07, 8) as u8);
            f.extend([0; 6]);
            f.extend(crc(&f, 0x8005, 16).to_be_bytes());
            out.extend(f);
        }
        out
    }

    fn board(files: Vec<(&str, Vec<u8>)>) -> crate::board::Board {
        crate::board::Board { manifest: Default::default(), files: files.into_iter().map(|(n, b)| (format!("sounds/{n}"), b)).collect() }
    }

    #[test]
    fn a_tiny_file_cannot_fill_the_memory() {
        let small = silent_flac(3);
        assert!((Sound::check_size(&small, "flac", 10.0).unwrap() - 4.1).abs() < 0.1, "the test file is a real sound");
        let bomb = silent_flac(800); // 18 minutes, 419 MB
        assert!(bomb.len() < 14_000);
        assert!(check_private(&board(vec![("a.flac", small.clone())])).is_ok());
        assert!(check_private(&board(vec![("a.flac", small), ("b.flac", bomb.clone())])).is_err());
        // Already in the library: refused as well, whatever its name says.
        let dir = std::env::temp_dir().join(format!("echo-ring-large-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a.flac", "a.mp3"] {
            let path = dir.join(name);
            std::fs::write(&path, &bomb).unwrap();
            assert!(Sound::load(&path).err().unwrap().is::<TooLarge>());
            assert!(Sound::load_for(&path, &SoundEntry { trim_end_ms: 1000, ..Default::default() }).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn private_boards_keep_ordinary_sounds() {
        let long = wav(8000, 1, 8000 * 700); // 11 minutes: too long to publish, fine from a friend
        assert!(check_board([("wav", &long[..])]).is_err());
        assert!(check_private(&board(vec![("a.wav", long), ("b.mp3", mp3(1.0)), ("c.mp3", b"not a sound".to_vec())])).is_ok());
        assert!(check_private(&board(vec![("a.wav", wav(8000, 1, 8000 * 901))])).is_err());
        // One second at 1 Hz would become 48,000 samples each.
        assert!(check_private(&board(vec![("a.wav", wav(1, 1, 800))])).is_err());
    }

    #[test]
    fn effects_on_long_sounds_are_refused() {
        let path = std::env::temp_dir().join(format!("echo-ring-fx-{}.flac", std::process::id()));
        std::fs::write(&path, silent_flac(441)).unwrap(); // just over 10 minutes
        let mut e = SoundEntry::default();
        e.fx.speed = 0.5;
        assert!(Sound::load_for(&path, &e).err().unwrap().is::<TooLarge>());
        e.trim_end_ms = 1000;
        assert!((Sound::load_for(&path, &e).unwrap().duration_secs() - 2.0).abs() < 0.05, "what is cut away does not count");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn length_and_shape_have_limits() {
        for load in [|b: &[u8], e: &str| Sound::check_untrusted(b, e, 5.0), |b: &[u8], e: &str| Sound::load_untrusted(b, e, 5.0).map(|s| s.duration_secs())] {
            assert!((load(&wav(8000, 1, 8000 * 4), "wav").unwrap() - 4.0).abs() < 0.05);
            assert!(load(&wav(8000, 1, 8000 * 6), "wav").is_err());
            assert!(load(&wav(100, 1, 400), "wav").is_err(), "100 Hz");
            assert!(load(b"MZ program", "mp3").is_err());
            assert!(load(&[], "flac").is_err());
        }
        let ok = wav(8000, 1, 8000 * 500);
        assert_eq!(check_board([("wav", &ok[..]), ("wav", &ok[..]), ("wav", &ok[..])]).unwrap().len(), 3);
        assert!(check_board([("wav", &ok[..]), ("wav", &ok[..]), ("wav", &ok[..]), ("wav", &ok[..])]).is_err(), "over 30 minutes together");
        assert!(check_board([("wav", &ok[..]), ("mp3", &b"no"[..])]).is_err(), "one bad sound refuses all");
        // Damaged files end in an error or a sound, never a crash.
        let m = mp3(0.5);
        for i in (0..m.len()).step_by(97) {
            let mut c = m.clone();
            c[i] ^= 0xFF;
            let _ = Sound::check_untrusted(&c, "mp3", 5.0);
            let _ = Sound::check_untrusted(&m[..i], "mp3", 5.0);
        }
    }
}
