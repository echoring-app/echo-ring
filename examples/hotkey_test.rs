//! End-to-end hotkey check: presses a hotkey with SendInput (seen by Echo Ring's
//! low-level hook like a real key press) and measures how long until the sound
//! shows up on "CABLE Output".
//!   cargo run --release --example hotkey_test -- Ctrl+Alt+T
use std::time::{Duration, Instant};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

fn key(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 } },
    }
}

fn main() {
    let combo = std::env::args().nth(1).unwrap_or("Ctrl+Alt+T".into());
    let hk = echo_ring::hotkey::Hotkey::parse(&combo).unwrap();
    let echo_ring::hotkey::Trigger::Key(vk) = hk.trigger else { panic!("keyboard hotkeys only") };
    let mut mods = vec![];
    if hk.mods & echo_ring::hotkey::MOD_CTRL != 0 { mods.push(0xA2u16) }
    if hk.mods & echo_ring::hotkey::MOD_ALT != 0 { mods.push(0xA4) }
    if hk.mods & echo_ring::hotkey::MOD_SHIFT != 0 { mods.push(0xA0) }

    let host = cpal::default_host();
    let dev = host.input_devices().unwrap().find(|d| d.description().unwrap().name().starts_with("CABLE Output")).unwrap();
    let cfg = dev.default_input_config().unwrap();
    let (tx, rx) = crossbeam_channel::unbounded::<(Instant, f32)>();
    let s = dev.build_input_stream::<f32, _, _>(cfg.config(), move |d: &[f32], _| {
        let _ = tx.send((Instant::now(), d.iter().fold(0.0f32, |m, x| m.max(x.abs()))));
    }, |_| {}, None).unwrap();
    s.play().unwrap();
    std::thread::sleep(Duration::from_millis(700));
    let base = rx.try_iter().map(|x| x.1).fold(0.0f32, f32::max);

    let mut seq: Vec<INPUT> = mods.iter().map(|&m| key(m, false)).collect();
    seq.push(key(vk, false));
    seq.push(key(vk, true));
    seq.extend(mods.iter().rev().map(|&m| key(m, true)));
    let t0 = Instant::now();
    unsafe { SendInput(&seq, std::mem::size_of::<INPUT>() as i32) };
    let mut onset = None;
    let mut peak = 0.0f32;
    while t0.elapsed() < Duration::from_millis(1500) {
        if let Ok((t, p)) = rx.recv_timeout(Duration::from_millis(50)) {
            peak = peak.max(p);
            if onset.is_none() && p > (base * 2.0).max(0.02) { onset = Some(t.duration_since(t0)); }
        }
    }
    println!("{combo}: background peak {:.3}, after hotkey peak {:.3}, sound reached the cable after {:?}", base, peak, onset);
    std::process::exit(if onset.is_some() { 0 } else { 1 });
}
