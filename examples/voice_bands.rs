//! Compare the tone and the dynamics of voice recordings: the first file as it is, the others as
//! differences to it, in dB per band, while someone talks.
//!   cargo run --release --example voice_bands -- BEFORE AFTER...
use realfft::RealFftPlanner;

const BANDS: [(f32, f32); 6] = [(60.0, 200.0), (200.0, 600.0), (600.0, 2000.0), (2000.0, 5000.0), (5000.0, 10000.0), (10000.0, 20000.0)];

fn stats(file: &str) -> ([f32; 6], f32) {
    const N: usize = 1024;
    let s = echo_ring::sound::Sound::load(std::path::Path::new(file)).expect("load");
    let x: Vec<f32> = s.samples.chunks_exact(2).map(|f| 0.5 * (f[0] + f[1])).collect();
    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(N);
    let mut out = fft.make_output_vec();
    let mut frames: Vec<(f32, [f32; 6])> = Vec::new();
    for w in x.windows(N).step_by(480) {
        let mut b: Vec<f32> = w.iter().enumerate().map(|(i, x)| x * (0.5 - 0.5 * (i as f32 * std::f32::consts::TAU / N as f32).cos())).collect();
        fft.process(&mut b, &mut out).unwrap();
        let mut e = [0.0; 6];
        for (i, c) in out.iter().enumerate() {
            let hz = i as f32 * 48_000.0 / N as f32;
            if let Some(k) = BANDS.iter().position(|&(a, z)| hz >= a && hz < z) {
                e[k] += c.norm_sqr();
            }
        }
        frames.push((e.iter().sum(), e));
    }
    frames.sort_by(|a, b| a.0.total_cmp(&b.0));
    let db = |p: f32| 10.0 * p.max(1e-12).log10();
    let talk = &frames[frames.len() / 2..];
    let total: f32 = talk.iter().map(|f| f.0).sum();
    let bands = std::array::from_fn(|k| db(talk.iter().map(|f| f.1[k]).sum::<f32>() / total));
    let loudest = db(frames[frames.len() * 99 / 100].0);
    let voiced: Vec<f32> = frames.iter().map(|f| db(f.0)).filter(|&d| d > loudest - 35.0).collect();
    (bands, voiced[voiced.len() * 9 / 10] - voiced[voiced.len() / 4])
}

fn main() {
    println!("{:<30} 60-200 200-600  600-2k   2-5k  5-10k 10-20k  quiet-to-loud spread", "");
    let mut first = None;
    for f in std::env::args().skip(1) {
        let (bands, spread) = stats(&f);
        let base = *first.get_or_insert(bands);
        let same = base == bands;
        let cols: Vec<String> = bands.iter().zip(base).map(|(b, a)| if same { format!("{b:>7.1}") } else { format!("{:>+7.1}", b - a) }).collect();
        println!("{:<30}{}  {spread:.1}", f.rsplit(['/', '\\']).next().unwrap_or(&f), cols.join(""));
    }
}
