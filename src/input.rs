//! Global hotkeys through low-level keyboard and mouse hooks
//! (`WH_KEYBOARD_LL` / `WH_MOUSE_LL`). These see input while a game has focus,
//! without injecting anything into the game process. Keys are never swallowed:
//! the game still receives them.
//!
//! Note: Windows does not deliver input from an elevated (administrator) window
//! to a non-elevated hook. If a game runs as administrator, Echo Ring must too.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};
use std::thread::JoinHandle;

use crossbeam_channel::Sender;
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetCursorPos, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT,
    PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::hotkey::{Hotkey, MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_WIN, Trigger};
use crate::wheel::WHEEL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEvent {
    /// Index into the bindings passed to [`InputHooks::set_bindings`].
    Pressed(usize),
    Released(usize),
    /// Capture mode: the next key or button pressed, with its modifiers.
    Captured(Hotkey),
    /// Quick Search is open: a key went down (virtual key, scan code, shift held).
    SearchKey { vk: u16, scan: u32, shift: bool },
    /// Quick Search is open: mouse wheel (+1 = towards the user / down the list).
    SearchScroll(i32),
    /// Quick Search is open: left click (play) or right click (close).
    SearchClick { left: bool },
    /// "Stay open" wheel: left click plays the aimed slot (the wheel stays open).
    WheelClick,
    /// "Stay open" wheel: Esc closes it without playing.
    WheelEscape,
}

/// Quick Search mode: keys and the mouse go to the search box, not to the game.
static SEARCH_OPEN: AtomicBool = AtomicBool::new(false);
static SEARCH_LOCK: AtomicBool = AtomicBool::new(true);
/// Last time (GetTickCount64, ms) the app's main loop said it was alive.
static MAIN_BEAT: AtomicU64 = AtomicU64::new(0);
/// Set when the watchdog closed the wheel / Quick Search because the main loop stopped answering.
static WATCHDOG_FIRED: AtomicBool = AtomicBool::new(false);
/// Main loop silent for this long while the wheel or Quick Search holds the mouse / keyboard:
/// give them back to the game.
const WATCHDOG_MS: u64 = 2000;

fn now_ms() -> u64 {
    unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }
}

/// Never keep the mouse or the keyboard from the user if the app stops answering: when the
/// wheel or Quick Search is open and the main loop has been silent too long, close them here.
fn watchdog() {
    let open = WHEEL.is_open() || SEARCH_OPEN.load(Ordering::Acquire);
    if !open {
        return;
    }
    let beat = MAIN_BEAT.load(Ordering::Relaxed);
    if beat != 0 && now_ms().saturating_sub(beat) > WATCHDOG_MS {
        WHEEL.close();
        SEARCH_OPEN.store(false, Ordering::Release);
        WATCHDOG_FIRED.store(true, Ordering::Release);
    }
}

/// The open wheel stays open: left click plays, Esc closes.
static WHEEL_STICKY: AtomicBool = AtomicBool::new(false);

struct HookState {
    bindings: RwLock<Vec<Hotkey>>,
    tx: RwLock<Sender<InputEvent>>,
    /// One bit per physical modifier key (L/R Ctrl, Alt, Shift, Win).
    mod_keys: AtomicU16,
    /// Triggers currently held down, with the binding they fired.
    held: Mutex<Vec<(Trigger, usize, bool)>>,
    capture: AtomicBool,
    /// Per binding: also hide the key from other apps (used for the wheel key).
    swallow: RwLock<Vec<bool>>,
    /// While the wheel is open: keep the cursor still and read movement from the hook.
    wheel_lock: AtomicBool,
    /// Cursor position when the wheel opened (lock) or last seen (no lock).
    last_x: AtomicI32,
    last_y: AtomicI32,
    /// Keys that turn the wheel pages while it is open (see [`encode_trigger`]).
    prev_page: AtomicU32,
    next_page: AtomicU32,
}

impl HookState {
    fn send(&self, e: InputEvent) {
        if let Ok(t) = self.tx.read() {
            let _ = t.send(e);
        }
    }
}

static STATE: OnceLock<HookState> = OnceLock::new();

