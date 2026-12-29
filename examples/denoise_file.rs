//! Clean a recording the way noise reduction cleans the mic, and write it as a WAV file.
//!
//!   cargo run --release --example denoise_file -- IN OUT.wav [STRENGTH 0..1]
fn main() -> Result<(), echo_ring::Error> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 2 {
        return Err("usage: denoise_file IN OUT.wav [STRENGTH 0..1]".into());
    }
    let strength = a.get(2).map_or(Ok(1.0), |s| s.parse::<f32>())?;
    let s = echo_ring::sound::Sound::load(std::path::Path::new(&a[0]))?;
    let mono: Vec<f32> = s.samples.chunks_exact(2).map(|f| 0.5 * (f[0] + f[1])).collect();
    let clean = echo_ring::denoise::clean(&mono, strength)?;
    let f = std::fs::File::create(&a[1])?;
    echo_ring::wav::write_wav_i16(std::io::BufWriter::new(f), echo_ring::SAMPLE_RATE, 1, &clean)?;
    Ok(())
}
