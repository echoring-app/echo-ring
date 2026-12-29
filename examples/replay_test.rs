//! End-to-end replay check, silent for the user: records "CABLE Input" by
//! loopback while the engine plays the test chime into it, saves the replay as
//! an MP3, decodes it back and checks its length and where the sound sits.
//! Then waits in silence and checks that a new replay is silent (gap filling).
//!   cargo run --release --example replay_test
use std::sync::Arc;
use std::time::{Duration, Instant};

use echo_ring::engine::{Engine, EngineSettings};
use echo_ring::replay::{Recorder, ReplaySettings, save_clip};
use echo_ring::sound::Sound;

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

fn main() {
    let dir = std::env::temp_dir().join("echo-ring-replay-test");
    let _ = std::fs::remove_dir_all(&dir);
    let rec = Recorder::start(ReplaySettings { source: "CABLE Input".into(), mic: None, seconds: 5 }, false);
    let engine = Engine::start(EngineSettings {
        mic_input: "none".into(),
        mix_output: "CABLE Input".into(),
        monitor_output: "none".into(),
        max_voices: 4,
        mic_volume: 0.0,
        mic_muted: true,
        sounds_volume: 1.0,
        monitor_volume: 0.0,
    })
    .expect("engine");
    std::thread::sleep(Duration::from_millis(3000)); // fill more than the 5 s ring with the 2.5 s below
    println!("recording: {:?}", rec.source_name());
    let chime = Arc::new(Sound::test_chime());
    let chime_s = chime.samples.len() as f32 / 2.0 / 48_000.0;
    engine.play(chime.clone(), 1.0);
    std::thread::sleep(Duration::from_millis(2500));

    let t = Instant::now();
    let (clip, _) = rec.snapshot(5, false).expect("snapshot");
    let copy_ms = t.elapsed().as_secs_f32() * 1000.0;
    let t = Instant::now();
    let path = save_clip(&clip, &dir, 192).expect("save");
    let save_ms = t.elapsed().as_secs_f32() * 1000.0;
    let size = std::fs::metadata(&path).unwrap().len();
    let back = Sound::load(&path).expect("decode");
    let secs = back.samples.len() as f32 / 2.0 / 48_000.0;
    // Where is the chime? Loudest 100 ms window, measured from the end.
    let win = 4800 * 2;
    let (mut best, mut at) = (0.0f32, 0usize);
    for (i, w) in back.samples.chunks(win).enumerate() {
        let r = rms(w);
        if r > best {
            best = r;
            at = i;
        }
    }
    let from_end = secs - at as f32 * 0.1;
    println!("replay 1: {} ({size} bytes), {secs:.2} s long, loudest at {from_end:.2} s before the end (rms {best:.3}); copy {copy_ms:.1} ms, encode+write {save_ms:.0} ms; chime is {chime_s:.2} s", path.display());

    // Silence: nothing plays for 6 s, so the loopback gets no packets at all.
    std::thread::sleep(Duration::from_millis(6000));
    let (clip2, _) = rec.snapshot(5, false).expect("snapshot 2");
    let r2 = rms(&clip2.samples);
    println!("replay 2 after 6 s of silence: {:.2} s, rms {r2:.5} (should be ~0)", clip2.samples.len() as f32 / 2.0 / clip2.rate as f32);
    let ok = (secs - 5.0).abs() < 0.1 && best > 0.01 && (2.0..4.5).contains(&from_end) && r2 < 0.001;
    println!("{}", if ok { "PASS" } else { "FAIL" });
}
