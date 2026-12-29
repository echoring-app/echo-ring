//! Shareable boards: a `.echoring` file holds sounds (the audio files themselves,
//! with their names, icons, volumes, trims, tags...), wheel pages and random
//! hotkeys, so a friend can import them in one go.
//!
//! Format: "ERBD", u32 version, u32 count, then `count` entries of
//! (u16 name length, UTF-8 name, u32 data length, data). The first entry is
//! `board.toml` (the [`Manifest`]); the others are `sounds/<file>`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::config::{Config, MAX_WHEEL_PAGES, RandomHotkey, SoundEntry, WheelPage};

const MAGIC: &[u8; 4] = b"ERBD";
const VERSION: u32 = 1;
/// Refuse absurd files (a board is a handful of short clips).
const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_SOUNDS: usize = 2000;
const EXTENSIONS: [&str; 5] = ["mp3", "wav", "ogg", "opus", "flac"];

/// A plain name that Windows keeps as it is: no folder, no device (CON, NUL...), nothing it would
/// cut off or refuse.
pub fn is_safe_name(name: &str) -> bool {
    if name.is_empty() || name.encode_utf16().count() > 240 || name.starts_with('.') || name.ends_with(['.', ' ']) {
        return false;
    }
    if name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let numbered = ["COM", "LPT"].iter().any(|d| stem.strip_prefix(d).is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit() || matches!(c, '\u{B9}' | '\u{B2}' | '\u{B3}'))));
    !numbered && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
}

/// Only sounds may come out of a board: it can be from anybody.
fn is_safe_sound(name: &str) -> bool {
    is_safe_name(name) && Path::new(name).extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Manifest {
    pub name: String,
    pub made_with: String,
    pub sounds: Vec<SoundEntry>,
    pub pages: Vec<WheelPage>,
    pub randoms: Vec<RandomHotkey>,
}

pub struct Board {
    pub manifest: Manifest,
    /// "sounds/<file>" -> bytes
    pub files: HashMap<String, Vec<u8>>,
}

impl Board {
    pub fn total_bytes(&self) -> u64 {
        self.files.values().map(|f| f.len() as u64).sum()
    }
}

/// What to put in a board.
pub struct ExportChoice<'a> {
    pub name: &'a str,
    pub sound_ids: Vec<String>,
    pub pages: Vec<usize>,
}

/// Sounds a choice really contains: the chosen ones plus every sound used by the chosen pages.
pub fn sounds_in(cfg: &Config, choice: &ExportChoice) -> Vec<String> {
    let mut ids: Vec<String> = choice.sound_ids.clone();
    for &p in &choice.pages {
        if let Some(page) = cfg.wheel.pages.get(p) {
            for s in &page.slots {
                if cfg.sound(s).is_some() && !ids.contains(s) {
                    ids.push(s.clone());
                }
            }
        }
    }
    ids
}

/// Write a board. `resolve` turns a sound path into a file on disk. Returns (sounds, bytes).
pub fn export(out: &Path, cfg: &Config, choice: &ExportChoice, resolve: impl Fn(&str) -> PathBuf) -> Result<(usize, u64), Error> {
    let (sounds, buf) = export_bytes(cfg, choice, resolve)?;
    let tmp = out.with_extension("echoring.part");
    std::fs::write(&tmp, &buf)?;
    std::fs::rename(&tmp, out)?;
    Ok((sounds, buf.len() as u64))
}

