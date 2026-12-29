//! The Echo Ring logo as image files.
//!   cargo run --release --example logo -- out.bmp 32     one size, on a dark background (to look at)
//!   cargo run --release --example logo -- assets/echo-ring.ico   the app icon (16 to 256 px)
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let out = &a[0];
    if out.ends_with(".ico") {
        std::fs::write(out, ico(&[16, 20, 24, 32, 40, 48, 64, 128, 256])).unwrap();
        return;
    }
    let n: u32 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(32);
    let px = echo_ring::logo_rgba(n, [79, 163, 255]);
    let mut b = Vec::new();
    b.extend_from_slice(b"BM");
    for v in [54 + n * n * 4, 0, 54, 40, n, n] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    b.extend_from_slice(&[0u8; 24]);
    for y in (0..n).rev() {
        for x in 0..n {
            let i = ((y * n + x) * 4) as usize;
            let al = px[i + 3] as u32;
            let mix = |c: u8, bg: u32| ((c as u32 * al + bg * (255 - al)) / 255) as u8;
            b.extend_from_slice(&[mix(px[i + 2], 30), mix(px[i + 1], 30), mix(px[i], 30), 255]);
        }
    }
    std::fs::write(out, b).unwrap();
}

/// A .ico with one 32-bit image per size (BMP entries, alpha in the pixels).
fn ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&n| dib(n)).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&n, img) in sizes.iter().zip(&images) {
        let d = if n >= 256 { 0 } else { n as u8 };
        out.extend_from_slice(&[d, d, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&(img.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for img in images {
        out.extend_from_slice(&img);
    }
    out
}

fn dib(n: u32) -> Vec<u8> {
    let px = echo_ring::logo_rgba(n, [79, 163, 255]);
    let mut b = Vec::new();
    for v in [40u32, n, n * 2] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    b.extend_from_slice(&[0u8; 24]);
    for y in (0..n).rev() {
        for x in 0..n {
            let i = ((y * n + x) * 4) as usize;
            b.extend_from_slice(&[px[i + 2], px[i + 1], px[i], px[i + 3]]);
        }
    }
    // AND mask: all zero (the alpha channel does the work), rows padded to 4 bytes.
    let row = n.div_ceil(32) * 4;
    b.extend(std::iter::repeat_n(0u8, (row * n) as usize));
    b
}
