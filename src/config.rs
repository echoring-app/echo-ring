//! Human-readable TOML settings, stored in `%APPDATA%\Echo Ring\config.toml`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::hotkey::Hotkey;
use crate::mixer::{PlayMode, Route};
use crate::soundfx::SoundFx;
use crate::voicefx::LiveVoice;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub audio: AudioConfig,
    pub noise_reduction: NoiseReductionConfig,
    pub voice: VoiceConfig,
    pub live_voices: LiveVoicesConfig,
    pub hotkeys: HotkeysConfig,
    pub ptt: PttConfig,
    pub replay: ReplayConfig,
    /// Hotkeys that play a random sound from a tag.
    pub randoms: Vec<RandomHotkey>,
    pub setup: SetupConfig,
    pub wheel: WheelConfig,
    pub quick_search: QuickSearchConfig,
    pub sounds: Vec<SoundEntry>,
}

/// Quick Search: a hotkey opens a search box over the game to find and play a sound.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuickSearchConfig {
    pub enabled: bool,
    pub hotkey: String,
    /// "top", "center" or "mouse".
    pub position: String,
    /// Rows shown, 5 to 12.
    pub results: u32,
    /// Before typing: "favorites", "recent" or "most".
    pub empty_shows: String,
    /// What Enter does: "everyone" or "me" (Shift+Enter does the other).
    pub enter_plays: String,
    pub close_after_play: bool,
    pub search_tags: bool,
    pub search_files: bool,
    /// "s", "m" or "l".
    pub size: String,
    /// 0.3 to 1.0.
    pub opacity: f32,
    pub lock_mouse: bool,
    /// Keys 1-9 play the matching row.
    pub number_keys: bool,
    /// Stop all, save replay, random from a tag... as results.
    pub include_actions: bool,
    /// Last replay, save replay, stop all... on top of the list before anything is typed.
    pub empty_actions: bool,
}

impl Default for QuickSearchConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hotkey: "Ctrl+Space".into(),
            position: "top".into(),
            results: 8,
            empty_shows: "favorites".into(),
            enter_plays: "everyone".into(),
            close_after_play: true,
            search_tags: true,
            search_files: false,
            size: "m".into(),
            opacity: 0.95,
            lock_mouse: true,
            number_keys: true,
            include_actions: true,
            empty_actions: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    /// Capture device name (or part of it), or "default".
    pub mic_input: String,
    /// Playback device that receives mic + sounds (the virtual cable).
    pub mix_output: String,
    /// Headphones: playback device that receives the sounds only. "default" or "none".
    pub monitor_output: String,
    pub mic_volume: f32,
    pub mic_muted: bool,
    /// Global soundboard volume into the virtual mic.
    pub sounds_volume: f32,
    /// Global soundboard volume into the headphones.
    pub monitor_volume: f32,
    pub max_voices: usize,
    pub cache_mb: u32,
    /// Bring every sound to `loudness_target_lufs` (EBU R128): all of them, or none.
    pub normalize: bool,
    /// Loudness every sound is brought to when `normalize` is on.
    pub loudness_target_lufs: f32,
}

impl AudioConfig {
    /// Gain that brings a sound of this loudness to the target; 1.0 when normalising is off.
    pub fn loudness_gain(&self, lufs: Option<f32>) -> f32 {
        if self.normalize { crate::loudness::normalisation_gain(lufs, self.loudness_target_lufs) } else { 1.0 }
    }
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            mic_input: "default".into(),
            mix_output: "CABLE Input".into(),
            monitor_output: "default".into(),
            mic_volume: 1.0,
            mic_muted: false,
            sounds_volume: 1.0,
            monitor_volume: 0.7,
            max_voices: 8,
            cache_mb: 32,
            normalize: true,
            loudness_target_lufs: -16.0,
        }
    }
}

/// Removes background noise from the mic (not from the sounds).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoiseReductionConfig {
    pub enabled: bool,
    /// 0.0 (the original mic) to 1.0 (as clean as possible).
    pub strength: f32,
}

impl Default for NoiseReductionConfig {
    fn default() -> Self {
        Self { enabled: false, strength: 1.0 }
    }
}

/// How the mic sounds, after noise reduction (see `voice.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceConfig {
    /// Bring the voice to the same loudness as the sounds, whatever the mic.
    pub auto_level: bool,
    /// Clearer, fuller voice: tone, softer "s", compressor.
    pub studio: bool,
    /// 0.0 (nothing) to 1.0 (radio host).
    pub studio_strength: f32,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self { auto_level: false, studio: false, studio_strength: 0.8 }
    }
}