/// The same in memory: the number of sounds and the file.
pub fn export_bytes(cfg: &Config, choice: &ExportChoice, resolve: impl Fn(&str) -> PathBuf) -> Result<(usize, Vec<u8>), Error> {
    let ids = sounds_in(cfg, choice);
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut sounds = Vec::new();
    let mut used_names: HashMap<String, usize> = HashMap::new();
    for id in &ids {
        let Some(s) = cfg.sound(id) else { continue };
        let file = resolve(&s.path);
        let data = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let base = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| format!("{id}.mp3"));
        let n = used_names.entry(base.to_lowercase()).or_insert(0);
        *n += 1;
        let fname = if *n == 1 { base } else { format!("{n}-{base}") };
        let mut e = s.clone();
        e.path = format!("sounds/{fname}");
        e.favorite = false;
        sounds.push(e);
        entries.push((format!("sounds/{fname}"), data));
    }
    let pages: Vec<WheelPage> = choice
        .pages
        .iter()
        .filter_map(|&p| cfg.wheel.pages.get(p).cloned())
        .map(|mut p| {
            // Keep slots that point to exported sounds or to built-in actions.
            for s in &mut p.slots {
                if !(s.starts_with('@') || ids.contains(s)) {
                    s.clear();
                }
            }
            p.hotkey = None;
            p
        })
        .collect();
    let tags: Vec<String> = sounds.iter().flat_map(|s| s.tags.clone()).collect();
    let randoms = cfg.randoms.iter().filter(|r| tags.iter().any(|t| t.eq_ignore_ascii_case(&r.tag))).cloned().collect();
    let manifest = Manifest { name: choice.name.to_string(), made_with: format!("Echo Ring {}", env!("CARGO_PKG_VERSION")), sounds, pages, randoms };
    let toml = toml::to_string(&manifest).map_err(|e| format!("board: {e}"))?;
    entries.insert(0, ("board.toml".into(), toml.into_bytes()));

    let mut buf = Vec::new();
    buf.extend_from_slice(MAGIC);
    buf.extend_from_slice(&VERSION.to_le_bytes());
    buf.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (name, data) in &entries {
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(name.as_bytes());
        buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
        buf.extend_from_slice(data);
    }
    Ok((manifest.sounds.len(), buf))
}

pub fn read(path: &Path) -> Result<Board, Error> {
    let len = std::fs::metadata(path)?.len();
    if len > MAX_BYTES {
        return Err("this board file is too large".into());
    }
    read_bytes(&std::fs::read(path)?)
}

/// The same from memory (a board that was downloaded).
pub fn read_bytes(b: &[u8]) -> Result<Board, Error> {
    if b.len() as u64 > MAX_BYTES {
        return Err("this board file is too large".into());
    }
    let bad = || -> Error { "not an Echo Ring board, or the file is damaged".into() };
    if b.len() < 12 || &b[..4] != MAGIC {
        return Err(bad());
    }
    let u32_at = |i: usize| -> Option<u32> { Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?)) };
    if u32_at(4).ok_or_else(bad)? > VERSION {
        return Err("this board was made by a newer Echo Ring: update first".into());
    }
    let count = u32_at(8).ok_or_else(bad)? as usize;
    let mut pos = 12;
    let mut files = HashMap::new();
    let mut manifest = None;
    for _ in 0..count {
        let n = u16::from_le_bytes(b.get(pos..pos + 2).ok_or_else(bad)?.try_into().map_err(|_| bad())?) as usize;
        let name = std::str::from_utf8(b.get(pos + 2..pos + 2 + n).ok_or_else(bad)?).map_err(|_| bad())?.to_string();
        pos += 2 + n;
        let len = u32_at(pos).ok_or_else(bad)? as usize;
        let data = b.get(pos + 4..pos + 4 + len).ok_or_else(bad)?.to_vec();
        pos += 4 + len;
        if name == "board.toml" {
            let text = String::from_utf8(data).map_err(|_| bad())?;
            manifest = Some(toml::from_str::<Manifest>(&text).map_err(|e| format!("board: {e}"))?);
        } else if let Some(f) = name.strip_prefix("sounds/") {
            // Never write outside the import folder, and never anything but a sound.
            if is_safe_sound(f) {
                files.insert(name, data);
            }
        }
        if files.len() > MAX_SOUNDS {
            return Err("this board has too many sounds".into());
        }
    }
    let mut manifest = manifest.ok_or_else(bad)?;
    // What the import window lists is what would be added.
    manifest.sounds.retain(|s| files.contains_key(&s.path));
    if manifest.sounds.len() > MAX_SOUNDS {
        return Err("this board has too many sounds".into());
    }
    // Every entry gets its own copy: many entries for one large file could fill the disk.
    if manifest.sounds.iter().map(|s| files[&s.path].len() as u64).sum::<u64>() > MAX_BYTES {
        return Err("this board is too large".into());
    }
    Ok(Board { manifest, files })
}

#[derive(Debug, Default, PartialEq)]
pub struct ImportReport {
    pub sounds_added: usize,
    pub sounds_already_there: usize,
    pub pages_added: usize,
    pub hotkeys_kept: usize,
}

