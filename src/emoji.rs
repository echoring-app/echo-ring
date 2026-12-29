//! Colour icons: emoji drawn with Windows' own colour emoji font (Segoe UI Emoji)
//! through Direct2D / DirectWrite, which (unlike GDI) keeps their colours.
//! Nothing is bundled: every Windows 10/11 PC has the font.

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::sync::Arc;

use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1CreateFactory,
    ID2D1Factory,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWriteCreateFactory,
    IDWriteFactory,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapCacheOnLoad, WICBitmapDitherTypeNone,
    WICBitmapInterpolationModeHighQualityCubic, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::core::w;

/// A square icon, premultiplied RGBA.
#[derive(Debug)]
pub struct IconImage {
    pub size: u32,
    pub rgba: Vec<u8>,
}

struct Factories {
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    wic: IWICImagingFactory,
}

thread_local! {
    /// Never released: Windows frees them with the process. The main thread's would otherwise be released
    /// while the process is ending, when Direct2D has already shut down, and that crashes.
    static FACTORIES: RefCell<Option<ManuallyDrop<Factories>>> = const { RefCell::new(None) };
    static CACHE: RefCell<HashMap<(String, u32), Option<Arc<IconImage>>>> = RefCell::new(HashMap::new());
}

fn factories() -> Option<Factories> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        Some(Factories {
            d2d: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?,
            dw: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?,
            wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?,
        })
    }
}

/// Draw `text` (usually one emoji; short text works too, in white) in colour into a
/// `size`×`size` image. Cached per thread.
pub fn render(text: &str, size: u32) -> Option<Arc<IconImage>> {
    let key = (text.to_string(), size);
    if let Some(hit) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return hit;
    }
    let img = FACTORIES.with(|f| {
        let mut f = f.borrow_mut();
        if f.is_none() {
            *f = factories().map(ManuallyDrop::new);
        }
        f.as_deref().and_then(|f| match text.strip_prefix("act:").map_or_else(|| crate::iconpack::get(text), |_| None) {
            None if text.starts_with("act:") => draw_action(f, &text[4..], size),
            Some(icon) => match icon.tile {
                Some(colour) => draw_tile(f, icon.png, colour, size),
                None => decode_png(f, icon.png, size),
            },
            None => draw(f, text, size, 0.42),
        })
    });
    let img = img.map(Arc::new);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 600 {
            c.clear();
        }
        c.insert(key, img.clone());
    });
    img
}

/// A built-in icon (PNG) scaled to `size` with Windows' image component.
fn decode_png(f: &Factories, png: &[u8], size: u32) -> Option<IconImage> {
    let size = size.clamp(8, 512);
    unsafe {
        let stream = f.wic.CreateStream().ok()?;
        stream.InitializeFromMemory(png).ok()?;
        let decoder = f.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let scaler = f.wic.CreateBitmapScaler().ok()?;
        scaler.Initialize(&frame, size, size, WICBitmapInterpolationModeHighQualityCubic).ok()?;
        let conv = f.wic.CreateFormatConverter().ok()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        let mut buf = vec![0u8; (size * size * 4) as usize];
        conv.CopyPixels(std::ptr::null(), size * 4, &mut buf).ok()?;
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        Some(IconImage { size, rgba: buf })
    }
}

/// Light, mid, dark and deep colour of each tile.
const TILES: [[u32; 4]; 9] = [
    [0xffe9a3, 0xf2a71b, 0x8a5a12, 0x33200a],
    [0xffc9bd, 0xff5340, 0x8a2320, 0x330c10],
    [0xd2fbff, 0x38c6e8, 0x155f7d, 0x07222f],
    [0xdcffc4, 0x5fcf52, 0x256b35, 0x0b2615],
    [0xf0d9ff, 0xb277ff, 0x53309a, 0x1d1040],
    [0xffe0b8, 0xff8a2b, 0x92440f, 0x351706],
    [0xffffff, 0xa9bccd, 0x48596b, 0x18212b],
    [0xffe0f1, 0xff6db5, 0x8f2a66, 0x330d26],
    [0xdfe6ff, 0x7d97ff, 0x34459c, 0x121a45],
];

