//! Noise reduction for the microphone: DeepFilterNet3 (Hendrik Schröter and others, MIT or
//! Apache-2.0), a small neural network made for voice, running on the CPU.
//!
//! The network is written out by hand here instead of going through an ONNX runtime: that would
//! add far more to the exe than the model itself. Once built, nothing in this file allocates,
//! locks or blocks, and a 10 ms frame takes a fraction of a millisecond, so it runs directly on
//! the audio thread and its latency never changes.
//!
//! * [`Denoiser`] cleans frames of [`HOP`] samples.
//! * [`MicDenoiser`] is what the audio thread owns: any block size, switched on and off without
//!   clicks, and a plain wire when there is no model.
//!
//! The weights are in `assets/denoise.bin`, made from the official model by
//! `examples/denoise_pack.rs` (8-bit, except the smallest ones).

use std::sync::Arc;
use std::time::Instant;

use realfft::num_complex::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

/// Samples per frame (10 ms at 48 kHz).
pub const HOP: usize = 480;
/// Delay added to the mic while noise reduction is on, in samples: 10 ms to fill a frame, 10 ms
/// of window overlap and the 20 ms the model looks ahead.
pub const DELAY: usize = 4 * HOP;
pub const DELAY_MS: f32 = DELAY as f32 * 1000.0 / crate::SAMPLE_RATE as f32;

const FFT: usize = 2 * HOP;
const FREQS: usize = HOP + 1;
/// Bands of the coarse gains, and bins that get the fine "deep filter" (up to 4.8 kHz).
const ERB: usize = 32;
const DF: usize = 96;
/// Taps (frames) of the deep filter, and frames the model looks ahead.
const ORDER: usize = 5;
const LOOKAHEAD: usize = 2;
const CH: usize = 64;
const EMB: usize = 512;
const HID: usize = 256;
/// Smoothing of the feature normalisation (1 s).
const ALPHA: f32 = 0.99;

pub const QUANT_BLOCK: usize = 256;
pub const MAGIC: &[u8; 8] = b"ERDFN3\x01\0";

/// The model weights, read from `assets/denoise.bin` next to the executable. If the file is
/// missing, noise reduction is simply unavailable and the mic is passed through untouched.
fn weights() -> Result<Vec<u8>, crate::Error> {
    std::fs::read(crate::asset_path("denoise.bin")).map_err(|e| format!("noise reduction model not found: {e}").into())
}

