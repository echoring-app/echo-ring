//! Diagnostic: print callback sizes and timing jitter of a capture and a playback device.
//! cargo run --release --example probe -- "NVIDIA Broadcast" "CABLE Input"
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let host = cpal::default_host();
    let find_in = |w: &str| host.input_devices().unwrap().find(|d| d.description().unwrap().name().contains(w)).unwrap();
    let find_out = |w: &str| host.output_devices().unwrap().find(|d| d.description().unwrap().name().contains(w)).unwrap();
    let mic = find_in(args.first().map(String::as_str).unwrap_or("NVIDIA Broadcast"));
    let out = find_out(args.get(1).map(String::as_str).unwrap_or("CABLE Input"));
    let log_in: Arc<Mutex<Vec<(Instant, usize)>>> = Default::default();
    let log_out: Arc<Mutex<Vec<(Instant, usize)>>> = Default::default();
    let mc = mic.default_input_config().unwrap();
    let ch = mc.channels() as usize;
    let li = log_in.clone();
    let s1 = mic.build_input_stream::<f32, _, _>(mc.config(), move |d: &[f32], _| li.lock().unwrap().push((Instant::now(), d.len() / ch)), |e| eprintln!("{e}"), None).unwrap();
    let lo = log_out.clone();
    let cfg = cpal::StreamConfig { channels: 2, sample_rate: 48_000, buffer_size: cpal::BufferSize::Fixed(480) };
    let s2 = out.build_output_stream::<f32, _, _>(cfg, move |d: &mut [f32], _| { d.fill(0.0); lo.lock().unwrap().push((Instant::now(), d.len() / 2)) }, |e| eprintln!("{e}"), None).unwrap();
    s1.play().unwrap();
    s2.play().unwrap();
    std::thread::sleep(Duration::from_secs(4));
    drop((s1, s2));
    for (name, log) in [("mic", log_in), ("out", log_out)] {
        let l = log.lock().unwrap();
        let l = &l[l.len() / 4..];
        let sizes: Vec<usize> = l.iter().map(|x| x.1).collect();
        let gaps: Vec<f32> = l.windows(2).map(|w| w[1].0.duration_since(w[0].0).as_secs_f32() * 1000.0).collect();
        let max = gaps.iter().cloned().fold(0.0, f32::max);
        let min = gaps.iter().cloned().fold(1e9, f32::min);
        let avg = gaps.iter().sum::<f32>() / gaps.len() as f32;
        println!("{name}: {} callbacks, frames min {} max {}, interval avg {avg:.2} ms min {min:.2} max {max:.2}", l.len(), sizes.iter().min().unwrap(), sizes.iter().max().unwrap());
    }
}
