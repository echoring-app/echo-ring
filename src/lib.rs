//! Echo Ring: a lightweight soundboard for Windows gamers.
//!
//! The audio engine mixes the mic and the soundboard into a virtual mic
//! (VB-Cable) and sends the sounds to the headphones as well, in 48 kHz
//! float32 with a soft limiter at -1 dBFS.

pub mod autostart;
pub mod board;
pub mod config;
pub mod denoise;
pub mod emoji;
pub mod emoji_list;
pub mod engine;
pub mod fifo;
pub mod hotkey;
pub mod iconpack;
pub mod i18n;
mod i18n_fr;
pub mod input;
pub mod ipc;
pub mod library;
pub mod limiter;
pub mod log;
pub mod loudness;
pub mod mixer;
pub mod overlay;
pub mod ptt;
pub mod quicksearch;
pub mod publish;
pub mod share;
pub mod untrusted;
pub mod shareclient;
pub mod replay;
pub mod search_overlay;
pub mod signature;
pub mod sound;
pub mod soundfx;
pub mod stats;
pub mod toast;
pub mod unzip;
pub mod update;
pub mod voice;
pub mod voicefx;
pub mod wav;
pub mod wheel;
pub mod winaudio;

/// Internal sample rate of the whole pipeline.
pub const SAMPLE_RATE: u32 = 48_000;

/// Frames per internal mixing block (2 ms at 48 kHz; divides the 10 ms WASAPI period evenly).
pub const BLOCK_FRAMES: usize = 96;

pub type Error = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Path to a file shipped in the `assets` folder next to the executable (the icon pack and the
/// noise-reduction model). During development (cargo run, the examples, the tests) the program
/// runs from the crate root, so a plain relative path is the fallback. No absolute build path is
/// baked in, so the Windows user name never ends up in the exe.
pub fn asset_path(name: &str) -> std::path::PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("assets").join(name);
            if p.exists() {
                return p;
            }
        }
    }
    std::path::PathBuf::from("assets").join(name)
}

/// Convert a linear amplitude to dBFS (floored at -120).
pub fn to_dbfs(x: f32) -> f32 {
    if x <= 1e-6 { -120.0 } else { 20.0 * x.log10() }
}

/// The Echo Ring mark (two rings around a dot, like a sound echo) as RGBA pixels,
/// antialiased, in one colour. Used for the tray icon and the window icon.
pub fn logo_rgba(size: u32, rgb: [u8; 3]) -> Vec<u8> {
    let n = size as usize;
    let k = size as f32 / 32.0;
    let c = (size as f32 - 1.0) / 2.0;
    // (inner radius, outer radius, opacity) at 32 px.
    let bands = [(12.2f32, 15.4f32, 1.0f32), (6.6, 9.2, 0.8), (0.0, 3.6, 1.0)];
    let mut px = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let r = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt() / k;
            let mut a = 0.0f32;
            for (r0, r1, o) in bands {
                // Coverage with a one-pixel soft edge.
                let cov = ((r1 - r) * k + 0.5).clamp(0.0, 1.0) * if r0 > 0.0 { ((r - r0) * k + 0.5).clamp(0.0, 1.0) } else { 1.0 };
                a = a.max(cov * o);
            }
            let i = (y * n + x) * 4;
            px[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], (a * 255.0).round() as u8]);
        }
    }
    px
}
