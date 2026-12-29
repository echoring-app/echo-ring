//! Decode a file the way the engine does and write it as WAV for listening/inspection.
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let s = echo_ring::sound::Sound::load(std::path::Path::new(&a[0])).unwrap();
    let peak = s.samples.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    let rms = (s.samples.iter().map(|x| x * x).sum::<f32>() / s.samples.len() as f32).sqrt();
    let zc = s.samples.chunks(2).collect::<Vec<_>>().windows(2).filter(|w| (w[0][0] >= 0.0) != (w[1][0] >= 0.0)).count();
    println!("frames {} peak {:.3} rms {:.3} zero-crossings/s {:.0}", s.frames(), peak, rms, zc as f32 / s.duration_secs());
    let f = std::fs::File::create(&a[1]).unwrap();
    echo_ring::wav::write_wav_i16(std::io::BufWriter::new(f), 48000, 2, &s.samples).unwrap();
}
