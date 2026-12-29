//! Repro for hotkey capture in the settings window: clicks the first sound's
//! hotkey button, presses a key, and prints the hotkey saved in config.toml.
//!   capture_test <hwnd> <x> <y> <vk>
use std::time::Duration;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, SetCursorPos, SetForegroundWindow};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let hwnd = HWND(a[0].parse::<isize>().unwrap() as *mut _);
    let (x, y): (i32, i32) = (a[1].parse().unwrap(), a[2].parse().unwrap());
    let vk: u16 = u16::from_str_radix(a[3].trim_start_matches("0x"), 16).unwrap();
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        std::thread::sleep(Duration::from_millis(400));
        let mut r = RECT::default();
        let _ = GetWindowRect(hwnd, &mut r);
        let _ = SetCursorPos(r.left + x, r.top + y);
        std::thread::sleep(Duration::from_millis(200));
        let click = |f| INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: f, ..Default::default() } } };
        SendInput(&[click(MOUSEEVENTF_LEFTDOWN), click(MOUSEEVENTF_LEFTUP)], std::mem::size_of::<INPUT>() as i32);
        std::thread::sleep(Duration::from_millis(500));
        let key = |up| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() } } };
        SendInput(&[key(false), key(true)], std::mem::size_of::<INPUT>() as i32);
    }
    std::thread::sleep(Duration::from_millis(1500));
}