/// A game icon: its shape, light at the top, on a dark rounded tile with a thin edge. The recipe is in
/// `tools/icon-pack/README.md`, in units of a 512 px tile.
fn draw_tile(f: &Factories, mask: &[u8], colour: u8, size: u32) -> Option<IconImage> {
    let size = size.clamp(8, 512);
    let [light, mid, dark, deep] = TILES.get(colour as usize)?.map(|c| [(c >> 16) as f32, (c >> 8 & 255) as f32, (c & 255) as f32]);
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| -> [f32; 3] { std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0)) };
    let glyph = ((size as f32 * 0.762).round() as u32).max(8);
    let shape = decode_png(f, mask, glyph)?;
    let left = (size - glyph) / 2;
    let unit = 512.0 / size as f32;
    // Distance to a rounded square around the middle (negative inside), in units.
    let edge = |x: f32, y: f32, half: f32, radius: f32| {
        let (qx, qy) = ((x - 256.0).abs() - half + radius, (y - 256.0).abs() - half + radius);
        qx.max(qy).min(0.0) + qx.max(0.0).hypot(qy.max(0.0)) - radius
    };
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let (x, y) = ((px as f32 + 0.5) * unit, (py as f32 + 0.5) * unit);
            let cover = (0.5 - edge(x, y, 248.0, 120.0) / unit).clamp(0.0, 1.0);
            let mut c = mix(dark, deep, (x - 256.0).hypot(y - 8.0 - 0.15 * 496.0) / (1.05 * 496.0));
            let line = (0.5 - (edge(x, y, 242.0, 114.0).abs() - 6.0) / unit).clamp(0.0, 1.0);
            c = mix(c, mid, 0.45 * line);
            if (left..left + glyph).contains(&px) && (left..left + glyph).contains(&py) {
                let at = ((py - left) * glyph + px - left) as usize * 4;
                c = mix(c, mix(light, mid, (py - left) as f32 / glyph as f32), shape.rgba[at] as f32 / 255.0);
            }
            rgba.extend(c.map(|v| (v * cover).round() as u8));
            rgba.push((cover * 255.0).round() as u8);
        }
    }
    Some(IconImage { size, rgba })
}

/// The icons of Echo Ring's own actions: "stop", "last", "save:5:30" (5 seconds, the longest replay
/// has 30) and "long:30:30". A coloured ring on a dark disc, so they show on every background.
fn draw_action(f: &Factories, what: &str, size: u32) -> Option<IconImage> {
    let size = size.clamp(8, 512);
    let mut parts = what.split(':');
    let colour: [f32; 3] = match parts.next()? {
        "stop" => [255.0, 90.0, 95.0],
        "last" => [90.0, 168.0, 255.0],
        "save" => [69.0, 208.0, 138.0],
        "long" => [255.0, 182.0, 56.0],
        _ => return None,
    };
    let secs: Option<u32> = parts.next().and_then(|n| n.parse().ok());
    let of: u32 = parts.next().and_then(|n| n.parse().ok()).unwrap_or(1).max(1);
    let full = secs.map_or(1.0, |s| (s as f32 / of as f32).clamp(0.0, 1.0));
    let number = match secs {
        // Three digits only fit when they are smaller.
        Some(s) => Some(draw(f, &s.to_string(), size, if s > 99 { 0.32 } else { 0.42 })?),
        None => None,
    };
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| -> [f32; 3] { std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0)) };
    // In units of a 64 px icon; `cover` turns a distance to an edge into how much of the pixel is inside.
    let unit = 64.0 / size as f32;
    let cover = |d: f32| (0.5 - d / unit).clamp(0.0, 1.0);
    let end = (full * std::f32::consts::TAU).sin_cos();
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let (x, y) = ((px as f32 + 0.5) * unit - 32.0, (py as f32 + 0.5) * unit - 32.0);
            let r = x.hypot(y);
            let mut c = mix([27.0, 31.0, 43.0], [69.0, 76.0, 96.0], cover((r - 26.0).abs() - 3.0));
            // The filled part starts at the top, clockwise, with round ends.
            let angle = x.atan2(-y).rem_euclid(std::f32::consts::TAU);
            let arc = if full >= 1.0 || angle <= full * std::f32::consts::TAU { (r - 26.0).abs() } else { x.hypot(y + 26.0).min((x - 26.0 * end.0).hypot(y + 26.0 * end.1)) };
            c = mix(c, colour, cover(arc - 3.0));
            match (&number, what) {
                (Some(n), _) => c = mix(c, [255.0; 3], n.rgba[(py * size + px) as usize * 4 + 3] as f32 / 255.0),
                (None, "stop") => {
                    let (qx, qy) = (x.abs() - 6.0, y.abs() - 6.0);
                    c = mix(c, colour, cover(qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - 4.0));
                }
                // A play triangle: left edge and two slopes, with round corners.
                (None, _) => {
                    let slope = (x + 5.0) * 0.5547 + y.abs() * 0.8321 - 9.98;
                    c = mix(c, colour, cover(slope.max(-5.0 - x) - 1.5));
                }
            }
            let a = cover(r - 29.0);
            rgba.extend(c.map(|v| (v * a).round() as u8));
            rgba.push((a * 255.0).round() as u8);
        }
    }
    Some(IconImage { size, rgba })
}

