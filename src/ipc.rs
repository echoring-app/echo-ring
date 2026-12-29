//! The settings window asks the tray app to play a sound "for real" (into the
//! virtual mic and the headphones, like a hotkey). The tray app owns a hidden
//! message-only window; the settings window sends it the sound id with WM_COPYDATA.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::voicefx::LiveVoice;
use crossbeam_channel::Sender;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowExW, GetMessageW, HWND_MESSAGE, MSG, RegisterClassExW, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_COPYDATA, WNDCLASSEXW,
};
use windows::core::{HSTRING, PCWSTR};

/// "Play this sound id" (or do one of the actions below).
const PLAY: usize = 1;
/// "Is the mic muted?"
const ASK_MUTED: usize = 2;
/// "Which live voice is on?"
const ASK_VOICE: usize = 3;

/// Sent in place of a sound id: switch the mic on or off ("@stop" stops every sound).
pub const MIC_ON: &str = "@mic-on";
pub const MIC_OFF: &str = "@mic-off";

static MUTED: AtomicBool = AtomicBool::new(false);
static VOICE: AtomicU8 = AtomicU8::new(0);

static TX: OnceLock<Sender<String>> = OnceLock::new();

/// Who receives: the tray app, or the settings window (share links opened in the browser).
const TRAY: &str = "EchoRingIpc";
const WINDOW: &str = "EchoRingLinks";

fn class_name(who: &str) -> HSTRING {
    // A test copy (ECHO_RING_INSTANCE) talks to its own tray app only.
    HSTRING::from(format!("{who}{}", std::env::var("ECHO_RING_INSTANCE").unwrap_or_default()))
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_COPYDATA {
            let cds = &*(lparam.0 as *const COPYDATASTRUCT);
            if cds.dwData == ASK_MUTED {
                return LRESULT(if MUTED.load(Ordering::Relaxed) { 2 } else { 1 });
            }
            if cds.dwData == ASK_VOICE {
                return LRESULT(VOICE.load(Ordering::Relaxed) as isize + 1);
            }
            if cds.dwData == PLAY && !cds.lpData.is_null() && cds.cbData < 4096 {
                let bytes = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                if let (Ok(id), Some(tx)) = (std::str::from_utf8(bytes), TX.get()) {
                    let _ = tx.send(id.to_string());
                }
                return LRESULT(1);
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

/// Tray app: start receiving; sound ids arrive on `tx`. The window lives on a thread of its own, so
/// that the settings window gets its answer at once: the main loop only looks at messages every now
/// and then, which was often too late for the settings window (60 ms).
pub fn listen(tx: Sender<String>) -> Result<(), crate::Error> {
    listen_as(TRAY, tx)
}

/// Settings window: start receiving share links on `tx`.
pub fn listen_links(tx: Sender<String>) -> Result<(), crate::Error> {
    listen_as(WINDOW, tx)
}

fn listen_as(who: &'static str, tx: Sender<String>) -> Result<(), crate::Error> {
    let _ = TX.set(tx);
    let (ready_tx, ready) = crossbeam_channel::bounded::<Result<(), String>>(1);
    std::thread::Builder::new()
        .name("ipc".into())
        .stack_size(128 * 1024)
        .spawn(move || {
            let made = create_window(who);
            let ok = made.is_ok();
            let _ = ready_tx.send(made);
            let mut m = MSG::default();
            while ok && unsafe { GetMessageW(&mut m, None, 0, 0) }.0 > 0 {
                unsafe { DispatchMessageW(&m) };
            }
        })
        .map_err(|e| format!("cannot start the IPC thread: {e}"))?;
    ready.recv().map_err(|e| e.to_string())??;
    Ok(())
}

fn create_window(who: &str) -> Result<(), String> {
    let class = class_name(who);
    unsafe {
        let hinst = GetModuleHandleW(None).ok();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.map(|h| h.into()).unwrap_or_default(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR(class.as_ptr()),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            hinst.map(|h| h.into()),
            None,
        )
        .map_err(|e| format!("cannot create the IPC window: {e}"))?;
    }
    Ok(())
}

/// Tray app: the mic state the window shows (it can also change with the hotkey or the tray menu).
pub fn publish_muted(muted: bool) {
    MUTED.store(muted, Ordering::Relaxed);
}

/// Tray app: the live voice the window shows.
pub fn publish_voice(voice: LiveVoice) {
    VOICE.store(voice.index(), Ordering::Relaxed);
}

/// Settings window: the live voice that is on. None if the tray app is not running (or is older).
pub fn live_voice() -> Option<LiveVoice> {
    match send(TRAY, ASK_VOICE, "", 60)? {
        0 => None,
        n => Some(LiveVoice::from_index((n - 1) as u8)),
    }
}

/// Settings window: ask the tray app to play `id`. False if it is not running.
pub fn play(id: &str) -> bool {
    send(TRAY, PLAY, id, 500).is_some()
}

/// Hand a share link to the settings window. False if it is not open.
pub fn open_link(link: &str) -> bool {
    send(WINDOW, PLAY, link, 1000).is_some()
}

/// Settings window: is the mic muted right now? None if the tray app is not running (or is older).
pub fn mic_muted() -> Option<bool> {
    match send(TRAY, ASK_MUTED, "", 60)? {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

fn send(who: &str, what: usize, text: &str, timeout_ms: u32) -> Option<usize> {
    let class = class_name(who);
    unsafe {
        let Ok(hwnd) = FindWindowExW(Some(HWND_MESSAGE), None, PCWSTR(class.as_ptr()), PCWSTR::null()) else { return None };
        let data = text.as_bytes();
        let cds = COPYDATASTRUCT { dwData: what, cbData: data.len() as u32, lpData: data.as_ptr() as *mut _ };
        let mut result = 0usize;
        let ok = SendMessageTimeoutW(hwnd, WM_COPYDATA, WPARAM(0), LPARAM(&cds as *const _ as isize), SMTO_ABORTIFHUNG, timeout_ms, Some(&mut result)).0 != 0;
        ok.then_some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only with ECHO_RING_INSTANCE set, so that it never talks to the app the user is running.
    #[test]
    fn window_and_tray_talk() {
        if std::env::var("ECHO_RING_INSTANCE").unwrap_or_default().is_empty() {
            return;
        }
        assert_eq!(mic_muted(), None);
        assert!(!play("x"));
        let (tx, rx) = crossbeam_channel::unbounded();
        // This thread never looks at its messages, like a busy main loop.
        listen(tx).unwrap();
        assert_eq!(mic_muted(), Some(false));
        publish_muted(true);
        assert_eq!(mic_muted(), Some(true));
        assert_eq!(live_voice(), Some(LiveVoice::Normal));
        publish_voice(LiveVoice::Echo);
        assert_eq!(live_voice(), Some(LiveVoice::Echo));
        assert!(play(MIC_ON));
        assert!(play("@stop"));
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [MIC_ON, "@stop"]);
    }
}
