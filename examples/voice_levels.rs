//! How loud a voice recording is before and after each stage of the mic chain.
//!   cargo run --release --example voice_levels -- FILE...
use echo_ring::{config::VoiceConfig, denoise, loudness, sound::Sound, voice};

fn main() {
    println!("{:<34} {:>9} {:>9} {:>9} {:>8} {:>8}", "", "LUFS", "talk dB", "peak dB", "<250 Hz", ">5 kHz");
    for f in std::env::args().skip(1) {
        let s = Sound::load(std::path::Path::new(&f)).expect("load");
        let raw: Vec<f32> = s.samples.chunks_exact(2).map(|f| 0.5 * (f[0] + f[1])).collect();
        println!("{f}");
        time(&raw);
        let quiet: Vec<f32> = raw.iter().map(|x| x * 0.1).collect();
        for (name, input) in [("as is", &raw), ("20 dB quieter", &quiet)] {
            show(&format!("  {name}"), input);
            let clean = denoise::clean(input, 1.0).unwrap();
            show("    + noise reduction", &clean);
            for (n, auto_level, studio_strength) in [("    + auto level", true, 0.0), ("    + studio 50 %", false, 0.5), ("    + studio 80 %", false, 0.8), ("    + studio 100 %", false, 1.0), ("    + auto level + studio 80 %", true, 0.8)] {
                let mut v = clean.clone();
                voice::enhance(&mut v, VoiceConfig { auto_level, studio: studio_strength > 0.0, studio_strength });
                show(n, &v);
            }
        }
    }
}

fn time(x: &[f32]) {
    let mut v = voice::VoiceChain::new();
    v.set(true, true, 1.0);
    let mut x = x.to_vec();
    let t = std::time::Instant::now();
    for b in x.chunks_mut(echo_ring::BLOCK_FRAMES) {
        v.process(b);
    }
    println!("auto level + studio: {:.2} % of one core", 100.0 * t.elapsed().as_secs_f32() / (x.len() as f32 / 48_000.0));
}

fn db(p: f32) -> f32 {
    10.0 * p.max(1e-12).log10()
}

fn show(name: &str, x: &[f32]) {
    let stereo: Vec<f32> = x.iter().flat_map(|&x| [x, x]).collect();
    let mut frames: Vec<f32> = x.chunks_exact(480).map(|c| c.iter().map(|x| x * x).sum::<f32>() / 480.0).collect();
    frames.sort_by(f32::total_cmp);
    let top = &frames[frames.len() / 2..];
    let talk = top.iter().sum::<f32>() / top.len() as f32;
    let peak = x.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    // Share of the sound below 250 Hz and above 5 kHz, with one-pole filters.
    let (mut a, mut b, mut lo, mut hi, mut all) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 1e-12f32);
    for &s in x {
        a += (s - a) * 0.0322;
        b += (s - b) * 0.48;
        lo += a * a;
        hi += (s - b) * (s - b);
        all += s * s;
    }
    println!(
        "{name:<34} {:>9.1} {:>9.1} {:>9.1} {:>8.1} {:>8.1}",
        loudness::integrated_lufs(&stereo).unwrap_or(-99.0), db(talk), 2.0 * db(peak), db(lo / all), db(hi / all)
    );
}
