//! The Quick Search box: like the wheel, an always-on-top, click-through window
//! that never takes focus (keys reach it through the input hook). It is drawn
//! only when something changes (typing, scrolling), with tiny-skia for shapes,
//! GDI for text and the colour icon renderer for icons.

use std::thread::JoinHandle;

use crossbeam_channel::{Receiver, Sender};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
    DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, GetDC,
    GetMonitorInfoW, HBITMAP, HDC, HFONT, HGDIOBJ, MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow, OUT_DEFAULT_PRECIS, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageW, HTTRANSPARENT, HWND_TOPMOST,
    MSG, PostThreadMessageW, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow, TranslateMessage,
    ULW_ALPHA, UpdateLayeredWindow, WM_APP, WM_NCHITTEST, WM_QUIT, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use crate::quicksearch::Item;
use crate::wheel::Theme;

/// What the box shows.
#[derive(Clone, Debug, Default)]
pub struct SearchView {
    pub query: String,
    pub placeholder: String,
    pub items: Vec<Item>,
    pub selected: usize,
    /// First visible row.
    pub scroll: usize,
    /// "3 / 214" style counter.
    pub counter: String,
    pub empty_text: String,
    pub hints: String,
    /// Show 1-9 next to the first rows.
    pub numbers: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct SearchStyle {
    pub theme: Theme,
    pub accent: [u8; 3],
    pub opacity: f32,
    /// 0.85 small, 1.0 medium, 1.2 large.
    pub size: f32,
    /// 0 top centre, 1 centre, 2 at the mouse.
    pub position: u8,
    pub rows: usize,
}

enum Cmd {
    Show(Box<SearchView>, SearchStyle),
    Update(Box<SearchView>),
    Hide,
}

const WM_WAKE: u32 = WM_APP + 31;

/// Where the rows are on screen (left, top, right, row height, row count), for clicks.
static ROWS: std::sync::Mutex<Option<(i32, i32, i32, i32, usize)>> = std::sync::Mutex::new(None);

/// The visible row under a screen point, if the box is shown.
pub fn row_at(x: i32, y: i32) -> Option<usize> {
    let (l, t, r, h, n) = (*ROWS.lock().ok()?)?;
    if x < l || x >= r || y < t || h <= 0 {
        return None;
    }
    let i = ((y - t) / h) as usize;
    (i < n).then_some(i)
}

pub struct SearchOverlay {
    tx: Sender<Cmd>,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl SearchOverlay {
    pub fn start() -> Result<Self, crate::Error> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (ready_tx, ready_rx) = crossbeam_channel::bounded(1);
        let thread = std::thread::Builder::new()
            .name("echo-ring-search".into())
            .spawn(move || search_thread(rx, ready_tx))
            .map_err(|e| format!("cannot start the search thread: {e}"))?;
        let thread_id = ready_rx.recv().map_err(|_| "search thread died")??;
        Ok(Self { tx, thread_id, thread: Some(thread) })
    }

    pub fn show(&self, view: SearchView, style: SearchStyle) {
        let _ = self.tx.send(Cmd::Show(Box::new(view), style));
        self.wake();
    }

    pub fn update(&self, view: SearchView) {
        let _ = self.tx.send(Cmd::Update(Box::new(view)));
        self.wake();
    }

    pub fn hide(&self) {
        let _ = self.tx.send(Cmd::Hide);
        self.wake();
    }

    fn wake(&self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_WAKE, WPARAM(0), LPARAM(0));
        }
    }
}

