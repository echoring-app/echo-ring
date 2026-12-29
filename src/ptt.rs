//! Push-to-talk auto-press: holds the game's PTT key while a sound plays into
//! the virtual mic, so games that only transmit on PTT send the sound.
//!
//! Uses `SendInput` (an ordinary synthetic key press, the same as a macro
//! keyboard); nothing touches the game process. Our own input hook ignores
//! these presses thanks to [`INJECT_TAG`].

use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, SendInput,
    VIRTUAL_KEY,
};

use crate::hotkey::{Hotkey, MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_WIN, Trigger};

/// Marks input synthesised by Echo Ring ("SWHL"), so our hook skips it.
pub const INJECT_TAG: usize = 0x5357_484C;

pub struct PushToTalk {
    key: Option<Hotkey>,
    tail: Duration,
    held: bool,
    last_active: Instant,
}

impl PushToTalk {
    pub fn new() -> Self {
        Self { key: None, tail: Duration::from_millis(300), held: false, last_active: Instant::now() }
    }

    /// `None` disables it (and releases the key if it is held).
    pub fn configure(&mut self, key: Option<Hotkey>, tail_ms: u32) {
        if self.key != key {
            self.release();
        }
        self.key = key;
        self.tail = Duration::from_millis(tail_ms as u64);
    }

    pub fn is_held(&self) -> bool {
        self.held
    }

    /// A sound just started on the virtual mic.
    pub fn sound_started(&mut self) {
        self.last_active = Instant::now();
        if !self.held {
            if let Some(k) = self.key {
                send(k, true);
                self.held = true;
            }
        }
    }

    /// Call regularly with the number of voices playing into the virtual mic.
    pub fn update(&mut self, mic_voices: u32) {
        if !self.held {
            return;
        }
        let now = Instant::now();
        if mic_voices > 0 {
            self.last_active = now;
        } else if now.duration_since(self.last_active) >= self.tail {
            self.release();
        }
    }

    pub fn release(&mut self) {
        if self.held {
            if let Some(k) = self.key {
                send(k, false);
            }
            self.held = false;
        }
    }
}

impl Default for PushToTalk {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PushToTalk {
    fn drop(&mut self) {
        self.release();
    }
}

fn key_input(vk: u16, down: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP },
                time: 0,
                dwExtraInfo: INJECT_TAG,
            },
        },
    }
}

fn mouse_input(button: u8, down: bool) -> INPUT {
    let (flags, data): (MOUSE_EVENT_FLAGS, i32) = match (button, down) {
        (1, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (1, false) => (MOUSEEVENTF_LEFTUP, 0),
        (2, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (2, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (3, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (3, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (b, true) => (MOUSEEVENTF_XDOWN, if b == 4 { 1 } else { 2 }),
        (b, false) => (MOUSEEVENTF_XUP, if b == 4 { 1 } else { 2 }),
    };
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: INJECT_TAG },
        },
    }
}

/// Press (`down`) or release a whole hotkey, modifiers included.
fn send(k: Hotkey, down: bool) {
    let mods: Vec<u16> = [(MOD_CTRL, 0xA2u16), (MOD_ALT, 0xA4), (MOD_SHIFT, 0xA0), (MOD_WIN, 0x5B)]
        .iter()
        .filter(|(m, _)| k.mods & m != 0)
        .map(|(_, vk)| *vk)
        .collect();
    let mut seq = Vec::new();
    if down {
        seq.extend(mods.iter().map(|&vk| key_input(vk, true)));
    }
    seq.push(match k.trigger {
        Trigger::Key(vk) => key_input(vk, down),
        Trigger::Mouse(b) => mouse_input(b, down),
    });
    if !down {
        seq.extend(mods.iter().rev().map(|&vk| key_input(vk, false)));
    }
    unsafe {
        SendInput(&seq, std::mem::size_of::<INPUT>() as i32);
    }
}