// ---------------------------------------------------------------------------
// Weights

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], crate::Error> {
        if self.0.len() < n {
            return Err("noise reduction model is damaged".into());
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }

    /// The next tensor, which must have `n` values: kind (0 = f32, 1 = 8-bit), length, data.
    fn tensor(&mut self, n: usize) -> Result<Vec<f32>, crate::Error> {
        let len = self.take(4)?;
        if u32::from_le_bytes([len[0], len[1], len[2], len[3]]) as usize != n {
            return Err("noise reduction model does not fit this version".into());
        }
        Ok(self.take(n * 4)?.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
    }

    fn matrix(&mut self, inputs: usize, outputs: usize) -> Result<Matrix, crate::Error> {
        let scale = self.tensor(inputs * outputs.div_ceil(QUANT_BLOCK))?;
        let w = self.take(inputs * outputs)?.iter().map(|&b| b as i8).collect();
        Ok(Matrix { outputs, w, scale })
    }
}

/// 8-bit weights, `[input][output]`, with a scale for each run of [`QUANT_BLOCK`] outputs. They
/// stay 8-bit in memory: fetching four times more would take longer than the arithmetic.
struct Matrix {
    outputs: usize,
    w: Vec<i8>,
    scale: Vec<f32>,
}

impl Matrix {
    /// `y += self * x`. Inputs that are 0 (about half of them, after a ReLU) cost nothing.
    #[inline(always)]
    fn add<const F: bool>(&self, x: &[f32], y: &mut [f32]) {
        self.add_part::<F>(0, x, y);
    }

    /// The same with the inputs from `first` on.
    #[inline(always)]
    fn add_part<const F: bool>(&self, first: usize, x: &[f32], y: &mut [f32]) {
        let n = self.outputs;
        let blocks = n.div_ceil(QUANT_BLOCK);
        for (k, y) in y[..n].chunks_mut(QUANT_BLOCK).enumerate() {
            let mut used = [(0usize, 0.0f32); 4];
            let mut count = 0;
            for (i, &v) in x.iter().enumerate() {
                if v == 0.0 {
                    continue;
                }
                let i = first + i;
                used[count] = (i * n + k * QUANT_BLOCK, v * self.scale[i * blocks + k]);
                count += 1;
                if count == 4 {
                    count = 0;
                    let [a, b, c, d] = used.map(|(at, _)| &self.w[at..at + y.len()]);
                    let [xa, xb, xc, xd] = used.map(|(_, x)| x);
                    for (((y, &a), &b), (&c, &d)) in y.iter_mut().zip(a).zip(b).zip(c.iter().zip(d)) {
                        let s = madd::<F>(d as f32, xd, *y);
                        let s = madd::<F>(c as f32, xc, s);
                        let s = madd::<F>(b as f32, xb, s);
                        *y = madd::<F>(a as f32, xa, s);
                    }
                }
            }
            for &(at, x) in &used[..count] {
                for (y, &w) in y.iter_mut().zip(&self.w[at..]) {
                    *y = madd::<F>(w as f32, x, *y);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Kernels. Plain loops the compiler vectorises; `F` picks fused multiply-add, which only exists
// on CPUs with FMA (see `Net::run`).

#[inline(always)]
fn madd<const F: bool>(a: f32, b: f32, c: f32) -> f32 {
    if F { a.mul_add(b, c) } else { a * b + c }
}

#[inline(always)]
fn axpy<const F: bool>(y: &mut [f32], a: &[f32], x: f32) {
    for (y, &a) in y.iter_mut().zip(a) {
        *y = madd::<F>(a, x, *y);
    }
}

#[inline(always)]
fn relu(x: &mut [f32]) {
    for v in x {
        *v = if *v > 0.0 { *v } else { 0.0 };
    }
}

/// e^x, to about 1e-6 relative, written so that it vectorises.
#[inline(always)]
fn exp<const F: bool>(x: f32) -> f32 {
    const ROUND: f32 = 12_582_912.0; // 1.5 * 2^23
    let x = if x > 80.0 { 80.0 } else { x };
    let x = if x < -80.0 { -80.0 } else { x };
    let t = x * std::f32::consts::LOG2_E + ROUND;
    let n = t - ROUND;
    let r = madd::<F>(n, -std::f32::consts::LN_2, x);
    let mut p = 1.0 / 720.0;
    for c in [1.0 / 120.0, 1.0 / 24.0, 1.0 / 6.0, 0.5, 1.0, 1.0] {
        p = madd::<F>(p, r, c);
    }
    let two_n = f32::from_bits(t.to_bits().wrapping_sub(ROUND.to_bits()).wrapping_add(127) << 23);
    p * two_n
}

#[inline(always)]
fn sigmoid<const F: bool>(x: f32) -> f32 {
    1.0 / (1.0 + exp::<F>(-x))
}

#[inline(always)]
fn tanh<const F: bool>(x: f32) -> f32 {
    1.0 - 2.0 / (1.0 + exp::<F>(2.0 * x))
}

// ---------------------------------------------------------------------------
// Layers. Feature maps are `[band][channel]`.

/// Fully connected in independent groups.
struct Grouped {
    groups: usize,
    w: Matrix,
}

impl Grouped {
    fn read(r: &mut Reader, groups: usize, input: usize, output: usize) -> Result<Self, crate::Error> {
        Ok(Self { groups, w: r.matrix(groups * input, output)? })
    }

    #[inline(always)]
    fn run<const F: bool>(&self, x: &[f32], y: &mut [f32]) {
        y.fill(0.0);
        let (i, o) = (x.len() / self.groups, y.len() / self.groups);
        for (g, (x, y)) in x.chunks_exact(i).zip(y.chunks_exact_mut(o)).enumerate() {
            self.w.add_part::<F>(g * i, x, y);
        }
    }
}

/// Mixes channels, the same way in every band (1x1 convolution), with a bias and a ReLU.
struct Pointwise {
    w: Matrix,
    bias: Vec<f32>,
}

impl Pointwise {
    fn read(r: &mut Reader, ch: usize) -> Result<Self, crate::Error> {
        Ok(Self { w: r.matrix(ch, ch)?, bias: r.tensor(ch)? })
    }

    #[inline(always)]
    fn run<const F: bool>(&self, x: &[f32], y: &mut [f32]) {
        let ch = self.bias.len();
        for (x, y) in x.chunks_exact(ch).zip(y.chunks_exact_mut(ch)) {
            y.copy_from_slice(&self.bias);
            self.w.add::<F>(x, y);
            relu(y);
        }
    }
}

/// Filters across 3 neighbouring bands, each channel by itself, then a [`Pointwise`].
struct Separable {
    w: Vec<f32>, // [tap][channel]
    mix: Pointwise,
}

impl Separable {
    fn read(r: &mut Reader) -> Result<Self, crate::Error> {
        Ok(Self { w: r.tensor(3 * CH)?, mix: Pointwise::read(r, CH)? })
    }

    /// `down`: input bands per output band (1 or 2).
    #[inline(always)]
    fn run<const F: bool>(&self, x: &[f32], tmp: &mut [f32], y: &mut [f32], down: usize) {
        let tmp = &mut tmp[..y.len()];
        tmp.fill(0.0);
        let bands = x.len() / CH;
        for (b, t) in tmp.chunks_exact_mut(CH).enumerate() {
            for tap in 0..3 {
                let i = b * down + tap;
                if i >= 1 && i <= bands {
                    self.add::<F>(tap, &x[(i - 1) * CH..i * CH], t);
                }
            }
        }
        self.mix.run::<F>(tmp, y);
    }

    /// Transposed: twice as many bands come out.
    #[inline(always)]
    fn run_up<const F: bool>(&self, x: &[f32], tmp: &mut [f32], y: &mut [f32]) {
        let tmp = &mut tmp[..y.len()];
        tmp.fill(0.0);
        let bands = y.len() / CH;
        for (b, x) in x.chunks_exact(CH).enumerate() {
            for tap in 0..3 {
                let i = b * 2 + tap;
                if i >= 1 && i <= bands {
                    self.add::<F>(tap, x, &mut tmp[(i - 1) * CH..i * CH]);
                }
            }
        }
        self.mix.run::<F>(tmp, y);
    }

    #[inline(always)]
    fn add<const F: bool>(&self, tap: usize, x: &[f32], y: &mut [f32]) {
        for ((y, &x), &w) in y.iter_mut().zip(x).zip(&self.w[tap * CH..(tap + 1) * CH]) {
            *y = madd::<F>(x, w, *y);
        }
    }
}

/// The shortcut from encoder to decoder: `y += relu(x * scale + bias)`, per channel.
struct Skip {
    scale: Vec<f32>,
    bias: Vec<f32>,
}

impl Skip {
    fn read(r: &mut Reader) -> Result<Self, crate::Error> {
        Ok(Self { scale: r.tensor(CH)?, bias: r.tensor(CH)? })
    }

    #[inline(always)]
    fn run<const F: bool>(&self, x: &[f32], y: &mut [f32]) {
        for (x, y) in x.chunks_exact(CH).zip(y.chunks_exact_mut(CH)) {
            for (((y, &x), &s), &b) in y.iter_mut().zip(x).zip(&self.scale).zip(&self.bias) {
                let v = madd::<F>(x, s, b);
                *y += if v > 0.0 { v } else { 0.0 };
            }
        }
    }
}

/// A gated recurrent unit: the memory of the network.
struct Gru {
    w: Matrix, // to 3 * HID outputs: update, reset, candidate
    r: Matrix,
    wb: Vec<f32>,
    rb: Vec<f32>,
    h: Vec<f32>,
    a: Vec<f32>,
    b: Vec<f32>,
}

impl Gru {
    fn read(r: &mut Reader) -> Result<Self, crate::Error> {
        let w = r.matrix(HID, 3 * HID)?;
        let rec = r.matrix(HID, 3 * HID)?;
        let bias = r.tensor(6 * HID)?;
        Ok(Self {
            w,
            r: rec,
            wb: bias[..3 * HID].to_vec(),
            rb: bias[3 * HID..].to_vec(),
            h: vec![0.0; HID],
            a: vec![0.0; 3 * HID],
            b: vec![0.0; 3 * HID],
        })
    }

    /// One step; the output is `self.h`.
    #[inline(always)]
    fn run<const F: bool>(&mut self, x: &[f32]) {
        self.a.copy_from_slice(&self.wb);
        self.b.copy_from_slice(&self.rb);
        self.w.add::<F>(x, &mut self.a);
        self.r.add::<F>(&self.h, &mut self.b);
        let (az, rest) = self.a.split_at(HID);
        let (ar, ac) = rest.split_at(HID);
        let (bz, rest) = self.b.split_at(HID);
        let (br, bc) = rest.split_at(HID);
        let (az, ar, ac, bz, br, bc) = (&az[..HID], &ar[..HID], &ac[..HID], &bz[..HID], &br[..HID], &bc[..HID]);
        let h = &mut self.h[..HID];
        for i in 0..HID {
            let z = sigmoid::<F>(az[i] + bz[i]);
            let r = sigmoid::<F>(ar[i] + br[i]);
            let c = tanh::<F>(madd::<F>(r, bc[i], ac[i]));
            h[i] = madd::<F>(z, h[i] - c, c);
        }
    }
}

// ---------------------------------------------------------------------------
// The network

struct Net {
    // Encoder
    erb_in: Vec<f32>, // [frame][band tap][channel]
    erb_in_bias: Vec<f32>,
    erb1: Separable,
    erb2: Separable,
    erb3: Separable,
    df_in: Vec<f32>,
    df_in_mix: Pointwise,
    df1: Separable,
    df_emb: Grouped,
    enc_in: Grouped,
    enc_gru: Gru,
    enc_out: Grouped,
    lsnr: Vec<f32>,
    lsnr_bias: f32,
    // Gains
    dec_in: Grouped,
    dec_gru: [Gru; 2],
    dec_out: Grouped,
    skip3: Skip,
    up3: Separable,
    skip2: Skip,
    up2: Separable,
    skip1: Skip,
    up1: Separable,
    skip0: Skip,
    gain_out: Vec<f32>, // [tap][channel]
    gain_bias: f32,
    // Deep filter
    coef_in: Grouped,
    coef_gru: [Gru; 2],
    coef_skip: Grouped,
    coef_out: Grouped,
    path_w: Vec<f32>, // [frame][output][channel]
    path_mix: Pointwise,

    // Inputs of the current frame, and past ones (oldest first)
    feat_erb: [Vec<f32>; 3],
    feat_df: [Vec<f32>; 3], // real parts, then imaginary ones
    c0: [Vec<f32>; ORDER],
    // Work space
    tmp: Vec<f32>,
    e0: Vec<f32>,
    e1: Vec<f32>,
    e2: Vec<f32>,
    e3: Vec<f32>,
    c1: Vec<f32>,
    d8: Vec<f32>,
    d8b: Vec<f32>,
    d16: Vec<f32>,
    d32: Vec<f32>,
    emb: Vec<f32>,
    emb2: Vec<f32>,
    hid: Vec<f32>,
    path: Vec<f32>,
    // Outputs
    gains: [f32; ERB],
    coefs: Vec<f32>, // [bin][tap][re, im]
}

impl Net {
    /// The order of the tensors is the one `examples/denoise_pack.rs` writes.
    fn read(data: &[u8]) -> Result<Self, crate::Error> {
        let mut r = Reader(data);
        if r.take(8)? != MAGIC {
            return Err("noise reduction model not recognised".into());
        }
        let r = &mut r;
        let v = |n: usize| vec![0.0f32; n];
        let net = Self {
            erb_in: r.tensor(9 * CH)?,
            erb_in_bias: r.tensor(CH)?,
            erb1: Separable::read(r)?,
            erb2: Separable::read(r)?,
            erb3: Separable::read(r)?,
            df_in: r.tensor(9 * CH)?,
            df_in_mix: Pointwise::read(r, CH)?,
            df1: Separable::read(r)?,
            df_emb: Grouped::read(r, 32, 96, 16)?,
            enc_in: Grouped::read(r, 16, 32, 16)?,
            enc_gru: Gru::read(r)?,
            enc_out: Grouped::read(r, 16, 16, 32)?,
            lsnr: r.tensor(EMB)?,
            lsnr_bias: r.tensor(1)?[0],
            dec_in: Grouped::read(r, 16, 32, 16)?,
            dec_gru: [Gru::read(r)?, Gru::read(r)?],
            dec_out: Grouped::read(r, 16, 16, 32)?,
            skip3: Skip::read(r)?,
            up3: Separable::read(r)?,
            skip2: Skip::read(r)?,
            up2: Separable::read(r)?,
            skip1: Skip::read(r)?,
            up1: Separable::read(r)?,
            skip0: Skip::read(r)?,
            gain_out: r.tensor(3 * CH)?,
            gain_bias: r.tensor(1)?[0],
            coef_in: Grouped::read(r, 8, 64, 32)?,
            coef_gru: [Gru::read(r)?, Gru::read(r)?],
            coef_skip: Grouped::read(r, 16, 32, 16)?,
            coef_out: Grouped::read(r, 16, 16, 60)?,
            path_w: r.tensor(ORDER * 2 * ORDER * CH / 2)?,
            path_mix: Pointwise::read(r, 2 * ORDER)?,
            feat_erb: std::array::from_fn(|_| v(ERB)),
            feat_df: std::array::from_fn(|_| v(2 * DF)),
            c0: std::array::from_fn(|_| v(DF * CH)),
            tmp: v(DF * CH),
            e0: v(ERB * CH),
            e1: v(ERB / 2 * CH),
            e2: v(EMB),
            e3: v(EMB),
            c1: v(DF / 2 * CH),
            d8: v(EMB),
            d8b: v(EMB),
            d16: v(ERB / 2 * CH),
            d32: v(ERB * CH),
            emb: v(EMB),
            emb2: v(EMB),
            hid: v(HID),
            path: v(DF * 2 * ORDER),
            gains: [0.0; ERB],
            coefs: v(DF * 2 * ORDER),
        };
        if !r.0.is_empty() {
            return Err("noise reduction model has unexpected data".into());
        }
        Ok(net)
    }

    fn run(&mut self) -> f32 {
        #[cfg(target_arch = "x86_64")]
        {
            #[target_feature(enable = "avx2,fma")]
            fn fast(net: &mut Net) -> f32 {
                net.frame::<true>()
            }
            if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
                // SAFETY: the CPU has both features.
                return unsafe { fast(self) };
            }
        }
        self.frame::<false>()
    }

    /// From the features to `gains` and `coefs`. Returns the estimated signal-to-noise ratio of
    /// the frame in dB (-15 to 35).
    #[inline(always)]
    fn frame<const F: bool>(&mut self) -> f32 {
        // Encoder, coarse bands
        for b in 0..ERB {
            let out = &mut self.e0[b * CH..(b + 1) * CH];
            out.copy_from_slice(&self.erb_in_bias);
            for (t, x) in self.feat_erb.iter().enumerate() {
                for tap in 0..3 {
                    if b + tap >= 1 && b + tap <= ERB {
                        let k = t * 3 + tap;
                        axpy::<F>(out, &self.erb_in[k * CH..(k + 1) * CH], x[b + tap - 1]);
                    }
                }
            }
            relu(out);
        }
        self.erb1.run::<F>(&self.e0, &mut self.tmp, &mut self.e1, 2);
        self.erb2.run::<F>(&self.e1, &mut self.tmp, &mut self.e2, 2);
        self.erb3.run::<F>(&self.e2, &mut self.tmp, &mut self.e3, 1);

        // Encoder, complex bins: the first half of the channels sees the real parts.
        self.tmp.fill(0.0);
        for (b, out) in self.tmp.chunks_exact_mut(CH).enumerate() {
            let (re, im) = out.split_at_mut(CH / 2);
            for (t, x) in self.feat_df.iter().enumerate() {
                for tap in 0..3 {
                    if b + tap >= 1 && b + tap <= DF {
                        let w = &self.df_in[(t * 3 + tap) * CH..(t * 3 + tap + 1) * CH];
                        axpy::<F>(re, &w[..CH / 2], x[b + tap - 1]);
                        axpy::<F>(im, &w[CH / 2..], x[DF + b + tap - 1]);
                    }
                }
            }
        }
        self.c0.rotate_left(1);
        let c0 = &mut self.c0[ORDER - 1];
        self.df_in_mix.run::<F>(&self.tmp, c0);
        self.df1.run::<F>(c0, &mut self.tmp, &mut self.c1, 2);
        self.df_emb.run::<F>(&self.c1, &mut self.emb);
        relu(&mut self.emb);
        for (a, b) in self.emb.iter_mut().zip(&self.e3) {
            *a += b;
        }
        self.enc_in.run::<F>(&self.emb, &mut self.hid);
        relu(&mut self.hid);
        self.enc_gru.run::<F>(&self.hid);
        self.enc_out.run::<F>(&self.enc_gru.h, &mut self.emb);
        relu(&mut self.emb);
        let l: f32 = self.emb.iter().zip(&self.lsnr).map(|(a, b)| a * b).sum();
        let lsnr = sigmoid::<F>(l + self.lsnr_bias) * 50.0 - 15.0;

        // Gains per band
        self.dec_in.run::<F>(&self.emb, &mut self.hid);
        relu(&mut self.hid);
        let [g0, g1] = &mut self.dec_gru;
        g0.run::<F>(&self.hid);
        g1.run::<F>(&g0.h);
        self.dec_out.run::<F>(&g1.h, &mut self.emb2);
        relu(&mut self.emb2);
        self.skip3.run::<F>(&self.e3, &mut self.emb2);
        self.up3.run::<F>(&self.emb2, &mut self.tmp, &mut self.d8, 1);
        self.d8b.copy_from_slice(&self.d8);
        self.skip2.run::<F>(&self.e2, &mut self.d8b);
        self.up2.run_up::<F>(&self.d8b, &mut self.tmp, &mut self.d16);
        self.skip1.run::<F>(&self.e1, &mut self.d16);
        self.up1.run_up::<F>(&self.d16, &mut self.tmp, &mut self.d32);
        self.skip0.run::<F>(&self.e0, &mut self.d32);
        for (b, g) in self.gains.iter_mut().enumerate() {
            let mut s = self.gain_bias;
            for tap in 0..3 {
                if b + tap >= 1 && b + tap <= ERB {
                    let x = &self.d32[(b + tap - 1) * CH..(b + tap) * CH];
                    s += x.iter().zip(&self.gain_out[tap * CH..(tap + 1) * CH]).map(|(a, b)| a * b).sum::<f32>();
                }
            }
            *g = sigmoid::<F>(s);
        }

        // Deep filter coefficients
        self.coef_in.run::<F>(&self.emb, &mut self.hid);
        relu(&mut self.hid);
        let [g0, g1] = &mut self.coef_gru;
        g0.run::<F>(&self.hid);
        g1.run::<F>(&g0.h);
        self.coef_skip.run::<F>(&self.emb, &mut self.hid);
        for (a, b) in self.hid.iter_mut().zip(&g1.h) {
            *a += b;
        }
        self.coef_out.run::<F>(&self.hid, &mut self.coefs);
        let half = CH / 2;
        for (b, out) in self.tmp[..DF * 2 * ORDER].chunks_exact_mut(2 * ORDER).enumerate() {
            for (o, out) in out.iter_mut().enumerate() {
                let first = b * CH + if o < ORDER { 0 } else { half };
                let mut acc = [0.0f32; CH / 2];
                for (t, c) in self.c0.iter().enumerate() {
                    let w = &self.path_w[(t * 2 * ORDER + o) * half..(t * 2 * ORDER + o + 1) * half];
                    for ((a, &x), &w) in acc.iter_mut().zip(&c[first..first + half]).zip(w) {
                        *a = madd::<F>(x, w, *a);
                    }
                }
                *out = acc.iter().sum();
            }
        }
        self.path_mix.run::<F>(&self.tmp[..DF * 2 * ORDER], &mut self.path);
        for (c, &p) in self.coefs.iter_mut().zip(&self.path) {
            *c = tanh::<F>(*c) + p;
        }
        lsnr
    }
}

// ---------------------------------------------------------------------------
// Frames of sound in, frames of sound out

/// Cleans mono 48 kHz sound in frames of [`HOP`] samples. Building one unpacks the model
/// (2.5 MB of memory, a millisecond or so); after that it never allocates.
pub struct Denoiser {
    net: Net,
    bands: [usize; ERB],
    window: Vec<f32>,
    fft: Arc<dyn RealToComplex<f32>>,
    ifft: Arc<dyn ComplexToReal<f32>>,
    fft_scratch: Vec<Complex32>,
    ifft_scratch: Vec<Complex32>,
    time: Vec<f32>,
    last_in: Vec<f32>,
    overlap: Vec<f32>,
    /// Spectra of the last frames, oldest first.
    spectra: [Vec<Complex32>; ORDER],
    out: Vec<Complex32>,
    erb_norm: [f32; ERB],
    df_norm: [f32; DF],
    gate: Gate,
    keep: f32,
}

impl Denoiser {
    pub fn new() -> Result<Self, crate::Error> {
        Self::from_weights(&weights()?)
    }

    pub fn from_weights(data: &[u8]) -> Result<Self, crate::Error> {
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT);
        let ifft = planner.plan_fft_inverse(FFT);
        let half_pi = std::f64::consts::FRAC_PI_2;
        let window = (0..FFT)
            .map(|i| {
                let s = (half_pi * (i as f64 + 0.5) / HOP as f64).sin();
                (half_pi * s * s).sin() as f32
            })
            .collect();
        Ok(Self {
            net: Net::read(data)?,
            bands: erb_bands(),
            window,
            fft_scratch: fft.make_scratch_vec(),
            ifft_scratch: ifft.make_scratch_vec(),
            fft,
            ifft,
            time: vec![0.0; FFT],
            last_in: vec![0.0; HOP],
            overlap: vec![0.0; HOP],
            spectra: std::array::from_fn(|_| vec![Complex32::default(); FREQS]),
            out: vec![Complex32::default(); FREQS],
            erb_norm: std::array::from_fn(|i| -60.0 - 30.0 * i as f32 / (ERB - 1) as f32),
            df_norm: std::array::from_fn(|i| 0.001 - 0.0009 * i as f32 / (DF - 1) as f32),
            gate: Gate::default(),
            keep: 0.0,
        })
    }

    /// 0 = the original sound, 1 = as clean as it gets. In between, some of the original is
    /// kept: 12 dB below at 0.5, 24 dB below at 0.75.
    pub fn set_strength(&mut self, strength: f32) {
        let s = if strength.is_finite() { strength.clamp(0.0, 1.0) } else { 1.0 };
        self.keep = (1.0 - s) * (1.0 - s);
    }

    /// Clean one frame. `output` is `3 * HOP` samples behind `input`. Returns the
    /// signal-to-noise ratio the model estimates, in dB.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) -> f32 {
        debug_assert!(input.len() == HOP && output.len() == HOP);
        // Spectrum of the last two frames
        for i in 0..HOP {
            // One bad sample would stay in the network's memory for good.
            let x = if input[i].is_finite() { input[i].clamp(-4.0, 4.0) } else { 0.0 };
            self.time[i] = self.last_in[i] * self.window[i];
            self.time[HOP + i] = x * self.window[HOP + i];
            self.last_in[i] = x;
        }
        self.spectra.rotate_left(1);
        let spec = &mut self.spectra[ORDER - 1];
        // Cannot fail: the buffers have the right sizes.
        let _ = self.fft.process_with_scratch(&mut self.time, spec, &mut self.fft_scratch);
        for x in spec.iter_mut() {
            *x *= 1.0 / FFT as f32;
        }

        // Features
        self.net.feat_erb.rotate_left(1);
        let mut first = 0;
        for ((&n, norm), out) in self.bands.iter().zip(&mut self.erb_norm).zip(&mut self.net.feat_erb[2]) {
            let e = spec[first..first + n].iter().map(|c| c.norm_sqr()).sum::<f32>() / n as f32;
            first += n;
            let db = (e + 1e-10).log10() * 10.0;
            *norm = db * (1.0 - ALPHA) + *norm * ALPHA;
            *out = (db - *norm) / 40.0;
        }
        self.net.feat_df.rotate_left(1);
        let (re, im) = self.net.feat_df[2].split_at_mut(DF);
        for (((x, norm), re), im) in spec.iter().zip(&mut self.df_norm).zip(re).zip(im) {
            // The floor keeps long digital silence from ending in 0 / 0 (or in denormals).
            *norm = (x.norm_sqr().sqrt() * (1.0 - ALPHA) + *norm * ALPHA).max(1e-12);
            let k = 1.0 / norm.sqrt();
            (*re, *im) = (x.re * k, x.im * k);
        }

        let lsnr = self.net.run();

        // Band gains on the frame LOOKAHEAD ago, then the deep filter for the low bins.
        let noisy = &self.spectra[ORDER - 1 - LOOKAHEAD];
        let mut bin = 0;
        for (&n, &g) in self.bands.iter().zip(&self.net.gains) {
            for i in bin..bin + n {
                self.out[i] = noisy[i] * g;
            }
            bin += n;
        }
        for (b, c) in self.net.coefs.chunks_exact(2 * ORDER).enumerate() {
            self.out[b] = self.spectra.iter().zip(c.chunks_exact(2)).map(|(s, c)| s[b] * Complex32::new(c[0], c[1])).sum();
        }
        let gate = self.gate.next(lsnr) * (1.0 - self.keep);
        for (o, &x) in self.out.iter_mut().zip(noisy) {
            *o = *o * gate + x * self.keep;
        }

        // Back to samples
        self.out[0].im = 0.0;
        self.out[FREQS - 1].im = 0.0;
        let _ = self.ifft.process_with_scratch(&mut self.out, &mut self.time, &mut self.ifft_scratch);
        for i in 0..HOP {
            output[i] = self.time[i] * self.window[i] + self.overlap[i];
            self.overlap[i] = self.time[HOP + i] * self.window[HOP + i];
        }
        lsnr
    }
}

/// Clean a whole mono 48 kHz recording. The result has the same length and is not delayed.
pub fn clean(sound: &[f32], strength: f32) -> Result<Vec<f32>, crate::Error> {
    let mut d = Denoiser::new()?;
    d.set_strength(strength);
    let late = DELAY - HOP;
    let mut out = Vec::with_capacity(sound.len() + late + HOP);
    let (mut input, mut output) = ([0.0; HOP], [0.0; HOP]);
    let mut at = 0;
    while out.len() < sound.len() + late {
        let part = &sound[at.min(sound.len())..(at + HOP).min(sound.len())];
        input.fill(0.0);
        input[..part.len()].copy_from_slice(part);
        d.process(&input, &mut output);
        out.extend_from_slice(&output);
        at += HOP;
    }
    out.drain(..late);
    out.truncate(sound.len());
    Ok(out)
}

/// Bins in each of the coarse bands: equal steps on the ERB scale of hearing, at least 2 bins.
fn erb_bands() -> [usize; ERB] {
    const Q: f32 = 9.265;
    const MIN: f32 = 24.7;
    let top = Q * (crate::SAMPLE_RATE as f32 / 2.0 / (MIN * Q)).ln_1p();
    let mut bands = [0; ERB];
    let (mut last, mut over) = (0i32, 0i32);
    for (i, band) in bands.iter_mut().enumerate() {
        let hz = MIN * Q * (((i + 1) as f32 * top / ERB as f32 / Q).exp() - 1.0);
        let edge = (hz / (crate::SAMPLE_RATE as f32 / FFT as f32)).round() as i32;
        let n = edge - last - over;
        over = (2 - n).max(0);
        *band = n.max(2) as usize;
        last = edge;
    }
    let others: usize = bands[..ERB - 1].iter().sum();
    bands[ERB - 1] = FREQS - others;
    bands
}

/// Turns down what is left between words, once the model has heard no voice for a while. It
/// opens at once: the model looks 20 ms ahead, so the start of a word is not cut.
struct Gate {
    gain: f32,
    quiet_frames: u32,
}

impl Default for Gate {
    fn default() -> Self {
        Self { gain: 1.0, quiet_frames: 0 }
    }
}

impl Gate {
    /// Below this estimated signal-to-noise ratio (dB) there is no voice.
    const NO_VOICE: f32 = -10.0;
    const HOLD_FRAMES: u32 = 15;
    /// 20 dB down when closed.
    const FLOOR: f32 = 0.1;

    fn next(&mut self, lsnr: f32) -> f32 {
        if lsnr > Self::NO_VOICE {
            self.quiet_frames = 0;
            self.gain = 1.0;
        } else if self.quiet_frames < Self::HOLD_FRAMES {
            self.quiet_frames += 1;
        } else {
            self.gain = (self.gain * 0.75).max(Self::FLOOR);
        }
        self.gain
    }
}

// ---------------------------------------------------------------------------
// On the audio thread

/// Frames the model hears before it is let through (0.3 s): it needs a moment to learn the noise.
const WARM_UP: u32 = 30;
/// Length of the fade between the untouched and the cleaned mic (30 ms).
const FADE: f32 = 1.0 / 1440.0;
/// Frames of digital silence after which the model rests.
const REST_AFTER: u32 = 50;
/// Average share of the frame time above which this PC is too slow (unoptimised builds always
/// are), and frames measured first.
const MAX_LOAD: f32 = if cfg!(debug_assertions) { f32::INFINITY } else { 0.5 };
const LOAD_FRAMES: u32 = 100;

/// The noise reduction stage of the mic. Without a model (or switched off) it is a plain wire:
/// no delay, no CPU. Never allocates, locks or blocks: models come in through
/// [`install`](Self::install) and leave through [`take_unused`](Self::take_unused), to be built
/// and freed on another thread.
pub struct MicDenoiser {
    model: Option<Box<Denoiser>>,
    wanted: bool,
    too_slow: bool,
    /// Share of the cleaned mic in the output, 0 to 1.
    wet: f32,
    frames: u32,
    silent: u32,
    pos: usize,
    input: [f32; HOP],
    output: [f32; HOP],
    load: f32,
}

impl Default for MicDenoiser {
    fn default() -> Self {
        Self::new()
    }
}

impl MicDenoiser {
    pub fn new() -> Self {
        Self {
            model: None,
            wanted: false,
            too_slow: false,
            wet: 0.0,
            frames: 0,
            silent: 0,
            pos: 0,
            input: [0.0; HOP],
            output: [0.0; HOP],
            load: 0.0,
        }
    }

    /// Give it a new model. Returns the one it replaces (or this one, if it is not wanted).
    pub fn install(&mut self, model: Box<Denoiser>) -> Option<Box<Denoiser>> {
        if !self.wanted || self.model.is_some() {
            return Some(model);
        }
        self.wet = 0.0;
        self.frames = 0;
        self.silent = 0;
        self.pos = 0;
        self.output.fill(0.0);
        self.load = 0.0;
        self.too_slow = false;
        self.model.replace(model)
    }

    pub fn set(&mut self, enabled: bool, strength: f32) {
        self.wanted = enabled;
        if let Some(m) = &mut self.model {
            m.set_strength(strength);
        }
    }

    /// The model, once it is switched off (or too slow) and faded out.
    pub fn take_unused(&mut self) -> Option<Box<Denoiser>> {
        if self.wet == 0.0 && (!self.wanted || self.too_slow) { self.model.take() } else { None }
    }

    /// The PC cannot keep up: the mic passes through untouched.
    pub fn too_slow(&self) -> bool {
        self.too_slow
    }

    /// The cleaned mic is (at least partly) what comes out.
    pub fn active(&self) -> bool {
        self.wet > 0.0
    }

    /// Average time spent on a frame, as a share of the frame's length (= of one CPU core).
    pub fn load(&self) -> f32 {
        if self.model.is_some() { self.load } else { 0.0 }
    }

    /// Clean a block of any size in place.
    pub fn process(&mut self, block: &mut [f32]) {
        let Some(model) = &mut self.model else { return };
        for x in block {
            let clean = self.output[self.pos];
            self.input[self.pos] = *x;
            self.pos += 1;
            let ready = self.wanted && !self.too_slow && self.frames >= WARM_UP;
            self.wet = if ready { (self.wet + FADE).min(1.0) } else { (self.wet - FADE).max(0.0) };
            *x += (clean - *x) * self.wet;
            if self.pos < HOP {
                continue;
            }
            self.pos = 0;
            self.frames = self.frames.saturating_add(1);
            self.silent = if self.input.iter().all(|x| x.abs() < 1e-5) { self.silent.saturating_add(1) } else { 0 };
            if self.silent > REST_AFTER {
                self.output.fill(0.0);
                self.load *= 0.98;
                continue;
            }
            let start = Instant::now();
            model.process(&self.input, &mut self.output);
            let load = start.elapsed().as_secs_f32() * (crate::SAMPLE_RATE as f32 / HOP as f32);
            self.load += (load - self.load) * if self.frames < 20 { 0.2 } else { 0.02 };
            if self.frames > LOAD_FRAMES && self.load > MAX_LOAD {
                self.too_slow = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Repeatable white noise, about -20 dBFS.
    fn noise(n: usize) -> Vec<f32> {
        let mut s = 0x1234_5678_9abc_def1u64;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                ((s >> 40) as f32 / (1u64 << 23) as f32 - 1.0) * 0.17
            })
            .collect()
    }

    /// Something voice-like: a gliding harmonic tone with syllables.
    fn voice(n: usize) -> Vec<f32> {
        let mut phase = 0.0f32;
        (0..n)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                phase = (phase + (140.0 + 30.0 * (t * 5.0).sin()) / 48_000.0).fract();
                let s: f32 = (1..20).map(|h| (phase * h as f32 * std::f32::consts::TAU).sin() / h as f32).sum();
                s * 0.1 * (t * 4.0 * std::f32::consts::PI).sin().max(0.0)
            })
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32).sqrt()
    }

    fn run(m: &mut MicDenoiser, x: &[f32], block: usize) -> Vec<f32> {
        let mut out = x.to_vec();
        for b in out.chunks_mut(block) {
            m.process(b);
        }
        out
    }

    fn started() -> MicDenoiser {
        let mut m = MicDenoiser::new();
        m.set(true, 1.0);
        assert!(m.install(Box::new(Denoiser::new().unwrap())).is_none());
        m
    }

    #[test]
    fn bands_cover_every_bin() {
        let b = erb_bands();
        assert_eq!(b.iter().sum::<usize>(), FREQS);
        assert!(b.iter().all(|&n| n >= 2));
    }

    #[test]
    fn fast_functions_are_accurate() {
        for i in -2000..2000 {
            let x = i as f32 * 0.01;
            assert!((exp::<false>(x) / x.exp() - 1.0).abs() < 1e-5, "exp {x}");
            assert!((tanh::<false>(x) - x.tanh()).abs() < 1e-6, "tanh {x}");
            assert!((sigmoid::<false>(x) - 1.0 / (1.0 + (-x).exp())).abs() < 1e-6, "sigmoid {x}");
        }
    }

    #[test]
    fn a_damaged_model_is_refused() {
        let w = weights().unwrap();
        assert!(Denoiser::from_weights(&w[..w.len() - 1]).is_err());
        assert!(Denoiser::from_weights(&[&w[..], &[0]].concat()).is_err());
        assert!(Denoiser::from_weights(b"nonsense").is_err());
        assert!(Denoiser::from_weights(b"").is_err());
    }

    #[test]
    fn noise_goes_away() {
        let x = noise(48_000 * 3);
        let y = run(&mut started(), &x, 96);
        let (a, b) = (rms(&x[96_000..]), rms(&y[96_000..]));
        assert!(b < a * 0.03, "in {a} out {b}");
    }

    #[test]
    fn strength_zero_is_the_mic_delayed() {
        let x = voice(48_000);
        let mut d = Denoiser::new().unwrap();
        d.set_strength(0.0);
        let mut y = vec![0.0; x.len()];
        for (x, y) in x.chunks_exact(HOP).zip(y.chunks_exact_mut(HOP)) {
            d.process(x, y);
        }
        let late = DELAY - HOP;
        for i in late + HOP..x.len() {
            assert!((y[i] - x[i - late]).abs() < 1e-4, "sample {i}: {} and {}", y[i], x[i - late]);
        }
    }

    #[test]
    fn whole_recordings_keep_length_and_timing() {
        for n in [0, 1, 479, 480, 20_001] {
            let x = voice(n);
            let y = clean(&x, 0.0).unwrap();
            assert_eq!(y.len(), n);
            assert!(x.iter().zip(&y).all(|(a, b)| (a - b).abs() < 1e-4), "length {n}");
        }
    }

    #[test]
    fn delay_and_result_do_not_depend_on_the_block_size() {
        let x: Vec<f32> = voice(96_000).iter().zip(noise(96_000)).map(|(a, b)| a + b * 0.1).collect();
        let a = run(&mut started(), &x, 96);
        assert_eq!(a, run(&mut started(), &x, 1));
        assert_eq!(a, run(&mut started(), &x, 1111));
        let mut m = started();
        m.set(true, 0.0);
        let y = run(&mut m, &x, 96);
        for i in 48_000..x.len() {
            assert!((y[i] - x[i - DELAY]).abs() < 1e-4, "sample {i}");
        }
    }

    #[test]
    fn off_is_a_plain_wire() {
        let x = voice(9_600);
        let mut m = MicDenoiser::new();
        assert_eq!(run(&mut m, &x, 96), x);
        // Not wanted any more by the time it arrives: handed straight back.
        assert!(m.install(Box::new(Denoiser::new().unwrap())).is_some());
        assert_eq!(run(&mut m, &x, 96), x);
    }

    #[test]
    fn switching_does_not_click_and_gives_the_model_back() {
        // A slow tone: any jump between two samples would stand out.
        let x: Vec<f32> = (0..96_000).map(|i| (i as f32 * 0.01).sin() * 0.3).collect();
        let mut m = started();
        let mut y = run(&mut m, &x[..48_000], 96);
        assert!(m.active() && m.take_unused().is_none());
        m.set(false, 1.0);
        y.extend(run(&mut m, &x[48_000..], 96));
        let jump = y.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.01, "jump {jump}");
        assert!(!m.active());
        assert!(m.take_unused().is_some());
        assert_eq!(y[60_000..], x[60_000..], "untouched again once off");
    }

    #[test]
    fn bad_samples_do_not_stick() {
        let mut m = started();
        run(&mut m, &noise(48_000), 96);
        run(&mut m, &[f32::NAN, f32::INFINITY, 1e30, -1e30], 96);
        let y = run(&mut m, &noise(48_000), 96);
        assert!(y[4_800..].iter().all(|x| x.is_finite() && x.abs() < 1.0));
    }

    #[test]
    fn silence_stays_silent_and_voice_comes_back() {
        let mut m = started();
        let y = run(&mut m, &vec![0.0; 48_000 * 5], 96);
        assert!(y.iter().all(|x| x.abs() < 1e-3));
        let x = voice(96_000);
        let y = run(&mut m, &x, 96);
        assert!(y.iter().all(|x| x.is_finite()));
        assert!(rms(&y[48_000..]) > 0.3 * rms(&x[48_000..]), "{} {}", rms(&y[48_000..]), rms(&x[48_000..]));
    }

    #[test]
    fn plain_and_fast_code_agree() {
        let x: Vec<f32> = voice(48_000).iter().zip(noise(48_000)).map(|(a, b)| a + b * 0.2).collect();
        let (mut a, mut b) = (Denoiser::new().unwrap(), Denoiser::new().unwrap());
        let mut out = [0.0; HOP];
        for f in x.chunks_exact(HOP) {
            a.process(f, &mut out);
            for (to, from) in b.net.feat_erb.iter_mut().zip(&a.net.feat_erb) {
                to.copy_from_slice(from);
            }
            for (to, from) in b.net.feat_df.iter_mut().zip(&a.net.feat_df) {
                to.copy_from_slice(from);
            }
            b.net.frame::<false>();
            for (x, y) in a.net.gains.iter().zip(&b.net.gains) {
                assert!((x - y).abs() < 1e-3, "{x} {y}");
            }
        }
    }
}
