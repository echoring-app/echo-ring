//! End-to-end wheel check: holds Mouse4 (via SendInput), optionally scrolls to
//! the next page, moves the mouse, saves a screenshot of the overlay as BMP,
//! then releases. Echo Ring's log tells which slot was played.
//!   wheel_test <dx> <dy> <scroll_pages> <out.bmp>
use std::time::{Duration, Instant};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowRect};
use windows::core::w;

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) -> INPUT {
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, ..Default::default() } } }
}
fn send(i: &[INPUT]) {
    unsafe { SendInput(i, std::mem::size_of::<INPUT>() as i32) };
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (dx, dy, scroll): (i32, i32, i32) = (a[0].parse().unwrap(), a[1].parse().unwrap(), a[2].parse().unwrap());
    let t0 = Instant::now();
    send(&[mouse(MOUSEEVENTF_XDOWN, 0, 0, 1)]);
    std::thread::sleep(Duration::from_millis(120));
    for _ in 0..scroll {
        send(&[mouse(MOUSEEVENTF_WHEEL, 0, 0, -120)]);
        std::thread::sleep(Duration::from_millis(60));
    }
    for _ in 0..10 {
        send(&[mouse(MOUSEEVENTF_MOVE, dx / 10, dy / 10, 0)]);
        std::thread::sleep(Duration::from_millis(15));
    }
    std::thread::sleep(Duration::from_millis(250));
    unsafe {
        if let Ok(h) = FindWindowW(w!("EchoRingOverlay"), None) {
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            let (wd, ht) = (r.right - r.left, r.bottom - r.top);
            println!("overlay at {},{} size {}x{}", r.left, r.top, wd, ht);
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, wd, ht);
            let old = SelectObject(mem, bmp.into());
            let _ = BitBlt(mem, 0, 0, wd, ht, Some(screen), r.left, r.top, SRCCOPY);
            let mut bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: wd, biHeight: ht, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
            let mut px = vec![0u8; (wd * ht * 4) as usize];
            GetDIBits(mem, bmp, 0, ht as u32, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
            SelectObject(mem, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            let mut f = Vec::new();
            let size = 54 + px.len() as u32;
            f.extend(b"BM"); f.extend(size.to_le_bytes()); f.extend([0u8; 4]); f.extend(54u32.to_le_bytes());
            f.extend(40u32.to_le_bytes()); f.extend(wd.to_le_bytes()); f.extend(ht.to_le_bytes()); f.extend(1u16.to_le_bytes()); f.extend(32u16.to_le_bytes());
            f.extend([0u8; 24]); f.extend(&px);
            std::fs::write(&a[3], f).unwrap();
        } else {
            println!("overlay window not found");
        }
    }
    send(&[mouse(MOUSEEVENTF_XUP, 0, 0, 1)]);
    println!("held for {:?}", t0.elapsed());
}
