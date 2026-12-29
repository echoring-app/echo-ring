//! Answers the settings window like the tray app does, without opening any sound device: to try
//! the window's live voice menu. Set ECHO_RING_INSTANCE to the same name for both.
//!   ECHO_RING_INSTANCE=x cargo run --example fake_tray -- SECONDS
use std::time::{Duration, Instant};

use echo_ring::{ipc, voicefx::LiveVoice};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW};

fn main() {
    assert!(!std::env::var("ECHO_RING_INSTANCE").unwrap_or_default().is_empty(), "set ECHO_RING_INSTANCE");
    let secs = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(20);
    let (tx, rx) = crossbeam_channel::unbounded::<String>();
    ipc::listen(tx).unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        let mut m = MSG::default();
        while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe { DispatchMessageW(&m) };
        }
        for id in rx.try_iter() {
            println!("{id}");
            if let Some(v) = LiveVoice::from_slot(&id) {
                ipc::publish_voice(v);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
