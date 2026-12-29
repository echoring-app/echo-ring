//! Integrated loudness (ITU-R BS.1770-4 / EBU R128) of a 48 kHz stereo clip,
//! used to bring every sound to the same perceived level.

/// Biquad in direct form I.
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    fn new(b: [f64; 3], a: [f64; 2]) -> Self {
        Self { b, a, x: [0.0; 2], y: [0.0; 2] }
    }

    fn run(&mut self, x0: f64) -> f64 {
        let y0 = self.b[0] * x0 + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[0] * self.y[0]
            - self.a[1] * self.y[1];
        self.x = [x0, self.x[0]];
        self.y = [y0, self.y[0]];
        y0
    }
}

/// K-weighting filter for 48 kHz (coefficients from BS.1770).
fn k_weighting() -> (Biquad, Biquad) {
    (
        Biquad::new([1.535_124_859_586_97, -2.691_696_189_406_38, 1.198_392_810_852_85], [-1.690_659_293_182_41, 0.732_480_774_215_85]),
        Biquad::new([1.0, -2.0, 1.0], [-1.990_047_454_833_98, 0.990_072_250_366_21]),
    )
}

/// Integrated loudness in LUFS of interleaved stereo at 48 kHz, or `None` for silence.
pub fn integrated_lufs(stereo: &[f32]) -> Option<f32> {
    let frames = stereo.len() / 2;
    if frames == 0 {
        return None;
    }
    // K-weighted squares, per channel.
    let (mut l1, mut l2) = k_weighting();
    let (mut r1, mut r2) = k_weighting();
    let mut sq = Vec::with_capacity(frames);
    for f in stereo.chunks_exact(2) {
        let l = l2.run(l1.run(f[0] as f64));
        let r = r2.run(r1.run(f[1] as f64));
        sq.push(l * l + r * r);
    }

    // 400 ms blocks, 75 % overlap (a single block for shorter clips).
    let block = 19_200.min(frames);
    let step = 4_800.min(block);
    let mut powers = Vec::new();
    let mut start = 0;
    while start + block <= frames {
        powers.push(sq[start..start + block].iter().sum::<f64>() / block as f64);
        start += step;
    }
    let lufs = |p: f64| -0.691 + 10.0 * p.log10();

    // Absolute gate at -70 LUFS, then relative gate 10 LU below the gated mean.
    let abs: Vec<f64> = powers.into_iter().filter(|&p| p > 0.0 && lufs(p) > -70.0).collect();
    if abs.is_empty() {
        return None;
    }
    let rel_threshold = lufs(abs.iter().sum::<f64>() / abs.len() as f64) - 10.0;
    let gated: Vec<f64> = abs.into_iter().filter(|&p| lufs(p) > rel_threshold).collect();
    if gated.is_empty() {
        return None;
    }
    Some(lufs(gated.iter().sum::<f64>() / gated.len() as f64) as f32)
}

/// Linear gain that brings `loudness` to `target`, limited to -24…+12 dB
/// (the soft limiter catches any peaks a boost creates).
pub fn normalisation_gain(loudness: Option<f32>, target_lufs: f32) -> f32 {
    match loudness {
        Some(l) => 10f32.powf(((target_lufs - l).clamp(-24.0, 12.0)) / 20.0),
        None => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, amp: f32, secs: f32, both: bool) -> Vec<f32> {
        let n = (48_000.0 * secs) as usize;
        (0..n)
            .flat_map(|i| {
                let s = amp * (std::f32::consts::TAU * freq * i as f32 / 48_000.0).sin();
                [s, if both { s } else { 0.0 }]
            })
            .collect()
    }

    #[test]
    fn full_scale_1k_sine_in_one_channel_is_minus_3_lufs() {
        // BS.1770 reference: 0 dBFS 1 kHz sine in one channel reads -3.01 LKFS.
        let l = integrated_lufs(&sine(1000.0, 1.0, 3.0, false)).unwrap();
        assert!((l + 3.01).abs() < 0.1, "{l}");
    }

    #[test]
    fn stereo_minus_20_dbfs_sine_is_minus_20_lufs() {
        let l = integrated_lufs(&sine(1000.0, 0.1, 3.0, true)).unwrap();
        assert!((l + 20.0).abs() < 0.1, "{l}");
    }

    #[test]
    fn silence_has_no_loudness_and_unity_gain() {
        assert_eq!(integrated_lufs(&vec![0.0; 96_000]), None);
        assert_eq!(normalisation_gain(None, -16.0), 1.0);
    }

    #[test]
    fn gating_ignores_quiet_tail() {
        let mut s = sine(1000.0, 0.1, 2.0, true);
        s.extend(sine(1000.0, 0.001, 4.0, true)); // 40 dB quieter tail
        let l = integrated_lufs(&s).unwrap();
        assert!((l + 20.0).abs() < 0.5, "{l}"); // blocks straddling the edge count a little
    }

    #[test]
    fn gain_is_clamped() {
        assert!((normalisation_gain(Some(-26.0), -16.0) - 10f32.powf(0.5)).abs() < 1e-4);
        assert!((normalisation_gain(Some(-60.0), -16.0) - 10f32.powf(0.6)).abs() < 1e-4, "+12 dB max");
    }
}
