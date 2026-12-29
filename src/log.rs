//! Tiny append-only log file (the tray app has no console).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static LOG: Mutex<Option<File>> = Mutex::new(None);

/// Open (and if over 1 MB, restart) the log file. Also mirrors to stderr.
pub fn init(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let too_big = std::fs::metadata(path).map(|m| m.len() > 1_000_000).unwrap_or(false);
    let file = OpenOptions::new()
        .create(true)
        .append(!too_big)
        .write(true)
        .truncate(too_big)
        .open(path)
        .ok();
    if let Ok(mut g) = LOG.lock() {
        *g = file;
    }
}

pub fn write(msg: &str) {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    let line = format!("[{}] {msg}\n", clock(secs));
    eprint!("{line}");
    if let Ok(mut g) = LOG.lock() {
        if let Some(f) = g.as_mut() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }
}

/// UTC wall-clock time of day, with milliseconds (good enough to line events up).
fn clock(secs: f64) -> String {
    let day = secs % 86_400.0;
    let h = (day / 3600.0) as u32;
    let m = ((day % 3600.0) / 60.0) as u32;
    let s = day % 60.0;
    format!("{h:02}:{m:02}:{s:06.3} UTC")
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(&format!($($arg)*)) };
}
