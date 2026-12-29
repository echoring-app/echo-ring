//! Builds `assets/denoise.bin` from the official DeepFilterNet3 model.
//!
//!   cargo run --release --example denoise_pack -- FOLDER assets/denoise.bin
//!
//! FOLDER holds `enc.onnx`, `erb_dec.onnx` and `df_dec.onnx`, unpacked from
//! `models/DeepFilterNet3_onnx.tar.gz` of <https://github.com/Rikorose/DeepFilterNet>
//! (MIT or Apache-2.0). Big tensors are stored in 8 bits, small ones as they are.

use std::collections::HashMap;

use echo_ring::denoise::{MAGIC, QUANT_BLOCK};

/// Fields of a protobuf message: (number, varint value or 0, bytes or empty).
fn fields(mut b: &[u8]) -> Vec<(u64, u64, &[u8])> {
    fn varint(b: &mut &[u8]) -> u64 {
        let (mut v, mut shift) = (0u64, 0);
        loop {
            let x = b[0];
            *b = &b[1..];
            v |= ((x & 127) as u64) << shift;
            shift += 7;
            if x < 128 {
                return v;
            }
        }
    }
    let mut out = Vec::new();
    while !b.is_empty() {
        let tag = varint(&mut b);
        let (value, n) = match tag & 7 {
            0 => (varint(&mut b), 0),
            1 => (0, 8),
            2 => (0, varint(&mut b) as usize),
            5 => (0, 4),
            t => panic!("wire type {t}"),
        };
        let (data, rest) = b.split_at(n);
        b = rest;
        out.push((tag >> 3, value, data));
    }
    out
}

/// Every float tensor of an ONNX file, by name (constants by the name of their output).
fn tensors(path: &str) -> HashMap<String, Vec<f32>> {
    let file = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let floats = |t: &[u8]| -> Vec<f32> {
        let raw = fields(t).iter().filter(|f| f.0 == 9 || f.0 == 4).flat_map(|f| f.2.to_vec()).collect::<Vec<u8>>();
        raw.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()
    };
    let mut out = HashMap::new();
    let model = fields(&file);
    let graph = model.iter().find(|f| f.0 == 7).expect("no graph").2;
    for (id, _, data) in fields(graph).into_iter().filter(|f| f.0 == 1 || f.0 == 5) {
        let f = fields(data);
        if id == 5 {
            let name = f.iter().find(|f| f.0 == 8).map(|f| text(f.2)).unwrap_or_default();
            out.insert(name, floats(data));
        } else {
            let name = f.iter().find(|f| f.0 == 2).map(|f| text(f.2)).unwrap_or_default();
            for a in f.iter().filter(|f| f.0 == 5) {
                if let Some(t) = fields(a.2).iter().find(|f| f.0 == 5) {
                    out.insert(name.clone(), floats(t.2));
                }
            }
        }
    }
    out
}

/// How a tensor is stored.
#[derive(Clone, Copy)]
enum Kind {
    /// As it is, in full precision.
    Plain,
    /// `[output][N]`, turned over to `[N][output]`, in full precision (the N of small filters).
    Turned(usize),
    /// `[output][input]`, turned over to `[input][output]`, in 8 bits.
    Matrix(usize),
    /// `[group][input][output]`, in 8 bits.
    Grouped(usize),
}
use Kind::*;

type List = &'static [(&'static str, Kind)];

