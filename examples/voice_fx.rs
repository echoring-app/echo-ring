//! Writes a voice recording in every live voice, with its loudness and the CPU time it takes, and
//! times the sound effects.
//!   cargo run --release --example voice_fx -- OUT_FOLDER FILE...
use std::time::Instant;

use echo_ring::{loudness, sound::Sound, soundfx::SoundFx, voicefx::{LiveVoice, VoiceFx}};

fn main() {
    let mut args = std::env::args().skip(1);
    let out = std::path::PathBuf::from(args.next().expect("OUT_FOLDER"));
    std::fs::create_dir_all(&out).unwrap();
    for v in LiveVoice::ALL {
        println!("{:<13} icon {}", v.label(), echo_ring::iconpack::all().iter().any(|i| i.id == v.icon()));
    }
    for f in args {
        let s = Sound::load(std::path::Path::new(&f)).expect("load");
        let raw: Vec<f32> = s.samples.chunks_exact(2).map(|f| 0.5 * (f[0] + f[1])).collect();
        println!("{f}: {:.1} LUFS", lufs(&raw));
        for v in LiveVoice::ALL {
            let mut y = raw.clone();
            let mut fx = VoiceFx::new();
            fx.set(v);
            let (t, mut worst) = (Instant::now(), 0.0f32);
            for b in y.chunks_mut(echo_ring::BLOCK_FRAMES) {
                let t = Instant::now();
                fx.process(b);
                worst = worst.max(t.elapsed().as_secs_f32() * 1e3);
            }
            let cpu = 100.0 * t.elapsed().as_secs_f32() / (y.len() as f32 / 48_000.0);
            println!("  {:<13} {:>6.1} LUFS, {cpu:.2} % of one core, slowest 2 ms block {worst:.3} ms", v.label(), lufs(&y));
            let stem = std::path::Path::new(&f).file_stem().unwrap().to_string_lossy().into_owned();
            echo_ring::wav::write_wav_i16(std::fs::File::create(out.join(format!("{stem}-{}.wav", v.id()))).unwrap(), 48_000, 1, &y).unwrap();
        }
        for fried in [0.0, 0.1, 0.25, 0.5, 0.75, 1.0] {
            let t = Instant::now();
            let y = SoundFx { fried, ..Default::default() }.apply(s.samples.to_vec()).unwrap();
            let ms = t.elapsed().as_secs_f32() * 1e3;
            let (sum, peak) = y.iter().fold((0.0f32, 0.0f32), |(a, p), s| (a + s * s, p.max(s.abs())));
            println!("  fried {:>3.0} %: {:>6.1} LUFS, peak {peak:.2}, crest {:.1} dB, {ms:.0} ms", fried * 100.0, loudness::integrated_lufs(&y).unwrap_or(-99.0), 20.0 * (peak / (sum / y.len() as f32).sqrt()).log10());
        }
        let fx = SoundFx { speed: 0.8, pitch: 4.0, bass: 8.0, fried: 0.7, reverb: 0.6, reverse: true };
        let t = Instant::now();
        fx.apply(s.samples.to_vec()).unwrap();
        println!("  every sound effect: {:.0} ms for {:.1} s of sound", t.elapsed().as_secs_f32() * 1e3, s.duration_secs());
    }
}

fn lufs(x: &[f32]) -> f32 {
    loudness::integrated_lufs(&x.iter().flat_map(|&x| [x, x]).collect::<Vec<f32>>()).unwrap_or(-99.0)
}