/// The keys of the live voices (see `voicefx.rs`). Which voice is on is not kept: Echo Ring always
/// starts with your normal voice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LiveVoicesConfig {
    /// The voice lasts while its key is held. Otherwise the key turns it on and off.
    pub hold: bool,
    pub robot: String,
    pub radio: String,
    pub deep: String,
    pub high: String,
    pub echo: String,
}

impl LiveVoicesConfig {
    /// The key field of a voice (None for the normal voice).
    pub fn key_mut(&mut self, v: LiveVoice) -> Option<&mut String> {
        match v {
            LiveVoice::Normal => None,
            LiveVoice::Robot => Some(&mut self.robot),
            LiveVoice::Radio => Some(&mut self.radio),
            LiveVoice::Deep => Some(&mut self.deep),
            LiveVoice::High => Some(&mut self.high),
            LiveVoice::Echo => Some(&mut self.echo),
        }
    }

    pub fn key(&self, v: LiveVoice) -> &str {
        match v {
            LiveVoice::Normal => "",
            LiveVoice::Robot => &self.robot,
            LiveVoice::Radio => &self.radio,
            LiveVoice::Deep => &self.deep,
            LiveVoice::High => &self.high,
            LiveVoice::Echo => &self.echo,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeysConfig {
    /// Fade out every playing sound. Empty = no hotkey.
    pub stop_all: String,
    /// Toggle the mic on/off in the virtual mic.
    pub mute_mic: String,
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self { stop_all: "Ctrl+Alt+S".into(), mute_mic: "Ctrl+Alt+M".into() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RandomHotkey {
    pub tag: String,
    pub hotkey: String,
}

/// State of the guided setup (kept across the restart VB-Cable needs).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SetupConfig {
    /// The VB-Cable installer was started: finish the setup after the restart.
    pub cable_pending: bool,
    /// Windows default devices before VB-Cable was installed (to put them back).
    pub prev_output_id: String,
    pub prev_output_name: String,
    pub prev_input_id: String,
    pub prev_input_name: String,
    /// The short tour of the window has been shown.
    pub tour_done: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplayConfig {
    pub enabled: bool,
    pub seconds: u32,
    pub bitrate_kbps: u32,
    pub include_mic: bool,
    pub hotkey: String,
    /// A second length with its own key, to choose how much to keep at the moment itself.
    pub long: bool,
    pub long_seconds: u32,
    pub long_hotkey: String,
    pub folder: String,
    /// Playback device whose sound is recorded ("default" = the Windows default output).
    pub source: String,
}

impl Default for ReplayConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            seconds: 5,
            bitrate_kbps: 192,
            include_mic: false,
            hotkey: "Ctrl+Alt+R".into(),
            long: true,
            long_seconds: 30,
            long_hotkey: "Ctrl+Alt+T".into(),
            folder: "Replays".into(),
            source: "default".into(),
        }
    }
}

impl ReplayConfig {
    /// Icon of "Save replay" / "Save long replay": the seconds in a ring that is full for the longer one.
    pub fn save_icon(&self, long: bool) -> String {
        let secs = if long { self.long_seconds } else { self.seconds };
        format!("act:{}:{secs}:{}", if long { "long" } else { "save" }, self.keep_seconds())
    }

    /// Seconds kept in memory: enough for both lengths.
    pub fn keep_seconds(&self) -> u32 {
        if self.long { self.seconds.max(self.long_seconds) } else { self.seconds }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WheelConfig {
    /// Hold to show the wheel, release to play the slot you aim at.
    pub hotkey: String,
    /// Wheel radius in pixels at 100 % display scaling.
    pub size: u32,
    /// 0.3 to 1.0.
    pub opacity: f32,
    /// Highlight colour, "#RRGGBB".
    pub color: String,
    /// Mouse travel (pixels) before a slot is selected.
    pub dead_zone: u32,
    /// Keep the mouse from moving the game camera / cursor while the wheel is open.
    pub lock_mouse: bool,
    /// A soft tick in your headphones when the aimed slot changes.
    pub hover_sound: bool,
    /// Open the wheel on the page it was on last time (otherwise on the first page).
    pub remember_page: bool,
    /// Pressing the wheel key opens the wheel and it stays open: left click plays the slot you aim
    /// at (as many times as you like), Esc or the wheel key closes it.
    pub stay_open: bool,
    /// Slots on each page, 6 to 14.
    pub slots: u32,
    /// Look: "midnight", "glass", "neon", "light", "retro", "candy".
    pub theme: String,
    pub label_size: u32,
    pub icon_size: u32,
    pub show_labels: bool,
    /// Centre circle size in % of the wheel radius (20 to 55).
    pub center_size: u32,
    /// Space between slots in pixels (0 to 10).
    pub gap: u32,
    /// "fill", "outline" or "glow".
    pub highlight: String,
    /// Keys that turn the pages while the wheel is open (the mouse wheel always works too).
    pub prev_page: String,
    pub next_page: String,
    pub pages: Vec<WheelPage>,
}

impl WheelConfig {
    /// Slots per page, always within 6..=14.
    pub fn slot_count(&self) -> usize {
        (self.slots as usize).clamp(crate::wheel::MIN_SLOTS, crate::wheel::MAX_SLOTS)
    }
}

impl Default for WheelConfig {
    fn default() -> Self {
        Self {
            hotkey: "Mouse3".into(),
            size: 220,
            opacity: 0.92,
            color: "#4FA3FF".into(),
            dead_zone: 40,
            lock_mouse: true,
            hover_sound: false,
            remember_page: true,
            stay_open: false,
            slots: WHEEL_SLOTS as u32,
            theme: "midnight".into(),
            label_size: 14,
            icon_size: 34,
            show_labels: true,
            center_size: 34,
            gap: 0,
            highlight: "fill".into(),
            prev_page: "Mouse1".into(),
            next_page: "Mouse2".into(),
            pages: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WheelPage {
    pub name: String,
    pub slots: Vec<String>,
    /// Optional: hold this to open the wheel directly on this page.
    pub hotkey: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundEntry {
    pub id: String,
    /// Shown first, and in the Favourites filter.
    pub favorite: bool,
    /// Non-destructive edit: play from `trim_start_ms` to `trim_end_ms` (0 = the end),
    /// with fades. The file itself is never changed.
    pub trim_start_ms: u32,
    pub trim_end_ms: u32,
    pub fade_in_ms: u32,
    pub fade_out_ms: u32,
    pub name: Option<String>,
    pub path: String,
    pub volume: f32,
    pub hotkey: Option<String>,
    pub tags: Vec<String>,
    /// Emoji or short text shown on the wheel above the name.
    pub icon: Option<String>,
    /// overlap | restart | toggle | hold
    pub mode: PlayMode,
    /// both | mic | monitor
    pub route: Route,
    /// Speed, pitch, bass, fried, reverb, reverse. The file itself is never changed.
    #[serde(skip_serializing_if = "SoundFx::is_none")]
    pub fx: SoundFx,
}

impl Default for SoundEntry {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: None,
            favorite: false,
            trim_start_ms: 0,
            trim_end_ms: 0,
            fade_in_ms: 0,
            fade_out_ms: 0,
            path: String::new(),
            volume: 1.0,
            hotkey: None,
            tags: Vec::new(),
            icon: None,
            mode: PlayMode::Overlap,
            route: Route::Both,
            fx: SoundFx::default(),
        }
    }
}

impl SoundEntry {
    /// Is it trimmed or faded?
    pub fn is_trimmed(&self) -> bool {
        self.trim_start_ms != 0 || self.trim_end_ms != 0 || self.fade_in_ms != 0 || self.fade_out_ms != 0
    }

    /// How long it plays, from the length of its file (without the tail of the reverb).
    pub fn played_ms(&self, file_ms: f32) -> f32 {
        let end = if self.trim_end_ms == 0 { file_ms } else { file_ms.min(self.trim_end_ms as f32) };
        (end - self.trim_start_ms as f32).max(0.0) / self.fx.speed.clamp(0.5, 2.0)
    }

    /// `file` plus every edit of this sound: two equal keys sound the same.
    pub fn edit_key(&self, file: &str) -> String {
        let mut key = file.to_string();
        if self.is_trimmed() {
            key += &format!("|{}-{}|{}-{}", self.trim_start_ms, self.trim_end_ms, self.fade_in_ms, self.fade_out_ms);
        }
        if !self.fx.is_none() {
            key += &format!("|{:?}", self.fx);
        }
        key
    }

    /// Display name: `name`, else the id.
    pub fn label(&self) -> &str {
        self.name.as_deref().filter(|n| !n.trim().is_empty()).unwrap_or(&self.id)
    }
}

/// Holds your push-to-talk key while a sound plays into the virtual mic, for
/// games that only transmit while PTT is held.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PttConfig {
    pub enabled: bool,
    /// The game's push-to-talk key, e.g. "V" or "Mouse5".
    pub key: String,
    /// Keep the key held this long after the last sound ends.
    pub tail_ms: u32,
}

impl Default for PttConfig {
    fn default() -> Self {
        Self { enabled: false, key: String::new(), tail_ms: 300 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub start_with_windows: bool,
    /// Small notification in the corner when a replay is saved or a live voice changes.
    pub notifications: bool,
    /// Look of the window: "light", "dark", or "" to follow Windows.
    pub theme: String,
    /// Order of the sounds list: one of [`SORTS`].
    pub sort: String,
    /// Favourites on top in "All sounds", whatever the order.
    pub favorites_first: bool,
    /// Hear your own mic in your headphones (a test; switched off when the window closes).
    pub hear_mic: bool,
    /// "en", "fr", or "" to follow the Windows language.
    pub language: String,
    /// The settings window asks GitHub for the latest version number, at most once a day.
    pub check_updates: bool,
    /// False until the first-run setup has been finished or skipped.
    pub setup_done: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self { start_with_windows: false, notifications: true, theme: String::new(), sort: "oldest".into(), favorites_first: true, hear_mic: false, language: String::new(), check_updates: true, setup_done: true }
    }
}

/// Orders of the sounds list. New sounds go to the end of `sounds`, so its order is the order added.
pub const SORTS: [&str; 7] = ["newest", "oldest", "name", "tag", "most", "recent", "length"];

/// Default slots per wheel page (the wheel can have 6 to 14).
pub const WHEEL_SLOTS: usize = 8;
pub const MAX_WHEEL_PAGES: usize = 10;
/// Wheel slot value that stops every sound instead of playing one (sound ids are slugs, never start with '@').
pub const STOP_ALL_SLOT: &str = "@stop";
/// Wheel slot value prefix: "@random:meme" plays a random sound tagged "meme".
pub const RANDOM_SLOT_PREFIX: &str = "@random:";
/// Wheel slot value that saves a replay (like the replay hotkey).
pub const SAVE_REPLAY_SLOT: &str = "@save-replay";
/// Wheel slot value that plays the newest saved replay.
pub const LAST_REPLAY_SLOT: &str = "@last-replay";
/// ... or save the longer replay.
pub const SAVE_LONG_REPLAY_SLOT: &str = "@save-replay-long";
/// Tag given to sounds added from a replay.
pub const REPLAY_TAG: &str = "replay";
/// Icons that Echo Ring draws itself (see `emoji::draw_action`).
pub const STOP_ICON: &str = "act:stop";
pub const REPLAY_ICON: &str = "act:last";

impl Config {
    /// `%APPDATA%\Echo Ring\config.toml`, falling back to `.\config.toml`.
    pub fn default_path() -> PathBuf {
        match std::env::var_os("APPDATA") {
            Some(appdata) => PathBuf::from(appdata).join("Echo Ring").join("config.toml"),
            None => PathBuf::from("config.toml"),
        }
    }

    pub fn parse(text: &str) -> Result<Self, Error> {
        let mut cfg: Config = toml::from_str(text).map_err(|e| format!("config: {e}"))?;
        cfg.sanitize();
        Ok(cfg)
    }

    pub fn to_toml(&self) -> Result<String, Error> {
        toml::to_string_pretty(self).map_err(|e| format!("config: {e}").into())
    }

    /// Load the config; a missing file gives the defaults.
    pub fn load(path: &Path) -> Result<Self, Error> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("cannot read {}: {e}", path.display()).into()),
        }
    }

    /// Write atomically (temp file + rename) so a crash never leaves a half-written file.
    pub fn save(&self, path: &Path) -> Result<(), Error> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
            }
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, self.to_toml()?).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        Ok(())
    }