/// In the order `Net::read` in `src/denoise.rs` reads them.
const ENC: List = &[
    ("onnx::Conv_282", Turned(9)),
    ("onnx::Conv_283", Plain),
    ("erb_conv1.0.weight", Turned(3)),
    ("onnx::Conv_285", Matrix(64)),
    ("onnx::Conv_286", Plain),
    ("erb_conv2.0.weight", Turned(3)),
    ("onnx::Conv_288", Matrix(64)),
    ("onnx::Conv_289", Plain),
    ("erb_conv3.0.weight", Turned(3)),
    ("onnx::Conv_291", Matrix(64)),
    ("onnx::Conv_292", Plain),
    ("df_conv0.1.weight", Turned(9)),
    ("onnx::Conv_294", Matrix(64)),
    ("onnx::Conv_295", Plain),
    ("df_conv1.0.weight", Turned(3)),
    ("onnx::Conv_297", Matrix(64)),
    ("onnx::Conv_298", Plain),
    ("df_fc_emb.0.weight", Grouped(16)),
    ("emb_gru.linear_in.0.weight", Grouped(16)),
    ("/emb_gru/Constant_3_output_0", Matrix(256)),
    ("/emb_gru/Constant_4_output_0", Matrix(256)),
    ("/emb_gru/Constant_5_output_0", Plain),
    ("emb_gru.linear_out.0.weight", Grouped(32)),
    ("onnx::MatMul_337", Plain),
    ("lsnr_fc.0.bias", Plain),
];
const ERB_DEC: List = &[
    ("emb_gru.linear_in.0.weight", Grouped(16)),
    ("/emb_gru/Constant_3_output_0", Matrix(256)),
    ("/emb_gru/Constant_4_output_0", Matrix(256)),
    ("/emb_gru/Constant_5_output_0", Plain),
    ("/emb_gru/Constant_9_output_0", Matrix(256)),
    ("/emb_gru/Constant_10_output_0", Matrix(256)),
    ("/emb_gru/Constant_11_output_0", Plain),
    ("emb_gru.linear_out.0.weight", Grouped(32)),
    ("onnx::Conv_288", Plain),
    ("onnx::Conv_289", Plain),
    ("convt3.0.weight", Turned(3)),
    ("onnx::Conv_291", Matrix(64)),
    ("onnx::Conv_292", Plain),
    ("onnx::Conv_294", Plain),
    ("onnx::Conv_295", Plain),
    ("convt2.0.weight", Turned(3)),
    ("onnx::Conv_297", Matrix(64)),
    ("onnx::Conv_298", Plain),
    ("onnx::Conv_300", Plain),
    ("onnx::Conv_301", Plain),
    ("convt1.0.weight", Turned(3)),
    ("onnx::Conv_303", Matrix(64)),
    ("onnx::Conv_304", Plain),
    ("onnx::Conv_306", Plain),
    ("onnx::Conv_307", Plain),
    ("onnx::Conv_309", Turned(3)),
    ("onnx::Conv_310", Plain),
];
const DF_DEC: List = &[
    ("df_gru.linear_in.0.weight", Grouped(32)),
    ("onnx::GRU_291", Matrix(256)),
    ("onnx::GRU_292", Matrix(256)),
    ("onnx::GRU_293", Plain),
    ("onnx::GRU_311", Matrix(256)),
    ("onnx::GRU_312", Matrix(256)),
    ("onnx::GRU_313", Plain),
    ("df_skip.weight", Grouped(16)),
    ("df_out.0.weight", Grouped(60)),
    ("df_convp.1.weight", Turned(5)),
    ("onnx::Conv_268", Matrix(10)),
    ("onnx::Conv_269", Plain),
];

fn turned(t: &[f32], cols: usize) -> Vec<f32> {
    (0..cols).flat_map(|c| t[c..].iter().step_by(cols).copied()).collect()
}

fn put_floats(bin: &mut Vec<u8>, t: &[f32]) {
    bin.extend((t.len() as u32).to_le_bytes());
    bin.extend(t.iter().flat_map(|x| x.to_le_bytes()));
}

/// 8-bit values with one scale per run of at most `QUANT_BLOCK` outputs.
fn put_matrix(bin: &mut Vec<u8>, t: &[f32], outputs: usize) {
    let runs = || t.chunks(outputs).flat_map(|c| c.chunks(QUANT_BLOCK));
    let scale = |b: &[f32]| (b.iter().fold(0.0f32, |m, x| m.max(x.abs())) / 127.0).max(f32::MIN_POSITIVE);
    put_floats(bin, &runs().map(scale).collect::<Vec<_>>());
    for b in runs() {
        let s = scale(b);
        bin.extend(b.iter().map(|x| (x / s).round().clamp(-127.0, 127.0) as i8 as u8));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, out] = &args[..] else { panic!("usage: denoise_pack FOLDER OUT.bin") };
    let mut bin = MAGIC.to_vec();
    for (file, list) in [("enc", ENC), ("erb_dec", ERB_DEC), ("df_dec", DF_DEC)] {
        let all = tensors(&format!("{dir}/{file}.onnx"));
        for &(name, kind) in list {
            let t = all.get(name).unwrap_or_else(|| panic!("{file}: no tensor {name}"));
            match kind {
                Plain => put_floats(&mut bin, t),
                Turned(cols) => put_floats(&mut bin, &turned(t, cols)),
                Matrix(cols) => put_matrix(&mut bin, &turned(t, cols), t.len() / cols),
                Grouped(outputs) => put_matrix(&mut bin, t, outputs),
            }
        }
    }
    std::fs::write(out, &bin).unwrap();
    println!("{out}: {} bytes", bin.len());
}
