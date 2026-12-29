//! A contact sheet of built-in icons (to look at the pack): BMP of `cols` x `rows` icons.
//!   cargo run --release --example icon_sheet -- out.bmp [category]
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let all = echo_ring::iconpack::all();
    let ids: Vec<&str> = match a.get(1) {
        Some(c) => echo_ring::iconpack::in_category(c),
        None => {
            // A mix: every 20th OpenMoji and every 6th game icon.
            let om = all.iter().filter(|i| i.id.starts_with("om:")).step_by(20);
            let gi = all.iter().filter(|i| i.id.starts_with("gi:")).step_by(6);
            om.chain(gi).map(|i| i.id).collect()
        }
    };
    let (cell, cols) = (52u32, 16u32);
    let rows = (ids.len() as u32).div_ceil(cols).min(12);
    let (w, h) = (cols * cell, rows * cell);
    let t = std::time::Instant::now();
    let n = ids.iter().take(300).filter(|id| echo_ring::emoji::render(id, 64).is_some()).count();
    println!("{} icons, {:.2} ms each", ids.len(), t.elapsed().as_secs_f32() * 1000.0 / n.max(1) as f32);
    let mut px = vec![[30u8, 33, 40]; (w * h) as usize];
    for (k, id) in ids.iter().take((cols * rows) as usize).enumerate() {
        let Some(img) = echo_ring::emoji::render(id, 44) else { continue };
        let (ox, oy) = ((k as u32 % cols) * cell + 4, (k as u32 / cols) * cell + 4);
        for y in 0..img.size {
            for x in 0..img.size {
                let i = ((y * img.size + x) * 4) as usize;
                let a = img.rgba[i + 3] as u32;
                let d = &mut px[((oy + y) * w + ox + x) as usize];
                for c in 0..3 {
                    d[c] = (img.rgba[i + c] as u32 + d[c] as u32 * (255 - a) / 255).min(255) as u8;
                }
            }
        }
    }
    let mut b = Vec::new();
    b.extend_from_slice(b"BM");
    for v in [54 + w * h * 4, 0, 54, 40, w, h] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    b.extend_from_slice(&[0u8; 24]);
    for y in (0..h).rev() {
        for x in 0..w {
            let p = px[(y * w + x) as usize];
            b.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
    }
    std::fs::write(&a[0], b).unwrap();
}