impl Drop for SearchOverlay {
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

fn search_thread(rx: Receiver<Cmd>, ready: Sender<Result<u32, String>>) {
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(None).ok();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.map(|h| h.into()).unwrap_or_default(),
            lpszClassName: w!("EchoRingSearch"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("EchoRingSearch"),
            w!("Echo Ring Quick Search"),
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
            let _ = ready.send(Err(format!("cannot create the search window: {e}")));
            return;
        }
    };
    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));
    let mut state: Option<(Painter, SearchStyle, POINT)> = None;
    let mut msg = MSG::default();
    loop {
        if !unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
            break;
        }
        if msg.hwnd.is_invalid() && msg.message == WM_WAKE {
            // Only the newest view matters.
            let mut last_view: Option<Box<SearchView>> = None;
            for cmd in rx.try_iter() {
                match cmd {
                    Cmd::Show(v, style) => {
                        let (painter, pos) = Painter::place(&style);
                        state = Some((painter, style, pos));
                        last_view = Some(v);
                    }
                    Cmd::Update(v) => last_view = Some(v),
                    Cmd::Hide => {
                        state = None;
                        last_view = None;
                        if let Ok(mut g) = ROWS.lock() {
                            *g = None;
                        }
                        unsafe {
                            let _ = ShowWindow(hwnd, SW_HIDE);
                        }
                    }
                }
            }
            if let (Some(v), Some((painter, style, pos))) = (last_view, state.as_mut()) {
                painter.draw(&v, style);
                painter.present(hwnd, *pos, style.opacity);
                if let Ok(mut g) = ROWS.lock() {
                    let pad = (12.0 * painter.s) as i32;
                    *g = Some((pos.x + pad, pos.y + painter.list_top as i32, pos.x + painter.w as i32 - pad, painter.row_h as i32, painter.rows));
                }
            }
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

struct Painter {
    w: u32,
    h: u32,
    s: f32,
    pixmap: Pixmap,
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    list_top: f32,
    row_h: f32,
    rows: usize,
}

struct TextRun {
    text: String,
    rect: RECT,
    px: f32,
    bold: bool,
    mono: bool,
    right: bool,
}

impl Painter {
    /// Size and place the box on the monitor of the game (or at the mouse).
    fn place(style: &SearchStyle) -> (Self, POINT) {
        let (work, dpi, cursor) = unsafe {
            let mut cur = POINT::default();
            let _ = GetCursorPos(&mut cur);
            let mon = if style.position == 2 {
                MonitorFromPoint(cur, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY)
            };
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            (mi.rcMonitor, dx.max(96), cur)
        };
        let s = dpi as f32 / 96.0 * style.size;
        let w = (560.0 * s) as u32;
        let rows = style.rows.clamp(3, 12) as f32;
        let h = ((24.0 + 52.0 + 10.0 + rows * 50.0 + 40.0) * s) as u32;
        let (mw, mh) = (work.right - work.left, work.bottom - work.top);
        let mut x = work.left + (mw - w as i32) / 2;
        let mut y = match style.position {
            1 => work.top + (mh - h as i32) / 2,
            2 => cursor.y - (40.0 * s) as i32,
            _ => work.top + mh / 8,
        };
        if style.position == 2 {
            x = cursor.x - w as i32 / 2;
        }
        x = x.clamp(work.left, work.right - w as i32);
        y = y.clamp(work.top, work.bottom - h as i32);
        let painter = unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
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
            Painter { w, h, s, pixmap: Pixmap::new(w, h).expect("pixmap"), dc, bitmap, old, bits: bits as *mut u8, list_top: 0.0, row_h: 1.0, rows: 0 }
        };
        (painter, POINT { x, y })
    }

    fn dib(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize) }
    }

    /// Draw some text in one colour (GDI renders it grey; the coverage becomes alpha).
    fn text(&mut self, runs: &[TextRun], rgb: [u8; 3], alpha: f32) {
        if runs.is_empty() {
            return;
        }
        self.dib().fill(0);
        unsafe {
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, COLORREF(0xFFFFFF));
            for r in runs {
                let font: HFONT = CreateFontW(
                    -(r.px * self.s).round() as i32,
                    0,
                    0,
                    0,
                    if r.bold { FW_SEMIBOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    FF_DONTCARE.0 as u32,
                    if r.mono { w!("Consolas") } else { w!("Segoe UI") },
                );
                let prev = SelectObject(self.dc, font.into());
                // Never hand DrawTextW an empty string: with DT_END_ELLIPSIS it reads the
                // (dangling) pointer of an empty slice and crashes. Keep a NUL after the text too.
                let mut wide: Vec<u16> = r.text.encode_utf16().collect();
                if wide.is_empty() {
                    SelectObject(self.dc, prev);
                    let _ = DeleteObject(font.into());
                    continue;
                }
                let len = wide.len();
                wide.push(0);
                let wide = &mut wide[..len];
                let mut rect = r.rect;
                let align = if r.right { DT_RIGHT } else { DT_LEFT };
                DrawTextW(self.dc, wide, &mut rect, align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
                SelectObject(self.dc, prev);
                let _ = DeleteObject(font.into());
            }
        }
        let n = (self.w * self.h * 4) as usize;
        let src = unsafe { std::slice::from_raw_parts(self.bits, n) };
        let dst = self.pixmap.data_mut();
        for (d, b) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            let v = b[0].max(b[1]).max(b[2]) as f32 / 255.0 * alpha;
            if v <= 0.0 {
                continue;
            }
            let a = (v * 255.0) as u32;
            for k in 0..3 {
                d[k] = (rgb[k] as u32 * a / 255 + d[k] as u32 * (255 - a) / 255).min(255) as u8;
            }
            d[3] = (a + d[3] as u32 * (255 - a) / 255).min(255) as u8;
        }
    }

    fn icon(&mut self, id: &str, cx: f32, cy: f32, px: u32) {
        let Some(img) = crate::emoji::render(id, px) else { return };
        let (w, h) = (self.w as i32, self.h as i32);
        let (x0, y0) = ((cx - img.size as f32 / 2.0) as i32, (cy - img.size as f32 / 2.0) as i32);
        let px_data = self.pixmap.data_mut();
        for y in 0..img.size as i32 {
            for x in 0..img.size as i32 {
                let (dx, dy) = (x0 + x, y0 + y);
                if dx < 0 || dy < 0 || dx >= w || dy >= h {
                    continue;
                }
                let si = ((y * img.size as i32 + x) * 4) as usize;
                let a = img.rgba[si + 3] as u32;
                if a == 0 {
                    continue;
                }
                let di = ((dy * w + dx) * 4) as usize;
                for k in 0..4 {
                    px_data[di + k] = (img.rgba[si + k] as u32 + px_data[di + k] as u32 * (255 - a) / 255).min(255) as u8;
                }
            }
        }
    }

    fn draw(&mut self, v: &SearchView, st: &SearchStyle) {
        let s = self.s;
        let (w, h) = (self.w as f32, self.h as f32);
        let th = st.theme;
        let [ar, ag, ab] = st.accent;
        let text_rgb = th.text;
        // Muted text: the text colour mixed with the background.
        let muted = [
            ((th.text[0] as u16 + th.bg[0] as u16 * 2) / 3) as u8,
            ((th.text[1] as u16 + th.bg[1] as u16 * 2) / 3) as u8,
            ((th.text[2] as u16 + th.bg[2] as u16 * 2) / 3) as u8,
        ];
        self.pixmap.fill(tiny_skia::Color::TRANSPARENT);
        let mut paint = Paint { anti_alias: true, ..Paint::default() };
        let round = |x: f32, y: f32, w: f32, h: f32, r: f32| -> Option<tiny_skia::Path> {
            let mut pb = PathBuilder::new();
            let r = r.min(w / 2.0).min(h / 2.0);
            pb.move_to(x + r, y);
            pb.line_to(x + w - r, y);
            pb.quad_to(x + w, y, x + w, y + r);
            pb.line_to(x + w, y + h - r);
            pb.quad_to(x + w, y + h, x + w - r, y + h);
            pb.line_to(x + r, y + h);
            pb.quad_to(x, y + h, x, y + h - r);
            pb.line_to(x, y + r);
            pb.quad_to(x, y, x + r, y);
            pb.close();
            pb.finish()
        };
        // Panel: only as tall as the results (the rest of the window stays see-through).
        let pad = 12.0 * s;
        let row_h = 50.0 * s;
        let list_top = pad + 46.0 * s + 10.0 * s;
        let rows = ((h - list_top - 40.0 * s) / row_h).floor().max(1.0) as usize;
        let shown = v.items.len().saturating_sub(v.scroll).clamp(1, rows);
        let ph = (list_top + shown as f32 * row_h + 40.0 * s).min(h);
        if let Some(p) = round(1.0, 1.0, w - 2.0, ph - 2.0, 14.0 * s) {
            paint.set_color_rgba8(th.bg[0], th.bg[1], th.bg[2], th.bg[3].max(215));
            self.pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            paint.set_color_rgba8(ar, ag, ab, 120);
            self.pixmap.stroke_path(&p, &paint, &Stroke { width: 1.5 * s, ..Stroke::default() }, Transform::identity(), None);
        }
        // Search field.
        let (fx, fy, fw, fh) = (pad, pad, w - 2.0 * pad, 46.0 * s);
        if let Some(p) = round(fx, fy, fw, fh, 10.0 * s) {
            paint.set_color_rgba8(th.inner[0], th.inner[1], th.inner[2], 255);
            self.pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            paint.set_color_rgba8(ar, ag, ab, 255);
            self.pixmap.stroke_path(&p, &paint, &Stroke { width: 2.0 * s, ..Stroke::default() }, Transform::identity(), None);
        }
        // Rows.
        self.list_top = list_top;
        self.row_h = row_h;
        self.rows = rows;
        let visible: Vec<(usize, &Item)> = v.items.iter().enumerate().skip(v.scroll).take(rows).collect();
        for (i, _) in &visible {
            if *i == v.selected {
                let y = list_top + (*i - v.scroll) as f32 * row_h;
                if let Some(p) = round(pad, y + 2.0 * s, w - 2.0 * pad, row_h - 4.0 * s, 9.0 * s) {
                    paint.set_color_rgba8(ar, ag, ab, 55);
                    self.pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                    paint.set_color_rgba8(ar, ag, ab, 230);
                    self.pixmap.stroke_path(&p, &paint, &Stroke { width: 2.0 * s, ..Stroke::default() }, Transform::identity(), None);
                }
            }
        }
        // Scroll bar when there are more results than rows.
        if v.items.len() > rows {
            let track_h = rows as f32 * row_h;
            let thumb_h = (track_h * rows as f32 / v.items.len() as f32).max(18.0 * s);
            let ty = list_top + (track_h - thumb_h) * v.scroll as f32 / (v.items.len() - rows) as f32;
            if let Some(r) = Rect::from_xywh(w - 6.0 * s, ty, 3.0 * s, thumb_h) {
                paint.set_color_rgba8(text_rgb[0], text_rgb[1], text_rgb[2], 90);
                self.pixmap.fill_rect(r, &paint, Transform::identity(), None);
            }
        }
        // Magnifier and caret.
        paint.set_color_rgba8(muted[0], muted[1], muted[2], 255);
        if let Some(c) = PathBuilder::from_circle(fx + 22.0 * s, fy + fh / 2.0 - 2.0 * s, 7.0 * s) {
            self.pixmap.stroke_path(&c, &paint, &Stroke { width: 2.0 * s, ..Stroke::default() }, Transform::identity(), None);
        }
        let mut pb = PathBuilder::new();
        pb.move_to(fx + 27.0 * s, fy + fh / 2.0 + 3.0 * s);
        pb.line_to(fx + 32.0 * s, fy + fh / 2.0 + 8.0 * s);
        if let Some(p) = pb.finish() {
            self.pixmap.stroke_path(&p, &paint, &Stroke { width: 2.4 * s, ..Stroke::default() }, Transform::identity(), None);
        }

        // ---- Text, by colour.
        let r = |x: f32, y: f32, w: f32, h: f32| RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 };
        let mut primary = Vec::new();
        let mut dim = Vec::new();
        let qx = fx + 44.0 * s;
        if v.query.is_empty() {
            dim.push(TextRun { text: v.placeholder.clone(), rect: r(qx, fy, fw - 150.0 * s, fh), px: 17.0, bold: false, mono: false, right: false });
        } else {
            primary.push(TextRun { text: format!("{}\u{258F}", v.query), rect: r(qx, fy, fw - 150.0 * s, fh), px: 18.0, bold: false, mono: false, right: false });
        }
        dim.push(TextRun { text: v.counter.clone(), rect: r(fx + fw - 140.0 * s, fy, 128.0 * s, fh), px: 12.5, bold: false, mono: false, right: true });
        if v.items.is_empty() {
            dim.push(TextRun { text: v.empty_text.clone(), rect: r(pad + 14.0 * s, list_top, w - 2.0 * pad, row_h), px: 14.0, bold: false, mono: false, right: false });
        }
        let mut icons = Vec::new();
        for (row, (i, it)) in visible.iter().enumerate() {
            let y = list_top + row as f32 * row_h;
            let lx = pad + 52.0 * s;
            let right_w = 150.0 * s;
            let has_detail = !it.detail.is_empty();
            let label_y = if has_detail { y + 5.0 * s } else { y };
            let label_h = if has_detail { 24.0 * s } else { row_h };
            primary.push(TextRun { text: it.label.clone(), rect: r(lx, label_y, w - lx - right_w - pad, label_h), px: 15.5, bold: *i == v.selected, mono: false, right: false });
            if has_detail {
                dim.push(TextRun { text: it.detail.clone(), rect: r(lx, y + 26.0 * s, w - lx - right_w - pad, 20.0 * s), px: 12.0, bold: false, mono: false, right: false });
            }
            if let Some(hk) = it.hotkey.as_ref().filter(|h| !h.is_empty()) {
                dim.push(TextRun { text: hk.clone(), rect: r(w - pad - right_w, y, right_w - 34.0 * s, row_h), px: 12.0, bold: false, mono: true, right: true });
            }
            if v.numbers && row < 9 {
                dim.push(TextRun { text: format!("{}", row + 1), rect: r(w - pad - 28.0 * s, y, 18.0 * s, row_h), px: 13.0, bold: true, mono: false, right: true });
            }
            match &it.icon {
                Some(ic) if !ic.trim().is_empty() => icons.push((ic.clone(), pad + 26.0 * s, y + row_h / 2.0)),
                _ => {
                    let initials: String = it.label.chars().filter(|c| c.is_alphanumeric()).take(2).collect::<String>().to_uppercase();
                    primary.push(TextRun { text: initials, rect: r(pad + 10.0 * s, y, 34.0 * s, row_h), px: 14.0, bold: true, mono: false, right: false });
                }
            }
        }
        dim.push(TextRun { text: v.hints.clone(), rect: r(pad + 4.0 * s, ph - 34.0 * s, w - 2.0 * pad, 26.0 * s), px: 12.0, bold: false, mono: false, right: false });
        self.text(&primary, text_rgb, 1.0);
        self.text(&dim, muted, 1.0);
        for (ic, x, y) in icons {
            self.icon(&ic, x, y, (30.0 * s) as u32);
        }
    }

    fn present(&mut self, hwnd: HWND, pos: POINT, opacity: f32) {
        let n = (self.w * self.h * 4) as usize;
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, n) };
        for (d, p) in dst.chunks_exact_mut(4).zip(self.pixmap.data().chunks_exact(4)) {
            d[0] = p[2];
            d[1] = p[1];
            d[2] = p[0];
            d[3] = p[3];
        }
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (opacity.clamp(0.3, 1.0) * 255.0) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let sz = SIZE { cx: self.w as i32, cy: self.h as i32 };
        let src = POINT { x: 0, y: 0 };
        unsafe {
            let screen = GetDC(None);
            let _ = UpdateLayeredWindow(hwnd, Some(screen), Some(&pos), Some(&sz), Some(self.dc), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
            ReleaseDC(None, screen);
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), pos.x, pos.y, self.w as i32, self.h as i32, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Draw a view off screen (tests and screenshots); returns RGBA premultiplied.
pub fn render_offscreen(v: &SearchView, style: &SearchStyle) -> (u32, u32, Vec<u8>) {
    let (mut p, _) = Painter::place(style);
    p.draw(v, style);
    (p.w, p.h, p.pixmap.data().to_vec())
}
