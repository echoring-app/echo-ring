//! CPU time of the audio thread's work with noise reduction off and on, without any audio
//! device: a mic FIFO, the drift resampler, noise reduction and the mixer, as in the engine.
//!
//!   cargo run --release --example denoise_bench
use std::time::Instant;

use echo_ring::denoise::{Denoiser, MicDenoiser};
use echo_ring::fifo::{DriftResampler, audio_fifo};
use echo_ring::mixer::{Gains, Mixer};
use echo_ring::{BLOCK_FRAMES, SAMPLE_RATE};
use ringbuf::traits::Producer;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn K32GetProcessMemoryInfo(process: isize, info: *mut [usize; 10], size: u32) -> i32;
    fn GetCurrentProcess() -> isize;
}

/// Private memory of this process in MB.
fn memory() -> f64 {
    let mut m = [0usize; 10];
    // SAFETY: PROCESS_MEMORY_COUNTERS_EX is 80 bytes on 64-bit Windows.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m, 80) };
    m[9] as f64 / 1_048_576.0
}

fn main() {
    const SECONDS: usize = 120;
    for on in [false, true] {
        let (mut mic, cons) = audio_fifo(SAMPLE_RATE as usize);
        let mut dr = DriftResampler::new(cons, 1, SAMPLE_RATE, SAMPLE_RATE, BLOCK_FRAMES, 96, 1920).unwrap();
        let mut mixer = Mixer::new(SAMPLE_RATE, 8, BLOCK_FRAMES);
        mixer.set_gains(Gains { mic: 1.0, sounds_mix: 1.0, sounds_monitor: 1.0, mic_monitor: 0.0 });
        let mut nr = MicDenoiser::new();
        nr.set(on, 1.0);
        let before = memory();
        if on {
            let t = Instant::now();
            let model = Box::new(Denoiser::new().unwrap());
            let took = t.elapsed().as_secs_f64() * 1000.0;
            println!("model: loaded in {took:.1} ms, {:.1} MB", memory() - before);
            nr.install(model);
        }
        let (mut block, mut out, mut mon) = ([0.0f32; BLOCK_FRAMES], [0.0f32; 2 * BLOCK_FRAMES], [0.0f32; 2 * BLOCK_FRAMES]);
        let mut seed = 1u32;
        let mut period = Vec::new();
        for _ in 0..SECONDS * 100 {
            for _ in 0..SAMPLE_RATE / 100 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let _ = mic.try_push((seed >> 8) as f32 / (1 << 24) as f32 * 0.1 - 0.05);
            }
            let t = Instant::now();
            for _ in 0..SAMPLE_RATE as usize / 100 / BLOCK_FRAMES {
                dr.produce(&mut block);
                nr.process(&mut block);
                mixer.process(&block, &mut out, &mut mon);
            }
            period.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let total: f64 = period.iter().sum();
        period.sort_by(f64::total_cmp);
        println!(
            "noise reduction {}: {:.2} % of one core; per 10 ms: median {:.3} ms, 99.9 % {:.3} ms, worst {:.3} ms",
            if on { "on " } else { "off" },
            total / (SECONDS * 10) as f64,
            period[period.len() / 2],
            period[period.len() * 999 / 1000],
            period[period.len() - 1],
        );
    }
}