pub struct InputHooks {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl InputHooks {
    /// Install the hooks on their own high-priority thread. One instance per process.
    pub fn start(tx: Sender<InputEvent>) -> Result<Self, crate::Error> {
        // Started again after a stop (the settings window does this): keep the state, use the new channel.
        if let Some(st) = STATE.get() {
            if let Ok(mut t) = st.tx.write() {
                *t = tx;
            }
            st.capture.store(false, Ordering::Relaxed);
            st.mod_keys.store(0, Ordering::Relaxed);
            if let Ok(mut h) = st.held.lock() {
                h.clear();
            }
            return Self::spawn_thread();
        }
        STATE
            .set(HookState {
                bindings: RwLock::new(Vec::new()),
                tx: RwLock::new(tx),
                mod_keys: AtomicU16::new(0),
                held: Mutex::new(Vec::new()),
                capture: AtomicBool::new(false),
                swallow: RwLock::new(Vec::new()),
                wheel_lock: AtomicBool::new(true),
                last_x: AtomicI32::new(0),
                last_y: AtomicI32::new(0),
                prev_page: AtomicU32::new(encode_trigger(Some(Trigger::Key(0x51)))),
                next_page: AtomicU32::new(encode_trigger(Some(Trigger::Key(0x45)))),
            })
            .map_err(|_| "input hooks already started")?;
        Self::spawn_thread()
    }

    fn spawn_thread() -> Result<Self, crate::Error> {
        let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<u32, String>>(1);
        let thread = std::thread::Builder::new()
            .name("echo-ring-input".into())
            .spawn(move || unsafe { hook_thread(ready_tx) })
            .map_err(|e| format!("cannot start input thread: {e}"))?;
        let thread_id = ready_rx.recv().map_err(|_| "input thread died")??;
        Ok(Self { thread_id, thread: Some(thread) })
    }

    /// While on, every key press is reported as [`InputEvent::Captured`] instead of
    /// firing bindings (used to record a hotkey in the settings window).
    pub fn set_capture(&self, on: bool) {
        if let Some(st) = STATE.get() {
            st.capture.store(on, Ordering::Relaxed);
        }
    }

    pub fn set_bindings(&self, bindings: Vec<Hotkey>) {
        let n = bindings.len();
        self.set_bindings_with(bindings, vec![false; n]);
    }

    /// Like [`set_bindings`](Self::set_bindings); bindings flagged in `swallow` are
    /// hidden from other apps (so holding Mouse4 for the wheel does not also go
    /// back a page in a browser).
    pub fn set_bindings_with(&self, bindings: Vec<Hotkey>, swallow: Vec<bool>) {
        if let Some(st) = STATE.get() {
            if let Ok(mut b) = st.bindings.write() {
                *b = bindings;
            }
            if let Ok(mut s) = st.swallow.write() {
                *s = swallow;
            }
            if let Ok(mut h) = st.held.lock() {
                h.clear();
            }
        }
    }
}

impl InputHooks {
    /// Start routing mouse movement, the mouse wheel and Q/E to the wheel.
    /// "Stay open" mode for the next wheels: left click plays, Esc closes.
    pub fn set_wheel_sticky(&self, on: bool) {
        WHEEL_STICKY.store(on, Ordering::Relaxed);
    }

    pub fn open_wheel(&self, page: usize, pages: usize, max_aim: i32, lock_mouse: bool) {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        if let Some(st) = STATE.get() {
            st.wheel_lock.store(lock_mouse, Ordering::Relaxed);
            st.last_x.store(p.x, Ordering::Relaxed);
            st.last_y.store(p.y, Ordering::Relaxed);
        }
        WHEEL.open(page, pages, max_aim);
    }

    pub fn close_wheel(&self) {
        WHEEL.close();
    }

    /// Start sending keys and the mouse wheel to Quick Search (and hiding them from the game).
    pub fn open_search(&self, lock_mouse: bool) {
        SEARCH_LOCK.store(lock_mouse, Ordering::Relaxed);
        SEARCH_OPEN.store(true, Ordering::Release);
    }

    pub fn close_search(&self) {
        SEARCH_OPEN.store(false, Ordering::Release);
    }

    /// The main loop calls this often (at least every 50 ms) to show it is alive.
    pub fn heartbeat(&self) {
        MAIN_BEAT.store(now_ms(), Ordering::Relaxed);
    }

    /// True once after the watchdog had to close the wheel / Quick Search.
    pub fn take_watchdog(&self) -> bool {
        WATCHDOG_FIRED.swap(false, Ordering::AcqRel)
    }