    /// Clamp every value into its documented range.
    pub fn sanitize(&mut self) {
        let a = &mut self.audio;
        a.mic_volume = clamp_vol(a.mic_volume, 2.0);
        a.sounds_volume = clamp_vol(a.sounds_volume, 2.0);
        a.monitor_volume = clamp_vol(a.monitor_volume, 2.0);
        a.max_voices = a.max_voices.clamp(1, 32);
        a.cache_mb = a.cache_mb.clamp(8, 4096);
        if !a.loudness_target_lufs.is_finite() {
            a.loudness_target_lufs = -16.0;
        }
        a.loudness_target_lufs = a.loudness_target_lufs.clamp(-40.0, -6.0);
        let n = &mut self.noise_reduction;
        n.strength = if n.strength.is_finite() { n.strength.clamp(0.0, 1.0) } else { 1.0 };
        let v = &mut self.voice;
        v.studio_strength = if v.studio_strength.is_finite() { v.studio_strength.clamp(0.0, 1.0) } else { 0.8 };
        self.ptt.tail_ms = self.ptt.tail_ms.min(5000);
        if !matches!(self.general.theme.as_str(), "light" | "dark") {
            self.general.theme.clear();
        }
        if !SORTS.contains(&self.general.sort.as_str()) {
            self.general.sort = "oldest".into();
        }
        let r = &mut self.replay;
        r.seconds = r.seconds.clamp(1, 120);
        r.long_seconds = r.long_seconds.clamp(1, 120);
        r.bitrate_kbps = r.bitrate_kbps.clamp(128, 320);
        let w = &mut self.wheel;
        w.slots = w.slots.clamp(crate::wheel::MIN_SLOTS as u32, crate::wheel::MAX_SLOTS as u32);
        w.label_size = w.label_size.clamp(10, 22);
        w.icon_size = w.icon_size.clamp(20, 56);
        w.center_size = w.center_size.clamp(20, 55);
        w.gap = w.gap.min(10);
        if !crate::wheel::THEMES.contains(&w.theme.as_str()) {
            w.theme = "midnight".into();
        }
        if !matches!(w.highlight.as_str(), "fill" | "outline" | "glow") {
            w.highlight = "fill".into();
        }
        w.size = w.size.clamp(120, 500);
        w.opacity = if w.opacity.is_finite() { w.opacity.clamp(0.3, 1.0) } else { 0.92 };
        w.dead_zone = w.dead_zone.clamp(10, 200);
        if parse_color(&w.color).is_none() {
            w.color = "#4FA3FF".into();
        }
        let q = &mut self.quick_search;
        q.results = q.results.clamp(5, 12);
        q.opacity = if q.opacity.is_finite() { q.opacity.clamp(0.3, 1.0) } else { 0.95 };
        if !matches!(q.position.as_str(), "top" | "center" | "mouse") {
            q.position = "top".into();
        }
        if !matches!(q.empty_shows.as_str(), "favorites" | "recent" | "most") {
            q.empty_shows = "favorites".into();
        }
        if !matches!(q.enter_plays.as_str(), "everyone" | "me") {
            q.enter_plays = "everyone".into();
        }
        if !matches!(q.size.as_str(), "s" | "m" | "l") {
            q.size = "m".into();
        }
        self.sounds.iter_mut().for_each(|s| s.fx.sanitize());
        self.wheel.pages.truncate(MAX_WHEEL_PAGES);
        for p in &mut self.wheel.pages {
            // Grow to the slot count, never shrink: going back to more slots brings them back.
            let n = self.wheel.slots as usize;
            if p.slots.len() < n {
                p.slots.resize(n, String::new());
            }
            p.slots.truncate(crate::wheel::MAX_SLOTS);
        }
        for s in &mut self.sounds {
            s.volume = clamp_vol(s.volume, 2.0);
        }
    }

