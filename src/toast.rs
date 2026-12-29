//! A small notification in the bottom-right corner ("Replay saved" + an
//! "Add to board" button). An ordinary always-on-top window that never takes
//! focus, so the game keeps the keyboard; it hides itself after a few seconds.

use std::cell::RefCell;
use std::thread::JoinHandle;

use crossbeam_channel::{Receiver, Sender};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint, FF_DONTCARE,
    FW_NORMAL, FW_SEMIBOLD, FillRect, GetMonitorInfoW, HFONT, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromWindow, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow, GetMessageW, HWND_TOPMOST, IDC_ARROW,
    KillTimer, LoadCursorW, MA_NOACTIVATE, MSG, PostThreadMessageW, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, WM_APP, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_PAINT, WM_QUIT, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

const WM_WAKE: u32 = WM_APP + 21;
const HIDE_TIMER: usize = 1;

struct Msg {
    title: String,
    detail: String,
    button: Option<String>,
    token: u32,
    seconds: u32,
}

pub struct Toast {
    tx: Sender<Msg>,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl Toast {
    /// `clicked` receives the token of a toast whose button was pressed.
    pub fn start(clicked: Sender<u32>) -> Result<Self, crate::Error> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (ready_tx, ready_rx) = crossbeam_channel::bounded(1);
        let thread = std::thread::Builder::new()
            .name("echo-ring-toast".into())
            .spawn(move || toast_thread(rx, clicked, ready_tx))
            .map_err(|e| format!("cannot start toast thread: {e}"))?;
        let thread_id = ready_rx.recv().map_err(|_| "toast thread died")??;
        Ok(Self { tx, thread_id, thread: Some(thread) })
    }

    pub fn show(&self, title: &str, detail: &str, button: Option<&str>, token: u32, seconds: u32) {
        let _ = self.tx.send(Msg {
            title: title.into(),
            detail: detail.into(),
            button: button.map(Into::into),
            token,
            seconds,
        });
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_WAKE, WPARAM(0), LPARAM(0));
        }
    }
}

impl Drop for Toast {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct State {
    msg: Option<Msg>,
    scale: f32,
    button: RECT,
    clicked: Sender<u32>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn toast_thread(rx: Receiver<Msg>, clicked: Sender<u32>, ready: Sender<Result<u32, String>>) {
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(None).ok();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.map(|h| h.into()).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("EchoRingToast"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("EchoRingToast"),
            w!("Echo Ring"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            hinst.map(|h| h.into()),
            None,
        )
    };
    let hwnd = match hwnd {
        Ok(h) => h,
        Err(e) => {
            let _ = ready.send(Err(format!("cannot create toast window: {e}")));
            return;
        }
    };
    STATE.with(|s| *s.borrow_mut() = Some(State { msg: None, scale: 1.0, button: RECT::default(), clicked }));
    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));

    let mut msg = MSG::default();
    loop {
        if !unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
            break;
        }
        if msg.hwnd.is_invalid() && msg.message == WM_WAKE {
            if let Some(m) = rx.try_iter().last() {
                show(hwnd, m);
            }
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn show(hwnd: HWND, m: Msg) {
    unsafe {
        let mon = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let s = dx.max(96) as f32 / 96.0;
        let (w, h) = ((380.0 * s) as i32, (72.0 * s) as i32);
        let margin = (16.0 * s) as i32;
        let r = mi.rcWork;
        let seconds = m.seconds.max(1);
        STATE.with(|st| {
            if let Some(st) = st.borrow_mut().as_mut() {
                st.scale = s;
                st.button = if m.button.is_some() {
                    RECT { left: w - (132.0 * s) as i32, top: (20.0 * s) as i32, right: w - (14.0 * s) as i32, bottom: h - (20.0 * s) as i32 }
                } else {
                    RECT::default()
                };
                st.msg = Some(m);
            }
        });
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), r.right - w - margin, r.bottom - h - margin, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = InvalidateRect(Some(hwnd), None, true);
        SetTimer(Some(hwnd), HIDE_TIMER, seconds * 1000, None);
    }
}

fn hide(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), HIDE_TIMER);
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

unsafe fn font(px: f32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -(px.round() as i32),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            FF_DONTCARE.0 as u32,
            w!("Segoe UI"),
        )
    }
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        STATE.with(|st| {
            let st = st.borrow();
            let Some(st) = st.as_ref() else { return };
            let Some(m) = &st.msg else { return };
            let s = st.scale;
            let mut client = RECT::default();
            let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client);
            let fill = |r: &RECT, c: COLORREF| {
                let b = CreateSolidBrush(c);
                FillRect(dc, r, b);
                let _ = DeleteObject(b.into());
            };
            fill(&client, rgb(110, 110, 120));
            let inner = RECT { left: 1, top: 1, right: client.right - 1, bottom: client.bottom - 1 };
            fill(&inner, rgb(32, 33, 38));
            let accent = RECT { left: 1, top: 1, right: (4.0 * s) as i32, bottom: client.bottom - 1 };
            fill(&accent, rgb(79, 163, 255));
            SetBkMode(dc, TRANSPARENT);
            let text_right = if st.button.right > 0 { st.button.left - (10.0 * s) as i32 } else { client.right - (14.0 * s) as i32 };
            let title_font = font(15.0 * s, FW_SEMIBOLD.0 as i32);
            let body_font = font(13.0 * s, FW_NORMAL.0 as i32);
            let old = SelectObject(dc, title_font.into());
            SetTextColor(dc, rgb(240, 240, 245));
            let mut r = RECT { left: (18.0 * s) as i32, top: (12.0 * s) as i32, right: text_right, bottom: (36.0 * s) as i32 };
            let mut t: Vec<u16> = m.title.encode_utf16().collect();
            if !t.is_empty() {
                DrawTextW(dc, &mut t, &mut r, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
            }
            SelectObject(dc, body_font.into());
            SetTextColor(dc, rgb(170, 172, 180));
            let mut r = RECT { left: (18.0 * s) as i32, top: (36.0 * s) as i32, right: text_right, bottom: (60.0 * s) as i32 };
            let mut t: Vec<u16> = m.detail.encode_utf16().collect();
            if !t.is_empty() {
                DrawTextW(dc, &mut t, &mut r, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
            }
            if let Some(label) = &m.button {
                fill(&st.button, rgb(79, 163, 255));
                SelectObject(dc, title_font.into());
                SetTextColor(dc, rgb(10, 20, 35));
                let mut r = st.button;
                let mut t: Vec<u16> = label.encode_utf16().collect();
                DrawTextW(dc, &mut t, &mut r, DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
            }
            SelectObject(dc, old);
            let _ = DeleteObject(title_font.into());
            let _ = DeleteObject(body_font.into());
        });
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_PAINT => {
                paint(hwnd);
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == HIDE_TIMER => {
                hide(hwnd);
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let p = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
                STATE.with(|st| {
                    if let Some(st) = st.borrow().as_ref() {
                        let b = st.button;
                        let inside = p.x >= b.left && p.x < b.right && p.y >= b.top && p.y < b.bottom;
                        if let (true, Some(m)) = (inside, &st.msg) {
                            let _ = st.clicked.send(m.token);
                        }
                    }
                });
                hide(hwnd);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}