    pub fn search_is_open(&self) -> bool {
        SEARCH_OPEN.load(Ordering::Acquire)
    }

    /// Keys (or mouse buttons) that turn the pages while the wheel is open.
    pub fn set_page_keys(&self, prev: Option<Trigger>, next: Option<Trigger>) {
        if let Some(st) = STATE.get() {
            st.prev_page.store(encode_trigger(prev), Ordering::Relaxed);
            st.next_page.store(encode_trigger(next), Ordering::Relaxed);
        }
    }
}

impl Drop for InputHooks {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

unsafe fn hook_thread(ready: Sender<Result<u32, String>>) {
    unsafe {
        // Low-level hooks are silently removed if they take too long; never get preempted.
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        let hmod = GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0));
        let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hmod, 0);
        let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hmod, 0);
        let (kb, ms) = match (kb, ms) {
            (Ok(k), Ok(m)) => (k, m),
            (k, m) => {
                let _ = ready.send(Err(format!("cannot install input hooks: {:?} {:?}", k.err(), m.err())));
                return;
            }
        };
        let _ = ready.send(Ok(GetCurrentThreadId()));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(kb);
        let _ = UnhookWindowsHookEx(ms);
    }
}

/// Bit for a physical modifier key in `mod_keys`, and the modifier it stands for.
fn modifier_bit(vk: u16) -> Option<(u16, u8)> {
    Some(match vk {
        0xA2 => (1 << 0, MOD_CTRL),
        0xA3 => (1 << 1, MOD_CTRL),
        0x11 => (1 << 0, MOD_CTRL),
        0xA4 => (1 << 2, MOD_ALT),
        0xA5 => (1 << 3, MOD_ALT),
        0x12 => (1 << 2, MOD_ALT),
        0xA0 => (1 << 4, MOD_SHIFT),
        0xA1 => (1 << 5, MOD_SHIFT),
        0x10 => (1 << 4, MOD_SHIFT),
        0x5B => (1 << 6, MOD_WIN),
        0x5C => (1 << 7, MOD_WIN),
        _ => return None,
    })
}

fn mods_from_bits(bits: u16) -> u8 {
    let mut m = 0;
    if bits & 0b11 != 0 {
        m |= MOD_CTRL;
    }
    if bits & 0b1100 != 0 {
        m |= MOD_ALT;
    }
    if bits & 0b11_0000 != 0 {
        m |= MOD_SHIFT;
    }
    if bits & 0b1100_0000 != 0 {
        m |= MOD_WIN;
    }
    m
}

/// Is the cursor over our own windows (settings, tray menu) or the taskbar / tray area?
fn click_on_protected_window() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetClassNameW, GetWindowTextW, GetWindowThreadProcessId, WindowFromPoint};
    unsafe {
        let mut p = POINT::default();
        if GetCursorPos(&mut p).is_err() {
            return false;
        }
        let w = WindowFromPoint(p);
        if w.is_invalid() {
            return false;
        }
        let root = GetAncestor(w, GA_ROOT);
        let mut pid = 0u32;
        GetWindowThreadProcessId(root, Some(&mut pid));
        if pid == std::process::id() {
            return true; // tray menu, notifications
        }
        let mut buf = [0u16; 128];
        let n = GetClassNameW(root, &mut buf) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if matches!(
            class.as_str(),
            "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland" | "#32768"
        ) {
            return true;
        }
        let n = GetWindowTextW(root, &mut buf) as usize;
        String::from_utf16_lossy(&buf[..n]).starts_with("Echo Ring")
    }
}

/// 0 = none, 0x1_00vv = key, 0x2_000b = mouse button.
fn encode_trigger(t: Option<Trigger>) -> u32 {
    match t {
        None => 0,
        Some(Trigger::Key(vk)) => 0x1_0000 | vk as u32,
        Some(Trigger::Mouse(b)) => 0x2_0000 | b as u32,
    }
}

/// -1 / +1 if `trigger` is a page key.
fn page_step(st: &HookState, trigger: Trigger) -> Option<i32> {
    let t = encode_trigger(Some(trigger));
    if st.prev_page.load(Ordering::Relaxed) == t {
        Some(-1)
    } else if st.next_page.load(Ordering::Relaxed) == t {
        Some(1)
    } else {
        None
    }
}