    /// The most recently added replay sound (replays are appended, so the last one tagged "replay").
    pub fn last_replay_id(&self) -> Option<&str> {
        self.sounds.iter().rev().find(|s| s.tags.iter().any(|t| t == REPLAY_TAG)).map(|s| s.id.as_str())
    }

    /// Every tag used by at least one sound, sorted.
    pub fn tags(&self) -> Vec<String> {
        let mut t: Vec<String> = self.sounds.iter().flat_map(|s| s.tags.iter().cloned()).filter(|t| !t.trim().is_empty()).collect();
        t.sort_by_key(|x| x.to_lowercase());
        t.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        t
    }

    /// Ids of the sounds with this tag.
    pub fn sounds_tagged(&self, tag: &str) -> Vec<&str> {
        self.sounds.iter().filter(|s| s.tags.iter().any(|t| t.eq_ignore_ascii_case(tag))).map(|s| s.id.as_str()).collect()
    }

    pub fn sound(&self, id: &str) -> Option<&SoundEntry> {
        self.sounds.iter().find(|s| s.id == id)
    }

    /// Every valid hotkey in use, with a description of what it does.
    pub fn hotkey_uses(&self) -> Vec<(Hotkey, String)> {
        let mut out = Vec::new();
        let mut add = |text: &str, what: String| {
            if let Ok(h) = Hotkey::parse(text) {
                out.push((h, what));
            }
        };
        add(&self.hotkeys.stop_all, "Stop all".into());
        add(&self.hotkeys.mute_mic, "Mute mic".into());
        add(&self.wheel.hotkey, "Wheel".into());
        if self.quick_search.enabled {
            add(&self.quick_search.hotkey, "Quick Search".into());
        }
        for (i, p) in self.wheel.pages.iter().enumerate() {
            if let Some(h) = &p.hotkey {
                add(h, format!("Wheel page {}", i + 1));
            }
        }
        if self.replay.enabled {
            add(&self.replay.hotkey, "Replay".into());
            if self.replay.long {
                add(&self.replay.long_hotkey, "Long replay".into());
            }
        }
        for v in LiveVoice::ALL {
            add(self.live_voices.key(v), v.label().into());
        }
        if self.ptt.enabled {
            add(&self.ptt.key, "Push-to-talk".into());
        }
        for s in &self.sounds {
            if let Some(h) = &s.hotkey {
                add(h, format!("Sound \"{}\"", s.label()));
            }
        }
        for r in &self.randoms {
            add(&r.hotkey, format!("Random \"{}\"", r.tag));
        }
        out
    }