/// Add a board to `cfg`: its files go to `dest` (a new folder), sounds get fresh ids,
/// wheel pages are appended. Hotkeys are kept only if asked and not already in use.
pub fn import(board: &Board, cfg: &mut Config, dest: &Path, with_hotkeys: bool, resolve: impl Fn(&str) -> PathBuf) -> Result<ImportReport, Error> {
    let mut report = ImportReport::default();
    let mut id_map: HashMap<String, String> = HashMap::new();
    std::fs::create_dir_all(dest)?;
    let used = |cfg: &Config, h: &str| cfg.hotkey_uses().iter().any(|(k, _)| crate::hotkey::Hotkey::parse(h).is_ok_and(|x| x == *k));
    for s in &board.manifest.sounds {
        let Some(data) = board.files.get(&s.path) else { continue };
        // Same name and same file size already here: reuse it.
        if let Some(existing) = cfg.sounds.iter().find(|e| e.label() == s.label() && std::fs::metadata(resolve(&e.path)).is_ok_and(|m| m.len() == data.len() as u64)) {
            id_map.insert(s.id.clone(), existing.id.clone());
            report.sounds_already_there += 1;
            continue;
        }
        let fname = s.path.trim_start_matches("sounds/");
        let mut target = dest.join(fname);
        let mut n = 2;
        while target.exists() {
            target = dest.join(format!("{n}-{fname}"));
            n += 1;
        }
        std::fs::write(&target, data)?;
        let mut e = s.clone();
        e.id = cfg.unique_sound_id(s.label());
        e.path = target.to_string_lossy().into_owned();
        e.hotkey = match (&s.hotkey, with_hotkeys) {
            (Some(h), true) if !used(cfg, h) => {
                report.hotkeys_kept += 1;
                Some(h.clone())
            }
            _ => None,
        };
        id_map.insert(s.id.clone(), e.id.clone());
        cfg.sounds.push(e);
        report.sounds_added += 1;
    }
    for p in &board.manifest.pages {
        if cfg.wheel.pages.len() >= MAX_WHEEL_PAGES {
            break;
        }
        let mut page = p.clone();
        page.slots = p
            .slots
            .iter()
            .map(|s| if s.starts_with('@') { s.clone() } else { id_map.get(s).cloned().unwrap_or_default() })
            .collect();
        let base = if page.name.trim().is_empty() { board.manifest.name.clone() } else { page.name.clone() };
        let mut name = base.clone();
        let mut n = 2;
        while cfg.wheel.pages.iter().any(|x| x.name.eq_ignore_ascii_case(&name)) {
            name = format!("{base} {n}");
            n += 1;
        }
        page.name = name;
        page.hotkey = None;
        cfg.wheel.pages.push(page);
        report.pages_added += 1;
    }
    for r in &board.manifest.randoms {
        if with_hotkeys && !r.hotkey.is_empty() && !used(cfg, &r.hotkey) && !cfg.randoms.iter().any(|x| x.tag.eq_ignore_ascii_case(&r.tag)) {
            cfg.randoms.push(r.clone());
            report.hotkeys_kept += 1;
        }
    }
    // Volumes, effects and so on back within their limits, whatever the board says.
    cfg.sanitize();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_then_import_round_trip() {
        let dir = std::env::temp_dir().join(format!("echo-ring-board-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/airhorn.mp3"), vec![1u8; 1000]).unwrap();
        std::fs::write(dir.join("src/bruh.wav"), vec![2u8; 500]).unwrap();
        let mut cfg = Config::default();
        cfg.sounds.push(SoundEntry { id: "airhorn".into(), path: "src/airhorn.mp3".into(), hotkey: Some("Ctrl+Num1".into()), icon: Some("om:1F4E2".into()), trim_start_ms: 120, tags: vec!["meme".into()], ..Default::default() });
        cfg.sounds.push(SoundEntry { id: "bruh".into(), path: "src/bruh.wav".into(), tags: vec!["meme".into()], ..Default::default() });
        cfg.wheel.pages.push(WheelPage { name: "Memes".into(), slots: vec!["airhorn".into(), "@stop".into(), "@random:meme".into()], hotkey: None });
        let resolve = |p: &str| dir.join(p);
        let out = dir.join("memes.echoring");
        let (n, bytes) = export(&out, &cfg, &ExportChoice { name: "Memes", sound_ids: vec!["bruh".into()], pages: vec![0] }, resolve).unwrap();
        assert_eq!(n, 2, "bruh chosen + airhorn from the page");
        assert!(bytes > 1500);

        let board = read(&out).unwrap();
        assert_eq!(board.manifest.name, "Memes");
        assert_eq!(board.files.len(), 2);

        // Import into an empty config.
        let mut other = Config::default();
        let r = import(&board, &mut other, &dir.join("imported"), true, |p: &str| PathBuf::from(p)).unwrap();
        assert_eq!(r.sounds_added, 2);
        assert_eq!(r.pages_added, 1);
        assert_eq!(r.hotkeys_kept, 1);
        let a = other.sounds.iter().find(|s| s.icon.as_deref() == Some("om:1F4E2")).unwrap();
        assert_eq!(a.trim_start_ms, 120);
        assert!(Path::new(&a.path).exists());
        assert_eq!(other.wheel.pages[0].slots[0], a.id, "slots point at the new ids");
        assert_eq!(other.wheel.pages[0].slots[1], "@stop");
        assert_eq!(other.wheel.pages[0].slots[2], "@random:meme");

        // Importing again: same sounds are reused, the page gets a new name, hotkey not reused.
        let r2 = import(&board, &mut other, &dir.join("imported2"), true, |p: &str| PathBuf::from(p)).unwrap();
        assert_eq!(r2.sounds_already_there, 2);
        assert_eq!(r2.sounds_added, 0);
        assert_eq!(other.wheel.pages[1].name, "Memes 2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_sounds_with_plain_names() {
        for ok in ["a.mp3", "\u{E9}t\u{E9} 2.WAV", "console.ogg", "com10.flac", "a.b.opus", "macron, \u{AB}la\u{BB}.mp3"] {
            assert!(is_safe_sound(ok), "{ok}");
        }
        for no in ["", ".mp3", "a", "a.exe", "a.mp3.lnk", "a.mp3 ", "a.mp3.", "../a.mp3", "x\\a.mp3", "c:a.mp3", "a.mp3:x.mp3", "CON.mp3", "nul .mp3", "Lpt1.wav", "com\u{B9}.ogg", "conin$.mp3", "a?.mp3", "a\n.mp3"] {
            assert!(!is_safe_sound(no), "{no}");
        }
        assert!(!is_safe_sound(&format!("{}.mp3", "a".repeat(250))));
    }

    #[test]
    fn hostile_board_adds_only_its_sounds() {
        let entry = |path: &str| SoundEntry { id: path.into(), path: path.into(), name: Some(path.into()), volume: f32::INFINITY, ..Default::default() };
        let manifest = Manifest { name: "x".into(), sounds: ["sounds/ok.mp3", "sounds/run.exe", "sounds/../up.mp3", "C:/Windows/win.ini", "sounds/missing.mp3"].map(entry).to_vec(), ..Default::default() };
        let mut b = Vec::new();
        b.extend_from_slice(MAGIC);
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&4u32.to_le_bytes());
        for (name, data) in [("board.toml", toml::to_string(&manifest).unwrap().into_bytes()), ("sounds/ok.mp3", vec![1; 9]), ("sounds/run.exe", vec![2; 9]), ("sounds/../up.mp3", vec![3; 9])] {
            b.extend_from_slice(&(name.len() as u16).to_le_bytes());
            b.extend_from_slice(name.as_bytes());
            b.extend_from_slice(&(data.len() as u32).to_le_bytes());
            b.extend_from_slice(&data);
        }
        let board = read_bytes(&b).unwrap();
        assert_eq!(board.manifest.sounds.len(), 1);
        assert_eq!(board.files.len(), 1);
        for cut in 0..b.len() {
            let _ = read_bytes(&b[..cut]); // must not panic
        }
        let dir = std::env::temp_dir().join(format!("echo-ring-board-hostile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = Config::default();
        import(&board, &mut cfg, &dir, true, |p: &str| PathBuf::from(p)).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert!(cfg.sounds[0].volume.is_finite());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_bad_files() {
        let dir = std::env::temp_dir().join(format!("echo-ring-board-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x.echoring");
        std::fs::write(&f, b"hello").unwrap();
        assert!(read(&f).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