/// `text_size`: height of plain text, as a part of the icon.
fn draw(f: &Factories, text: &str, size: u32, text_size: f32) -> Option<IconImage> {
    let size = size.clamp(8, 512);
    unsafe {
        let bmp = f.wic.CreateBitmap(size, size, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).ok()?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let rt = f.d2d.CreateWicBitmapRenderTarget(&bmp, &props).ok()?;
        // Emoji fill most of the square; plain text is smaller so a few letters fit.
        let is_text = text.chars().all(|c| c.is_ascii());
        let font_px = if is_text { size as f32 * text_size } else { size as f32 * 0.74 };
        let format = f
            .dw
            .CreateTextFormat(w!("Segoe UI Emoji"), None, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, font_px, w!("en-us"))
            .ok()?;
        let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let brush = rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None).ok()?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        let rect = D2D_RECT_F { left: 0.0, top: 0.0, right: size as f32, bottom: size as f32 };
        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
        rt.DrawText(&wide, &format, &rect, &brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL);
        rt.EndDraw(None, None).ok()?;
        let mut buf = vec![0u8; (size * size * 4) as usize];
        bmp.CopyPixels(std::ptr::null(), size * 4, &mut buf).ok()?;
        // BGRA -> RGBA (both premultiplied).
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        if buf.chunks_exact(4).all(|p| p[3] == 0) {
            return None; // nothing drawn (unknown glyph)
        }
        Some(IconImage { size, rgba: buf })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_icons() {
        // How much of the ring's middle has the action's colour.
        let ring = |id: &str| {
            let img = render(id, 64).expect(id);
            let hits = (0..360).filter(|a| {
                let (s, c) = (*a as f32).to_radians().sin_cos();
                let at = ((32.0 - 26.0 * c) as usize * 64 + (32.0 + 26.0 * s) as usize) * 4;
                img.rgba[at + 1] > 150
            });
            hits.count() as f32 / 360.0
        };
        assert!((ring("act:save:5:30") - 5.0 / 30.0).abs() < 0.06, "{}", ring("act:save:5:30"));
        assert!((ring("act:save:15:30") - 0.5).abs() < 0.06);
        assert!(ring("act:long:30:30") > 0.99 && ring("act:last") > 0.99);
        assert_ne!(render("act:save:5:30", 64).unwrap().rgba, render("act:save:6:30", 64).unwrap().rgba);
        assert!(render("act:stop", 20).is_some() && render("act:save:120:120", 41).is_some());
        assert!(render("act:nothing", 64).is_none());
    }

    #[test]
    fn emoji_render_in_colour() {
        let fire = render("\u{1F525}", 64).expect("fire emoji");
        assert_eq!(fire.rgba.len(), 64 * 64 * 4);
        // A colour emoji has pixels where red and blue differ a lot (white text would not).
        let coloured = fire.rgba.chunks_exact(4).filter(|p| p[3] > 200 && (p[0] as i32 - p[2] as i32).abs() > 80).count();
        assert!(coloured > 100, "only {coloured} coloured pixels");
        // Plain text renders too (white).
        let gg = render("GG", 64).expect("text");
        assert!(gg.rgba.chunks_exact(4).any(|p| p[3] > 200));
        // Cached.
        assert!(Arc::ptr_eq(&fire, &render("\u{1F525}", 64).unwrap()));
    }
}