    /// Hotkeys used by more than one action, with all their users.
    pub fn hotkey_conflicts(&self) -> HashMap<Hotkey, Vec<String>> {
        let mut map: HashMap<Hotkey, Vec<String>> = HashMap::new();
        for (h, what) in self.hotkey_uses() {
            map.entry(h).or_default().push(what);
        }
        map.retain(|_, v| v.len() > 1);
        map
    }

    /// A sound id derived from `name` that no other sound uses yet.
    pub fn unique_sound_id(&self, name: &str) -> String {
        let base = slugify(name);
        let base = if base.is_empty() { "sound".to_string() } else { base };
        let mut id = base.clone();
        let mut n = 2;
        while self.sounds.iter().any(|s| s.id == id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    }
}

/// "#RRGGBB" → (r, g, b)
pub fn parse_color(s: &str) -> Option<[u8; 3]> {
    let h = s.trim().strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// "Sad Trombone (HD).mp3" → "sad-trombone-hd-mp3"
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

fn clamp_vol(v: f32, max: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, max) } else { 1.0 }
}

#[cfg(test)]
mod release_013_tests {
    use super::*;

    #[test]
    fn save_icons_follow_the_settings() {
        let mut r = Config::default().replay;
        assert_eq!((r.save_icon(false).as_str(), r.save_icon(true).as_str()), ("act:save:5:30", "act:long:30:30"));
        (r.seconds, r.long_seconds) = (45, 20);
        assert_eq!((r.save_icon(false).as_str(), r.save_icon(true).as_str()), ("act:save:45:45", "act:long:20:45"));
        r.long = false;
        assert_eq!(r.save_icon(false), "act:save:45:45");
    }