/// Handle a key or button; returns true if it must be hidden from other apps.
fn on_input(st: &HookState, trigger: Trigger, down: bool) -> bool {
    if let Trigger::Key(vk) = trigger {
        if let Some((bit, _)) = modifier_bit(vk) {
            if down {
                st.mod_keys.fetch_or(bit, Ordering::Relaxed);
            } else {
                st.mod_keys.fetch_and(!bit, Ordering::Relaxed);
            }
            return false;
        }
    }
    if down && st.capture.load(Ordering::Relaxed) {
        let mods = mods_from_bits(st.mod_keys.load(Ordering::Relaxed));
        // A plain left/right click is how the user operates the window, not a hotkey.
        if !(matches!(trigger, Trigger::Mouse(1) | Trigger::Mouse(2)) && mods == 0) {
            st.send(InputEvent::Captured(Hotkey { mods, trigger }));
        }
        return false;
    }
    let Ok(mut held) = st.held.lock() else { return false };
    if down {
        if let Some((_, _, sw)) = held.iter().find(|(t, _, _)| *t == trigger) {
            return *sw; // key auto-repeat
        }
        let mods = mods_from_bits(st.mod_keys.load(Ordering::Relaxed));
        let Ok(bindings) = st.bindings.read() else { return false };
        if let Some(idx) = bindings.iter().position(|h| h.trigger == trigger && h.mods == mods) {
            // A left/right-click hotkey must not take over clicks on Echo Ring itself or the
            // taskbar, or there would be no way to click anything to change it back.
            if matches!(trigger, Trigger::Mouse(1) | Trigger::Mouse(2)) && click_on_protected_window() {
                return false;
            }
            let sw = st.swallow.read().map(|s| s.get(idx).copied().unwrap_or(false)).unwrap_or(false);
            held.push((trigger, idx, sw));
            st.send(InputEvent::Pressed(idx));
            return sw;
        }
        false
    } else if let Some(pos) = held.iter().position(|(t, _, _)| *t == trigger) {
        let (_, idx, sw) = held.swap_remove(pos);
        st.send(InputEvent::Released(idx));
        sw
    } else {
        false
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            watchdog();
            if let Some(st) = STATE.get() {
                let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
                if kb.dwExtraInfo == crate::ptt::INJECT_TAG {
                    return CallNextHookEx(None, code, wparam, lparam);
                }
                let msg = wparam.0 as u32;
                let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
                let vk = kb.vkCode as u16;
                // Quick Search: every key goes to the search box. Modifiers still reach the
                // game (it saw them go down, it must see them come up), and so does the
                // release of the key that opened the search (the hotkey logic handles it).
                if SEARCH_OPEN.load(Ordering::Acquire) && (down || up) {
                    if modifier_bit(vk).is_some() {
                        on_input(st, Trigger::Key(vk), down);
                        return CallNextHookEx(None, code, wparam, lparam);
                    }
                    let held = st.held.lock().map(|h| h.iter().any(|(t, _, _)| *t == Trigger::Key(vk))).unwrap_or(false);
                    if up && held {
                        if on_input(st, Trigger::Key(vk), false) {
                            return LRESULT(1);
                        }
                        return CallNextHookEx(None, code, wparam, lparam);
                    }
                    // Auto-repeat of the key that opened the search: not typing.
                    if down && held {
                        return LRESULT(1);
                    }
                    if down {
                        let bits = st.mod_keys.load(Ordering::Relaxed);
                        let shift = mods_from_bits(bits) & crate::hotkey::MOD_SHIFT != 0;
                        st.send(InputEvent::SearchKey { vk, scan: kb.scanCode, shift });
                    }
                    return LRESULT(1);
                }
                // "Stay open" wheel: Esc closes it (and does not reach the game).
                if WHEEL.is_open() && WHEEL_STICKY.load(Ordering::Relaxed) && vk == 0x1B {
                    if down {
                        st.send(InputEvent::WheelEscape);
                    }
                    return LRESULT(1);
                }
                // The page keys (Q / E by default) turn the pages while the wheel is open,
                // and do not reach the game.
                if WHEEL.is_open() {
                    if let Some(step) = page_step(st, Trigger::Key(vk)) {
                        if down {
                            WHEEL.turn_page(step);
                        }
                        return LRESULT(1);
                    }
                }
                if (down || up) && on_input(st, Trigger::Key(vk), down) {
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            watchdog();
            if let Some(st) = STATE.get() {
                let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
                if ms.dwExtraInfo == crate::ptt::INJECT_TAG {
                    return CallNextHookEx(None, code, wparam, lparam);
                }
                let xbutton = || if (ms.mouseData >> 16) & 0xFFFF == 1 { 4 } else { 5 };
                let ev = match wparam.0 as u32 {
                    WM_LBUTTONDOWN => Some((1, true)),
                    WM_LBUTTONUP => Some((1, false)),
                    WM_RBUTTONDOWN => Some((2, true)),
                    WM_RBUTTONUP => Some((2, false)),
                    WM_MBUTTONDOWN => Some((3, true)),
                    WM_MBUTTONUP => Some((3, false)),
                    WM_XBUTTONDOWN => Some((xbutton(), true)),
                    WM_XBUTTONUP => Some((xbutton(), false)),
                    _ => None,
                };
                // Quick Search: clicks pick / close, the wheel scrolls, the cursor can be frozen.
                if SEARCH_OPEN.load(Ordering::Acquire) {
                    let held = |b: u8| st.held.lock().map(|h| h.iter().any(|(t, _, _)| *t == Trigger::Mouse(b))).unwrap_or(false);
                    match (wparam.0 as u32, ev) {
                        (_, Some((b, false))) if held(b) => {
                            if on_input(st, Trigger::Mouse(b), false) {
                                return LRESULT(1);
                            }
                            return CallNextHookEx(None, code, wparam, lparam);
                        }
                        (_, Some((b, down))) => {
                            if down && (b == 1 || b == 2) {
                                st.send(InputEvent::SearchClick { left: b == 1 });
                            }
                            return LRESULT(1);
                        }
                        (WM_MOUSEWHEEL, None) => {
                            let delta = (ms.mouseData >> 16) as u16 as i16;
                            st.send(InputEvent::SearchScroll(if delta > 0 { -1 } else { 1 }));
                            return LRESULT(1);
                        }
                        (WM_MOUSEMOVE, None) if SEARCH_LOCK.load(Ordering::Relaxed) => return LRESULT(1),
                        _ => {}
                    }
                }
                if let Some((b, down)) = ev {
                    // "Stay open" wheel: a left click plays the aimed slot (before the page keys).
                    if b == 1 && WHEEL.is_open() && WHEEL_STICKY.load(Ordering::Relaxed) {
                        if down {
                            st.send(InputEvent::WheelClick);
                        }
                        return LRESULT(1);
                    }
                    if WHEEL.is_open() {
                        if let Some(step) = page_step(st, Trigger::Mouse(b)) {
                            if down {
                                WHEEL.turn_page(step);
                            }
                            return LRESULT(1);
                        }
                    }
                    if on_input(st, Trigger::Mouse(b), down) {
                        return LRESULT(1);
                    }
                } else if WHEEL.is_open() {
                    match wparam.0 as u32 {
                        WM_MOUSEMOVE => {
                            let (lx, ly) = (st.last_x.load(Ordering::Relaxed), st.last_y.load(Ordering::Relaxed));
                            WHEEL.add_aim(ms.pt.x - lx, ms.pt.y - ly);
                            if st.wheel_lock.load(Ordering::Relaxed) {
                                return LRESULT(1); // the cursor stays put and the camera does not turn
                            }
                            st.last_x.store(ms.pt.x, Ordering::Relaxed);
                            st.last_y.store(ms.pt.y, Ordering::Relaxed);
                        }
                        WM_MOUSEWHEEL => {
                            let delta = (ms.mouseData >> 16) as u16 as i16;
                            WHEEL.turn_page(if delta > 0 { -1 } else { 1 });
                            return LRESULT(1);
                        }
                        _ => {}
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> (HookState, crossbeam_channel::Receiver<InputEvent>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let st = HookState {
            bindings: RwLock::new(vec![
                Hotkey::parse("Ctrl+Num1").unwrap(),
                Hotkey::parse("Num1").unwrap(),
                Hotkey::parse("Mouse4").unwrap(),
            ]),
            tx: RwLock::new(tx),
            mod_keys: AtomicU16::new(0),
            held: Mutex::new(Vec::new()),
            capture: AtomicBool::new(false),
            swallow: RwLock::new(vec![false, false, true]),
            wheel_lock: AtomicBool::new(true),
            last_x: AtomicI32::new(0),
            last_y: AtomicI32::new(0),
                prev_page: AtomicU32::new(encode_trigger(Some(Trigger::Key(0x51)))),
                next_page: AtomicU32::new(encode_trigger(Some(Trigger::Key(0x45)))),
        };
        (st, rx)
    }

    const NUM1: Trigger = Trigger::Key(0x61);

    #[test]
    fn page_keys_are_configurable() {
        let (st, _rx) = state();
        assert_eq!(page_step(&st, Trigger::Key(0x51)), Some(-1)); // Q
        assert_eq!(page_step(&st, Trigger::Key(0x45)), Some(1)); // E
        st.prev_page.store(encode_trigger(Some(Trigger::Mouse(4))), Ordering::Relaxed);
        st.next_page.store(encode_trigger(None), Ordering::Relaxed);
        assert_eq!(page_step(&st, Trigger::Mouse(4)), Some(-1));
        assert_eq!(page_step(&st, Trigger::Key(0x51)), None);
        assert_eq!(page_step(&st, Trigger::Key(0x45)), None);
    }

    #[test]
    fn exact_modifiers_select_the_binding() {
        let (st, rx) = state();
        on_input(&st, Trigger::Key(0xA3), true); // right Ctrl down
        on_input(&st, NUM1, true);
        on_input(&st, NUM1, false);
        on_input(&st, Trigger::Key(0xA3), false);
        on_input(&st, NUM1, true);
        let ev: Vec<_> = rx.try_iter().collect();
        assert_eq!(ev, vec![InputEvent::Pressed(0), InputEvent::Released(0), InputEvent::Pressed(1)]);
    }

    #[test]
    fn auto_repeat_fires_once() {
        let (st, rx) = state();
        for _ in 0..5 {
            on_input(&st, NUM1, true);
        }
        on_input(&st, NUM1, false);
        assert_eq!(rx.try_iter().count(), 2);
    }

    #[test]
    fn mouse_button_and_unbound_keys() {
        let (st, rx) = state();
        on_input(&st, Trigger::Mouse(4), true);
        on_input(&st, Trigger::Key(0x41), true); // A: unbound
        on_input(&st, Trigger::Mouse(4), false);
        let ev: Vec<_> = rx.try_iter().collect();
        assert_eq!(ev, vec![InputEvent::Pressed(2), InputEvent::Released(2)]);
    }

    #[test]
    fn left_and_right_modifiers_are_tracked_separately() {
        let (st, rx) = state();
        on_input(&st, Trigger::Key(0xA2), true); // LCtrl
        on_input(&st, Trigger::Key(0xA3), true); // RCtrl
        on_input(&st, Trigger::Key(0xA2), false); // LCtrl up, RCtrl still held
        on_input(&st, NUM1, true);
        assert_eq!(rx.try_recv().unwrap(), InputEvent::Pressed(0));
    }
}

#[cfg(test)]
mod swallow_tests {
    use super::*;

    #[test]
    fn swallowed_binding_hides_press_and_release_only() {
        let (tx, _rx) = crossbeam_channel::unbounded();
        let st = HookState {
            bindings: RwLock::new(vec![Hotkey::parse("Mouse4").unwrap(), Hotkey::parse("F13").unwrap()]),
            tx: RwLock::new(tx),
            mod_keys: AtomicU16::new(0),
            held: Mutex::new(Vec::new()),
            capture: AtomicBool::new(false),
            swallow: RwLock::new(vec![true, false]),
            wheel_lock: AtomicBool::new(true),
            last_x: AtomicI32::new(0),
            last_y: AtomicI32::new(0),
                prev_page: AtomicU32::new(encode_trigger(Some(Trigger::Key(0x51)))),
                next_page: AtomicU32::new(encode_trigger(Some(Trigger::Key(0x45)))),
        };
        assert!(on_input(&st, Trigger::Mouse(4), true));
        assert!(on_input(&st, Trigger::Mouse(4), false));
        assert!(!on_input(&st, Trigger::Key(0x7C), true), "F13 is not swallowed");
        assert!(!on_input(&st, Trigger::Mouse(5), true), "unbound buttons pass through");
    }
}
