//! The wheel overlay: a transparent, click-through, always-on-top window that
//! never takes focus (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST |
//! WS_EX_NOACTIVATE`). It is drawn with tiny-skia, labels with GDI, and shown
//! with `UpdateLayeredWindow`. Nothing is injected into any game: it is an
//! ordinary window on top, so it shows over the desktop and over borderless
//! windowed games (not over exclusive fullscreen).
//!
//! The window is created once at start-up and only drawn while open, so opening
//! it is a single render (a couple of milliseconds).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::Instant;

use crossbeam_channel::{Receiver, Sender};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS,
    DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, FF_DONTCARE, FW_BOLD,
    FW_SEMIBOLD, GetDC, GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromWindow, OUT_DEFAULT_PRECIS, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow, GetMessageW, HTTRANSPARENT,
    HWND_TOPMOST, KillTimer, MSG, PostThreadMessageW, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetTimer, SetWindowPos, ShowWindow, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WM_APP, WM_NCHITTEST,
    WM_QUIT, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::wheel::{SLOTS, Theme, WHEEL, slot_angle_n, slot_for_n};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlotView {
    pub label: String,
    pub icon: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageView {
    pub name: String,
    /// Shown under the page dots, e.g. "Q  <  >  E" (the page keys).
    pub hint: String,
    /// `None` = empty slot.
    pub slots: Vec<Option<SlotView>>,
    /// Shown in the centre under the name when the wheel has nothing to play. Nothing can be
    /// aimed at then.
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// Radius at 100 % display scaling.
    pub radius: u32,
    pub opacity: f32,
    pub color: [u8; 3],
    /// Mouse travel before a slot is selected (mouse pixels).
    pub dead_zone: f32,
    /// Longest aim vector kept (mouse pixels).
    pub max_aim: f32,
    pub theme: Theme,
    /// Label and icon size at 100 % scaling.
    pub label_px: f32,
    pub icon_px: f32,
    pub show_labels: bool,
    /// Centre circle radius as a share of the wheel radius.
    pub center: f32,
    /// Space between slots in pixels (0 = thin lines).
    pub gap: f32,
    /// 0 = filled, 1 = outline, 2 = glow.
    pub highlight: u8,
}

impl Style {
    /// The look of 0.6 (used when nothing else is set).
    pub fn classic(radius: u32, color: [u8; 3]) -> Self {
        Self {
            radius,
            opacity: 0.92,
            color,
            dead_zone: 40.0,
            max_aim: 120.0,
            theme: crate::wheel::theme("midnight"),
            label_px: 14.0,
            icon_px: 34.0,
            show_labels: true,
            center: 0.34,
            gap: 0.0,
            highlight: 0,
        }
    }
}

enum Cmd {
    Open { pages: Arc<Vec<PageView>>, style: Style, since: Instant },
    Close,
}

/// Time from the hotkey to the first frame on screen, of the last opening (µs).
pub static LAST_OPEN_US: AtomicU32 = AtomicU32::new(0);

pub struct Overlay {
    tx: Sender<Cmd>,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

const WM_WAKE: u32 = WM_APP + 1;
const FADE_MS: f32 = 80.0;
/// The wheel grows from 85 % to full size while it fades in.
const POP_MS: f32 = 110.0;

/// Sends `()` each time the aimed slot changes to a new slot (for the hover tick).
static HOVER_TX: std::sync::OnceLock<Sender<()>> = std::sync::OnceLock::new();

impl Overlay {
    /// Get a message each time the aim moves onto another slot.
    pub fn set_hover_sender(tx: Sender<()>) {
        let _ = HOVER_TX.set(tx);
    }

    pub fn start() -> Result<Self, crate::Error> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<u32, String>>(1);
        let thread = std::thread::Builder::new()
            .name("echo-ring-overlay".into())
            .spawn(move || overlay_thread(rx, ready_tx))
            .map_err(|e| format!("cannot start overlay thread: {e}"))?;
        let thread_id = ready_rx.recv().map_err(|_| "overlay thread died")??;
        Ok(Self { tx, thread_id, thread: Some(thread) })
    }

    pub fn open(&self, pages: Arc<Vec<PageView>>, style: Style, since: Instant) {
        let _ = self.tx.send(Cmd::Open { pages, style, since });
        self.wake();
    }

    pub fn close(&self) {
        let _ = self.tx.send(Cmd::Close);
        self.wake();
    }

    fn wake(&self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_WAKE, WPARAM(0), LPARAM(0));
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCHITTEST {
            return LRESULT(HTTRANSPARENT as isize);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

struct OpenState {
    pages: Arc<Vec<PageView>>,
    style: Style,
    opened: Instant,
    since: Instant,
    first_frame: bool,
    last: Option<(usize, Option<usize>, i32, i32, (u8, u16))>,
    renderer: Renderer,
    pos: POINT,
    timer: usize,
}

fn overlay_thread(rx: Receiver<Cmd>, ready: Sender<Result<u32, String>>) {
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(None).ok();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.map(|h| h.into()).unwrap_or_default(),
            lpszClassName: w!("EchoRingOverlay"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("EchoRingOverlay"),
            w!("Echo Ring wheel"),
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
            let _ = ready.send(Err(format!("cannot create overlay window: {e}")));
            return;
        }
    };
    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));

    let mut open: Option<OpenState> = None;
    let mut msg = MSG::default();
    loop {
        let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if !got.as_bool() {
            break;
        }
        if msg.hwnd.is_invalid() && msg.message == WM_WAKE {
            for cmd in rx.try_iter() {
                match cmd {
                    Cmd::Open { pages, style, since } => {
                        if let Some(o) = open.take() {
                            unsafe {
                                let _ = KillTimer(None, o.timer);
                            }
                        }
                        let (renderer, pos) = Renderer::for_foreground_monitor(style);
                        // ~8 ms frames while open; nothing at all while closed.
                        let timer = unsafe { SetTimer(None, 0, 8, None) };
                        let mut st = OpenState {
                            pages,
                            style,
                            opened: Instant::now(),
                            since,
                            first_frame: true,
                            last: None,
                            renderer,
                            pos,
                            timer,
                        };
                        frame(hwnd, &mut st);
                        open = Some(st);
                    }
                    Cmd::Close => {
                        if let Some(o) = open.take() {
                            unsafe {
                                let _ = KillTimer(None, o.timer);
                                let _ = ShowWindow(hwnd, SW_HIDE);
                            }
                        }
                    }
                }
            }
            continue;
        }
        if msg.message == WM_TIMER && msg.hwnd.is_invalid() {
            if let Some(st) = open.as_mut() {
                frame(hwnd, st);
            }
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Draw if anything changed (aim, page, fade) and push it to the screen.
fn frame(hwnd: HWND, st: &mut OpenState) {
    let pages = st.pages.len().max(1);
    let page = WHEEL.page().min(pages - 1);
    let (ax, ay) = WHEEL.aim();
    let n = st.pages.get(page).map(|v| v.slots.len()).unwrap_or(SLOTS).max(1);
    let notice = st.pages.get(page).is_some_and(|v| !v.message.is_empty());
    // A notice does not follow the mouse.
    let (ax, ay) = if notice { (0.0, 0.0) } else { (ax, ay) };
    let slot = slot_for_n(ax, ay, st.style.dead_zone, n).filter(|_| !notice);
    let ms = st.opened.elapsed().as_secs_f32() * 1000.0;
    let fade = (ms / FADE_MS).min(1.0);
    let alpha = (fade * st.style.opacity * 255.0).round() as u8;
    let pop = (ms / POP_MS).min(1.0);
    // Ease-out: fast at first, settling at full size.
    let zoom = 0.85 + 0.15 * (1.0 - (1.0 - pop) * (1.0 - pop));
    let key = (page, slot, ax as i32, ay as i32, (alpha, (zoom * 1000.0) as u16));
    if st.last == Some(key) {
        return;
    }
    let redraw = st.last.map(|(p, s, x, y, _)| (p, s, x, y)) != Some((page, slot, ax as i32, ay as i32));
    let prev_slot = st.last.map(|(p, s, ..)| (p, s));
    st.last = Some(key);
    if slot.is_some() && prev_slot.is_some() && prev_slot != Some((page, slot)) {
        if let Some(tx) = HOVER_TX.get() {
            let _ = tx.try_send(());
        }
    }
    let empty = PageView::default();
    let view = st.pages.get(page).unwrap_or(&empty);
    if redraw {
        st.renderer.draw(view, page, pages, slot, (ax, ay), &st.style);
    }
    st.renderer.present(hwnd, st.pos, alpha, zoom);
    if st.first_frame {
        st.first_frame = false;
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                st.pos.x,
                st.pos.y,
                st.renderer.size as i32,
                st.renderer.size as i32,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        LAST_OPEN_US.store(st.since.elapsed().as_micros() as u32, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------
// Rendering

struct Renderer {
    size: u32,
    scale: f32,
    pixmap: Pixmap,
    /// GDI memory DC with a top-down 32-bit DIB of `size`², used both to draw
    /// text and to hand the final image to UpdateLayeredWindow.
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    /// Text layer of the current page (premultiplied grey, alpha = coverage).
    text: Vec<u8>,
    text_page: Option<(usize, usize)>,
}

impl Renderer {
    fn for_foreground_monitor(style: Style) -> (Self, POINT) {
        let (center, dpi) = unsafe {
            let mon = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let r = mi.rcMonitor;
            (((r.left + r.right) / 2, (r.top + r.bottom) / 2), dx.max(96))
        };
        let scale = dpi as f32 / 96.0;
        let size = ((style.radius as f32 * scale + 12.0) * 2.0).round() as u32;
        let r = Self::new(size, scale);
        let pos = POINT { x: center.0 - size as i32 / 2, y: center.1 - size as i32 / 2 };
        (r, pos)
    }

    fn new(size: u32, scale: f32) -> Self {
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size as i32,
                    biHeight: -(size as i32), // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap_or_default();
            let old = SelectObject(dc, bitmap.into());
            Self {
                size,
                scale,
                pixmap: Pixmap::new(size, size).expect("pixmap"),
                dc,
                bitmap,
                old,
                bits: bits as *mut u8,
                text: vec![0; (size * size * 4) as usize],
                text_page: None,
            }
        }
    }

    fn bits_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.size * self.size * 4) as usize) }
    }

    fn draw(&mut self, view: &PageView, page: usize, pages: usize, slot: Option<usize>, aim: (f32, f32), style: &Style) {
        if self.text_page != Some((page, pages)) {
            self.draw_text_layer(view, page, pages, style);
            self.text_page = Some((page, pages));
        }
        let n = view.slots.len().max(1);
        let s = self.scale;
        let c = self.size as f32 / 2.0;
        let r_out = style.radius as f32 * s;
        let r_in = r_out * style.center.clamp(0.2, 0.55);
        let [cr, cg, cb] = style.color;
        let th = style.theme;
        let rgba = |paint: &mut Paint, c: [u8; 4]| paint.set_color_rgba8(c[0], c[1], c[2], c[3]);
        let pm = &mut self.pixmap;
        pm.fill(Color::TRANSPARENT);

        let mut paint = Paint { anti_alias: true, ..Paint::default() };
        let fill_circle = |pm: &mut Pixmap, paint: &Paint, r: f32| {
            if let Some(p) = PathBuilder::from_circle(c, c, r) {
                pm.fill_path(&p, paint, FillRule::Winding, Transform::identity(), None);
            }
        };
        // Background disc.
        rgba(&mut paint, th.bg);
        fill_circle(pm, &paint, r_out);

        // Separate slot tiles when there is a gap between slots.
        let gap = style.gap * s;
        let half = std::f32::consts::PI / n as f32;
        let r_mid = (r_in + r_out) / 2.0;
        let inset = if gap > 0.0 { (gap / 2.0) / r_mid } else { 0.0 };
        if gap > 0.0 {
            rgba(&mut paint, th.slot);
            for i in 0..n {
                let a = slot_angle_n(i, n);
                if let Some(p) = sector(c, r_in + gap, r_out - gap, a - half + inset, a + half - inset) {
                    pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
        }

        // Highlighted slot: filled, outlined, or a glow (soft fill + outline).
        let mut stroke = Stroke { width: 1.5 * s, ..Stroke::default() };
        if let Some(sl) = slot {
            let a = slot_angle_n(sl, n);
            if let Some(p) = sector(c, r_in + 3.0 * s + gap, r_out - 3.0 * s - gap, a - half + inset, a + half - inset) {
                if style.highlight != 1 {
                    let alpha = if style.highlight == 2 { th.highlight_alpha / 2 } else { th.highlight_alpha };
                    paint.set_color_rgba8(cr, cg, cb, alpha);
                    pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
                if style.highlight != 0 {
                    let w = if style.highlight == 2 { 4.0 } else { 3.0 };
                    let st = Stroke { width: w * s, line_join: tiny_skia::LineJoin::Round, ..Stroke::default() };
                    paint.set_color_rgba8(cr, cg, cb, 255);
                    pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
                }
            }
        }

        // Spokes between slots (only without a gap) and the outer ring.
        rgba(&mut paint, th.line);
        for i in 0..if gap > 0.0 { 0 } else { n } {
            let a = slot_angle_n(i, n) + std::f32::consts::PI / n as f32;
            let mut pb = PathBuilder::new();
            pb.move_to(c + r_in * a.sin(), c - r_in * a.cos());
            pb.line_to(c + r_out * a.sin(), c - r_out * a.cos());
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        stroke.width = 2.0 * s;
        paint.set_color_rgba8(cr, cg, cb, th.ring_alpha);
        if let Some(p) = PathBuilder::from_circle(c, c, r_out - 1.0 * s) {
            pm.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
        }

        // Centre (the dead zone) with page name and dots.
        rgba(&mut paint, th.inner);
        fill_circle(pm, &paint, r_in);
        paint.set_color_rgba8(cr, cg, cb, th.ring_alpha.saturating_add(30));
        if let Some(p) = PathBuilder::from_circle(c, c, r_in) {
            pm.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
        }
        if pages > 1 {
            let gap = 11.0 * s;
            let x0 = c - gap * (pages as f32 - 1.0) / 2.0;
            for i in 0..pages {
                if i == page {
                    paint.set_color_rgba8(cr, cg, cb, 255);
                } else {
                    paint.set_color_rgba8(th.text[0], th.text[1], th.text[2], 70);
                }
                if let Some(p) = PathBuilder::from_circle(x0 + gap * i as f32, c + r_in * 0.42, 3.2 * s) {
                    pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
        }

        // Aim marker on the centre ring: shows the direction (and, inside the dead
        // zone, how far you still have to move) without covering the labels.
        let (ax, ay) = aim;
        let len = (ax * ax + ay * ay).sqrt();
        if len > 1.0 {
            let k = (len / style.dead_zone.max(1.0)).min(1.0) * r_in / len;
            paint.set_color_rgba8(th.text[0], th.text[1], th.text[2], if slot.is_some() { 230 } else { 120 });
            if let Some(p) = PathBuilder::from_circle(c + ax * k, c + ay * k, 4.5 * s) {
                pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }

        // Composite the text layer (premultiplied "over").
        let px = self.pixmap.data_mut();
        for (d, t) in px.chunks_exact_mut(4).zip(self.text.chunks_exact(4)) {
            let a = t[3] as u32;
            if a == 0 {
                continue;
            }
            for k in 0..4 {
                d[k] = (t[k] as u32 + d[k] as u32 * (255 - a) / 255).min(255) as u8;
            }
        }
    }

    /// Render the labels with GDI (antialiased, grey) into `self.text`.
    fn draw_text_layer(&mut self, view: &PageView, page: usize, _pages: usize, style: &Style) {
        let size = self.size;
        let s = self.scale;
        let mut icons: Vec<(String, f32, f32, u32)> = Vec::new();
        self.bits_mut().fill(0);
        let c = size as f32 / 2.0;
        let r_out = (size as f32 / 2.0) - 12.0 * s;
        let r_in = r_out * style.center.clamp(0.2, 0.55);
        let r_mid = (r_in + r_out) / 2.0 + 2.0 * s;
        unsafe {
            SetBkMode(self.dc, TRANSPARENT);
            let font = |h: f32, weight: i32, face: PCWSTR| {
                CreateFontW(
                    -(h * s).round() as i32,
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
                    ANTIALIASED_QUALITY,
                    FF_DONTCARE.0 as u32,
                    face,
                )
            };
            let n = view.slots.len().max(1);
            // Smaller text when the wheel has many slots.
            let k = if n > 10 { 0.82 } else { 1.0 };
            let label_font = font(style.label_px * k, FW_SEMIBOLD.0 as i32, w!("Segoe UI"));
            let hint_font = font(11.0, 400, w!("Segoe UI"));
            let message_font = font(13.0, 400, w!("Segoe UI"));
            let title_font = font(15.0, FW_BOLD.0 as i32, w!("Segoe UI"));
            let old_font = SelectObject(self.dc, label_font.into());

            let draw = |dc: HDC, text: &str, cx: f32, cy: f32, wdt: f32, grey: u8| {
                let mut wide: Vec<u16> = text.encode_utf16().collect();
                if wide.is_empty() {
                    return; // DrawTextW crashes on an empty string with DT_END_ELLIPSIS
                }
                let mut rc = RECT {
                    left: (cx - wdt / 2.0) as i32,
                    top: (cy - 14.0 * s) as i32,
                    right: (cx + wdt / 2.0) as i32,
                    bottom: (cy + 14.0 * s) as i32,
                };
                SetTextColor(dc, COLORREF(grey as u32 * 0x010101));
                DrawTextW(dc, &mut wide, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | windows::Win32::Graphics::Gdi::DT_END_ELLIPSIS);
            };

            let cell_w = r_out * 0.62 * (8.0 / n as f32).min(1.15);
            let icon_px = (style.icon_px * k * s).round() as u32;
            let icon_dy = style.icon_px * 0.38 * s;
            for (i, sl) in view.slots.iter().enumerate() {
                let a = slot_angle_n(i, n);
                let (x, y) = (c + r_mid * a.sin(), c - r_mid * a.cos());
                match sl {
                    Some(v) => {
                        let has_icon = v.icon.as_ref().is_some_and(|t| !t.trim().is_empty());
                        if has_icon {
                            // Colour icon, composited after the text (see below).
                            if style.show_labels {
                                icons.push((v.icon.clone().unwrap_or_default(), x, y - icon_dy, icon_px));
                                SelectObject(self.dc, label_font.into());
                                draw(self.dc, &v.label, x, y + style.label_px * 1.1 * s, cell_w, 255);
                            } else {
                                icons.push((v.icon.clone().unwrap_or_default(), x, y, icon_px));
                            }
                        } else {
                            draw(self.dc, &v.label, x, y, cell_w, 255);
                        }
                    }
                    None => draw(self.dc, "-", x, y, cell_w, 90),
                }
            }
            SelectObject(self.dc, title_font.into());
            let title = if view.name.trim().is_empty() { format!("Page {}", page + 1) } else { view.name.clone() };
            if view.message.is_empty() {
                draw(self.dc, &title, c, c - 4.0 * s, r_in * 1.8, 255);
            } else {
                draw(self.dc, &title, c, c - r_in * 0.36, r_in * 1.7, 255);
                SelectObject(self.dc, message_font.into());
                let mut wide: Vec<u16> = view.message.encode_utf16().collect();
                let w = r_in * 0.78;
                let mut rc = RECT { left: (c - w) as i32, top: (c - r_in * 0.18) as i32, right: (c + w) as i32, bottom: (c + r_in * 0.66) as i32 };
                SetTextColor(self.dc, COLORREF(215 * 0x010101));
                DrawTextW(self.dc, &mut wide, &mut rc, DT_CENTER | DT_WORDBREAK | DT_NOPREFIX);
            }
            if !view.hint.is_empty() {
                SelectObject(self.dc, hint_font.into());
                draw(self.dc, &view.hint, c, c + r_in * 0.70, r_in * 1.8, 170);
            }

            SelectObject(self.dc, old_font);
            let _ = DeleteObject(label_font.into());
            let _ = DeleteObject(title_font.into());
            let _ = DeleteObject(hint_font.into());
            let _ = DeleteObject(message_font.into());
        }
        // GDI wrote grey text on black (BGRX). Coverage = brightness; store as
        // premultiplied RGBA grey with that alpha.
        let size2 = (size * size * 4) as usize;
        let src = unsafe { std::slice::from_raw_parts(self.bits, size2) };
        for (t, b) in self.text.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            let v = b[0].max(b[1]).max(b[2]);
            let [tr_, tg, tb] = style.theme.text;
            let m = |c: u8| (c as u32 * v as u32 / 255) as u8;
            t.copy_from_slice(&[m(tr_), m(tg), m(tb), v]);
        }
        // Colour icons (premultiplied RGBA) over the text layer.
        for (text, cx, cy, px) in icons {
            let Some(img) = crate::emoji::render(text.trim(), px) else { continue };
            let x0 = (cx - img.size as f32 / 2.0).round() as i32;
            let y0 = (cy - img.size as f32 / 2.0).round() as i32;
            // A thin white outline (the icon's shape, grown by about 1.5 px) so dark icons
            // stand out on the dark wheel.
            let n = img.size as i32;
            let r = (1.5 * s).ceil() as i32;
            for iy in -r..n + r {
                for ix in -r..n + r {
                    let mut a = 0u32;
                    'near: for dy in -r..=r {
                        for dx in -r..=r {
                            if dx * dx + dy * dy > r * r + 1 {
                                continue;
                            }
                            let (sx, sy) = (ix + dx, iy + dy);
                            if sx >= 0 && sy >= 0 && sx < n && sy < n {
                                a = a.max(img.rgba[((sy * n + sx) * 4 + 3) as usize] as u32);
                                if a == 255 {
                                    break 'near;
                                }
                            }
                        }
                    }
                    let a = a * 210 / 255;
                    let (x, y) = (x0 + ix, y0 + iy);
                    if a == 0 || x < 0 || y < 0 || x >= size as i32 || y >= size as i32 {
                        continue;
                    }
                    let di = ((y * size as i32 + x) * 4) as usize;
                    for k in 0..4 {
                        let d = self.text[di + k] as u32;
                        self.text[di + k] = (a + d * (255 - a) / 255).min(255) as u8;
                    }
                }
            }
            for iy in 0..img.size as i32 {
                for ix in 0..img.size as i32 {
                    let (x, y) = (x0 + ix, y0 + iy);
                    if x < 0 || y < 0 || x >= size as i32 || y >= size as i32 {
                        continue;
                    }
                    let si = ((iy * img.size as i32 + ix) * 4) as usize;
                    let a = img.rgba[si + 3] as u32;
                    if a == 0 {
                        continue;
                    }
                    let di = ((y * size as i32 + x) * 4) as usize;
                    for k in 0..4 {
                        let d = self.text[di + k] as u32;
                        self.text[di + k] = (img.rgba[si + k] as u32 + d * (255 - a) / 255).min(255) as u8;
                    }
                }
            }
        }
    }

    /// Copy the pixmap into the DIB as premultiplied BGRA and update the window.
    fn present(&mut self, hwnd: HWND, pos: POINT, alpha: u8, zoom: f32) {
        let size = self.size;
        let n = (size * size * 4) as usize;
        // While popping in, show a scaled-down copy of the finished frame.
        let scaled;
        let src_px: &Pixmap = if zoom < 0.999 {
            let mut p = Pixmap::new(size, size).expect("pixmap");
            let c = size as f32 / 2.0;
            let t = Transform::from_translate(c, c).pre_scale(zoom, zoom).pre_translate(-c, -c);
            p.draw_pixmap(
                0,
                0,
                self.pixmap.as_ref(),
                &tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() },
                t,
                None,
            );
            scaled = p;
            &scaled
        } else {
            &self.pixmap
        };
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, n) };
        for (d, s) in dst.chunks_exact_mut(4).zip(src_px.data().chunks_exact(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = s[3];
        }
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let sz = SIZE { cx: size as i32, cy: size as i32 };
        let src = POINT { x: 0, y: 0 };
        unsafe {
            let screen = GetDC(None);
            let _ = UpdateLayeredWindow(
                hwnd,
                Some(screen),
                Some(&pos),
                Some(&sz),
                Some(self.dc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(None, screen);
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Annular sector between two radii and two angles (clockwise from up).
fn sector(c: f32, r0: f32, r1: f32, a0: f32, a1: f32) -> Option<tiny_skia::Path> {
    let steps = 24;
    let mut pb = PathBuilder::new();
    for i in 0..=steps {
        let a = a0 + (a1 - a0) * i as f32 / steps as f32;
        let (x, y) = (c + r1 * a.sin(), c - r1 * a.cos());
        if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
    }
    for i in (0..=steps).rev() {
        let a = a0 + (a1 - a0) * i as f32 / steps as f32;
        pb.line_to(c + r0 * a.sin(), c - r0 * a.cos());
    }
    pb.close();
    pb.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With ECHO_RING_DUMP=dir set, write a picture to look at.
    fn dump(px: &[u8], size: u32, name: &str) {
        let Some(dir) = std::env::var_os("ECHO_RING_DUMP") else { return };
        let mut out = Vec::new();
        out.extend_from_slice(b"BM");
        for v in [54 + size * size * 4, 0, 54, 40, size, size] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&[0u8; 24]);
        for y in (0..size).rev() {
            for x in 0..size {
                let i = ((y * size + x) * 4) as usize;
                let a = px[i + 3] as u32;
                let bg = 60u32;
                let m = |c: u8| (c as u32 + bg * (255 - a) / 255).min(255) as u8;
                out.extend_from_slice(&[m(px[i + 2]), m(px[i + 1]), m(px[i]), 255]);
            }
        }
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.bmp")), out).unwrap();
    }

    /// The message of an empty wheel, in both languages, on the smallest wheel it is shown on.
    #[test]
    fn an_empty_wheel_says_what_to_do() {
        let fr = |en: &str| crate::i18n_fr::FR.iter().find(|(e, _)| *e == en).expect("translated").1.to_string();
        let (name, message) = ("Your wheel is empty", "Open Echo Ring, go to Wheel, and click a sound to put it here.");
        for (lang, name, message) in [("en", name.to_string(), message.to_string()), ("fr", fr(name), fr(message))] {
            for scale in [1.0f32, 1.5] {
                let style = Style { center: 0.55, ..Style::classic(200, [79, 163, 255]) };
                let size = ((200.0 * scale + 12.0) * 2.0) as u32;
                let mut r = Renderer::new(size, scale);
                let view = PageView { name: name.clone(), message: message.clone(), slots: vec![None; 8], ..Default::default() };
                r.draw(&view, 0, 1, None, (0.0, 0.0), &style);
                // Text under the title, inside the centre circle.
                let (c, r_in) = (size as f32 / 2.0, 200.0 * scale * 0.55);
                let row = (c + r_in * 0.05) as u32;
                let lit = (0..size).filter(|x| r.text[((row * size + x) * 4 + 3) as usize] > 100).count();
                assert!(lit > 5, "{lang} {scale}: no message");
                dump(r.pixmap.data(), size, &format!("empty-{lang}-{scale}"));
            }
        }
    }

    /// Draws wheels of 6, 8 and 14 slots off screen. With ECHO_RING_DUMP=dir set, also
    /// writes them as BMP files to look at.
    #[test]
    fn renders_any_slot_count() {
        for n in [6usize, 8, 14] {
            let style = if n == 14 {
                Style { theme: crate::wheel::theme("light"), gap: 4.0, highlight: 2, ..Style::classic(220, [79, 163, 255]) }
            } else if n == 6 {
                Style { theme: crate::wheel::theme("neon"), highlight: 1, center: 0.42, ..Style::classic(220, [255, 60, 200]) }
            } else {
                Style::classic(220, [79, 163, 255])
            };
            let size = ((220.0 + 12.0) * 2.0) as u32;
            let mut r = Renderer::new(size, 1.0);
            let slots = (0..n)
                .map(|i| Some(SlotView { label: format!("Sound {}", i + 1), icon: (i % 2 == 0).then(|| "\u{1F525}".to_string()) }))
                .collect();
            let view = PageView { name: "Memes".into(), hint: "Q  \u{25C0}   \u{25B6}  E".into(), slots, ..Default::default() };
            r.draw(&view, 0, 2, Some(1), (60.0, -80.0), &style);
            let px = r.pixmap.data();
            assert!(px.chunks_exact(4).any(|p| p[3] > 200), "{n} slots: nothing drawn");
            dump(px, size, &format!("wheel{n}"));
        }
    }
}