    #[test]
    fn effects_voices_and_long_replay_are_saved() {
        let mut c = Config::default();
        c.sounds.push(SoundEntry { id: "a".into(), path: "a.mp3".into(), ..Default::default() });
        c.sounds.push(SoundEntry { id: "b".into(), path: "b.mp3".into(), fx: SoundFx { pitch: 5.0, reverse: true, ..Default::default() }, ..Default::default() });
        c.live_voices.robot = "F6".into();
        c.replay.long_seconds = 45;
        let text = c.to_toml().unwrap();
        assert_eq!(text.matches("[sounds.fx]").count(), 1, "sounds without effects stay short\n{text}");
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back, c);
        assert_eq!(back.replay.keep_seconds(), 45);
        assert_eq!(back.hotkey_conflicts().len(), 0);
        // Every edit gives another key, no edit gives the plain file.
        assert_eq!(c.sounds[0].edit_key("f"), "f");
        assert_ne!(c.sounds[1].edit_key("f"), "f");
    }

    #[test]
    fn an_older_file_gets_the_defaults() {
        let c: Config = toml::from_str("[replay]\nseconds = 7\n[[sounds]]\nid = \"a\"\npath = \"a.mp3\"\n").unwrap();
        assert!(c.replay.long && c.replay.seconds == 7 && c.replay.long_seconds == 30);
        assert!(c.sounds[0].fx.is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC_SKETCH: &str = r#"
[audio]
mic_input = "Microphone (NVIDIA Broadcast)"
mix_output = "CABLE Input (VB-Audio Virtual Cable)"
monitor_output = "default"

[replay]
enabled = true
seconds = 5
bitrate_kbps = 192
include_mic = false
hotkey = "Ctrl+Alt+R"

[wheel]
hotkey = "Mouse4"

[[wheel.pages]]
name = "Memes"
slots = ["airhorn", "bruh", "", "", "", "", "", "sad-trombone"]

[[sounds]]
id = "airhorn"
path = "sounds/airhorn.mp3"
volume = 0.8
hotkey = "Ctrl+Num1"
"#;

    #[test]
    fn parses_the_spec_sketch() {
        let c = Config::parse(SPEC_SKETCH).unwrap();
        assert_eq!(c.audio.mic_input, "Microphone (NVIDIA Broadcast)");
        assert_eq!(c.audio.mix_output, "CABLE Input (VB-Audio Virtual Cable)");
        assert_eq!(c.audio.max_voices, 8, "missing keys take defaults");
        assert_eq!(c.replay.seconds, 5);
        assert_eq!(c.wheel.pages[0].slots[7], "sad-trombone");
        let s = c.sound("airhorn").unwrap();
        assert_eq!(s.volume, 0.8);
        assert_eq!(s.hotkey.as_deref(), Some("Ctrl+Num1"));
    }

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn round_trips_through_toml() {
        let c = Config::parse(SPEC_SKETCH).unwrap();
        let text = c.to_toml().unwrap();
        assert_eq!(Config::parse(&text).unwrap(), c);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let c = Config::parse(
            "[audio]\nmic_volume = 9.0\nmax_voices = 0\n[replay]\nseconds = 500\nbitrate_kbps = 64\n\
             [[wheel.pages]]\nname = \"p\"\nslots = [\"a\"]\n[[sounds]]\nid = \"x\"\npath = \"x.wav\"\nvolume = -1.0\n",
        )
        .unwrap();
        assert_eq!(c.audio.mic_volume, 2.0);
        assert_eq!(c.audio.max_voices, 1);
        assert_eq!(c.replay.seconds, 120);
        assert_eq!(c.replay.bitrate_kbps, 128);
        assert_eq!(c.wheel.pages[0].slots.len(), WHEEL_SLOTS);
        assert_eq!(c.sounds[0].volume, 0.0);
    }

    #[test]
    fn invalid_toml_is_an_error() {
        assert!(Config::parse("[audio\nmic_input = ").is_err());
    }

    #[test]
    fn save_and_load() {
        let dir = std::env::temp_dir().join(format!("echo-ring-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut c = Config::default();
        c.audio.mic_input = "Microphone (NVIDIA Broadcast)".into();
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), c);
        assert_eq!(Config::load(&dir.join("missing.toml")).unwrap(), Config::default());
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod m3_tests {
    use super::*;

    #[test]
    fn new_sound_fields_parse_and_default() {
        let c = Config::parse(
            "[[sounds]]\nid = \"a\"\npath = \"a.wav\"\nmode = \"hold\"\nroute = \"monitor\"\nnormalize = false\n\
             [[sounds]]\nid = \"b\"\npath = \"b.wav\"\n[ptt]\nenabled = true\nkey = \"V\"\n",
        )
        .unwrap();
        assert_eq!(c.sounds[0].mode, PlayMode::Hold);
        assert_eq!(c.sounds[0].route, Route::Monitor);
        assert_eq!(c.sounds[1].mode, PlayMode::Overlap);
        assert_eq!(c.sounds[1].route, Route::Both);
        assert_eq!(c.ptt.key, "V");
        assert_eq!(c.audio.loudness_target_lufs, -16.0);
        assert!(Config::parse("[[sounds]]\nid=\"x\"\nmode = \"bogus\"\n").is_err());
    }

    #[test]
    fn normalize_is_one_setting_for_every_sound() {
        // Older configs had `normalize` on each sound: it is ignored, and not written again.
        let old = Config::parse("[[sounds]]\nid = \"a\"\npath = \"a.wav\"\nnormalize = false\n").unwrap();
        assert!(old.audio.normalize);
        assert_eq!(old.to_toml().unwrap().matches("normalize").count(), 1);
        let off = Config::parse("[audio]\nnormalize = false\n").unwrap();
        assert_eq!(off.audio.loudness_gain(Some(-30.0)), 1.0);
        assert!(old.audio.loudness_gain(Some(-30.0)) > 1.0);
        assert_eq!(Config::parse(&off.to_toml().unwrap()).unwrap(), off);
    }

    #[test]
    fn conflicts_are_found_across_actions() {
        let mut c = Config::default(); // stop_all = Ctrl+Alt+S, mute = Ctrl+Alt+M, replay = Ctrl+Alt+R
        c.sounds.push(SoundEntry { id: "a".into(), hotkey: Some("ctrl+alt+s".into()), ..Default::default() });
        c.sounds.push(SoundEntry { id: "b".into(), hotkey: Some("Ctrl+Num1".into()), ..Default::default() });
        c.sounds.push(SoundEntry { id: "c".into(), hotkey: Some("ctrl + num1".into()), ..Default::default() });
        let k = c.hotkey_conflicts();
        assert_eq!(k.len(), 2);
        assert_eq!(k[&Hotkey::parse("Ctrl+Alt+S").unwrap()], vec!["Stop all".to_string(), "Sound \"a\"".to_string()]);
        assert_eq!(k[&Hotkey::parse("Ctrl+Num1").unwrap()].len(), 2);
    }

    #[test]
    fn ids_are_slugs_and_unique() {
        assert_eq!(slugify("Sad Trombone (HD)"), "sad-trombone-hd");
        assert_eq!(slugify("  --  "), "");
        let mut c = Config::default();
        c.sounds.push(SoundEntry { id: "airhorn".into(), ..Default::default() });
        assert_eq!(c.unique_sound_id("Airhorn"), "airhorn-2");
        assert_eq!(c.unique_sound_id("Bruh!"), "bruh");
        assert_eq!(c.unique_sound_id("???"), "sound");
    }
}

#[cfg(test)]
mod m4_tests {
    use super::*;

    #[test]
    fn wheel_appearance_defaults_and_clamps() {
        let c = Config::parse("[wheel]\nsize = 5000\nopacity = 0.0\ncolor = \"blue\"\n").unwrap();
        assert_eq!(c.wheel.size, 500);
        assert_eq!(c.wheel.opacity, 0.3);
        assert_eq!(c.wheel.color, "#4FA3FF");
        assert!(c.wheel.lock_mouse);
        assert_eq!(parse_color("#ff8000"), Some([255, 128, 0]));
        assert_eq!(parse_color("#ff80"), None);
    }

    #[test]
    fn page_hotkeys_count_in_conflicts() {
        let c = Config::parse(
            "[wheel]\nhotkey = \"Mouse4\"\n[[wheel.pages]]\nname = \"a\"\nhotkey = \"Mouse4\"\nslots = []\n",
        )
        .unwrap();
        assert_eq!(c.hotkey_conflicts().len(), 1);
    }
}

#[cfg(test)]
mod m5_tests {
    use super::*;

    #[test]
    fn m5_defaults_and_round_trip() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.replay.source, "default");
        assert_eq!((c.wheel.prev_page.as_str(), c.wheel.next_page.as_str()), ("Mouse1", "Mouse2"));
        let mut c = Config::default();
        c.wheel.next_page = "Mouse5".into();
        c.wheel.pages.push(WheelPage { name: "A".into(), slots: vec![STOP_ALL_SLOT.into()], hotkey: None });
        let back = Config::parse(&toml::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.wheel.next_page, "Mouse5");
        assert_eq!(back.wheel.pages[0].slots[0], STOP_ALL_SLOT);
        assert!(!slugify("@stop").starts_with('@'));
        let mut c = Config::default();
        assert_eq!(c.last_replay_id(), None);
        for (id, tag) in [("a", "replay"), ("b", "replay"), ("c", "memes")] {
            c.sounds.push(SoundEntry { id: id.into(), tags: vec![tag.into()], ..Default::default() });
        }
        assert_eq!(c.last_replay_id(), Some("b"));
    }

    #[test]
    fn voice_options_are_off_until_asked_and_kept() {
        assert_eq!(Config::parse("").unwrap().voice, VoiceConfig { auto_level: false, studio: false, studio_strength: 0.8 });
        let c = Config::parse("[voice]\nauto_level = true\nstudio = true\nstudio_strength = 3").unwrap();
        assert!(c.voice.auto_level && c.voice.studio && c.voice.studio_strength == 1.0);
        assert_eq!(Config::parse(&c.to_toml().unwrap()).unwrap().voice, c.voice);
    }

    #[test]
    fn noise_reduction_defaults_and_limits() {
        assert_eq!(Config::parse("").unwrap().noise_reduction, NoiseReductionConfig { enabled: false, strength: 1.0 });
        let c = Config::parse("[noise_reduction]\nenabled = true\nstrength = 7.0").unwrap();
        assert_eq!(c.noise_reduction, NoiseReductionConfig { enabled: true, strength: 1.0 });
        let c = Config::parse("[noise_reduction]\nstrength = nan").unwrap();
        assert_eq!(c.noise_reduction.strength, 1.0);
    }
}
