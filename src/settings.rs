//! The settings window (`EchoRing.exe --settings`).
//!
//! It runs as its own short-lived process, started from the tray. It edits
//! `config.toml` (saved automatically a moment after each change), and the tray
//! app picks the file up within a second. Closing the window ends the process,
//! so its memory goes back to Windows and the tray app stays tiny.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use crossbeam_channel::{Receiver, Sender};
use eframe::egui::{self, Color32, RichText};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_OVERWRITEPROMPT, OPENFILENAMEW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow};
use windows::core::PWSTR;

use echo_ring::i18n::tr;
use echo_ring::soundfx::SoundFx;
use echo_ring::voicefx::LiveVoice;
use echo_ring::config::{Config, LAST_REPLAY_SLOT, MAX_WHEEL_PAGES, REPLAY_ICON, SAVE_LONG_REPLAY_SLOT, SAVE_REPLAY_SLOT, STOP_ALL_SLOT, STOP_ICON, SoundEntry, WheelPage};
use echo_ring::engine::{self, DeviceList, Engine, EngineSettings, LevelMeter};
use echo_ring::hotkey::Hotkey;
use echo_ring::input::{InputEvent, InputHooks};
use echo_ring::mixer::{PlayMode, PlayParams, Route};
use echo_ring::sound::Sound;

const TITLE: &str = "Echo Ring";
mod browse;
mod links;
mod sharing;
mod votes;
mod smartlist;
mod discord_pic;
mod tour;
mod update;

const AUDIO_EXTS: [&str; 5] = ["mp3", "wav", "ogg", "flac", "opus"];

pub fn run() {
    unsafe {
        // ECHO_RING_INSTANCE lets a test copy run next to the real one.
        let name = format!("Local\\EchoRingSettings{}", std::env::var("ECHO_RING_INSTANCE").unwrap_or_default());
        let _ = CreateMutexW(None, true, &windows::core::HSTRING::from(name));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Already open: bring that window to the front instead.
            if let Some(l) = arg("--open-link") {
                echo_ring::ipc::open_link(&l);
            }
            to_front();
            return;
        }
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([960.0, 600.0])
        .with_drag_and_drop(true)
        .with_icon(egui::IconData { rgba: echo_ring::logo_rgba(64, [79, 163, 255]), width: 64, height: 64 });
    if arg("--shot").is_some() {
        // A picture of the window for development: drawn off the screen, never takes the focus.
        viewport = viewport.with_title("Echo Ring shot").with_position([-20_000.0, -20_000.0]).with_active(false).with_taskbar(false);
        if let Some((w, h)) = arg("--size").as_deref().and_then(|s| s.split_once('x')).and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))) {
            viewport = viewport.with_inner_size([w, h]);
        }
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let _ = eframe::run_native(TITLE, options, Box::new(|cc| Ok(Box::new(SettingsApp::new(cc)))));
}

/// Bring the open settings window to the front.
pub fn to_front() {
    // The title is the same for a test copy: never move the real window for it.
    if std::env::var("ECHO_RING_INSTANCE").is_ok() {
        return;
    }
    unsafe {
        if let Ok(hwnd) = FindWindowW(None, &windows::core::HSTRING::from(TITLE)) {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// The value after a command-line option.
fn arg(name: &str) -> Option<String> {
    std::env::args().skip_while(|a| a != name).nth(1)
}

/// What is being dragged in the wheel editor.
#[derive(Clone, Debug)]
enum WheelDrag {
    Sound(String),
    Slot(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Sounds,
    Wheel,
    QuickSearch,
    Shortcuts,
    /// Published by other people.
    Browse,
    // The three pages of Settings
    Audio,
    ReplaySettings,
    General,
}

impl Tab {
    fn in_settings(self) -> bool {
        matches!(self, Tab::Audio | Tab::ReplaySettings | Tab::General)
    }
}

/// Which hotkey field is waiting for a key press.
#[derive(Clone, PartialEq, Eq)]
enum Capture {
    Sound(String),
    StopAll,
    MuteMic,
    Wheel,
    Ptt,
    Page(usize),
    Replay,
    LongReplay,
    Voice(LiveVoice),
    PrevPage,
    NextPage,
    Random(usize),
    QuickSearch,
}

/// Which sounds the Sounds page shows.
#[derive(Clone, PartialEq, Eq)]
enum SoundFilter {
    All,
    Favorites,
    Recent,
    MostPlayed,
    Replays,
    Tag(String),
    /// In my private links, or in what I published.
    Online(sharing::Kind),
}

struct SettingsApp {
    path: PathBuf,
    cfg: Config,
    saved: Config,
    load_error: Option<String>,
    status: String,
    changed_at: Option<Instant>,
    tab: Tab,
    search: String,
    page: usize,
    capture: Option<Capture>,
    /// Keyboard / mouse hooks, installed only while a hotkey is being recorded: while they are
    /// installed, Windows stops passing keys aimed at this window to the tray app's hooks, so the
    /// wheel and Quick Search would not open over the window.
    hooks: Option<InputHooks>,
    input_tx: crossbeam_channel::Sender<InputEvent>,
    input_rx: Receiver<InputEvent>,
    devices: DeviceList,
    preview: Option<Engine>,
    preview_cache: HashMap<PathBuf, Arc<Sound>>,
    files_tx: Sender<Vec<PathBuf>>,
    files_rx: Receiver<Vec<PathBuf>>,
    folder_tx: Sender<PathBuf>,
    folder_rx: Receiver<PathBuf>,
    /// config.toml as last read or written here, to notice changes made by the tray app.
    disk_stamp: Option<(SystemTime, u64)>,
    next_disk_check: Instant,
    /// Sound shown in the panel on the right of the list.
    selected: Option<String>,
    /// Slot selected in the wheel preview.
    wheel_sel: Option<usize>,
    wheel_search: String,
    smart: smartlist::SmartList,
    meters: Option<Meters>,
    replays: Vec<ReplayFile>,
    replays_at: Option<Instant>,
    confirm_delete: Option<PathBuf>,
    /// The look in use (dark or light), once it has been applied.
    look: Option<bool>,
    /// Step of the first-run setup, while it is shown.
    wizard_step: Option<usize>,
    /// VB-Cable download / install running in the background.
    install_rx: Option<Receiver<InstallMsg>>,
    install_state: Option<InstallMsg>,
    /// "Put back" choices on the cable fix-up page: device ids, or "" for no change.
    fix_out: Option<String>,
    fix_in: Option<String>,
    fix_volume: bool,
    fix_done: Option<String>,
    fix_cache: Option<(Instant, SoundSnapshot)>,
    confirm_restart: bool,
    /// Step of the first-launch tour, and where what it points at was drawn.
    tour_step: Option<usize>,
    tour_spots: Vec<(tour::Spot, egui::Rect)>,
    /// Colour icon textures by icon text (None = could not be drawn).
    icon_tex: HashMap<String, Option<egui::TextureHandle>>,
    /// Sound whose icon is being chosen in the picker.
    icon_picker: Option<String>,
    icon_search: String,
    icon_cat: usize,
    icon_custom: String,
    sound_filter: SoundFilter,
    stats: echo_ring::stats::PlayStats,
    /// Picture of the Quick Search box for the current options (key, texture).
    qs_preview: Option<(String, egui::TextureHandle)>,
    stats_at: Option<Instant>,
    editor: Option<Editor>,
    /// Text being typed in the details panel to add a tag.
    new_tag: String,
    /// Tab of the panel on the right: playing, effects, file.
    detail_tab: usize,
    /// Shape and length of the sounds shown in the side panel (None = cannot be read).
    waves: HashMap<String, Option<Wave>>,
    wave_tx: Sender<(String, Option<Wave>)>,
    wave_rx: Receiver<(String, Option<Wave>)>,
    wave_busy: bool,
    /// Last sound started from this window, and when.
    playing: Option<(String, Instant)>,
    /// Mic muted, as the tray app says (None = not running), and when it was asked.
    mic_live: Option<bool>,
    mic_at: Option<Instant>,
    /// The live voice that is on, as the tray app says (None = not running).
    voice_live: Option<LiveVoice>,
    /// The sound removed last, while it can still be brought back.
    removed: Option<Removed>,
    /// Length of the sound files in ms, by path, read in the background to sort by length.
    lengths: HashMap<String, f32>,
    lengths_rx: Option<Receiver<(String, f32)>>,
    /// The Discord check, while it is open.
    discord: Option<DiscordCheck>,
    mic_volume: Option<MicVolume>,
    share: Option<Share>,
    share_tx: Sender<ShareMsg>,
    share_rx: Receiver<ShareMsg>,
    /// Number of the last job given to a worker thread: older answers are dropped.
    share_job: u64,
    browse: browse::Browse,
    votes: votes::Votes,
    update: update::Update,
    /// The item whose vote is being sent.
    voting: Option<String>,
    /// Sounds being published one by one: how many are done, of how many, and whether to go on.
    publishing: Option<(usize, usize, Arc<AtomicBool>)>,
    listening: Option<browse::Listening>,
    listen_job: u64,
    /// Rows of the open published board that were added one by one.
    added_rows: Vec<usize>,
    /// The private link being opened.
    private_id: Option<String>,
    /// Your own links and published sounds.
    shares: Vec<links::MyShare>,
    /// The one to take offline, after a question.
    offline: Option<links::MyShare>,
    ticks: sharing::Ticks,
    /// The link this window was opened with.
    first_link: Option<String>,
}

impl SettingsApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_pixels_per_point(cc.egui_ctx.pixels_per_point().max(1.0));
        install_emoji_fonts(&cc.egui_ctx);
        // Tests never read or write the real settings.
        let path = if cfg!(test) { std::env::temp_dir().join(format!("echo-ring-test-{}.toml", std::process::id())) } else { Config::default_path() };
        let (cfg, load_error) = match if cfg!(test) { Ok(Config::default()) } else { Config::load(&path) } {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(e.to_string())),
        };
        let cfg_setup_done = cfg.general.setup_done || load_error.is_some();
        let cfg_pending = cfg.setup.cable_pending && load_error.is_none();
        let cfg_tour_due = tour_is_due(cfg_setup_done, cfg_pending, load_error.is_some(), cfg.setup.tour_done);
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let hooks: Option<InputHooks> = None;
        let (files_tx, files_rx) = crossbeam_channel::unbounded();
        let (folder_tx, folder_rx) = crossbeam_channel::unbounded();
        let (share_tx, share_rx) = crossbeam_channel::unbounded();
        if !cfg!(test) && echo_ring::shareclient::server().is_some() {
            // Links clicked in the browser while this window is open.
            let (link_tx, link_rx) = crossbeam_channel::unbounded();
            let _ = echo_ring::ipc::listen_links(link_tx);
            let (tx, ctx) = (share_tx.clone(), cc.egui_ctx.clone());
            std::thread::spawn(move || {
                for l in link_rx {
                    let _ = tx.send(ShareMsg::OpenLink(l));
                    ctx.request_repaint();
                }
            });
        }
        let (wave_tx, wave_rx) = crossbeam_channel::unbounded();
        let shares = links::load_shares(path.parent().unwrap_or(Path::new(".")));
        let votes = votes::Votes::load(path.parent().unwrap_or(Path::new(".")));
        let update = update::Update::load(path.parent().unwrap_or(Path::new(".")));
        Self {
            path,
            shares,
            offline: None,
            ticks: Default::default(),
            saved: cfg.clone(),
            cfg,
            load_error,
            status: String::new(),
            changed_at: None,
            tab: match std::env::args().skip_while(|a| a != "--tab").nth(1).as_deref() {
                Some("wheel") => Tab::Wheel,
                Some("search") => Tab::QuickSearch,
                Some("shortcuts") => Tab::Shortcuts,
                Some("browse") if echo_ring::shareclient::server().is_some() => Tab::Browse,
                Some("audio") => Tab::Audio,
                Some("replay-settings") => Tab::ReplaySettings,
                Some("general") => Tab::General,
                _ => Tab::Sounds,
            },
            search: String::new(),
            page: 0,
            capture: None,
            hooks,
            input_tx,
            input_rx,
            // Not in tests: cpal keeps one device list object for the whole program, made on the first
            // thread that asks, and each test has its own short-lived thread.
            devices: if cfg!(test) { None } else { engine::list_devices().ok() }.unwrap_or(DeviceList {
                inputs: vec![],
                outputs: vec![],
                default_input: None,
                default_output: None,
            }),
            preview: None,
            preview_cache: HashMap::new(),
            files_tx,
            files_rx,
            folder_tx,
            folder_rx,
            disk_stamp: None,
            next_disk_check: Instant::now(),
            // `--select <id>` opens a sound's panel (handy for screenshots of the window).
            selected: std::env::args().skip_while(|a| a != "--select").nth(1),
            wheel_sel: None,
            wheel_search: String::new(),
            smart: Default::default(),
            meters: None,
            replays: Vec::new(),
            replays_at: None,
            confirm_delete: None,
            look: None,
            // `--setup-step` and `--tour-step` open one step (for pictures of the window).
            wizard_step: if let Some(n) = arg("--setup-step") { n.parse().ok() } else if cfg_pending { Some(1) } else { (!cfg_setup_done).then_some(0) },
            install_rx: None,
            install_state: None,
            fix_out: None,
            fix_in: None,
            fix_volume: true,
            fix_done: None,
            fix_cache: None,
            confirm_restart: false,
            tour_step: match arg("--tour-step") {
                Some(n) => n.parse().ok(),
                // Not when the window was opened for something else: then the next time.
                None if cfg!(test) || arg("--tab").is_some() || arg("--select").is_some() || arg("--setup-step").is_some() => None,
                None => cfg_tour_due.then_some(0),
            },
            tour_spots: Vec::new(),
            icon_tex: HashMap::new(),
            icon_picker: None,
            icon_search: String::new(),
            icon_cat: 0,
            icon_custom: String::new(),
            sound_filter: if arg("--tab").as_deref() == Some("replays") { SoundFilter::Replays } else { SoundFilter::All },
            stats: echo_ring::stats::PlayStats::default(),
            qs_preview: None,
            stats_at: None,
            editor: None,
            new_tag: String::new(),
            detail_tab: arg("--detail").and_then(|t| t.parse().ok()).unwrap_or(0),
            waves: HashMap::new(),
            wave_tx,
            wave_rx,
            wave_busy: false,
            playing: None,
            mic_live: None,
            mic_at: None,
            voice_live: None,
            removed: None,
            lengths: HashMap::new(),
            lengths_rx: None,
            // `--discord-check` opens it (for pictures of the window).
            discord: std::env::args().any(|a| a == "--discord-check").then(DiscordCheck::now),
            mic_volume: None,
            // Like --tab: open the window on this board.
            share: arg("--import").and_then(|p| Some(Share::Import { board: links::checked(echo_ring::board::read(Path::new(&p)), "").ok()?, from: file_name(Path::new(&p)), public: None, private: None, with_hotkeys: false })),
            share_job: 0,
            browse: Default::default(),
            votes,
            update,
            voting: None,
            publishing: None,
            listening: None,
            listen_job: 0,
            added_rows: Vec::new(),
            private_id: None,
            first_link: arg("--open-link"),
            share_tx,
            share_rx,
        }
    }

    fn config_dir(&self) -> PathBuf {
        self.path.parent().map(Path::to_path_buf).unwrap_or_default()
    }

    fn resolve(&self, p: &str) -> PathBuf {
        let pb = PathBuf::from(p);
        if pb.is_absolute() { pb } else { self.config_dir().join(pb) }
    }

    // ---- saving ---------------------------------------------------------

    fn autosave(&mut self) {
        if self.load_error.is_some() {
            return; // never overwrite a file we could not read
        }
        if self.cfg != self.saved {
            match self.changed_at {
                None => self.changed_at = Some(Instant::now()),
                Some(t) if t.elapsed() >= Duration::from_millis(600) => {
                    self.cfg.sanitize();
                    match self.cfg.save(&self.path) {
                        Ok(()) => {
                            self.saved = self.cfg.clone();
                            self.disk_stamp = file_stamp(&self.path);
                            self.status = tr("Saved. Echo Ring applies changes within a second.").into();
                        }
                        Err(e) => self.status = tr("Could not save: {e}").replace("{e}", &e.to_string()),
                    }
                    self.changed_at = None;
                }
                Some(_) => {}
            }
        } else {
            self.changed_at = None;
        }
    }

    // ---- inputs from other threads -------------------------------------

    fn poll(&mut self) {
        self.sync_from_disk();
        // Windows does not run our low-level keyboard hook for key presses aimed at
        // our own focused window, so while recording also read the key state directly.
        let mut events: Vec<InputEvent> = self.input_rx.try_iter().collect();
        if self.capture.is_some() {
            if let Some(h) = poll_pressed_key() {
                events.push(InputEvent::Captured(h));
            }
        }
        for ev in events {
            if let (InputEvent::Captured(h), Some(target)) = (ev, self.capture.clone()) {
                let esc = h.mods == 0 && h.trigger == echo_ring::hotkey::Trigger::Key(0x1B);
                if !esc {
                    let text = h.to_string();
                    match target {
                        Capture::Sound(id) => {
                            if let Some(s) = self.cfg.sounds.iter_mut().find(|s| s.id == id) {
                                s.hotkey = Some(text);
                            }
                        }
                        Capture::StopAll => self.cfg.hotkeys.stop_all = text,
                        Capture::MuteMic => self.cfg.hotkeys.mute_mic = text,
                        Capture::Wheel => self.cfg.wheel.hotkey = text,
                        Capture::Ptt => self.cfg.ptt.key = text,
                        Capture::Replay => self.cfg.replay.hotkey = text,
                        Capture::LongReplay => self.cfg.replay.long_hotkey = text,
                        Capture::Voice(v) => {
                            if let Some(k) = self.cfg.live_voices.key_mut(v) {
                                *k = text;
                            }
                        }
                        Capture::QuickSearch => self.cfg.quick_search.hotkey = text,
                        // Page keys work while the wheel key is held: the key alone, no modifiers.
                        Capture::PrevPage => self.cfg.wheel.prev_page = Hotkey { mods: 0, trigger: h.trigger }.to_string(),
                        Capture::NextPage => self.cfg.wheel.next_page = Hotkey { mods: 0, trigger: h.trigger }.to_string(),
                        Capture::Random(i) => {
                            if let Some(r) = self.cfg.randoms.get_mut(i) {
                                r.hotkey = text;
                            }
                        }
                        Capture::Page(i) => {
                            if let Some(p) = self.cfg.wheel.pages.get_mut(i) {
                                p.hotkey = Some(text);
                            }
                        }
                    }
                }
                self.stop_capture();
            }
        }
        while let Ok(files) = self.files_rx.try_recv() {
            self.add_files(files);
        }
        while let Ok(folder) = self.folder_rx.try_recv() {
            self.cfg.replay.folder = folder.to_string_lossy().into_owned();
            self.status = tr("Replays will be saved in {}").replace("{}", &folder.display().to_string());
        }
    }

    /// The tray app also writes config.toml (a replay joins the sounds). Take those
    /// changes in, so this window never saves its older copy over them.
    fn sync_from_disk(&mut self) {
        if Instant::now() < self.next_disk_check || self.load_error.is_some() {
            return;
        }
        self.next_disk_check = Instant::now() + Duration::from_millis(700);
        let stamp = file_stamp(&self.path);
        if self.disk_stamp.is_none() {
            self.disk_stamp = stamp;
            return;
        }
        if stamp == self.disk_stamp {
            return;
        }
        self.disk_stamp = stamp;
        let Ok(disk) = Config::load(&self.path) else { return };
        if disk == self.saved {
            return;
        }
        if self.cfg == self.saved {
            // Nothing pending here: just show what is on disk.
            self.cfg = disk.clone();
        } else {
            // Edits pending here: keep them, and add the sounds that appeared on disk.
            for s in &disk.sounds {
                let known = self.saved.sounds.iter().any(|x| x.id == s.id) || self.cfg.sounds.iter().any(|x| x.id == s.id);
                if !known {
                    self.cfg.sounds.push(s.clone());
                }
            }
        }
        self.saved = disk;
    }

    fn start_capture(&mut self, c: Capture) {
        reset_key_latches();
        self.capture = Some(c);
        if self.hooks.is_none() {
            self.hooks = InputHooks::start(self.input_tx.clone()).ok();
        }
        if let Some(h) = &self.hooks {
            h.set_capture(true);
        }
    }

    fn stop_capture(&mut self) {
        self.capture = None;
        if let Some(h) = &self.hooks {
            h.set_capture(false);
        }
        // Remove the hooks (see the `hooks` field).
        self.hooks = None;
    }

    fn add_files(&mut self, files: Vec<PathBuf>) {
        let mut added = 0;
        for f in files {
            let ok_ext = f
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| AUDIO_EXTS.contains(&e.to_ascii_lowercase().as_str()));
            if !ok_ext {
                continue;
            }
            let path = f.to_string_lossy().into_owned();
            if self.cfg.sounds.iter().any(|s| s.path == path) {
                continue;
            }
            let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let id = self.cfg.unique_sound_id(&stem);
            self.cfg.sounds.push(SoundEntry { id, name: Some(stem), path, ..Default::default() });
            added += 1;
        }
        self.status = tr("Added {added} sound(s).").replace("{added}", &added.to_string());
    }

    fn pick_files(&self) {
        let tx = self.files_tx.clone();
        std::thread::spawn(move || {
            let files = open_file_dialog();
            if !files.is_empty() {
                let _ = tx.send(files);
            }
        });
    }

    fn preview(&mut self, entry: &SoundEntry) {
        if self.preview.is_none() {
            let out = match self.cfg.audio.monitor_output.trim() {
                "" | "none" | "None" => "default".to_string(),
                o => o.to_string(),
            };
            let settings = EngineSettings {
                mic_input: "none".into(),
                mix_output: out,
                monitor_output: "none".into(),
                max_voices: 4,
                mic_volume: 0.0,
                mic_muted: true,
                sounds_volume: self.cfg.audio.monitor_volume.max(0.2),
                monitor_volume: 0.0,
            };
            match Engine::start(settings) {
                Ok(e) => self.preview = Some(e),
                Err(e) => {
                    self.status = tr("Preview unavailable: {e}").replace("{e}", &e.to_string());
                    return;
                }
            }
        }
        let path = self.resolve(&entry.path);
        let file = path.to_string_lossy().into_owned();
        let key = PathBuf::from(entry.edit_key(&file));
        let sound = match self.preview_cache.get(&key) {
            Some(s) => s.clone(),
            None => match Sound::load_for(&path, entry) {
                Ok(s) => {
                    let s = Arc::new(s);
                    // Trying out effects: only the latest version of this sound stays in memory.
                    self.preview_cache.retain(|k, _| !k.to_string_lossy().starts_with(&format!("{file}|")));
                    self.keep_preview(key, &s);
                    s
                }
                Err(e) => {
                    self.status = tr("Cannot play {}: {e}").replace("{}", entry.label()).replace("{e}", &e.to_string());
                    return;
                }
            },
        };
        let norm = self.cfg.audio.loudness_gain(sound.loudness_lufs);
        if let Some(e) = &self.preview {
            e.stop_all();
            e.play_with(sound.clone(), PlayParams { gain: entry.volume * norm, ..PlayParams::default() });
            self.playing = Some((entry.id.clone(), Instant::now()));
        }
        self.status = match sound.loudness_lufs {
            Some(l) => tr("Previewing {} in your headphones ({l} LUFS)").replace("{}", entry.label()).replace("{l}", &format!("{l:.1}")),
            None => tr("Previewing {}").replace("{}", entry.label()),
        };
    }

    /// Keep a decoded sound to play it again at once. Past 256 MB the others go first.
    fn keep_preview(&mut self, key: PathBuf, s: &Arc<Sound>) {
        let held: usize = self.preview_cache.values().map(|s| s.memory_bytes()).sum();
        if held + s.memory_bytes() > 256 << 20 {
            self.preview_cache.clear();
        }
        self.preview_cache.insert(key, s.clone());
    }

    // ---- widgets --------------------------------------------------------

    /// A button showing a hotkey; click to record a new one, ✕ to clear.
    fn hotkey_button(
        &mut self,
        ui: &mut egui::Ui,
        current: &str,
        target: Capture,
        conflicts: &HashMap<Hotkey, Vec<String>>,
    ) -> Option<Option<String>> {
        let capturing = self.capture.as_ref() == Some(&target);
        let parsed = Hotkey::parse(current).ok();
        let conflict = parsed.and_then(|h| conflicts.get(&h));
        let set = !current.trim().is_empty();
        let invalid = set && parsed.is_none();
        let c = pal();
        let (text, font, col) = if capturing {
            (tr("Press a key... (Esc cancels)").to_string(), egui::FontId::proportional(13.5), c.link)
        } else if !set {
            (tr("Set...").to_string(), egui::FontId::proportional(14.0), c.soft)
        } else {
            let col = if conflict.is_some() || invalid { c.danger } else { c.ink };
            (parsed.map(|h| h.to_string()).unwrap_or_else(|| current.to_string()), egui::FontId::monospace(13.5), col)
        };
        // One box: the key, and at its right end (inside) a cross to remove it.
        let clear = set && !capturing;
        let g = ui.painter().layout_no_wrap(text.clone(), font, col);
        let (rect, mut r) = ui.allocate_exact_size(egui::vec2((g.size().x + 24.0 + if clear { 26.0 } else { 0.0 }).max(170.0), 30.0), egui::Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &text));
        let cross = egui::Rect::from_min_max(egui::pos2(rect.right() - 30.0, rect.top()), rect.max);
        let x = clear.then(|| {
            let x = ui.interact(cross, r.id.with("clear"), egui::Sense::click());
            x.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Remove hotkey")));
            x.on_hover_text(tr("Remove hotkey"))
        });
        let over_x = x.as_ref().is_some_and(|x| x.hovered() || x.has_focus());
        let p = ui.painter();
        let active = capturing || (r.hovered() || r.has_focus()) && !over_x;
        p.rect_filled(rect, 8.0, if active && !capturing { c.hover } else { c.bg });
        p.rect_stroke(rect, 8.0, egui::Stroke::new(if capturing { 1.6 } else { 1.0 }, if capturing || r.has_focus() { c.link } else { c.edge }), egui::StrokeKind::Inside);
        let text_right = if clear { cross.left() } else { rect.right() };
        let mid = egui::pos2((rect.left() + text_right) / 2.0, rect.center().y);
        p.galley(mid - g.size() / 2.0, g, col);
        if clear {
            let at = cross.center() - egui::vec2(2.0, 0.0);
            if over_x {
                p.circle_filled(at, 9.5, c.danger.gamma_multiply(0.18));
            }
            let s = egui::Stroke::new(1.5, if over_x { c.danger } else { c.soft });
            p.line_segment([at + egui::vec2(-3.6, -3.6), at + egui::vec2(3.6, 3.6)], s);
            p.line_segment([at + egui::vec2(-3.6, 3.6), at + egui::vec2(3.6, -3.6)], s);
        }
        if let Some(users) = conflict {
            r = r.on_hover_text(tr("Also used by: {}").replace("{}", &users.join(", ")));
        } else if invalid {
            r = r.on_hover_text(tr("Not a valid hotkey"));
        } else {
            r = r.on_hover_text(tr("Click, then press the key or mouse button (with Ctrl/Alt/Shift if you want)"));
        }
        let mut result = None;
        if x.is_some_and(|x| x.clicked()) {
            result = Some(None);
        } else if r.clicked() {
            r.surrender_focus(); // so Enter/Space are recorded, not treated as a click
            if capturing {
                self.stop_capture();
            } else {
                self.start_capture(target);
            }
        }
        result
    }

    fn device_combo(ui: &mut egui::Ui, id: &str, value: &mut String, options: &[String], extra: &[(&str, &str)]) {
        let shown = extra
            .iter()
            .find(|(v, _)| v.eq_ignore_ascii_case(value))
            .map(|(_, l)| tr(l).to_string())
            .or_else(|| engine::match_device_name(options, value).map(str::to_string))
            .unwrap_or_else(|| tr("{} (not connected)").replace("{}", value));
        egui::ComboBox::from_id_salt(id).width(380.0).selected_text(shown).show_ui(ui, |ui| {
            for (v, label) in extra {
                ui.selectable_value(value, v.to_string(), tr(label));
            }
            for o in options {
                ui.selectable_value(value, o.clone(), o);
            }
        });
    }

    // ---- look ---------------------------------------------------------------

    /// Is the window dark? The setting, or the Windows app theme.
    fn wants_dark(&self, ctx: &egui::Context) -> bool {
        match self.cfg.general.theme.as_str() {
            "light" => false,
            "dark" => true,
            _ => ctx.system_theme() != Some(egui::Theme::Light),
        }
    }

    /// Light or dark look (applied again when it changes).
    fn apply_theme(&mut self, ctx: &egui::Context) {
        let dark = self.wants_dark(ctx);
        if self.look == Some(dark) {
            return;
        }
        self.look = Some(dark);
        DARK.store(dark, std::sync::atomic::Ordering::Relaxed);
        let c = pal();
        ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
        let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        v.panel_fill = c.bg;
        v.window_fill = c.bg;
        v.window_stroke = egui::Stroke::new(1.0, c.line);
        v.extreme_bg_color = c.deep;
        v.faint_bg_color = c.card;
        v.weak_text_color = Some(c.soft);
        v.selection.bg_fill = c.accent;
        v.selection.stroke = egui::Stroke::new(1.0, Color32::WHITE);
        v.hyperlink_color = c.link;
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = egui::CornerRadius::same(8);
            w.fg_stroke = egui::Stroke::new(1.0, c.ink);
            w.bg_stroke = egui::Stroke::new(1.0, c.edge);
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, c.line);
        v.widgets.inactive.weak_bg_fill = c.bg;
        v.widgets.inactive.bg_fill = c.ctl;
        v.widgets.hovered.weak_bg_fill = c.ctl;
        v.widgets.hovered.bg_fill = c.hover;
        v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, c.link);
        v.widgets.active.weak_bg_fill = c.pick;
        v.widgets.active.bg_fill = c.pick;
        v.widgets.open.weak_bg_fill = c.pick;
        v.window_corner_radius = egui::CornerRadius::same(12);
        v.slider_trailing_fill = true;
        v.menu_corner_radius = egui::CornerRadius::same(8);
        ctx.all_styles_mut(|s| {
            use egui::FontFamily::Proportional;
            use egui::FontId;
            use egui::TextStyle::*;
            s.visuals = v.clone();
            s.spacing.item_spacing = egui::vec2(8.0, 7.0);
            s.spacing.button_padding = egui::vec2(12.0, 6.0);
            s.spacing.interact_size.y = 30.0;
            s.text_styles = [
                (Heading, FontId::new(26.0, egui::FontFamily::Name("semibold".into()))),
                (Body, FontId::new(14.5, Proportional)),
                (Button, FontId::new(14.5, Proportional)),
                (Small, FontId::new(12.5, Proportional)),
                (Monospace, FontId::new(13.5, egui::FontFamily::Monospace)),
            ]
            .into();
        });
    }

    fn accent(&self) -> Color32 {
        pal().accent
    }

    /// The wheel's own highlight colour (its preview, not the window).
    fn wheel_accent(&self) -> Color32 {
        let [r, g, b] = echo_ring::config::parse_color(&self.cfg.wheel.color).unwrap_or([79, 163, 255]);
        Color32::from_rgb(r, g, b)
    }

    // ---- sidebar --------------------------------------------------------------

    /// One line of the sidebar: a list of sounds, a tag (smaller, with a #) or a page (with an icon).
    fn nav_row(ui: &mut egui::Ui, selected: bool, label: &str, kind: NavKind) -> egui::Response {
        let c = pal();
        let (height, size, indent, count) = match kind {
            NavKind::List(n) => (31.0, 14.5, 12.0, Some(n)),
            NavKind::Tag(n) => (33.0, 13.5, 28.0, Some(n)),
            NavKind::Page(_) => (35.0, 14.5, 42.0, None),
            NavKind::Online(_, n) => (31.0, 14.5, 38.0, n),
        };
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
        let p = ui.painter();
        if selected {
            p.rect_filled(rect, 8.0, c.pick);
        } else if resp.hovered() || resp.has_focus() {
            p.rect_filled(rect, 8.0, c.hover);
        }
        let mut right = rect.right() - 12.0;
        if let Some(n) = count {
            let g = p.layout_no_wrap(n.to_string(), egui::FontId::proportional(13.5), c.soft);
            right -= g.size().x;
            p.galley(egui::pos2(right, rect.center().y - g.size().y / 2.0), g, c.soft);
            right -= 8.0;
        }
        match kind {
            NavKind::Tag(_) => {
                let (text, back) = tag_colors(label, dark());
                let w = tag_size(p, label, size).x.min(right - rect.left() - 10.0);
                paint_tag(p, egui::Rect::from_min_size(egui::pos2(rect.left() + 10.0, rect.center().y - TAG_H / 2.0), egui::vec2(w, TAG_H)), label, size, text, back, 10.0);
                return resp;
            }
            NavKind::Page(tab) => nav_icon(p, tab, egui::pos2(rect.left() + 22.0, rect.center().y), if selected { c.link } else { c.ink }),
            NavKind::Online(kind, _) => kind.icon(p, egui::pos2(rect.left() + 20.0, rect.center().y), 16.0, kind.colors().0),
            NavKind::List(_) => {}
        }
        let font = if selected || matches!(kind, NavKind::Page(_)) { semibold(size) } else { egui::FontId::proportional(size) };
        paint_text(p, egui::Rect::from_min_max(egui::pos2(rect.left() + indent, rect.top()), egui::pos2(right, rect.bottom())), label, font, c.ink);
        resp
    }

    fn nav_tab(&mut self, ui: &mut egui::Ui, tab: Tab, label: &str) {
        let settings = tab.in_settings();
        let on = self.tab == tab || (settings && self.tab.in_settings());
        let r = Self::nav_row(ui, on, tr(label), NavKind::Page(tab));
        match tab {
            Tab::Shortcuts => self.tour_spot(tour::Spot::Shortcuts, r.rect),
            _ if settings => self.tour_spot(tour::Spot::Settings, r.rect),
            _ => {}
        }
        if r.clicked() && !on {
            self.tab = tab;
            self.stop_capture();
        }
    }

    /// Every tag in use with its number of sounds, by name (replays have their own list).
    fn tags_in_use(&self) -> Vec<(String, usize)> {
        let mut tags: std::collections::BTreeMap<String, (String, usize)> = std::collections::BTreeMap::new();
        for s in &self.cfg.sounds {
            for t in s.tags.iter().filter(|t| t.as_str() != echo_ring::config::REPLAY_TAG) {
                tags.entry(t.to_lowercase()).or_insert_with(|| (t.clone(), 0)).1 += 1;
            }
        }
        tags.into_values().collect()
    }

    /// My private links, My public, Browse public.
    fn online_nav(&mut self, ui: &mut egui::Ui, heading: &impl Fn(&mut egui::Ui, &str)) {
        use sharing::Kind;
        ui.add_space(10.0);
        heading(ui, tr("Online"));
        for (kind, name) in [(Kind::Link, "My private links"), (Kind::Public, "My public")] {
            let f = SoundFilter::Online(kind);
            let on = self.tab == Tab::Sounds && self.sound_filter == f;
            let n = self.online(kind).count();
            if Self::nav_row(ui, on, tr(name), NavKind::Online(kind, Some(n))).clicked() {
                self.sound_filter = f;
                self.tab = Tab::Sounds;
                self.stop_capture();
            }
        }
        let r = Self::nav_row(ui, self.tab == Tab::Browse, tr("Browse public"), NavKind::Online(Kind::Public, None));
        if self.tour_step == Some(tour::BROWSE_STEP) {
            // In a low window it is further down in the list.
            r.scroll_to_me(None);
        }
        self.tour_spot(tour::Spot::Browse, r.rect.intersect(ui.clip_rect()));
        if r.clicked() {
            self.tab = Tab::Browse;
            self.stop_capture();
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            let (r, _) = ui.allocate_exact_size(egui::vec2(26.0, 30.0), egui::Sense::hover());
            draw_logo(ui.painter(), r.center(), 11.0, self.accent());
            ui.label(RichText::new(tr("Echo Ring")).font(semibold(19.0)));
        });
        ui.add_space(8.0);
        self.refresh_stats();
        pick_tag_colors(self.cfg.sounds.iter().flat_map(|s| &s.tags));
        let total = self.cfg.sounds.len();
        let favs = self.cfg.sounds.iter().filter(|s| s.favorite).count();
        let mut lists = vec![
            (SoundFilter::All, total),
            (SoundFilter::Favorites, favs),
            (SoundFilter::Recent, self.cfg.sounds.iter().filter(|s| self.stats.get(&s.id).last > 0).count().min(PLAYED_MAX)),
            (SoundFilter::MostPlayed, self.cfg.sounds.iter().filter(|s| self.stats.get(&s.id).count > 0).count().min(PLAYED_MAX)),
        ];
        let dir = self.replay_dir();
        lists.push((SoundFilter::Replays, self.cfg.sounds.iter().filter(|s| self.is_replay(s, &dir)).count()));
        lists.extend(self.tags_in_use().into_iter().map(|(t, n)| (SoundFilter::Tag(t), n)));
        let mut pick = None;
        let online = echo_ring::shareclient::server().is_some();
        let heading = |ui: &mut egui::Ui, text: &str| {
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(RichText::new(text).font(semibold(12.5)).color(pal().soft));
            });
            ui.add_space(2.0);
        };
        const ONLINE: f32 = 131.0;
        // Room for the message at the bottom: always two lines, so that saving moves nothing.
        let font = egui::TextStyle::Small.resolve(ui.style());
        let lines = ui.painter().layout(self.status.clone(), font, Color32::WHITE, ui.available_width() - 22.0).rows.len().max(2);
        let lists_room = ui.available_height() - 4.0 * 37.0 - 40.0 - 18.0 * lines as f32;
        // What is online has its own place, always in view unless the window is very low.
        let apart = online && lists_room > 330.0;
        egui::ScrollArea::vertical().id_salt("nav-lists").max_height((lists_room - if apart { ONLINE } else { 0.0 }).max(120.0)).auto_shrink([false, true]).show(ui, |ui| {
            if online {
                heading(ui, tr("On this PC"));
            }
            let mut tags = false;
            for (f, n) in &lists {
                let on = self.tab == Tab::Sounds && self.sound_filter == *f;
                let tag = matches!(f, SoundFilter::Tag(_));
                if tag && !std::mem::replace(&mut tags, true) {
                    if online && !apart {
                        self.online_nav(ui, &heading);
                    }
                    ui.add_space(8.0);
                    heading(ui, tr("Tags"));
                }
                let r = Self::nav_row(ui, on, &f.title(), if tag { NavKind::Tag(*n) } else { NavKind::List(*n) });
                if r.clicked() {
                    pick = Some(f.clone());
                }
            }
            if online && !apart && !tags {
                self.online_nav(ui, &heading);
            }
        });
        if let Some(f) = pick {
            self.sound_filter = f;
            self.tab = Tab::Sounds;
            self.stop_capture();
        }
        if apart {
            self.online_nav(ui, &heading);
        }
        ui.add_space(12.0);
        // The pages sit on their own card, so they never read as more tags.
        egui::Frame::new().fill(pal().bg).stroke(egui::Stroke::new(1.0, pal().line)).corner_radius(12.0).inner_margin(4.0).show(ui, |ui| {
            self.nav_tab(ui, Tab::Wheel, "Wheel");
            self.nav_tab(ui, Tab::QuickSearch, "Quick Search");
            self.nav_tab(ui, Tab::Shortcuts, "Shortcuts");
            self.nav_tab(ui, Tab::Audio, "Settings");
        });
        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            let status = if self.load_error.is_some() {
                RichText::new(tr("config.toml has an error")).small().color(pal().danger)
            } else if self.cfg != self.saved {
                RichText::new(tr("Saving...")).small().weak()
            } else {
                RichText::new(if self.status.is_empty() { tr("All changes saved") } else { &self.status }).small().weak()
            };
            ui.add_space(6.0);
            // Not in a row: a row is one line high, and the end of a longer message was cut.
            egui::Frame::new().inner_margin(egui::Margin { left: 12, ..Default::default() }).show(ui, |ui| ui.add(egui::Label::new(status).wrap()));
        });
    }

    /// `--shot <file.bmp>`: save a picture of the window after a moment, then quit.
    fn take_shot(&mut self, ctx: &egui::Context) {
        let Some(file) = arg("--shot") else { return };
        ctx.request_repaint();
        if ctx.cumulative_pass_nr() != arg("--shot-after").and_then(|n| n.parse().ok()).unwrap_or(90) {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
            let [w, h] = img.size;
            let mut out = Vec::with_capacity(54 + w * h * 4);
            out.extend_from_slice(b"BM");
            for v in [(54 + w * h * 4) as u32, 0, 54, 40, w as u32, (h as i32).wrapping_neg() as u32, 1 | (32 << 16), 0, 0, 0, 0, 0, 0] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            for p in &img.pixels {
                out.extend_from_slice(&[p.b(), p.g(), p.r(), 255]);
            }
            let _ = std::fs::write(&file, out);
            std::process::exit(0);
        })));
    }

    // ---- bottom bar -------------------------------------------------------------

    /// What was started from this window and is still sounding: (id, 0..1 played).
    fn now_playing(&mut self) -> Option<(String, f32)> {
        let (id, started) = self.playing.clone()?;
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        let Some(entry) = self.cfg.sound(&id) else {
            self.playing = None;
            return None;
        };
        let key = Self::wave_key(entry);
        let frac = match self.waves.get(&key) {
            Some(Some(w)) => ms / w.ms.max(1.0),
            Some(None) => 1.0,
            None => 0.0, // still being read
        };
        if frac >= 1.0 || ms > 600_000.0 {
            self.playing = None;
            return None;
        }
        Some((id, frac))
    }

    fn stop_everything(&mut self) {
        echo_ring::ipc::play(STOP_ALL_SLOT);
        if let Some(e) = &self.preview {
            e.stop_all();
        }
        self.playing = None;
    }

    /// Always in view: stop, what is playing, and the switches that apply to everything.
    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        // The bar is dark in both looks.
        let white = Color32::WHITE;
        let v = ui.visuals_mut();
        v.override_text_color = Some(white);
        v.widgets.inactive.bg_fill = Color32::from_rgb(90, 96, 114);
        v.widgets.inactive.fg_stroke.color = white;
        v.widgets.hovered.bg_fill = white;
        v.widgets.active.bg_fill = white;
        v.selection.bg_fill = BAR_ACCENT;
        let now = self.now_playing();
        if self.mic_at.is_none_or(|t| t.elapsed() > Duration::from_millis(700)) {
            self.mic_live = echo_ring::ipc::mic_muted();
            self.voice_live = if self.mic_live.is_some() { echo_ring::ipc::live_voice() } else { None };
            self.mic_at = Some(Instant::now());
        }
        ui.horizontal_centered(|ui| {
            let stop = egui::Button::new(RichText::new(tr("Stop")).font(semibold(15.0)).color(Color32::from_rgb(18, 20, 28))).fill(white).stroke(egui::Stroke::NONE).min_size(egui::vec2(82.0, 42.0));
            if ui.add(stop).on_hover_text(tr("Stop all sounds")).clicked() {
                self.stop_everything();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // French names are longer: a small window gets less space between and shorter sliders.
                let width = ui.ctx().content_rect().width();
                let narrow = width < 1060.0;
                ui.spacing_mut().item_spacing.x = if width < 940.0 { 8.0 } else if narrow { 13.0 } else { 18.0 };
                let slider: f32 = if narrow { 72.0 } else { 104.0 };
                let a = &mut self.cfg.audio;
                if bar_switch(ui, a.normalize, tr("Same loudness")).on_hover_text(tr("Quiet and loud sounds all play at about the same level. Applies to every sound.")).clicked() {
                    a.normalize = !a.normalize;
                }
                let nr = &mut self.cfg.noise_reduction.enabled;
                if bar_switch(ui, *nr, tr("Noise reduction")).on_hover_text(tr("Removes background noise from your mic. Your sounds are not touched.")).clicked() {
                    *nr = !*nr;
                }
                let on = self.voice_live.unwrap_or_default();
                let name = if on == LiveVoice::Normal { tr("Live voice") } else { tr(on.label()) };
                let b = egui::Button::new(RichText::new(format!("{name}  \u{23F7}")).size(14.0).color(white))
                    .fill(if on == LiveVoice::Normal { Color32::from_rgb(44, 48, 62) } else { BAR_ACCENT })
                    .stroke(egui::Stroke::NONE)
                    .corner_radius(8)
                    .min_size(egui::vec2(0.0, 32.0));
                let r = ui.add_enabled(self.voice_live.is_some(), b).on_hover_text(tr("Change your voice while you talk: robot, radio, deep, high or echo"))
                    .on_disabled_hover_text(tr("Echo Ring is not running in the tray. Start it again to use the live voices."));
                let mut pick = None;
                egui::Popup::menu(&r).show(|ui| {
                    ui.visuals_mut().override_text_color = None;
                    for v in std::iter::once(LiveVoice::Normal).chain(LiveVoice::ALL) {
                        if ui.selectable_label(v == on, tr(v.label())).clicked() {
                            pick = Some(v);
                        }
                    }
                });
                if let Some(v) = pick {
                    if echo_ring::ipc::play(&v.slot()) {
                        self.voice_live = Some(v);
                    }
                }
                let muted = self.mic_live.unwrap_or(a.mic_muted);
                if bar_switch(ui, !muted, tr("Mic")).on_hover_text(tr("Your voice in the virtual mic")).clicked() {
                    let mute = !muted;
                    if echo_ring::ipc::play(if mute { echo_ring::ipc::MIC_OFF } else { echo_ring::ipc::MIC_ON }) {
                        self.mic_live = Some(mute);
                        // Do not start muted next time.
                        a.mic_muted &= mute;
                    } else {
                        a.mic_muted = mute;
                    }
                }
                // The same switch as in Settings, Audio.
                let hear = &mut self.cfg.general.hear_mic;
                let name = (ui.ctx().content_rect().width() >= 1150.0).then(|| tr("Hear myself"));
                if bar_hear(ui, *hear, name).on_hover_text(tr("Hear your own microphone in your headphones, to check how you sound. Switches off when this window closes.")).clicked() {
                    *hear = !*hear;
                }
                // Two sliders for every sound at once, one above the other: what goes into the virtual
                // mic, and what the player hears.
                // They take what is left, and never go under Stop: with no room at all they are
                // only in Settings, Audio.
                let slider = slider.min(ui.available_width() - 98.0);
                if slider >= 30.0 {
                    let (both, _) = ui.allocate_exact_size(egui::vec2(98.0 + slider, 52.0), egui::Sense::hover());
                    let rows = [
                        (tr("Sounds: others"), tr("How loud your friends hear your sounds (virtual mic). Each sound keeps its own volume on top."), &mut a.sounds_volume),
                        (tr("Sounds: me"), tr("How loud you hear your sounds in your headphones. Your friends don't hear a difference."), &mut a.monitor_volume),
                    ];
                    for (i, (name, help, v)) in rows.into_iter().enumerate() {
                        let row = egui::Rect::from_min_size(both.min + egui::vec2(0.0, 26.0 * i as f32), egui::vec2(both.width(), 26.0));
                        paint_text(ui.painter(), row.with_max_x(row.left() + 94.0), name, egui::FontId::proportional(13.0), white);
                        let mut pct = *v * 100.0;
                        // A child of its own, so that the bar goes on left of the names.
                        let mut line = ui.new_child(egui::UiBuilder::new().id_salt(("vol", i)).max_rect(row.with_min_x(row.left() + 98.0)).layout(egui::Layout::left_to_right(egui::Align::Center)));
                        line.spacing_mut().slider_width = slider;
                        line.spacing_mut().interact_size.y = 18.0;
                        let s = line.add(egui::Slider::new(&mut pct, 0.0..=200.0).show_value(false));
                        if s.on_hover_text(format!("{pct:.0} %\n{help}")).changed() {
                            *v = pct.round() / 100.0;
                        }
                    }
                }
                // What is playing takes the room that is left.
                let room = egui::vec2(ui.available_width(), 42.0);
                let (rect, _) = ui.allocate_exact_size(room, egui::Sense::hover());
                let rect = rect.shrink2(egui::vec2(10.0, 0.0));
                let p = ui.painter();
                match &now {
                    // A narrow window: no room for a name.
                    _ if rect.width() < 50.0 => {}
                    Some((id, frac)) => {
                        let name = self.cfg.sound(id).map(|s| s.label().to_string()).unwrap_or_default();
                        paint_text(p, rect.translate(egui::vec2(0.0, -5.0)), &name, semibold(14.5), white);
                        let line = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.bottom() - 7.0), egui::vec2(rect.width().min(260.0), 3.0));
                        p.rect_filled(line, 1.5, Color32::from_rgb(70, 76, 94));
                        p.rect_filled(egui::Rect::from_min_size(line.min, egui::vec2(line.width() * frac, 3.0)), 1.5, white);
                    }
                    None => paint_text(p, rect, tr("Nothing playing"), egui::FontId::proportional(14.5), Color32::from_rgb(178, 184, 200)),
                }
            });
        });
        if now.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(40));
        }
    }

    /// Settings has two pages.
    fn settings_header(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(tr("Settings")).heading());
        ui.horizontal(|ui| {
            let accent = self.accent();
            for (t, l) in [(Tab::Audio, tr("Audio")), (Tab::ReplaySettings, tr("Replays")), (Tab::General, tr("General"))] {
                if chip(ui, l, self.tab == t, accent, 110.0).clicked() {
                    self.tab = t;
                    self.stop_capture();
                }
            }
        });
        ui.add_space(10.0);
    }

    fn page_header(ui: &mut egui::Ui, title: &str, subtitle: &str) {
        ui.add_space(4.0);
        ui.label(RichText::new(tr(title)).heading());
        if !subtitle.is_empty() {
            ui.label(RichText::new(tr(subtitle)).weak());
        }
        ui.add_space(8.0);
    }

    // ---- Sounds ---------------------------------------------------------------

    fn sound_ids_filtered(&self) -> Vec<String> {
        let q = self.search.trim().to_lowercase();
        let mut list: Vec<&SoundEntry> = self
            .cfg
            .sounds
            .iter()
            .filter(|s| {
                q.is_empty()
                    || s.label().to_lowercase().contains(&q)
                    || s.id.contains(&q)
                    || s.tags.iter().any(|t| t.to_lowercase().contains(&q))
            })
            .collect();
        match &self.sound_filter {
            SoundFilter::All => self.sort_sounds(&mut list),
            SoundFilter::Favorites => {
                list.retain(|s| s.favorite);
                self.sort_sounds(&mut list);
            }
            SoundFilter::Online(kind) => {
                list.retain(|s| self.is_online(&s.id, *kind));
                self.sort_sounds(&mut list);
            }
            SoundFilter::Tag(tag) => {
                list.retain(|s| s.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)));
                self.sort_sounds(&mut list);
            }
            SoundFilter::Recent => {
                list.retain(|s| self.stats.get(&s.id).last > 0);
                list.sort_by_key(|s| std::cmp::Reverse(self.stats.get(&s.id).last));
                list.truncate(PLAYED_MAX);
            }
            SoundFilter::MostPlayed => {
                list.retain(|s| self.stats.get(&s.id).count > 0);
                list.sort_by_key(|s| std::cmp::Reverse(self.stats.get(&s.id).count));
                list.truncate(PLAYED_MAX);
            }
            // The newest first.
            SoundFilter::Replays => {
                let dir = self.replay_dir();
                let when: HashMap<&Path, SystemTime> = self.replays.iter().map(|f| (f.path.as_path(), f.modified)).collect();
                list.retain(|s| self.is_replay(s, &dir));
                list.reverse();
                list.sort_by_cached_key(|s| std::cmp::Reverse(when.get(self.resolve(&s.path).as_path()).copied()));
            }
        }
        list.into_iter().map(|s| s.id.clone()).collect()
    }

    /// Put them in the order chosen above the list. They come in the order they were added.
    fn sort_sounds(&self, list: &mut [&SoundEntry]) {
        use std::cmp::Reverse;
        let name = |s: &SoundEntry| s.label().to_lowercase();
        match self.cfg.general.sort.as_str() {
            "newest" => list.reverse(),
            "name" => list.sort_by_cached_key(|s| name(s)),
            // By first tag; the ones without a tag at the end.
            "tag" => list.sort_by_cached_key(|s| (s.tags.is_empty(), s.tags.first().map(|t| t.to_lowercase()), name(s))),
            "most" => list.sort_by_cached_key(|s| (Reverse(self.stats.get(&s.id).count), name(s))),
            "recent" => list.sort_by_cached_key(|s| (Reverse(self.stats.get(&s.id).last), name(s))),
            "length" => list.sort_by_cached_key(|s| (self.length_of(s).map_or(u32::MAX, |ms| ms as u32), name(s))),
            _ => {}
        }
        if self.cfg.general.favorites_first && self.sound_filter == SoundFilter::All {
            list.sort_by_key(|s| !s.favorite);
        }
    }

    fn length_of(&self, s: &SoundEntry) -> Option<f32> {
        self.lengths.get(&s.path).map(|ms| s.played_ms(*ms))
    }

    /// Sorting by length: read the lengths that are not known yet, in the background.
    fn read_lengths(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.lengths_rx {
            loop {
                match rx.try_recv() {
                    Ok((path, ms)) => {
                        self.lengths.insert(path, ms);
                    }
                    Err(crossbeam_channel::TryRecvError::Empty) => return,
                    Err(crossbeam_channel::TryRecvError::Disconnected) => break,
                }
            }
            self.lengths_rx = None;
        }
        if self.cfg.general.sort != "length" {
            return;
        }
        let todo: Vec<(String, PathBuf)> = self.cfg.sounds.iter().filter(|s| !self.lengths.contains_key(&s.path)).map(|s| (s.path.clone(), self.resolve(&s.path))).collect();
        if todo.is_empty() {
            return;
        }
        let (tx, rx) = crossbeam_channel::unbounded();
        self.lengths_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for (path, file) in todo {
                // A file that cannot be read goes to the end of the list.
                let _ = tx.send((path, echo_ring::sound::file_ms(&file).unwrap_or(f32::MAX)));
            }
            ctx.request_repaint();
        });
    }

    /// "130 sounds    Sort by: Name"
    fn sort_line(&mut self, ui: &mut egui::Ui, ids: &[String]) {
        ui.horizontal(|ui| {
            if !ids.is_empty() {
                let text = tr("Select all {}").replace("{}", &ids.len().to_string());
                let g = ui.painter().layout_no_wrap(text.clone(), egui::FontId::proportional(13.0), pal().soft);
                let (r, resp) = ui.allocate_exact_size(egui::vec2(g.size().x + 36.0, 30.0), egui::Sense::click());
                let on = self.ticks.of(ids);
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on == Some(true), &text));
                let hot = resp.hovered() || resp.has_focus();
                sharing::paint_tick(ui.painter(), egui::pos2(r.left() + 16.0, r.center().y), on, hot);
                ui.painter().galley_with_override_text_color(egui::pos2(r.left() + 34.0, r.center().y - g.size().y / 2.0), g, if hot { pal().ink } else { pal().soft });
                if resp.clicked() {
                    self.ticks.all(ids);
                }
            }
            // These lists have an order of their own.
            if matches!(self.sound_filter, SoundFilter::Recent | SoundFilter::MostPlayed | SoundFilter::Replays) {
                return;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                let all = self.sound_filter == SoundFilter::All;
                let g = &mut self.cfg.general;
                egui::ComboBox::from_id_salt("sort").width(160.0).height(400.0).selected_text(sort_label(&g.sort)).show_ui(ui, |ui| {
                    for s in echo_ring::config::SORTS {
                        ui.selectable_value(&mut g.sort, s.to_string(), sort_label(s));
                    }
                    if all {
                        ui.separator();
                        ui.checkbox(&mut g.favorites_first, tr("Favourites on top"));
                    }
                });
                if ui.available_width() > 60.0 {
                    ui.label(RichText::new(tr("Sort by")).size(13.0).weak());
                }
            });
        });
    }

    /// Re-read the play counts the tray app keeps (every few seconds).
    fn refresh_stats(&mut self) {
        if self.stats_at.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            self.stats = echo_ring::stats::PlayStats::load(&echo_ring::stats::PlayStats::path(&self.config_dir()));
            self.stats_at = Some(Instant::now());
        }
    }

    fn sounds_tab(&mut self, ui: &mut egui::Ui) {
        // The last sound with this tag is gone.
        if let SoundFilter::Tag(t) = &self.sound_filter {
            if !self.cfg.sounds.iter().any(|s| s.tags.iter().any(|x| x.eq_ignore_ascii_case(t))) {
                self.sound_filter = SoundFilter::All;
            }
        }
        self.read_lengths(ui.ctx());
        self.delete_confirm_modal(ui);
        // Before the list is put in order: it is sorted by the date of the files.
        if self.sound_filter == SoundFilter::Replays && self.replays_at.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            self.refresh_replays();
        }
        let ids = self.sound_ids_filtered();
        if self.selected.as_ref().is_none_or(|id| self.cfg.sound(id).is_none()) {
            self.selected = ids.first().cloned();
        }
        if let Some(id) = self.selected.clone() {
            // In a small window the list keeps enough room for the names.
            let width = if ui.available_width() < 880.0 { 380.0 } else { 440.0 };
            egui::Panel::right("details")
                .exact_size(width)
                .resizable(false)
                .frame(egui::Frame::new().fill(pal().bg))
                .show(ui, |ui| self.sound_details(ui, &id));
        }
        egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 8, top: 16, bottom: 0 }).show(ui, |ui| self.sounds_list(ui, ids));
    }

    /// The list and what is above it.
    fn sounds_list(&mut self, ui: &mut egui::Ui, ids: Vec<String>) {
        self.ticks.ids.retain(|id| self.cfg.sound(id).is_some());
        if self.ticks.open || !self.ticks.ids.is_empty() {
            let r = egui::Panel::bottom("share-bar").resizable(false).show_separator_line(false).frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 6, bottom: 10 })).show(ui, |ui| self.share_bar(ui));
            self.tour_spot(tour::Spot::ShareBar, r.response.rect);
        }
        let narrow = ui.available_width() < 560.0;
        ui.horizontal(|ui| {
            // Two buttons of the same size.
            let word = |t: &str, col: Color32| RichText::new(tr(t)).font(semibold(14.5)).color(col);
            let width = |t: &str, font: egui::FontId| ui.painter().layout_no_wrap(t.to_string(), font, Color32::WHITE).size().x;
            let both = |add: &str| (width(tr(add), semibold(14.5)).max(width(tr("Share"), semibold(14.5))) + 2.0 * ui.spacing().button_padding.x).ceil();
            let name = self.sound_filter.title();
            let room = |add: &str, title: f32| title + 2.0 * both(add) + 30.0 <= ui.available_width();
            let big = egui::TextStyle::Heading.resolve(ui.style());
            let small = egui::FontId::new(18.0, big.family.clone());
            // Narrow window: a smaller title, then a shorter button.
            let fits = room("Add sounds", width(&name, big));
            let add_text = if fits || room("Add sounds", width(&name, small)) { "Add sounds" } else { "Add" };
            let size = egui::vec2(both(add_text), 36.0);
            let title = RichText::new(&name).heading();
            ui.label(if fits { title } else { title.size(18.0) });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let add = egui::Button::new(word(add_text, Color32::WHITE)).fill(pal().accent).stroke(egui::Stroke::NONE).min_size(size);
                let (add, _) = egui::containers::menu::MenuButton::from_button(add).ui(ui, |ui| self.add_menu(ui));
                self.tour_spot(tour::Spot::Add, add.rect);
                let share = ui.add(egui::Button::new(word("Share", pal().ink)).min_size(size)).on_hover_text(tr("Tick sounds, then choose where they go"));
                self.tour_spot(tour::Spot::Share, share.rect);
                if share.clicked() {
                    self.ticks.open = !self.ticks.open || !self.ticks.ids.is_empty();
                }
                if !narrow {

                    let w = (ui.available_width() - 8.0).clamp(60.0, 200.0);
                    self.search_field(ui, w);
                }
            });
        });
        if narrow {
            self.search_field(ui, ui.available_width() - 30.0);
        }
        if self.sound_filter == SoundFilter::Replays {
            self.replays_bar(ui);
        }
        if let SoundFilter::Online(kind) = self.sound_filter {
            self.online_cards(ui, kind);
            if ids.is_empty() {
                return;
            }
        }
        self.sort_line(ui, &ids);

        ui.add_space(4.0);
        if ids.is_empty() {
            ui.add_space(50.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(match self.sound_filter {
                    _ if self.cfg.sounds.is_empty() => tr("No sounds yet. Click \"Add sounds\" or drop files here."),
                    _ if !self.search.trim().is_empty() => tr("No sound matches."),
                    SoundFilter::Favorites => tr("No favourites yet: click the star on a sound."),
                    SoundFilter::Recent | SoundFilter::MostPlayed => tr("Nothing played yet."),
                    SoundFilter::Replays => tr("No replays yet."),
                    _ => tr("No sound matches."),
                }).weak());
            });
            return;
        }
        self.sound_rows(ui, &ids);
    }

    fn search_field(&mut self, ui: &mut egui::Ui, width: f32) {
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(tr("Search name or tag")).desired_width(width).margin(egui::Margin::symmetric(10, 8)));
    }

    /// The list: play, icon, name, hotkey. Everything else is in the panel on the right.
    fn sound_rows(&mut self, ui: &mut egui::Ui, ids: &[String]) {
        const ROW: f32 = 46.0;
        let c = pal();
        let ctx = ui.ctx().clone();
        let mut act: Option<(RowAct, String)> = None;
        // Up / Down move through the list when nothing is being typed or recorded.
        let mut scroll_to = None;
        let free = self.capture.is_none() && self.editor.is_none() && self.icon_picker.is_none() && self.share.is_none() && ctx.memory(|m| m.focused().is_none());
        if free {
            let step = ctx.input(|i| i.key_pressed(egui::Key::ArrowDown) as i32 - i.key_pressed(egui::Key::ArrowUp) as i32);
            if step != 0 {
                let cur = self.selected.as_ref().and_then(|s| ids.iter().position(|i| i == s)).map_or(0, |i| i as i32 + step);
                let i = cur.clamp(0, ids.len() as i32 - 1) as usize;
                self.selected = Some(ids[i].clone());
                scroll_to = Some(i);
            }
        }
        let playing = self.now_playing().map(|(id, _)| id);
        let replays = self.sound_filter == SoundFilter::Replays;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("sound-rows").auto_shrink([false, false]).show_rows(ui, ROW, ids.len(), |ui, range| {
            if let Some(i) = scroll_to {
                let top = ui.min_rect().top() + (i as f32 - range.start as f32) * ROW;
                ui.scroll_to_rect(egui::Rect::from_min_size(egui::pos2(ui.min_rect().left(), top), egui::vec2(10.0, ROW)), None);
            }
            for id in &ids[range] {
                let Some(s) = self.cfg.sound(id).cloned() else { continue };
                let selected = self.selected.as_ref() == Some(id);
                let missing = !self.resolve(&s.path).exists();
                let on = playing.as_ref() == Some(id);
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width() - 8.0, ROW), egui::Sense::click());
                if ui.clip_rect().contains(rect.center()) && !self.tour_spots.iter().any(|(s, _)| *s == tour::Spot::FirstSound) {
                    self.tour_spot(tour::Spot::FirstSound, rect.intersect(ui.clip_rect()));
                }
                let tick_r = egui::Rect::from_min_size(rect.min, egui::vec2(32.0, ROW));
                let tick = ui.interact(tick_r, egui::Id::unique(("row-tick", id)), egui::Sense::click());
                let ticked = self.ticks.ids.contains(id);
                tick.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, ticked, format!("{} {}", tr("Share"), s.label())));
                let play_r = tick_r.translate(egui::vec2(32.0, 0.0));
                let play = ui.interact(play_r, egui::Id::unique(("row-play", id)), egui::Sense::click());
                let star_r = egui::Rect::from_min_max(egui::pos2(rect.right() - 40.0, rect.top()), rect.max);
                let hear_r = star_r.translate(egui::vec2(-38.0, 0.0));
                let hear = ui.interact(hear_r, egui::Id::unique(("row-hear", id)), egui::Sense::click());
                hear.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{} {}", tr("Preview"), s.label())));
                let star = ui.interact(star_r, egui::Id::unique(("row-star", id)), egui::Sense::click());
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, s.label()));
                play.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{} {}", tr("Play"), s.label())));
                star.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Favourite")));
                let bin_r = hear_r.translate(egui::vec2(-38.0, 0.0));
                let bin = replays.then(|| ui.interact(bin_r, egui::Id::unique(("row-bin", id)), egui::Sense::click()));
                if let Some(b) = &bin {
                    b.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{} {}", tr("Delete"), s.label())));
                }
                let hovered = resp.hovered() || tick.hovered() || play.hovered() || star.hovered() || hear.hovered() || bin.as_ref().is_some_and(|b| b.hovered());
                let p = ui.painter();
                if selected {
                    p.rect_filled(rect, 8.0, c.pick);
                } else if hovered {
                    p.rect_filled(rect, 8.0, c.hover);
                } else {
                    p.hline(rect.x_range(), rect.bottom(), egui::Stroke::new(1.0, c.line));
                }
                sharing::paint_tick(p, egui::pos2(rect.left() + 16.0, rect.center().y), Some(ticked), tick.hovered() || tick.has_focus());
                // Play or stop.
                let pc = play_r.center();
                let col = if on || play.hovered() { c.link } else { c.ink };
                if on {
                    p.rect_filled(egui::Rect::from_center_size(pc, egui::vec2(11.0, 11.0)), 1.0, col);
                } else {
                    p.add(egui::Shape::convex_polygon(vec![pc + egui::vec2(-4.5, -6.5), pc + egui::vec2(6.5, 0.0), pc + egui::vec2(-4.5, 6.5)], col, egui::Stroke::NONE));
                }
                // Icon, or the initials.
                let ic = egui::pos2(rect.left() + 82.0, rect.center().y);
                let icon = s.icon.clone().filter(|i| !i.trim().is_empty()).or_else(|| s.tags.iter().any(|t| t == echo_ring::config::REPLAY_TAG).then(|| REPLAY_ICON.to_string()));
                match icon.as_deref().and_then(|i| self.icon_texture(&ctx, i)) {
                    Some(t) => {
                        p.image(t, egui::Rect::from_center_size(ic, egui::vec2(32.0, 32.0)), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    None => {
                        p.circle_filled(ic, 13.0, c.ctl);
                        p.text(ic, egui::Align2::CENTER_CENTER, initials(s.label()), egui::FontId::proportional(11.5), c.soft);
                    }
                }
                // Right side: star, preview, hotkey or what the list is sorted by.
                headphones(p, hear_r.center(), if hear.hovered() { c.link } else { c.soft });
                if let Some(b) = &bin {
                    trash(p, bin_r.center(), if b.hovered() { c.danger } else { c.soft });
                }
                if s.favorite || hovered {
                    let col = if s.favorite { c.star } else { c.soft };
                    p.text(star_r.center(), egui::Align2::CENTER_CENTER, if s.favorite { "\u{2605}" } else { "\u{2606}" }, egui::FontId::proportional(21.0), col);
                }
                let st = self.stats.get(id);
                let mut note = s.hotkey.clone().unwrap_or_default();
                match self.sound_filter {
                    SoundFilter::MostPlayed => note = format!("\u{00D7}{}", st.count),
                    SoundFilter::Recent => note = ago(st.last),
                    SoundFilter::Replays => {
                        note = self.replay_file(&s).map(|f| {
                            let when = f.modified.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                            // A long name matters more than the length, and than the date.
                            let long = format!("{}  \u{00B7}  {:.0} s", ago(when), f.bytes as f32 * 8.0 / (self.cfg.replay.bitrate_kbps.max(1) as f32 * 1000.0));
                            let width = |t: &str, f: egui::FontId| p.layout_no_wrap(t.to_string(), f, c.ink).size().x;
                            let room = bin_r.left() - 4.0 - 10.0 - (rect.left() + 106.0) - width(s.label(), semibold(14.5));
                            [long, ago(when)].into_iter().find(|t| width(t, egui::FontId::proportional(13.0)) <= room).unwrap_or_default()
                        }).unwrap_or_default();
                    }
                    _ => match self.cfg.general.sort.as_str() {
                        "most" => note = format!("\u{00D7}{}", st.count),
                        "recent" => note = if st.last > 0 { ago(st.last) } else { String::new() },
                        "length" => note = self.length_of(&s).filter(|ms| *ms < 1e9).map(fmt_secs).unwrap_or_default(),
                        _ => {}
                    },
                }
                let g = p.layout_no_wrap(note, egui::FontId::proportional(13.0), c.soft);
                let mut right = if replays { bin_r.left() } else { hear_r.left() } - 4.0 - g.size().x;
                p.galley(egui::pos2(right, rect.center().y - g.size().y / 2.0), g, c.soft);
                // Tags, as many as fit beside the whole name; "+2" for the others.
                let name_w = p.layout_no_wrap(s.label().to_string(), semibold(14.5), c.ink).size().x;
                let mut room = right - 10.0 - (rect.left() + 106.0) - name_w - 12.0;
                let (after, badge_hit) = self.online_badges(ui, id, rect, right, &mut room);
                right = after;
                let p = ui.painter();
                let mut shown: Vec<&String> = Vec::new();
                // Every line here is a replay: no need to say it again.
                let tags: Vec<&String> = s.tags.iter().filter(|t| !replays || t.as_str() != echo_ring::config::REPLAY_TAG).collect();
                for t in tags.iter().copied().take(3) {
                    let w = tag_size(p, t, 12.5).x + 6.0;
                    if w > room - if shown.len() + 1 < tags.len() { 24.0 } else { 0.0 } {
                        break;
                    }
                    room -= w;
                    shown.push(t);
                }
                if !shown.is_empty() && shown.len() < tags.len() {
                    let g = p.layout_no_wrap(format!("+{}", tags.len() - shown.len()), egui::FontId::proportional(12.5), c.soft);
                    right -= g.size().x + 10.0;
                    p.galley(egui::pos2(right, rect.center().y - g.size().y / 2.0), g, c.soft);
                }
                let mut tag_hit = None;
                for t in shown.iter().rev() {
                    let w = tag_size(p, t, 12.5).x;
                    right -= w + if right > if replays { bin_r.left() } else { hear_r.left() } - 5.0 { 0.0 } else { 6.0 };
                    let r = egui::Rect::from_min_size(egui::pos2(right, rect.center().y - 12.0), egui::vec2(w, 24.0));
                    let (text, back) = tag_colors(t, dark());
                    let back = if selected && !dark() { c.bg } else { back };
                    paint_tag(p, r, t, 12.5, text, back, 10.0);
                    let hit = ui.interact(r, egui::Id::unique(("row-tag", id, t.as_str())), egui::Sense::click());
                    if hit.hovered() {
                        p.rect_stroke(r, 5.0, egui::Stroke::new(1.5, text), egui::StrokeKind::Inside);
                    }
                    if hit.on_hover_text(tr("Show the sounds with this tag")).clicked() {
                        tag_hit = Some((*t).clone());
                    }
                }
                let name_r = egui::Rect::from_min_max(egui::pos2(rect.left() + 106.0, rect.top()), egui::pos2(right - 10.0, rect.bottom()));
                paint_text(p, name_r, s.label(), semibold(14.5), if missing { c.danger } else { c.ink });

                if tick.clicked() {
                    self.ticks.click(id, ids, ui.input(|i| i.modifiers.shift));
                } else if let Some(kind) = badge_hit {
                    self.sound_filter = SoundFilter::Online(kind);
                } else if play.on_hover_text(if on { tr("Stop all sounds") } else { tr("Play for everyone (virtual mic and headphones)") }).clicked() {
                    act = Some((if on { RowAct::Stop } else { RowAct::Live }, id.clone()));
                } else if hear.on_hover_text(tr("Preview in your headphones only")).clicked() {
                    act = Some((RowAct::Preview, id.clone()));
                } else if bin.is_some_and(|b| b.on_hover_text(tr("Delete the file from your PC")).clicked()) {
                    self.confirm_delete = Some(self.resolve(&s.path));
                } else if star.on_hover_text(tr("Favourite")).clicked() {
                    act = Some((RowAct::Star, id.clone()));
                } else if let Some(t) = tag_hit {
                    self.sound_filter = SoundFilter::Tag(t);
                } else if resp.clicked() {
                    self.selected = Some(id.clone());
                } else if resp.double_clicked() {
                    act = Some((RowAct::Live, id.clone()));
                }
                resp.context_menu(|ui| {
                    let star_label = if s.favorite { tr("Remove from favourites") } else { tr("Add to favourites") };
                    for (a, label) in [
                        (RowAct::Live, tr("Play for everyone")),
                        (RowAct::Preview, tr("Preview in your headphones only")),
                        (RowAct::Edit, tr("Trim & fade...")),
                        (RowAct::Star, star_label),
                    ] {
                        if ui.button(label).clicked() {
                            act = Some((a, id.clone()));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button(RichText::new(tr("Remove from Echo Ring")).color(c.danger)).on_hover_text(tr("The file stays on your PC")).clicked() {
                        act = Some((RowAct::Remove, id.clone()));
                        ui.close();
                    }
                });
                if missing {
                    resp.on_hover_text(tr("File not found: {}").replace("{}", &s.path));
                }
            }
        });
        let Some((a, id)) = act else { return };
        let Some(entry) = self.cfg.sound(&id).cloned() else { return };
        match a {
            RowAct::Live => {
                self.selected = Some(id.clone());
                self.play_live(&id);
            }
            RowAct::Stop => self.stop_everything(),
            RowAct::Preview => {
                self.selected = Some(id);
                self.preview(&entry);
            }
            RowAct::Edit => self.open_editor(&entry),
            RowAct::Star => {
                if let Some(s) = self.cfg.sounds.iter_mut().find(|s| s.id == id) {
                    s.favorite = !s.favorite;
                }
            }
            RowAct::Remove => self.remove_with_undo(&id),
        }
    }

    /// Everything about one sound, in the panel on the right: a coloured header (icon, name, tags,
    /// shape of the sound, preview) that stays in view, and three tabs under it.
    fn sound_details(&mut self, ui: &mut egui::Ui, id: &str) {
        let Some(idx) = self.cfg.sounds.iter().position(|s| s.id == id) else { return };
        let conflicts = self.cfg.hotkey_conflicts();
        let entry = self.cfg.sounds[idx].clone();
        let c = pal();
        self.request_wave(ui.ctx(), &entry);
        let mut remove = false;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::Frame::new().fill(c.accent).inner_margin(egui::Margin { left: 20, right: 20, top: 18, bottom: 16 }).show(ui, |ui| self.sound_header(ui, idx, &entry));

        // ---- Tabs
        let (bar, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), egui::Sense::hover());
        ui.painter().hline(bar.x_range(), bar.bottom(), egui::Stroke::new(1.0, c.line));
        for (i, name) in [tr("Playing"), tr("Effects"), tr("File")].into_iter().enumerate() {
            let w = bar.width() / 3.0;
            let r = egui::Rect::from_min_size(bar.min + egui::vec2(w * i as f32, 0.0), egui::vec2(w, bar.height()));
            let resp = ui.interact(r, egui::Id::unique(("d-tab", i)), egui::Sense::click());
            let on = self.detail_tab == i;
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
            let col = if on || resp.hovered() || resp.has_focus() { c.link } else { c.ink };
            let text = if i == 1 && !entry.fx.is_none() { format!("{name} \u{2022}") } else { name.to_string() };
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, text, if on { semibold(14.5) } else { egui::FontId::proportional(14.5) }, col);
            if on {
                ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(r.left(), r.bottom() - 3.0), r.max), 0.0, c.link);
            }
            if resp.clicked() {
                self.detail_tab = i;
                self.stop_capture();
            }
        }
        egui::Frame::new().inner_margin(egui::Margin { left: 20, right: 6, top: 14, bottom: 8 }).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt(("details-scroll", self.detail_tab)).auto_shrink([false, false]).show(ui, |ui| {
                let w = ui.available_width() - 14.0;
                ui.set_max_width(w);
                ui.spacing_mut().item_spacing.y = 14.0;
                match self.detail_tab {
                    0 => self.sound_playing(ui, idx, id, &conflicts, w),
                    1 => effects_ui(ui, &mut self.cfg.sounds[idx].fx, w),
                    _ => {
                        let path = self.resolve(&entry.path);
                        ui.add(egui::Label::new(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).wrap());
                        ui.add(egui::Label::new(RichText::new(path.parent().map(|p| p.display().to_string()).unwrap_or_default()).small().weak()).wrap());
                        ui.horizontal(|ui| {
                            if ui.add(egui::Button::new(tr("Show in folder")).min_size(egui::vec2(0.0, 36.0))).clicked() {
                                let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
                            }
                            if ui.add(egui::Button::new(RichText::new(tr("Remove")).color(c.danger)).min_size(egui::vec2(0.0, 36.0))).on_hover_text(tr("Remove from Echo Ring (the file stays on disk)")).clicked() {
                                remove = true;
                            }
                        });
                    }
                }
            });
        });
        if remove {
            self.remove_with_undo(id);
            self.selected = None;
        }
    }

    /// The coloured part: white on the accent in both looks.
    fn sound_header(&mut self, ui: &mut egui::Ui, idx: usize, entry: &SoundEntry) {
        const WHITE: Color32 = Color32::WHITE;
        let faint = Color32::from_white_alpha(90);
        let w = ui.available_width();
        let ctx = ui.ctx().clone();
        // ---- Icon, name, star
        let (top, _) = ui.allocate_exact_size(egui::vec2(w, 76.0), egui::Sense::hover());
        let icon_r = egui::Rect::from_min_size(top.min, egui::vec2(76.0, 76.0));
        let icon = ui.interact(icon_r, egui::Id::unique("d-icon"), egui::Sense::click());
        icon.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{} {}", tr("Preview"), entry.label())));
        // On top of the icon's corner, so it gets the click there.
        let edit_r = egui::Rect::from_center_size(icon_r.right_bottom() - egui::vec2(7.0, 7.0), egui::vec2(28.0, 28.0));
        let edit = ui.interact(edit_r, egui::Id::unique("d-icon-edit"), egui::Sense::click());
        edit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Choose an icon")));
        let tex = entry.icon.as_deref().and_then(|i| self.icon_texture(&ctx, i));
        let p = ui.painter();
        p.rect_filled(icon_r, 16.0, WHITE);
        match tex {
            Some(t) => {
                p.image(t, egui::Rect::from_center_size(icon_r.center(), egui::vec2(60.0, 60.0)), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), WHITE);
            }
            None => {
                let v = |x: f32, y: f32| icon_r.center() + egui::vec2(x, y);
                p.add(egui::Shape::convex_polygon(vec![v(-10.0, -15.0), v(15.0, 0.0), v(-10.0, 15.0)], LIGHT_PAL.soft, egui::Stroke::NONE));
            }
        }
        if icon.hovered() || icon.has_focus() {
            p.rect_stroke(icon_r, 16.0, egui::Stroke::new(3.0, faint), egui::StrokeKind::Outside);
        }
        // A pencil
        let c = edit_r.center();
        let (back, ink) = if edit.hovered() || edit.has_focus() { (WHITE, pal().accent) } else { (LIGHT_PAL.ink, WHITE) };
        p.circle(c, 13.0, back, egui::Stroke::new(2.0, WHITE));
        p.line_segment([c + egui::vec2(-2.8, 2.8), c + egui::vec2(4.2, -4.2)], egui::Stroke::new(4.0, ink));
        p.add(egui::Shape::convex_polygon(vec![c + egui::vec2(-5.8, 5.8), c + egui::vec2(-4.9, 2.1), c + egui::vec2(-2.1, 4.9)], ink, egui::Stroke::NONE));
        if edit.on_hover_text(tr("Choose an icon")).clicked() {
            self.open_icon_picker(&entry.id);
        } else if icon.on_hover_text(tr("Preview in your headphones only")).clicked() {
            self.preview(entry);
        }
        let star_r = egui::Rect::from_min_size(egui::pos2(top.right() - 40.0, top.center().y - 20.0), egui::vec2(40.0, 40.0));
        let star = ui.interact(star_r, egui::Id::unique("d-star"), egui::Sense::click());
        star.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Favourite")));
        if star.hovered() || star.has_focus() {
            ui.painter().circle_filled(star_r.center(), 19.0, Color32::from_white_alpha(40));
        }
        ui.painter().text(star_r.center(), egui::Align2::CENTER_CENTER, if entry.favorite { "\u{2605}" } else { "\u{2606}" }, egui::FontId::proportional(27.0), WHITE);
        if star.on_hover_text(tr("Favourite")).clicked() {
            self.cfg.sounds[idx].favorite = !entry.favorite;
        }
        let name_r = egui::Rect::from_min_max(egui::pos2(icon_r.right() + 12.0, top.top() + 10.0), egui::pos2(star_r.left() - 4.0, top.top() + 44.0));
        let mut name = entry.name.clone().unwrap_or_else(|| entry.id.clone());
        let mut line = ui.new_child(egui::UiBuilder::new().id_salt("d-name").max_rect(name_r).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let r = line.add(egui::TextEdit::singleline(&mut name).font(semibold(21.0)).text_color(WHITE).frame(egui::Frame::NONE).desired_width(name_r.width()));
        if r.has_focus() {
            ui.painter().hline(name_r.x_range(), name_r.bottom(), egui::Stroke::new(1.5, WHITE));
        }
        let renamed = r.lost_focus();
        r.on_hover_text(tr("Click to rename"));
        let s = &mut self.cfg.sounds[idx];
        if Some(&name) != s.name.as_ref() && !(s.name.is_none() && name == s.id) {
            s.name = Some(name);
        }
        if renamed {
            self.sync_replay_file_name(&entry.id);
        }
        let wave = self.waves.get(&Self::wave_key(entry)).and_then(|w| w.as_ref());
        let mut info: Vec<String> = wave.map(|w| fmt_secs(w.ms)).into_iter().collect();
        let st = self.stats.get(&entry.id);
        if st.count > 0 {
            info.push(tr("Played {n} times, last {ago}").replace("{n}", &st.count.to_string()).replace("{ago}", &ago(st.last)));
        }
        let info_r = egui::Rect::from_min_max(egui::pos2(name_r.left(), name_r.bottom()), egui::pos2(name_r.right(), name_r.bottom() + 22.0));
        paint_text(ui.painter(), info_r, &info.join("  \u{00B7}  "), egui::FontId::proportional(12.5), WHITE);
        ui.add_space(12.0);

        // ---- Tags
        self.header_tags(ui, idx, entry);
        ui.add_space(10.0);

        // ---- Waveform with the play position
        let frac = self.now_playing().filter(|(p, _)| *p == entry.id).map(|(_, f)| f);
        let (rect, graph) = ui.allocate_exact_size(egui::vec2(w, 70.0), egui::Sense::click());
        graph.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{} {}", tr("Preview"), entry.label())));
        let p = ui.painter();
        if graph.hovered() || graph.has_focus() {
            p.rect_filled(rect.expand2(egui::vec2(6.0, 4.0)), 10.0, Color32::from_white_alpha(28));
        }
        match self.waves.get(&Self::wave_key(entry)).and_then(|w| w.as_ref()) {
            Some(wv) => {
                let n = wv.bars.len() as f32;
                for (i, b) in wv.bars.iter().enumerate() {
                    let x = rect.left() + rect.width() * (i as f32 + 0.5) / n;
                    let h = (b * rect.height() * 0.5).max(1.5);
                    let done = frac.is_none_or(|f| (i as f32) < f * n);
                    p.line_segment([egui::pos2(x, rect.center().y - h), egui::pos2(x, rect.center().y + h)], egui::Stroke::new(rect.width() / n * 0.6, if done { WHITE } else { faint }));
                }
            }
            None => {
                p.hline(rect.x_range(), rect.center().y, egui::Stroke::new(2.0, faint));
            }
        }
        if graph.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr("Preview in your headphones only")).clicked() {
            self.preview(entry);
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let size = egui::vec2((w - 8.0) / 2.0, 42.0);
            let b = egui::Button::new(RichText::new(tr("Preview")).font(semibold(15.0)).color(LIGHT_PAL.ink)).fill(WHITE).stroke(egui::Stroke::NONE).min_size(size);
            if ui.add(b).on_hover_text(tr("Preview in your headphones only")).clicked() {
                self.preview(entry);
            }
            let edited = entry.is_trimmed();
            let label = if edited { format!("{} \u{2022}", tr("Trim & fade")) } else { tr("Trim & fade").to_string() };
            let b = egui::Button::new(RichText::new(label).font(semibold(15.0)).color(WHITE)).fill(Color32::from_white_alpha(45)).stroke(egui::Stroke::NONE).min_size(size);
            if ui.add(b).on_hover_text(if edited { tr("Trimmed / faded (the file is unchanged)") } else { tr("Cut the start or end and add fades. The file itself is not changed.") }).clicked() {
                self.open_editor(entry);
            }
        });
    }

    /// The tags of a sound: click one to list its sounds, point at it for the cross, "+ tag" adds one.
    fn header_tags(&mut self, ui: &mut egui::Ui, idx: usize, entry: &SoundEntry) {
        let mut add: Option<String> = None;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            ui.horizontal_wrapped(|ui| {
                for t in &entry.tags {
                    let size = tag_size(ui.painter(), t, 13.5) + egui::vec2(12.0, 0.0);
                    let size = egui::vec2(size.x.min(ui.max_rect().width()), size.y);
                    let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
                    let cross = egui::Rect::from_min_max(egui::pos2(rect.right() - 22.0, rect.top()), rect.max);
                    let x = ui.interact(cross, r.id.with("x"), egui::Sense::click());
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, t));
                    x.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}: {t}", tr("Remove this tag"))));
                    let col = tag_colors(t, false).0;
                    let show = r.hovered() || x.hovered() || r.has_focus() || x.has_focus();
                    // In the middle; it moves aside for the cross.
                    ui.painter().rect_filled(rect, 5.0, Color32::WHITE);
                    paint_tag(ui.painter(), rect.translate(egui::vec2(if show { 0.0 } else { 6.0 }, 0.0)), t, 13.5, col, Color32::TRANSPARENT, 22.0);
                    if show {
                        let at = cross.center() - egui::vec2(1.0, 0.0);
                        if x.hovered() || x.has_focus() {
                            ui.painter().circle_filled(at, 8.0, col.gamma_multiply(0.2));
                        }
                        for d in [egui::vec2(3.5, 3.5), egui::vec2(3.5, -3.5)] {
                            ui.painter().line_segment([at - d, at + d], egui::Stroke::new(1.5, col));
                        }
                    }
                    if x.on_hover_text(tr("Remove this tag")).clicked() {
                        self.cfg.sounds[idx].tags.retain(|x| x != t);
                    } else if r.on_hover_text(tr("Show the sounds with this tag")).clicked() {
                        self.sound_filter = SoundFilter::Tag(t.clone());
                    }
                }
                let plus = egui::Button::new(RichText::new(tr("+ tag")).size(13.0).color(Color32::WHITE)).fill(Color32::from_white_alpha(35)).stroke(egui::Stroke::NONE).corner_radius(5).min_size(egui::vec2(0.0, TAG_H));
                let r = ui.add(plus);
                // Stays open while typing; a tag that is used elsewhere is one click away.
                egui::Popup::menu(&r).id(egui::Id::unique("add-tag")).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                    ui.set_width(210.0);
                    let e = ui.add(egui::TextEdit::singleline(&mut self.new_tag).hint_text(tr("New tag")).desired_width(186.0).margin(egui::Margin::symmetric(8, 7)));
                    if r.clicked() {
                        e.request_focus();
                    }
                    if e.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        add = Some(std::mem::take(&mut self.new_tag));
                        ui.close();
                    }
                    let typed = self.new_tag.trim().to_lowercase();
                    let others: Vec<String> = self.tags_in_use().into_iter().map(|t| t.0).filter(|t| !entry.tags.iter().any(|x| x.eq_ignore_ascii_case(t)) && t.to_lowercase().contains(&typed)).collect();
                    if !others.is_empty() {
                        ui.add_space(6.0);
                        egui::ScrollArea::vertical().max_height(170.0).show(ui, |ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                            ui.horizontal_wrapped(|ui| {
                                for t in others {
                                    if tag_button(ui, &t).clicked() {
                                        add = Some(t);
                                        ui.close();
                                    }
                                }
                            });
                        });
                    }
                });
            });
        });
        if let Some(t) = add {
            let t = t.trim().to_string();
            let tags = &mut self.cfg.sounds[idx].tags;
            if !t.is_empty() && !tags.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                tags.push(t);
            }
            self.new_tag.clear();
        }
    }

    /// Hotkey, volume, who hears it, pressed again.
    fn sound_playing(&mut self, ui: &mut egui::Ui, idx: usize, id: &str, conflicts: &HashMap<Hotkey, Vec<String>>, w: f32) {
        side_line(ui, tr("Hotkey"), |ui| {
            let hk = self.cfg.sounds[idx].hotkey.clone().unwrap_or_default();
            if let Some(new) = self.hotkey_button(ui, &hk, Capture::Sound(id.to_string()), conflicts) {
                self.cfg.sounds[idx].hotkey = new;
            }
        });
        let s = &mut self.cfg.sounds[idx];
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(92.0, 30.0), egui::Sense::hover());
            paint_text(ui.painter(), r, tr("Volume"), egui::FontId::proportional(14.5), pal().ink);
            ui.spacing_mut().slider_width = (w - 92.0 - 72.0).max(60.0);
            let mut pct = s.volume * 100.0;
            if ui.add(egui::Slider::new(&mut pct, 0.0..=200.0).show_value(false)).changed() {
                s.volume = pct.round() / 100.0;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(format!("{:.0} %", s.volume * 100.0)));
        });
        side_line(ui, tr("Who hears it"), |ui| {
            egui::ComboBox::from_id_salt("d-route").width(170.0).selected_text(route_label(s.route)).show_ui(ui, |ui| {
                for r in Route::ALL {
                    ui.selectable_value(&mut s.route, r, route_label(r)).on_hover_text(match r {
                        Route::Both => tr("Into the virtual mic and in your headphones"),
                        Route::Mic => tr("Only into the virtual mic (you don't hear it)"),
                        Route::Monitor => tr("Only in your headphones (others don't hear it)"),
                    });
                }
            });
        });
        side_line(ui, tr("Pressed again"), |ui| {
            egui::ComboBox::from_id_salt("d-mode").width(170.0).selected_text(mode_label(s.mode)).show_ui(ui, |ui| {
                for m in PlayMode::ALL {
                    ui.selectable_value(&mut s.mode, m, mode_label(m)).on_hover_text(mode_help(m));
                }
            });
        });
    }

    fn wave_key(e: &SoundEntry) -> String {
        e.edit_key(&e.path)
    }

    /// Read a sound's shape and length in the background, one sound at a time. Only the bars are kept.
    fn request_wave(&mut self, ctx: &egui::Context, e: &SoundEntry) {
        while let Ok((key, wave)) = self.wave_rx.try_recv() {
            self.waves.insert(key, wave);
            self.wave_busy = false;
        }
        let key = Self::wave_key(e);
        if self.wave_busy || self.waves.contains_key(&key) {
            return;
        }
        self.wave_busy = true;
        let (tx, ctx, path, e) = (self.wave_tx.clone(), ctx.clone(), self.resolve(&e.path), e.clone());
        std::thread::spawn(move || {
            let wave = Sound::load_for(&path, &e).ok().map(|s| Wave::of(&s));
            let _ = tx.send((key, wave));
            ctx.request_repaint();
        });
    }

    /// Take a sound off the list, with a way back for a few seconds.
    fn remove_with_undo(&mut self, id: &str) {
        let sounds: Vec<(usize, SoundEntry)> = self.cfg.sounds.iter().cloned().enumerate().filter(|(_, s)| s.id == id).collect();
        let mut slots = Vec::new();
        for (p, page) in self.cfg.wheel.pages.iter().enumerate() {
            slots.extend(page.slots.iter().enumerate().filter(|(_, s)| *s == id).map(|(i, _)| (p, i)));
        }
        self.remove_sounds(|s| s.id == id);
        self.removed = sounds.into_iter().next().map(|(at, sound)| Removed { sound, at, slots, when: Instant::now() });
        self.wheel_pages_changed();
    }

    /// Bring the removed sound back: same place in the list, same wheel slots, same hotkey.
    fn undo_remove(&mut self) {
        let Some(r) = self.removed.take() else { return };
        if self.cfg.sound(&r.sound.id).is_some() {
            return;
        }
        for (p, i) in r.slots {
            // A slot that got something else meanwhile keeps it.
            if let Some(slot) = self.cfg.wheel.pages.get_mut(p).and_then(|p| p.slots.get_mut(i)).filter(|s| s.is_empty()) {
                *slot = r.sound.id.clone();
            }
        }
        self.selected = Some(r.sound.id.clone());
        let at = r.at.min(self.cfg.sounds.len());
        self.cfg.sounds.insert(at, r.sound);
    }

    /// "Airhorn removed  Undo", over the bottom of the page.
    fn undo_ui(&mut self, ctx: &egui::Context) {
        const SECONDS: f32 = 12.0;
        let Some(r) = &self.removed else { return };
        if r.when.elapsed().as_secs_f32() > SECONDS {
            self.removed = None;
            return;
        }
        let c = pal();
        let text = tr("{} removed").replace("{}", r.sound.label());
        let mut undo = !ctx.egui_wants_keyboard_input() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z));
        let mut close = false;
        egui::Area::new(egui::Id::unique("undo")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(106.0, -80.0)).show(ctx, |ui| {
            egui::Frame::new().fill(c.bar).corner_radius(12).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(ellipsize(&text, 48)).size(14.5).color(Color32::WHITE));
                    ui.add_space(8.0);
                    let b = egui::Button::new(RichText::new(tr("Undo")).font(semibold(14.5)).color(Color32::WHITE)).fill(BAR_ACCENT).stroke(egui::Stroke::NONE).corner_radius(8).min_size(egui::vec2(84.0, 30.0));
                    undo |= ui.add(b).on_hover_text("Ctrl+Z").clicked();
                    close = ui.add(egui::Button::new(RichText::new("\u{2715}").color(Color32::from_rgb(178, 184, 200))).frame(false)).on_hover_text(tr("Close")).clicked();
                });
            });
        });
        if undo {
            self.undo_remove();
        } else if close {
            self.removed = None;
        }
    }

    /// Remove sounds (and their wheel slots) matching `pred`.
    fn remove_sounds(&mut self, pred: impl Fn(&SoundEntry) -> bool) {
        let gone: Vec<String> = self.cfg.sounds.iter().filter(|s| pred(s)).map(|s| s.id.clone()).collect();
        self.cfg.sounds.retain(|s| !gone.contains(&s.id));
        for p in &mut self.cfg.wheel.pages {
            for slot in &mut p.slots {
                if gone.contains(slot) {
                    slot.clear();
                }
            }
        }
    }

    // ---- Wheel ----------------------------------------------------------------

    /// Label and icon a wheel slot value shows.
    fn slot_display(&self, id: &str) -> Option<(String, String)> {
        if id.is_empty() {
            None
        } else if id == STOP_ALL_SLOT {
            Some((tr("Stop all").into(), STOP_ICON.into()))
        } else if id == LAST_REPLAY_SLOT {
            Some((tr("Last replay").into(), REPLAY_ICON.into()))
        } else if id == SAVE_REPLAY_SLOT {
            Some((tr("Save replay").into(), self.cfg.replay.save_icon(false)))
        } else if id == SAVE_LONG_REPLAY_SLOT {
            Some((tr("Save long replay").into(), self.cfg.replay.save_icon(true)))
        } else if let Some(v) = LiveVoice::from_slot(id) {
            Some((tr(v.label()).into(), v.icon().into()))
        } else if let Some(tag) = id.strip_prefix(echo_ring::config::RANDOM_SLOT_PREFIX) {
            Some((format!("{} {tag}", tr("Random")), "om:1F3B2".into()))
        } else {
            self.cfg.sound(id).map(|s| (s.label().to_string(), s.icon.clone().unwrap_or_default()))
        }
    }

    /// A small menu to use a mouse button (including left/right click) as the key.
    fn mouse_menu(ui: &mut egui::Ui, id: &str) -> Option<String> {
        let mut out = None;
        ui.push_id(id, |ui| {
            ui.menu_button(tr("Mouse..."), |ui| {
                for (label, v) in [
                    ("Left click", "Mouse1"),
                    ("Right click", "Mouse2"),
                    ("Middle click (wheel button)", "Mouse3"),
                    ("Back side button", "Mouse4"),
                    ("Forward side button", "Mouse5"),
                ] {
                    if ui.button(tr(label)).clicked() {
                        out = Some(v.to_string());
                        ui.close();
                    }
                }
            });
        });
        out
    }

    fn wheel_tab(&mut self, ui: &mut egui::Ui) {
        let conflicts = self.cfg.hotkey_conflicts();
        Self::page_header(ui, "Wheel", "Click a sound to add it. Greyed sounds are already on a wheel, and the label says which one.");
        egui::Frame::group(ui.style()).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut line = egui::text::LayoutJob::default();
            let w = &self.cfg.wheel;
            for (i, (text, key)) in [("Wheel keys: hold", &w.hotkey), ("previous page", &w.prev_page), ("next page", &w.next_page)].into_iter().enumerate() {
                let soft = egui::TextFormat::simple(egui::FontId::proportional(14.0), pal().soft);
                line.append(&format!("{}{} ", if i > 0 { ", " } else { "" }, tr(text)), 0.0, soft);
                line.append(if key.trim().is_empty() { tr("(no key)") } else { key }, 0.0, egui::TextFormat::simple(semibold(14.0), pal().ink));
            }
            egui::CollapsingHeader::new(line).id_salt("wheel-keys-line").show(ui, |ui| {
                ui.add_space(4.0);
                self.wheel_keys(ui, &conflicts);
            });
        });
        ui.add_space(8.0);
        self.wheel_editor(ui, &conflicts);
    }

    /// The wheel's keys: on the Wheel page and on the Shortcuts page.
    fn wheel_keys(&mut self, ui: &mut egui::Ui, conflicts: &HashMap<Hotkey, Vec<String>>) {
        egui::Grid::new("wheel-keys").num_columns(3).min_col_width(60.0).spacing([12.0, 8.0]).show(ui, |ui| {
            key_label(ui, "Hold to open the wheel");
            let cur = self.cfg.wheel.hotkey.clone();
            if let Some(v) = self.hotkey_button(ui, &cur, Capture::Wheel, conflicts) {
                self.cfg.wheel.hotkey = v.unwrap_or_default();
            }
            if let Some(m) = Self::mouse_menu(ui, "m-wheel") {
                self.cfg.wheel.hotkey = m;
            }
            ui.end_row();
            key_label(ui, "Previous page (while open)");
            let cur = self.cfg.wheel.prev_page.clone();
            if let Some(v) = self.hotkey_button(ui, &cur, Capture::PrevPage, conflicts) {
                self.cfg.wheel.prev_page = v.unwrap_or_default();
            }
            if let Some(m) = Self::mouse_menu(ui, "m-prev") {
                self.cfg.wheel.prev_page = m;
            }
            ui.end_row();
            key_label(ui, "Next page (while open)");
            let cur = self.cfg.wheel.next_page.clone();
            if let Some(v) = self.hotkey_button(ui, &cur, Capture::NextPage, conflicts) {
                self.cfg.wheel.next_page = v.unwrap_or_default();
            }
            if let Some(m) = Self::mouse_menu(ui, "m-next") {
                self.cfg.wheel.next_page = m;
            }
            ui.end_row();
        });
        ui.label(RichText::new(tr("The mouse wheel also turns the pages. These keys and the wheel key are hidden from the game.")).small().weak());
        if matches!(self.cfg.wheel.hotkey.trim(), "Mouse1" | "Mouse2") {
            ui.label(
                RichText::new(tr("A plain left/right click now only opens the wheel in games and apps. Echo Ring and the taskbar still get normal clicks, so you can always change it back."))
                    .small()
                    .color(pal().warn),
            );
        }
    }

    fn wheel_editor(&mut self, ui: &mut egui::Ui, conflicts: &HashMap<Hotkey, Vec<String>>) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            for i in 0..self.cfg.wheel.pages.len() {
                if smartlist::page_tab(ui, &self.page_name(i), self.page_fill(i), self.cfg.wheel.slot_count(), self.page == i).clicked() {
                    self.page = i;
                    self.wheel_sel = None;
                }
            }
            if self.cfg.wheel.pages.len() < MAX_WHEEL_PAGES && ui.add(egui::Button::new(tr("+ New page")).min_size(egui::vec2(0.0, 34.0))).clicked() {
                let n = self.cfg.wheel.pages.len() + 1;
                self.cfg.wheel.pages.push(WheelPage { name: tr("Page {}").replace("{}", &n.to_string()), slots: vec![String::new(); self.cfg.wheel.slot_count()], hotkey: None });
                self.page = n - 1;
                self.wheel_sel = None;
            }
            if !self.cfg.wheel.pages.is_empty() {
                let r = ui.add(egui::Button::new(tr("Edit page")).selected(self.smart.edit_page).min_size(egui::vec2(0.0, 34.0))).on_hover_text(tr("Its name, its own key, its place, or delete it"));
                if r.clicked() {
                    self.smart.edit_page = !self.smart.edit_page;
                }
                if ui.add(egui::Button::new(tr("Share this page")).min_size(egui::vec2(0.0, 34.0))).on_hover_text(tr("The page and its sounds, as a file or a private link")).clicked() {
                    self.share_page(self.page);
                }
            }
        });
        if self.cfg.wheel.pages.is_empty() {
            ui.add_space(20.0);
            ui.label(tr("No wheel pages yet. Click \"New page\" to start one."));
            return;
        }
        self.page = self.page.min(self.cfg.wheel.pages.len() - 1);
        let p = self.page;
        if self.smart.edit_page {
          ui.horizontal(|ui| {
            ui.label(tr("Name"));
            ui.add(egui::TextEdit::singleline(&mut self.cfg.wheel.pages[p].name).desired_width(160.0));
            ui.label(tr("Open straight on this page with"));
            let cur = self.cfg.wheel.pages[p].hotkey.clone().unwrap_or_default();
            if let Some(v) = self.hotkey_button(ui, &cur, Capture::Page(p), conflicts) {
                self.cfg.wheel.pages[p].hotkey = v;
            }
            if ui.add_enabled(p > 0, egui::Button::new("\u{25C0}")).on_hover_text(tr("Move page left")).clicked() {
                self.cfg.wheel.pages.swap(p, p - 1);
                self.page -= 1;
                self.wheel_pages_changed();
            }
            let last = self.cfg.wheel.pages.len() - 1;
            if ui.add_enabled(p < last, egui::Button::new("\u{25B6}")).on_hover_text(tr("Move page right")).clicked() {
                self.cfg.wheel.pages.swap(p, p + 1);
                self.page += 1;
                self.wheel_pages_changed();
            }
            if ui.button(tr("Delete page")).clicked() {
                self.cfg.wheel.pages.remove(p);
                self.page = self.page.saturating_sub(1);
                self.wheel_pages_changed();
            }
          });
        }
        if self.cfg.wheel.pages.is_empty() {
            return;
        }
        let p = self.page;
        let n = self.cfg.wheel.slot_count();
        if self.cfg.wheel.pages[p].slots.len() < n {
            self.cfg.wheel.pages[p].slots.resize(n, String::new());
        }
        if self.wheel_sel.is_some_and(|s| s >= n) {
            self.wheel_sel = None;
        }
        ui.add_space(6.0);
        let mut dropped: Option<(usize, WheelDrag)> = None;
        // Both fit in the window without scrolling, unless it is very low.
        let window = ui.ctx().content_rect().height();
        let size = (ui.available_width() * 0.46).min(window - 375.0).clamp(280.0, 420.0);
        let height = (window - 412.0).clamp(size - 60.0, 700.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(size);
                self.wheel_guide(ui, size);
                dropped = self.wheel_preview(ui, p, size);
            });
            ui.add_space(12.0);
            ui.vertical(|ui| self.smart_list(ui, height));
        });
        match dropped {
            Some((to, WheelDrag::Sound(id))) => self.wheel_add(&id, Some(to)),
            Some((to, WheelDrag::Slot(from))) => self.wheel_swap(from, to),
            None => {}
        }
        ui.add_space(8.0);
        egui::CollapsingHeader::new(tr("Look and feel")).default_open(true).show(ui, |ui| {
            let wc = &mut self.cfg.wheel;
            ui.label(tr("Theme"));
            ui.horizontal_wrapped(|ui| {
                let accent = {
                    let [r, g, b] = echo_ring::config::parse_color(&wc.color).unwrap_or([79, 163, 255]);
                    Color32::from_rgb(r, g, b)
                };
                for t in echo_ring::wheel::THEMES {
                    if theme_chip(ui, t, wc.theme == t, accent).clicked() {
                        wc.theme = t.to_string();
                    }
                }
            });
            ui.add_space(6.0);
            egui::Grid::new("wheel-look").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label(tr("Highlight"));
                ui.horizontal(|ui| {
                    for (v, l) in [("fill", "Filled"), ("outline", "Outline"), ("glow", "Glow")] {
                        if ui.selectable_label(wc.highlight == v, tr(l)).clicked() {
                            wc.highlight = v.to_string();
                        }
                    }
                });
                ui.end_row();
                ui.label(tr("Label size"));
                ui.add(egui::Slider::new(&mut wc.label_size, 10..=22).suffix(" px"));
                ui.end_row();
                ui.label(tr("Icon size"));
                ui.add(egui::Slider::new(&mut wc.icon_size, 20..=56).suffix(" px"));
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut wc.show_labels, tr("Show names under the icons"))
                    .on_hover_text(tr("Off: slots with an icon show only the icon (slots without one still show their name)"));
                ui.end_row();
                ui.label(tr("Centre size"));
                ui.add(egui::Slider::new(&mut wc.center_size, 20..=55).suffix(" %"));
                ui.end_row();
                ui.label(tr("Space between slots"));
                ui.add(egui::Slider::new(&mut wc.gap, 0..=10).suffix(" px"));
                ui.end_row();
                ui.label(tr("Slots per page"));
                ui.add(egui::Slider::new(&mut wc.slots, 6..=14))
                    .on_hover_text(tr("Fewer slots are easier to hit; more fit more sounds. Sounds in slots you hide come back if you add slots again."));
                ui.end_row();
                ui.label(tr("Size"));
                ui.add(egui::Slider::new(&mut wc.size, 120..=500).suffix(" px"));
                ui.end_row();
                ui.label(tr("Opacity"));
                let mut pct = wc.opacity * 100.0;
                if ui.add(egui::Slider::new(&mut pct, 30.0..=100.0).suffix(" %").integer()).changed() {
                    wc.opacity = pct / 100.0;
                }
                ui.end_row();
                ui.label(tr("Colour"));
                let mut rgb = echo_ring::config::parse_color(&wc.color).unwrap_or([79, 163, 255]);
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    wc.color = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                }
                ui.end_row();
                ui.label(tr("Dead zone"));
                ui.add(egui::Slider::new(&mut wc.dead_zone, 10..=200).suffix(" px"))
                    .on_hover_text(tr("How far the mouse must move before a slot is picked. Releasing inside it plays nothing."));
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut wc.lock_mouse, tr("Freeze the mouse while the wheel is open"))
                    .on_hover_text(tr("The cursor and the game camera do not move while you aim"));
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut wc.hover_sound, tr("Soft tick in my headphones when moving between slots"));
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut wc.remember_page, tr("Open on the page I used last"))
                    .on_hover_text(tr("Off: the wheel always opens on the first page"));
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut wc.stay_open, tr("Keep the wheel open: click to play, Esc to close"))
                    .on_hover_text(tr("Press the wheel key once to open it. Each left click plays the slot you aim at and the wheel stays open. A click in the middle, Esc or the wheel key closes it. Turn pages with the mouse wheel."));
                ui.end_row();
            });
        });
    }

    /// The wheel as it looks in game: click a slot to select it, drop sounds on it,
    /// drag a slot onto another to swap. Returns a drop to apply.
    fn wheel_preview(&mut self, ui: &mut egui::Ui, p: usize, size: f32) -> Option<(usize, WheelDrag)> {
        let n = self.cfg.wheel.slot_count();
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click_and_drag());
        let c = rect.center();
        let r_out = size / 2.0 - 6.0;
        let r_in = r_out * (self.cfg.wheel.center_size as f32 / 100.0).clamp(0.2, 0.55);
        let accent = self.wheel_accent();
        let slot_at = |pos: egui::Pos2| -> Option<usize> {
            let d = pos - c;
            let len = d.length();
            (len > r_in && len < r_out + 4.0).then(|| echo_ring::wheel::slot_for_n(d.x, d.y, 0.0, n)).flatten()
        };
        let pointer = ui.ctx().pointer_latest_pos();
        let hovered_slot = pointer.filter(|_| resp.contains_pointer()).and_then(slot_at);
        let dragging_payload = resp.dnd_hover_payload::<WheelDrag>().is_some();

        // Colour icon textures for this page's slots (made before painting).
        let ctx2 = ui.ctx().clone();
        let slot_tex: Vec<Option<egui::TextureId>> = (0..n)
            .map(|i| {
                let cur = self.cfg.wheel.pages[p].slots.get(i).cloned().unwrap_or_default();
                let icon = self.slot_display(&cur).map(|(_, icon)| icon).unwrap_or_default();
                self.icon_texture(&ctx2, &icon)
            })
            .collect();
        let th = echo_ring::wheel::theme(&self.cfg.wheel.theme);
        let col4 = |c: [u8; 4]| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
        let text_col = Color32::from_rgb(th.text[0], th.text[1], th.text[2]);
        let gap = self.cfg.wheel.gap as f32;
        let painter = ui.painter_at(rect.expand(4.0));
        painter.circle_filled(c, r_out, col4(th.bg));
        let half = std::f32::consts::PI / n as f32;
        let flash = self.slot_flash(p, ui.ctx());
        let next = if self.wheel_sel.is_none() { self.next_free_slot(p) } else { None };
        let inset = if gap > 0.0 { (gap / 2.0) / ((r_in + r_out) / 2.0) } else { 0.0 };
        for i in 0..n {
            let a = echo_ring::wheel::slot_angle_n(i, n);
            if gap > 0.0 {
                fill_sector(&painter, c, r_in + gap, r_out - gap, a - half + inset, a + half - inset, col4(th.slot));
            }
            let highlight = if Some(i) == flash {
                Some(Color32::from_rgb(38, 128, 84))
            } else if Some(i) == self.wheel_sel {
                Some(accent.gamma_multiply(0.85))
            } else if Some(i) == hovered_slot {
                Some(accent.gamma_multiply(if dragging_payload { 0.6 } else { 0.3 }))
            } else if Some(i) == next {
                Some(accent.gamma_multiply(0.14))
            } else {
                None
            };
            if let Some(col) = highlight {
                fill_sector(&painter, c, r_in + 3.0 + gap, r_out - 3.0 - gap, a - half + inset, a + half - inset, col);
            }
            if Some(i) == next {
                // Where the next sound goes.
                let (r0, r1, a0, a1) = (r_in + 5.0 + gap, r_out - 5.0 - gap, a - half + inset + 0.02, a + half - inset - 0.02);
                let pt = |r: f32, k: f32| c + egui::vec2((a0 + (a1 - a0) * k).sin(), -(a0 + (a1 - a0) * k).cos()) * r;
                let mut line: Vec<egui::Pos2> = (0..=12).map(|k| pt(r1, k as f32 / 12.0)).collect();
                line.extend((0..=12).rev().map(|k| pt(r0, k as f32 / 12.0)));
                line.push(line[0]);
                painter.extend(egui::Shape::dashed_line(&line, egui::Stroke::new(1.5, accent), 6.0, 5.0));
            }
            if gap == 0.0 {
                let sp = a + half;
                painter.line_segment(
                    [c + egui::vec2(sp.sin(), -sp.cos()) * r_in, c + egui::vec2(sp.sin(), -sp.cos()) * r_out],
                    egui::Stroke::new(1.0, col4(th.line)),
                );
            }
        }
        painter.circle_stroke(c, r_out - 1.0, egui::Stroke::new(2.0, accent.gamma_multiply(th.ring_alpha as f32 / 255.0)));
        painter.circle_filled(c, r_in, col4(th.inner));
        painter.circle_stroke(c, r_in, egui::Stroke::new(2.0, accent.gamma_multiply(0.7)));
        let page_name = self.cfg.wheel.pages[p].name.clone();
        painter.text(c, egui::Align2::CENTER_CENTER, if page_name.trim().is_empty() { tr("Page {}").replace("{}", &(p + 1).to_string()) } else { page_name }, egui::FontId::proportional(15.0), text_col);
        let r_mid = (r_in + r_out) / 2.0 + 2.0;
        let small = n > 10;
        for i in 0..n {
            let a = echo_ring::wheel::slot_angle_n(i, n);
            let pos = c + egui::vec2(a.sin(), -a.cos()) * r_mid;
            let cur = self.cfg.wheel.pages[p].slots.get(i).cloned().unwrap_or_default();
            let max_chars = if small { 9 } else if size < 350.0 { 11 } else { 14 };
            match self.slot_display(&cur) {
                Some((label, icon)) => {
                    if icon.trim().is_empty() {
                        painter.text(pos, egui::Align2::CENTER_CENTER, ellipsize(&label, max_chars), egui::FontId::proportional(if small { 11.5 } else { 13.0 }), text_col);
                    } else {
                        match slot_tex.get(i).copied().flatten() {
                            Some(t) => {
                                let sz = if small { 22.0 } else { 28.0 };
                                painter.image(t, egui::Rect::from_center_size(pos - egui::vec2(0.0, 10.0), egui::vec2(sz, sz)), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                            }
                            None => {
                                painter.text(pos - egui::vec2(0.0, 10.0), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(20.0), Color32::WHITE);
                            }
                        }
                        if self.cfg.wheel.show_labels {
                            painter.text(pos + egui::vec2(0.0, 13.0), egui::Align2::CENTER_CENTER, ellipsize(&label, max_chars), egui::FontId::proportional(if small { 11.0 } else { 12.5 }), text_col);
                        }
                    }
                }
                None => {
                    painter.text(pos, egui::Align2::CENTER_CENTER, "+", egui::FontId::proportional(20.0), text_col.gamma_multiply(0.55));
                }
            }
        }

        if resp.drag_started() {
            if let Some(i) = resp.interact_pointer_pos().and_then(slot_at) {
                if !self.cfg.wheel.pages[p].slots[i].is_empty() {
                    egui::DragAndDrop::set_payload(ui.ctx(), WheelDrag::Slot(i));
                }
            }
        }
        // Show what is being dragged next to the cursor.
        if let (Some(pl), Some(pos)) = (egui::DragAndDrop::payload::<WheelDrag>(ui.ctx()), pointer) {
            let text = match &*pl {
                WheelDrag::Sound(id) => self.slot_display(id).map(|(l, _)| l).unwrap_or_default(),
                WheelDrag::Slot(i) => self.slot_display(&self.cfg.wheel.pages[p].slots[*i]).map(|(l, _)| l).unwrap_or_default(),
            };
            let lp = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("wheel-dnd-tag")));
            let g = lp.layout_no_wrap(text, egui::FontId::proportional(13.0), Color32::WHITE);
            let r = egui::Rect::from_min_size(pos + egui::vec2(14.0, 10.0), g.size() + egui::vec2(14.0, 8.0));
            lp.rect_filled(r, 6.0, accent);
            lp.galley(r.min + egui::vec2(7.0, 4.0), g, Color32::WHITE);
        }
        if let Some(pl) = resp.dnd_release_payload::<WheelDrag>() {
            if let Some(i) = pointer.and_then(slot_at) {
                return Some((i, (*pl).clone()));
            }
        }
        if resp.clicked() {
            self.wheel_sel = resp.interact_pointer_pos().and_then(slot_at).filter(|s| Some(*s) != self.wheel_sel);
        }
        None
    }

    // ---- Replays ----------------------------------------------------------------

    fn replay_dir(&self) -> PathBuf {
        self.resolve(self.cfg.replay.folder.trim())
    }

    fn refresh_replays(&mut self) {
        let dir = self.replay_dir();
        let mut list: Vec<ReplayFile> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("mp3")))
                    .filter_map(|e| {
                        let m = e.metadata().ok()?;
                        Some(ReplayFile { path: e.path(), modified: m.modified().ok()?, bytes: m.len() })
                    })
                    .collect()
            })
            .unwrap_or_default();
        list.sort_by(|a, b| b.modified.cmp(&a.modified));
        self.replays = list;
        self.replays_at = Some(Instant::now());
    }

    /// The sound in the list that uses this file, if any.
    fn sound_for_file(&self, path: &Path) -> Option<String> {
        self.cfg.sounds.iter().find(|s| self.resolve(&s.path) == path).map(|s| s.id.clone())
    }

    fn replay_file(&self, s: &SoundEntry) -> Option<&ReplayFile> {
        let path = self.resolve(&s.path);
        self.replays.iter().find(|f| f.path == path)
    }

    /// Make sure a replay file is in the sound list; returns its id.
    fn ensure_sound_for_file(&mut self, path: &Path) -> String {
        if let Some(id) = self.sound_for_file(path) {
            return id;
        }
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let name = replay_title(&stem);
        let id = self.cfg.unique_sound_id(&name);
        self.cfg.sounds.push(SoundEntry {
            id: id.clone(),
            name: Some(name),
            path: path.to_string_lossy().into_owned(),
            tags: vec![echo_ring::config::REPLAY_TAG.into()],
            ..Default::default()
        });
        id
    }

    /// Is this one of the replays? By its tag, or because its file is in the replays folder.
    fn is_replay(&self, s: &SoundEntry, dir: &Path) -> bool {
        s.tags.iter().any(|t| t == echo_ring::config::REPLAY_TAG) || self.resolve(&s.path).parent().is_some_and(|p| p == dir)
    }

    /// Above the list of replays: save one now, and where to change how.
    fn replays_bar(&mut self, ui: &mut egui::Ui) {
        let r = self.cfg.replay.clone();
        ui.horizontal_wrapped(|ui| {
            if r.enabled {
                for (long, secs, key) in [(false, r.seconds, &r.hotkey), (true, r.long_seconds, &r.long_hotkey)] {
                    if long && !r.long {
                        continue;
                    }
                    let mut b = egui::Button::new(RichText::new(tr("Save last {} s").replace("{}", &secs.to_string())).font(semibold(14.0))).min_size(egui::vec2(0.0, 34.0));
                    if !long {
                        b = b.fill(pal().accent).stroke(egui::Stroke::NONE);
                    }
                    let b = ui.scope(|ui| {
                        if !long {
                            ui.visuals_mut().override_text_color = Some(Color32::WHITE);
                        }
                        ui.add(b)
                    });
                    let tip = if key.trim().is_empty() { tr("Save what your PC just played").to_string() } else { format!("{} ({key})", tr("Save what your PC just played")) };
                    if b.inner.on_hover_text(tip).clicked() {
                        let slot = if long { SAVE_LONG_REPLAY_SLOT } else { SAVE_REPLAY_SLOT };
                        self.status = if echo_ring::ipc::play(slot) { String::new() } else { tr("Echo Ring is not running in the tray.").to_string() };
                    }
                }
            } else {
                ui.label(RichText::new(tr("Replays are turned off. You can turn them on in the replay settings.")).weak());
            }
            if ui.add(egui::Button::new(tr("Replay settings")).min_size(egui::vec2(0.0, 34.0))).clicked() {
                self.tab = Tab::ReplaySettings;
            }
            if ui.add(egui::Button::new(tr("Open folder")).min_size(egui::vec2(0.0, 34.0))).clicked() {
                let dir = self.replay_dir();
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::process::Command::new("explorer").arg(&dir).spawn();
            }
        });
        // Clips that were removed from the sounds but are still on the PC.
        let known: std::collections::HashSet<PathBuf> = self.cfg.sounds.iter().map(|s| self.resolve(&s.path)).collect();
        let others: Vec<PathBuf> = self.replays.iter().filter(|f| !known.contains(&f.path)).map(|f| f.path.clone()).collect();
        if !others.is_empty() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("{} more in the folder").replace("{}", &others.len().to_string())).size(13.0).weak()).on_hover_text(tr("Clips that you removed from your sounds. Their files are still on your PC."));
                if ui.small_button(tr("Add them")).clicked() {
                    // Oldest first, like they were made.
                    for p in others.iter().rev() {
                        self.ensure_sound_for_file(p);
                    }
                }
            });
        }
        ui.add_space(4.0);
    }

    /// A replay renamed in Sounds: give its MP3 the same name, so the Replays list (and the
    /// folder) shows it too. Other sounds' files are never renamed.
    fn sync_replay_file_name(&mut self, id: &str) {
        let Some(s) = self.cfg.sound(id) else { return };
        let path = self.resolve(&s.path);
        let name = s.label().to_string();
        let in_replays = path.parent().is_some_and(|p| p == self.replay_dir().as_path());
        let stem = path.file_stem().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        if in_replays && path.exists() && !name.trim().is_empty() && name.trim() != stem {
            self.rename_replay(&path, &name);
        }
    }

    fn rename_replay(&mut self, old: &Path, name: &str) {
        let clean: String = name.trim().chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
        let clean = clean.trim_end_matches(".mp3").trim().to_string();
        if clean.is_empty() {
            return;
        }
        let new = old.with_file_name(format!("{clean}.mp3"));
        if new == old {
            return;
        }
        if new.exists() {
            self.status = tr("A replay called {} already exists").replace("{}", &clean);
            return;
        }
        match std::fs::rename(old, &new) {
            Ok(()) => {
                let new_s = new.to_string_lossy().into_owned();
                let old_r = old.to_path_buf();
                let ids: Vec<usize> = (0..self.cfg.sounds.len()).filter(|&i| self.resolve(&self.cfg.sounds[i].path) == old_r).collect();
                for i in ids {
                    let s = &mut self.cfg.sounds[i];
                    s.path = new_s.clone();
                    s.name = Some(clean.clone());
                }
                self.status = tr("Renamed to {}").replace("{}", &clean);
                self.refresh_replays();
            }
            Err(e) => self.status = tr("Cannot rename: {e}").replace("{e}", &e.to_string()),
        }
    }

    fn delete_confirm_modal(&mut self, ui: &mut egui::Ui) {
        let Some(path) = self.confirm_delete.clone() else { return };
        // The name the list shows, not the one of the file.
        let name = self.sound_for_file(&path).and_then(|id| self.cfg.sound(&id).map(|s| s.label().to_string())).unwrap_or_else(|| path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        let title = tr("Delete \"{}\"?").replace("{}", &ellipsize(&name, 30));
        let Some(yes) = confirm(ui.ctx(), "confirm-delete", &title, tr("The file is deleted from your PC, and the replay leaves your sounds and the wheel. This cannot be undone."), tr("Delete"), true) else { return };
        self.confirm_delete = None;
        if !yes {
            return;
        }
        // A file that is gone already: only its line in the list is left to remove.
        let gone = std::fs::remove_file(&path).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
        match gone {
            Ok(()) => {
                let dir = self.config_dir();
                self.remove_sounds(|s| {
                    let sp = PathBuf::from(&s.path);
                    (if sp.is_absolute() { sp } else { dir.join(sp) }) == path
                });
                self.status = tr("Deleted {}").replace("{}", &name);
            }
            Err(e) => self.status = tr("Cannot delete: {e}").replace("{e}", &e.to_string()),
        }
        self.refresh_replays();
    }

    // ---- Quick Search -----------------------------------------------------------

    fn quick_search_tab(&mut self, ui: &mut egui::Ui) {
        let conflicts = self.cfg.hotkey_conflicts();
        let accent = self.accent();
        Self::page_header(ui, "Quick Search", "Press the key in game, type a few letters, and play any sound without leaving the game.");
        card(ui, |ui| {
            pill_toggle(ui, &mut self.cfg.quick_search.enabled, tr("Quick Search on"), accent);
            ui.add_space(6.0);
            ui.add_enabled_ui(self.cfg.quick_search.enabled, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr("Open with"));
                    self.quick_search_key(ui, &conflicts);
                });
                ui.label(RichText::new(tr("Press it again, Esc or a right click to close. While the box is open, your keys and the mouse wheel go to it, not to the game.")).small().weak());
            });
        });
        if !self.cfg.quick_search.enabled {
            return;
        }
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() * 0.55).max(300.0));
                self.quick_search_options(ui, accent);
            });
            ui.add_space(10.0);
            ui.vertical(|ui| {
                // Not tr(): on the buttons, "Preview" means listening ("Écouter").
                ui.label(RichText::new(if echo_ring::i18n::is_french() { "Aperçu" } else { "Preview" }).strong());
                self.quick_search_preview(ui);
            });
        });
    }

    /// On the Quick Search page and on the Shortcuts page.
    fn quick_search_key(&mut self, ui: &mut egui::Ui, conflicts: &HashMap<Hotkey, Vec<String>>) {
        let cur = self.cfg.quick_search.hotkey.clone();
        if let Some(v) = self.hotkey_button(ui, &cur, Capture::QuickSearch, conflicts) {
            self.cfg.quick_search.hotkey = v.unwrap_or_default();
        }
        if let Some(m) = Self::mouse_menu(ui, "m-search") {
            self.cfg.quick_search.hotkey = m;
        }
    }

    fn quick_search_options(&mut self, ui: &mut egui::Ui, accent: Color32) {
        let q = &mut self.cfg.quick_search;
        let group = |ui: &mut egui::Ui, title: &str| {
            ui.add_space(6.0);
            ui.label(RichText::new(tr(title)).strong());
        };
        card(ui, |ui| {
            group(ui, "When I press Enter, play");
            ui.horizontal_wrapped(|ui| {
                for (v, l) in [("everyone", "For everyone"), ("me", "Only me")] {
                    if chip(ui, tr(l), q.enter_plays == v, accent, 110.0).clicked() {
                        q.enter_plays = v.into();
                    }
                }
            });
            ui.label(RichText::new(tr("Shift+Enter does the other one.")).small().weak());
            ui.add_space(4.0);
            pill_toggle(ui, &mut q.close_after_play, tr("Close after playing"), accent);
            ui.add_space(4.0);
            pill_toggle(ui, &mut q.number_keys, tr("Keys 1-9 play a result"), accent);
            ui.add_space(4.0);
            pill_toggle(ui, &mut q.lock_mouse, tr("Freeze the mouse while open"), accent)
                .on_hover_text(tr("The game camera does not move while you search. Off: you can click a result."));
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            group(ui, "Before typing, show");
            ui.horizontal_wrapped(|ui| {
                for (v, l) in [("favorites", "Favourites"), ("recent", "Recently played"), ("most", "Most played")] {
                    if chip(ui, tr(l), q.empty_shows == v, accent, 0.0).clicked() {
                        q.empty_shows = v.into();
                    }
                }
            });
            ui.add_space(4.0);
            pill_toggle(ui, &mut q.empty_actions, tr("Actions first (Last replay, Save replay, Stop all)"), accent);
            group(ui, "Search in");
            ui.horizontal_wrapped(|ui| {
                let mut names = true;
                ui.add_enabled_ui(false, |ui| pill_toggle(ui, &mut names, tr("Names"), accent));
                pill_toggle(ui, &mut q.search_tags, tr("Tags"), accent);
                pill_toggle(ui, &mut q.search_files, tr("File names"), accent);
            });
            ui.add_space(4.0);
            pill_toggle(ui, &mut q.include_actions, tr("Include actions (Stop all, Save replay, Random...)"), accent);
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            group(ui, "Look");
            ui.label(RichText::new(tr("Colours follow the wheel theme.")).small().weak());
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Position"));
                for (v, l) in [("top", "Top"), ("center", "Centre"), ("mouse", "At the mouse")] {
                    if chip(ui, tr(l), q.position == v, accent, 0.0).clicked() {
                        q.position = v.into();
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Size"));
                for (v, l) in [("s", "S"), ("m", "M"), ("l", "L")] {
                    if chip(ui, l, q.size == v, accent, 40.0).clicked() {
                        q.size = v.into();
                    }
                }
            });
            egui::Grid::new("qs-look").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label(tr("Results shown"));
                ui.add(egui::Slider::new(&mut q.results, 5..=12));
                ui.end_row();
                ui.label(tr("Opacity"));
                let mut pct = (q.opacity * 100.0).round() as u32;
                if ui.add(egui::Slider::new(&mut pct, 30..=100).suffix(" %")).changed() {
                    q.opacity = pct as f32 / 100.0;
                }
                ui.end_row();
            });
        });
        ui.add_space(8.0);
        ui.label(
            RichText::new(tr("In game: type to search, mouse wheel or arrows to move, Enter to play, Shift+Enter for the other way, Esc or right click to close."))
                .small()
                .weak(),
        );
    }

    /// Draw the real box (same code as in game) for the current options.
    fn quick_search_preview(&mut self, ui: &mut egui::Ui) {
        let q = self.cfg.quick_search.clone();
        let key = format!("{q:?}{:?}{}{}{}", self.cfg.replay, self.cfg.wheel.theme, self.cfg.wheel.color, self.cfg.sounds.len());
        if self.qs_preview.as_ref().is_none_or(|(k, _)| *k != key) {
            use echo_ring::quicksearch::{EmptyShows, Options, search};
            use echo_ring::search_overlay::{SearchStyle, SearchView, render_offscreen};
            let opt = Options {
                search_tags: q.search_tags,
                search_files: q.search_files,
                include_actions: q.include_actions,
                empty_actions: q.empty_actions,
                empty: match q.empty_shows.as_str() {
                    "recent" => EmptyShows::Recent,
                    "most" => EmptyShows::MostPlayed,
                    _ => EmptyShows::Favorites,
                },
                limit: 200,
            };
            let mut items = search(&self.cfg, &self.stats, "", &opt, &|s| tr(s).to_string());
            if items.is_empty() {
                items = search(&self.cfg, &self.stats, "", &Options { empty: EmptyShows::MostPlayed, ..opt }, &|s| tr(s).to_string());
            }
            let (enter, shift) = if q.enter_plays == "me" { (tr("only me"), tr("for everyone")) } else { (tr("for everyone"), tr("only me")) };
            let mut hints = format!("\u{2191}\u{2193} {}   Enter {enter}   Shift+Enter {shift}", tr("move"));
            if q.number_keys {
                hints += "   1-9";
            }
            hints.push_str(&format!("   Esc {}", tr("close")));
            let total = items.len();
            let view = SearchView {
                query: String::new(),
                placeholder: tr("Search a sound...").to_string(),
                items,
                selected: 0,
                scroll: 0,
                counter: if total > 0 { format!("{total}") } else { String::new() },
                empty_text: tr("No sounds yet: add some in Echo Ring").to_string(),
                hints,
                numbers: q.number_keys,
            };
            let style = SearchStyle {
                theme: echo_ring::wheel::theme(&self.cfg.wheel.theme),
                accent: echo_ring::config::parse_color(&self.cfg.wheel.color).unwrap_or([79, 163, 255]),
                opacity: q.opacity,
                size: match q.size.as_str() {
                    "s" => 0.85,
                    "l" => 1.2,
                    _ => 1.0,
                },
                position: 0,
                rows: q.results as usize,
            };
            let (w, h, mut rgba) = render_offscreen(&view, &style);
            // The window's opacity, as in game.
            let a = q.opacity.clamp(0.3, 1.0);
            for p in rgba.iter_mut() {
                *p = (*p as f32 * a) as u8;
            }
            let img = egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], &rgba);
            let tex = ui.ctx().load_texture("qs-preview", img, egui::TextureOptions::LINEAR);
            self.qs_preview = Some((key, tex));
        }
        if let Some((_, tex)) = &self.qs_preview {
            let [w, h] = tex.size();
            let ppp = ui.ctx().pixels_per_point();
            let mut size = egui::vec2(w as f32 / ppp, h as f32 / ppp);
            let max = ui.available_width().max(200.0);
            if size.x > max {
                size *= max / size.x;
            }
            // A dark checker behind it, like a game screen.
            let (rect, _) = ui.allocate_exact_size(size + egui::vec2(16.0, 16.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 10.0, Color32::from_rgb(58, 74, 66));
            ui.painter().image(tex.id(), egui::Rect::from_min_size(rect.min + egui::vec2(8.0, 8.0), size), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
    }

    fn replay_settings(&mut self, ui: &mut egui::Ui) {
        self.settings_header(ui);
        let outs = self.devices.outputs.clone();
        ui.checkbox(&mut self.cfg.replay.enabled, tr("Keep the last seconds of what the PC plays, ready to save"));
        ui.add_enabled_ui(self.cfg.replay.enabled, |ui| {
            egui::Grid::new("replay").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label(tr("Save replay"));
                ui.horizontal(|ui| {
                    let key = self.cfg.replay.hotkey.trim();
                    ui.label(if key.is_empty() { RichText::new(tr("No shortcut")).weak() } else { RichText::new(key).monospace() });
                    if ui.button(tr("Change in Shortcuts")).clicked() {
                        self.tab = Tab::Shortcuts;
                    }
                });
                ui.end_row();
                ui.label(tr("Length"));
                ui.add(egui::Slider::new(&mut self.cfg.replay.seconds, 1..=120).suffix(" s")).on_hover_text(tr("Kept in memory: about 0.4 MB per second"));
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut self.cfg.replay.long, tr("Second length, with its own key")).on_hover_text(tr("Choose at the moment itself how much to keep. Only the longer of the two is kept in memory."));
                ui.end_row();
                if self.cfg.replay.long {
                    ui.label(tr("Save long replay"));
                    ui.horizontal(|ui| {
                        let key = self.cfg.replay.long_hotkey.trim();
                        ui.label(if key.is_empty() { RichText::new(tr("No shortcut")).weak() } else { RichText::new(key).monospace() });
                        if ui.button(tr("Change in Shortcuts")).clicked() {
                            self.tab = Tab::Shortcuts;
                        }
                    });
                    ui.end_row();
                    ui.label(tr("Long length"));
                    ui.add(egui::Slider::new(&mut self.cfg.replay.long_seconds, 1..=120).suffix(" s")).on_hover_text(tr("Kept in memory: about 0.4 MB per second"));
                    ui.end_row();
                }
                ui.label(tr("Record from"));
                Self::device_combo(ui, "replay-src", &mut self.cfg.replay.source, &outs, &[("default", "Windows default output (what you hear)")]);
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut self.cfg.replay.include_mic, tr("Include my microphone"));
                ui.end_row();
                ui.label(tr("MP3 quality"));
                egui::ComboBox::from_id_salt("replay-kbps").selected_text(format!("{} kbps", self.cfg.replay.bitrate_kbps)).show_ui(ui, |ui| {
                    for k in [128u32, 160, 192, 256, 320] {
                        ui.selectable_value(&mut self.cfg.replay.bitrate_kbps, k, format!("{k} kbps"));
                    }
                });
                ui.end_row();
                ui.label(tr("Folder"));
                ui.horizontal(|ui| {
                    ui.add_sized([300.0, 22.0], egui::TextEdit::singleline(&mut self.cfg.replay.folder))
                        .on_hover_text(tr("A full path, or a folder name inside the settings folder"));
                    if ui.button(tr("Browse...")).clicked() {
                        let start = self.resolve(self.cfg.replay.folder.trim());
                        let tx = self.folder_tx.clone();
                        std::thread::spawn(move || {
                            if let Some(f) = pick_folder_dialog(&start) {
                                let _ = tx.send(f);
                            }
                        });
                    }
                });
                ui.end_row();
            });
        });
    }

    // ---- Audio ------------------------------------------------------------------

    fn update_meters(&mut self, on: bool) {
        if !on {
            self.meters = None;
            return;
        }
        let key = (self.cfg.audio.mic_input.clone(), self.cfg.audio.mix_output.clone());
        if self.meters.as_ref().is_some_and(|m| m.key == key) {
            return;
        }
        let mic = if engine_is_none(&key.0) { None } else { LevelMeter::open(&key.0, true).ok() };
        let mix = LevelMeter::open(&key.1, false).ok();
        self.meters = Some(Meters { key, mic, mix, levels: [0.0; 2] });
    }

    fn meter_bar(ui: &mut egui::Ui, label: &str, sub: &str, level: Option<f32>) {
        Self::meter_bar_with(ui, label, sub, level, None);
    }

    /// A meter, optionally followed by the "Test hearing output" toggle.
    fn meter_bar_with(ui: &mut egui::Ui, label: &str, sub: &str, level: Option<f32>, hear: Option<(&mut bool, Color32)>) {
        ui.horizontal(|ui| {
            // Both meter labels get the width of the longer one (it depends on the language).
            let w = ["Your microphone", "What others hear (virtual mic)"]
                .iter()
                .map(|t| ui.painter().layout_no_wrap(tr(t).to_string(), egui::TextStyle::Body.resolve(ui.style()), Color32::WHITE).size().x)
                .fold(150.0f32, f32::max)
                + 16.0;
            ui.allocate_ui_with_layout(egui::vec2(w, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_width(w);
                ui.label(tr(label));
            });
            // In the setup window: leave room for what is written after it.
            let long = (ui.available_width() - 100.0).clamp(120.0, 320.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(long, 12.0), egui::Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, 6.0, pal().deep);
            match level {
                Some(l) => {
                    let db = echo_ring::to_dbfs(l).max(-60.0);
                    let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
                    let col = if db > -3.0 {
                        pal().danger
                    } else if db > -12.0 {
                        Color32::from_rgb(240, 190, 70)
                    } else {
                        Color32::from_rgb(90, 200, 120)
                    };
                    if frac > 0.0 {
                        p.rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(rect.width() * frac, rect.height())), 6.0, col);
                    }
                    ui.label(RichText::new(if db <= -59.0 { tr("silent").to_string() } else { format!("{db:.0} dB") }).monospace().weak());
                }
                None => {
                    ui.label(RichText::new(tr("not available")).weak());
                }
            }
            if let Some((on, accent)) = hear {
                ui.add_space(10.0);
                pill_toggle(ui, on, &format!("\u{1F3A7} {}", tr("Test hearing output")), accent)
                    .on_hover_text(tr("Hear your own microphone in your headphones, to check how you sound. Switches off when this window closes."));
            }
        });
        if !sub.is_empty() {
            ui.label(RichText::new(tr(sub)).small().weak());
        }
    }

    fn audio_tab(&mut self, ui: &mut egui::Ui) {
        let conflicts = self.cfg.hotkey_conflicts();
        let ins = self.devices.inputs.clone();
        let outs = self.devices.outputs.clone();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            self.settings_header(ui);
            egui::Frame::group(ui.style()).corner_radius(10).inner_margin(12.0).show(ui, |ui| {
                ui.label(RichText::new(tr("Live levels")).strong());
                let (mic, mix) = match &mut self.meters {
                    Some(m) => {
                        for (i, meter) in [&m.mic, &m.mix].into_iter().enumerate() {
                            if let Some(mt) = meter {
                                let p = mt.take_peak();
                                m.levels[i] = p.max(m.levels[i] * 0.82);
                            }
                        }
                        (m.mic.as_ref().map(|_| m.levels[0]), m.mix.as_ref().map(|_| m.levels[1]))
                    }
                    None => (None, None),
                };
                Self::meter_bar(ui, "Your microphone", "", mic);
                let accent = self.accent();
                Self::meter_bar_with(
                    ui,
                    "What others hear (virtual mic)",
                    "Your voice plus the sounds, as sent to Discord or the game.",
                    mix,
                    Some((&mut self.cfg.general.hear_mic, accent)),
                );
            });
            ui.add_space(10.0);
            ui.label(RichText::new(tr("Your voice")).strong());
            let a = &mut self.cfg.audio;
            let nr = &mut self.cfg.noise_reduction;
            let voice = &mut self.cfg.voice;
            egui::Grid::new("voice").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label(tr("Automatic level"));
                if ui.checkbox(&mut voice.auto_level, tr("Keep my voice as loud as my sounds, even with a quiet mic"))
                    .on_hover_text(tr("Turns your voice up or down by itself while you talk. 100 % on the microphone slider is then the right level."))
                    .changed()
                    && voice.auto_level
                {
                    a.mic_volume = 1.0;
                }
                ui.end_row();
                percent_slider(ui, "Microphone", &mut a.mic_volume);
                ui.end_row();
                ui.label(tr("Noise reduction"));
                ui.checkbox(&mut nr.enabled, tr("Remove background noise from my mic"))
                    .on_hover_text(tr("Removes background noise from your mic. Your sounds are not touched."));
                ui.end_row();
                ui.label(tr("Noise reduction strength"));
                let mut pct = nr.strength * 100.0;
                if ui.add_enabled(nr.enabled, egui::Slider::new(&mut pct, 0.0..=100.0).suffix(" %").integer()).on_hover_text(tr("Lower it if your voice sounds thin: some of the original mic is mixed back in.")).changed() {
                    nr.strength = pct / 100.0;
                }
                ui.end_row();
                ui.label(tr("Studio voice"));
                ui.checkbox(&mut voice.studio, tr("Make my voice fuller and clearer"))
                    .on_hover_text(tr("Cuts rumble and muddiness, adds clarity, softens sharp S sounds and evens out quiet and loud words. No added delay."));
                ui.end_row();
                ui.label(tr("Studio voice strength"));
                let mut pct = voice.studio_strength * 100.0;
                if ui.add_enabled(voice.studio, egui::Slider::new(&mut pct, 0.0..=100.0).suffix(" %").integer()).on_hover_text(tr("Lower it if your voice sounds too processed.")).changed() {
                    voice.studio_strength = pct / 100.0;
                }
                ui.end_row();
            });
            ui.add_space(12.0);
            ui.label(RichText::new(tr("Devices")).strong());
            egui::Grid::new("devices").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label(tr("Your microphone"));
                Self::device_combo(ui, "mic", &mut self.cfg.audio.mic_input, &ins, &[("default", "Windows default (skips CABLE Output)"), ("none", "No microphone")]);
                ui.end_row();
                // The meter above knows which microphone "default" is.
                let name = self.meters.as_ref().and_then(|m| m.mic.as_ref()).map(|m| m.device.clone());
                if let Some(e) = mic_volume_row(ui, name, &mut self.mic_volume) {
                    self.status = e;
                }
                ui.label(tr("Virtual mic output"));
                Self::device_combo(ui, "mix", &mut self.cfg.audio.mix_output, &outs, &[]);
                ui.end_row();
                ui.label("");
                ui.label(RichText::new(tr("Pick \"CABLE Input\" here, and \"CABLE Output\" as the microphone in Discord or the game.")).small().weak());
                ui.end_row();
                ui.label(tr("Your headphones"));
                Self::device_combo(ui, "mon", &mut self.cfg.audio.monitor_output, &outs, &[("default", "Windows default"), ("none", "Don't play sounds to me")]);
                ui.end_row();
            });
            ui.horizontal(|ui| {
                if ui.button(tr("Refresh device list")).clicked() {
                    if let Ok(d) = engine::list_devices() {
                        self.devices = d;
                    }
                    self.meters = None;
                }
                if ui.button(tr("Check Discord")).on_hover_text(tr("See if Discord uses the right microphone, and what to change in its settings")).clicked() {
                    self.discord = Some(DiscordCheck::now());
                }
            });
            ui.add_space(12.0);
            ui.label(RichText::new(tr("Sounds")).strong());
            let a = &mut self.cfg.audio;
            egui::Grid::new("levels").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                percent_slider(ui, "Sounds into the virtual mic", &mut a.sounds_volume);
                ui.end_row();
                percent_slider(ui, "Sounds in your headphones", &mut a.monitor_volume);
                ui.end_row();
                ui.label(tr("Same loudness for every sound"));
                ui.checkbox(&mut a.normalize, tr("Normalise all sounds"))
                    .on_hover_text(tr("Quiet and loud sounds all play at about the same level. Applies to every sound."));
                ui.end_row();
                ui.label(tr("Loudness target"));
                ui.add_enabled(a.normalize, egui::Slider::new(&mut a.loudness_target_lufs, -30.0..=-8.0).suffix(" LUFS").step_by(0.5))
                    .on_hover_text(tr("Every sound is brought to this loudness. -16 suits voice chat."));
                ui.end_row();
                ui.label(tr("Sounds at once"));
                ui.add(egui::Slider::new(&mut a.max_voices, 1..=32));
                ui.end_row();
            });
            ui.add_space(12.0);
            ui.label(RichText::new(tr("Push-to-talk")).strong());
            ui.checkbox(&mut self.cfg.ptt.enabled, tr("Hold my push-to-talk key while a sound plays into the virtual mic")).on_hover_text(tr(PTT_NOTE));
            ui.add_enabled_ui(self.cfg.ptt.enabled, |ui| {
                egui::Grid::new("ptt").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label(tr("Game's push-to-talk key")).on_hover_text(tr(PTT_NOTE));
                    let cur = self.cfg.ptt.key.clone();
                    if let Some(v) = self.hotkey_button(ui, &cur, Capture::Ptt, &conflicts) {
                        self.cfg.ptt.key = v.unwrap_or_default();
                    }
                    ui.end_row();
                    ui.label(tr("Keep holding after the sound"));
                    ui.add(egui::Slider::new(&mut self.cfg.ptt.tail_ms, 0..=2000).suffix(" ms"));
                    ui.end_row();
                });
            });
            ui.label(RichText::new(tr("Only needed for games that use push-to-talk. Discord with voice activity doesn't need it.")).small().weak());
        });
    }

    // ---- Shortcuts --------------------------------------------------------------

    /// Every hotkey in one place. The wheel's and Quick Search's are also on their own pages, a
    /// sound's also in its panel.
    fn shortcuts_tab(&mut self, ui: &mut egui::Ui) {
        let conflicts = self.cfg.hotkey_conflicts();
        Self::page_header(ui, "Shortcuts", "Every key Echo Ring listens to. Click one, then press the new key or mouse button.");
        if !conflicts.is_empty() {
            let mut twice: Vec<String> = conflicts.iter().map(|(k, users)| format!("{k}: {}", users.join(", "))).collect();
            twice.sort();
            ui.label(RichText::new(format!("{} {}", tr("Used more than once:"), twice.join("  ·  "))).color(pal().danger));
            ui.add_space(6.0);
        }
        // Every group is a box with its own heading, and the keys of all boxes are under each other.
        let grid = |id: &str| egui::Grid::new(id.to_string()).num_columns(2).min_col_width(KEY_LABELS).spacing([12.0, 8.0]);
        key_box(ui, "Everywhere", "", |ui| {
            grid("keys-main").show(ui, |ui| {
                for (label, what) in [("Stop all sounds", Capture::StopAll), ("Mute / unmute mic", Capture::MuteMic), ("Save replay", Capture::Replay), ("Save long replay", Capture::LongReplay)] {
                    if what == Capture::LongReplay && !self.cfg.replay.long {
                        continue;
                    }
                    ui.label(tr(label));
                    let cur = match what {
                        Capture::StopAll => self.cfg.hotkeys.stop_all.clone(),
                        Capture::MuteMic => self.cfg.hotkeys.mute_mic.clone(),
                        Capture::LongReplay => self.cfg.replay.long_hotkey.clone(),
                        _ => self.cfg.replay.hotkey.clone(),
                    };
                    if let Some(v) = self.hotkey_button(ui, &cur, what.clone(), &conflicts) {
                        let v = v.unwrap_or_default();
                        match what {
                            Capture::StopAll => self.cfg.hotkeys.stop_all = v,
                            Capture::MuteMic => self.cfg.hotkeys.mute_mic = v,
                            Capture::LongReplay => self.cfg.replay.long_hotkey = v,
                            _ => self.cfg.replay.hotkey = v,
                        }
                    }
                    ui.end_row();
                }
                ui.label(tr("Quick Search"));
                ui.horizontal(|ui| {
                    self.quick_search_key(ui, &conflicts);
                    if !self.cfg.quick_search.enabled {
                        ui.label(RichText::new(tr("Quick Search is off")).weak());
                    }
                });
                ui.end_row();
            });
        });
        key_box(ui, "Live voices", "", |ui| {
            grid("keys-voices").show(ui, |ui| {
                for v in LiveVoice::ALL {
                    ui.label(tr(v.label()));
                    let cur = self.cfg.live_voices.key(v).to_string();
                    if let Some(new) = self.hotkey_button(ui, &cur, Capture::Voice(v), &conflicts) {
                        if let Some(k) = self.cfg.live_voices.key_mut(v) {
                            *k = new.unwrap_or_default();
                        }
                    }
                    ui.end_row();
                }
            });
            ui.add_space(4.0);
            ui.checkbox(&mut self.cfg.live_voices.hold, tr("Only while I hold the key"))
                .on_hover_text(tr("Off: press once for the voice, and again for your normal voice."));
        });
        key_box(ui, "Wheel", "", |ui| self.wheel_keys(ui, &conflicts));
        if !self.cfg.wheel.pages.is_empty() {
            key_box(ui, "Open the wheel straight on a page", "", |ui| {
                grid("keys-pages").show(ui, |ui| {
                    for i in 0..self.cfg.wheel.pages.len() {
                        let name = self.cfg.wheel.pages[i].name.clone();
                        ui.label(if name.trim().is_empty() { tr("Page {}").replace("{}", &(i + 1).to_string()) } else { name });
                        let cur = self.cfg.wheel.pages[i].hotkey.clone().unwrap_or_default();
                        if let Some(v) = self.hotkey_button(ui, &cur, Capture::Page(i), &conflicts) {
                            self.cfg.wheel.pages[i].hotkey = v;
                        }
                        ui.end_row();
                    }
                });
            });
        }
        let mut with_key: Vec<(String, String, String)> = self
            .cfg
            .sounds
            .iter()
            .filter_map(|s| {
                let hk = s.hotkey.clone().unwrap_or_default();
                let waiting = matches!(&self.capture, Some(Capture::Sound(id)) if *id == s.id);
                (!hk.trim().is_empty() || waiting).then(|| (s.id.clone(), s.label().to_string(), hk))
            })
            .collect();
        with_key.sort_by_key(|(_, name, _)| name.to_lowercase());
        key_box(ui, "Sounds", "To give another sound a shortcut, click it in All sounds.", |ui| {
            grid("keys-sounds").show(ui, |ui| {
                for (id, name, hk) in with_key {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(KEY_LABELS, 30.0), egui::Sense::hover());
                    paint_text(ui.painter(), r, &name, egui::TextStyle::Body.resolve(ui.style()), pal().ink);
                    if let Some(v) = self.hotkey_button(ui, &hk, Capture::Sound(id.clone()), &conflicts) {
                        if let Some(s) = self.cfg.sounds.iter_mut().find(|s| s.id == id) {
                            s.hotkey = v;
                        }
                    }
                    ui.end_row();
                }
            });
        });
        key_box(ui, "Random sound", "A hotkey that plays a random sound with a tag (never the same twice in a row). Wheel slots can do this too: pick [Random ...] in the Wheel section.", |ui| {
            self.random_hotkeys(ui, &conflicts)
        });
    }

    // ---- General ----------------------------------------------------------------

    fn general_tab(&mut self, ui: &mut egui::Ui) {
        self.settings_header(ui);
        ui.horizontal(|ui| {
            ui.label(tr("Look:"));
            let accent = self.accent();
            for (v, l) in [("", tr("Same as Windows")), ("light", tr("Light")), ("dark", tr("Dark"))] {
                if chip(ui, l, self.cfg.general.theme == v, accent, 0.0).clicked() {
                    self.cfg.general.theme = v.to_string();
                }
            }
        });
        ui.checkbox(&mut self.cfg.general.start_with_windows, tr("Start Echo Ring with Windows (in the tray)"));
        ui.checkbox(&mut self.cfg.general.notifications, tr("Show small notifications (replay saved, live voice)"));
        ui.checkbox(&mut self.cfg.general.check_updates, tr("Tell me when there is a new version (asks GitHub at most once a day, installs nothing)"));
        ui.horizontal(|ui| {
            ui.label(tr("Language:"));
            let shown = match self.cfg.general.language.as_str() {
                "en" => "English",
                "fr" => "Français",
                _ => tr("Same as Windows"),
            };
            egui::ComboBox::from_id_salt("lang").selected_text(shown).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.cfg.general.language, String::new(), tr("Same as Windows"));
                ui.selectable_value(&mut self.cfg.general.language, "en".to_string(), "English");
                ui.selectable_value(&mut self.cfg.general.language, "fr".to_string(), "Français");
            });
        });
        ui.label(RichText::new(tr("Closing this window keeps Echo Ring running in the tray, where your hotkeys and the wheel keep working. Quit it from the tray icon.")).small().weak());
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if ui.button(tr("Open settings folder")).clicked() {
                let _ = std::process::Command::new("explorer").arg(self.config_dir()).spawn();
            }
            if ui.button(tr("Run the setup again")).clicked() {
                self.start_wizard();
            }
            if ui.button(tr("Show the tour again")).clicked() {
                self.start_tour();
            }
            if ui.button(tr("Open the log")).clicked() {
                let _ = std::process::Command::new("notepad").arg(self.config_dir().join("echo-ring.log")).spawn();
            }
        });
        ui.add_space(18.0);
        egui::Frame::group(ui.style()).corner_radius(10).inner_margin(16.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(56.0, 56.0), egui::Sense::hover());
                draw_logo(ui.painter(), r.center(), 25.0, self.accent());
                ui.vertical(|ui| {
                    ui.label(RichText::new(tr("Echo Ring")).size(22.0).family(egui::FontFamily::Name("semibold".into())));
                    ui.label(tr("Version {}").replace("{}", env!("CARGO_PKG_VERSION")));
                    self.update_line(ui);
                    ui.label(RichText::new(tr("A lightweight soundboard for Windows gamers. Free and open source (GPL 3.0 licence).")).weak());
                    ui.label(RichText::new(tr("MP3 encoding by LAME (LGPL). Audio decoding by Symphonia.")).small().weak());
                    ui.label(RichText::new(tr("Icons: 80 of our own, game-icons.net authors (CC BY 3.0), Fluent Emoji by Microsoft (MIT) and OpenMoji (CC BY-SA 4.0).")).small().weak());
                    ui.add_space(6.0);
                    ui.label(RichText::new(tr("Settings: {}").replace("{}", &self.path.display().to_string())).small().weak());
                });
            });
        });
    }
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        echo_ring::i18n::set_language(&self.cfg.general.language);
        self.apply_theme(ui.ctx());
        self.poll();
        self.take_shot(ui.ctx());
        let mut dropped: Vec<PathBuf> = ui.ctx().input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        // A dropped .echoring is a board to import, not a sound.
        if let Some(i) = dropped.iter().position(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("echoring"))) {
            let p = dropped.remove(i);
            self.open_import(ui.ctx(), p);
        }
        while let Ok(m) = self.share_rx.try_recv() {
            match m {
                ShareMsg::ImportFrom(p) => self.open_import(ui.ctx(), p),
                ShareMsg::ExportTo(p) => self.do_export(p),
                ShareMsg::OpenLink(l) => self.open_link(ui.ctx(), &l),
                ShareMsg::Finished(job, done) => self.link_finished(job, done),
                ShareMsg::Browsed(job, more, page) => self.browsed(job, more, page),
                ShareMsg::Listen(job, sound) => self.listen_ready(job, sound),
                ShareMsg::Voted(id, on, r) => {
                    if let Some(n) = self.voted(&id, on, r) {
                        self.browse.set_votes(&id, n);
                    }
                }
                ShareMsg::PublishedOne(job, s) => self.published_one(job, s),
                ShareMsg::Latest(r) => self.update_answer(r),
                ShareMsg::Single(id, add, board) => self.single_ready(ui.ctx(), id, add, board),
            }
        }
        if let Some(l) = self.first_link.take() {
            self.open_link(ui.ctx(), &l);
        }
        if !dropped.is_empty() {
            self.add_files(dropped);
            self.tab = Tab::Sounds;
        }
        self.update_meters(self.tab == Tab::Audio || matches!(self.wizard_step, Some(2) | Some(4)));

        egui::Panel::bottom("bar")
            .exact_size(66.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(pal().bar).inner_margin(egui::Margin::symmetric(20, 0)))
            .show(ui, |ui| self.bottom_bar(ui));
        egui::Panel::left("nav")
            .exact_size(212.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(pal().side).inner_margin(egui::Margin::symmetric(12, 16)))
            .show(ui, |ui| self.sidebar(ui));
        self.update_check(ui.ctx());
        self.update_notice(ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal().bg).inner_margin(match self.tab {
                // The coloured panel of a sound goes to the edges of the window.
                Tab::Sounds => egui::Margin { left: 22, right: 0, top: 0, bottom: 0 },
                _ => egui::Margin::symmetric(22, 16),
            }))
            .show(ui, |ui| {
                if let Some(e) = self.load_error.clone() {
                    ui.horizontal(|ui| {
                        ui.colored_label(pal().danger, format!("config.toml has an error, nothing is saved until it is fixed: {e}"));
                        if ui.button(tr("Reload")).clicked() {
                            if let Ok(c) = Config::load(&self.path) {
                                self.saved = c.clone();
                                self.cfg = c;
                                self.load_error = None;
                            }
                        }
                    });
                }
                match self.tab {
                    Tab::Sounds => self.sounds_tab(ui),
                    Tab::Wheel => {
                        // Scrolls with the mouse wheel or the bar (with a mouse, dragging never scrolls, so it stays free for the wheel editor).
                        egui::ScrollArea::vertical()
                            .id_salt("wheel-page")
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.wheel_tab(ui));
                    }
                    Tab::QuickSearch => {
                        egui::ScrollArea::vertical().id_salt("search-page").auto_shrink([false, false]).show(ui, |ui| self.quick_search_tab(ui));
                    }
                    Tab::Shortcuts => {
                        egui::ScrollArea::vertical().id_salt("shortcuts-page").auto_shrink([false, false]).show(ui, |ui| self.shortcuts_tab(ui));
                    }
                    Tab::Browse => self.browse_tab(ui),
                    Tab::Audio => self.audio_tab(ui),
                    Tab::ReplaySettings => {
                        egui::ScrollArea::vertical().id_salt("replay-settings").auto_shrink([false, false]).show(ui, |ui| self.replay_settings(ui));
                    }
                    Tab::General => self.general_tab(ui),
                }
            });

        self.wizard(ui.ctx());
        self.icon_picker_ui(ui.ctx());
        self.editor_ui(ui.ctx());
        self.share_ui(ui.ctx());
        self.offline_ui(ui.ctx());
        self.discord_ui(ui.ctx());
        self.undo_ui(ui.ctx());
        self.wheel_note_ui(ui.ctx());
        self.tour(ui.ctx());
        self.autosave();
        if self.capture.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(15));
        } else if self.tab == Tab::Audio || self.wizard_step.is_some() || self.install_rx.is_some() || self.changed_at.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.cfg.general.hear_mic = false;
        // Save immediately on close rather than losing the last edit.
        if self.load_error.is_none() && self.cfg != self.saved {
            self.cfg.sanitize();
            let _ = self.cfg.save(&self.path);
        }
    }
}

/// "Top", "Bottom left"... for 8 slots; "Slot 3" otherwise (counting clockwise from the top).
fn slot_name(i: usize, n: usize) -> String {
    const NAMES: [&str; 8] = ["Top", "Top right", "Right", "Bottom right", "Bottom", "Bottom left", "Left", "Top left"];
    if n == 8 { tr(NAMES[i % 8]).to_string() } else if i == 0 { tr("Top").to_string() } else { tr("Slot {}").replace("{}", &(i + 1).to_string()) }
}

struct Meters {
    key: (String, String),
    mic: Option<LevelMeter>,
    mix: Option<LevelMeter>,
    levels: [f32; 2],
}

#[derive(Clone)]
struct ReplayFile {
    path: PathBuf,
    modified: SystemTime,
    bytes: u64,
}

fn engine_is_none(s: &str) -> bool {
    s.trim().is_empty() || s.eq_ignore_ascii_case("none")
}

/// "Replay 09:35:06" from "EchoRing_2026-11-15_09-35-06".
fn replay_title(stem: &str) -> String {
    match stem.rsplit_once('_') {
        Some((_, t)) if t.len() == 8 && t.chars().filter(|c| *c == '-').count() == 2 => tr("Replay {}").replace("{}", &t.replace('-', ":")),
        _ => stem.to_string(),
    }
}

/// "Sad trombone" -> "ST", "airhorn" -> "AI".
fn initials(label: &str) -> String {
    let words: Vec<&str> = label.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()).collect();
    let out: String = match words.len() {
        0 => label.chars().take(2).collect(),
        1 => words[0].chars().take(2).collect(),
        _ => words.iter().take(2).filter_map(|w| w.chars().next()).collect(),
    };
    out.to_uppercase()
}

fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { format!("{}...", s.chars().take(max.saturating_sub(1)).collect::<String>()) }
}

/// Annular sector, drawn as small convex quads (egui only fills convex shapes).
fn fill_sector(p: &egui::Painter, c: egui::Pos2, r0: f32, r1: f32, a0: f32, a1: f32, col: Color32) {
    let steps = 12;
    let pt = |r: f32, a: f32| c + egui::vec2(a.sin(), -a.cos()) * r;
    for k in 0..steps {
        let (x0, x1) = (a0 + (a1 - a0) * k as f32 / steps as f32, a0 + (a1 - a0) * (k + 1) as f32 / steps as f32);
        p.add(egui::Shape::convex_polygon(vec![pt(r1, x0), pt(r1, x1), pt(r0, x1), pt(r0, x0)], col, egui::Stroke::NONE));
    }
}

/// The Echo Ring mark: concentric rings, like a sound echo.
fn draw_logo(p: &egui::Painter, c: egui::Pos2, r: f32, accent: Color32) {
    p.circle_stroke(c, r, egui::Stroke::new(r * 0.16, accent));
    p.circle_stroke(c, r * 0.62, egui::Stroke::new(r * 0.14, accent.gamma_multiply(0.75)));
    p.circle_filled(c, r * 0.24, accent);
}

fn percent_slider(ui: &mut egui::Ui, label: &str, v: &mut f32) {
    ui.label(tr(label));
    let mut pct = *v * 100.0;
    if ui.add(egui::Slider::new(&mut pct, 0.0..=200.0).suffix(" %").integer()).changed() {
        *v = pct / 100.0;
    }
}

fn mode_label(m: PlayMode) -> &'static str {
    tr(match m {
        PlayMode::Overlap => "Overlap",
        PlayMode::Restart => "Restart",
        PlayMode::Toggle => "Toggle",
        PlayMode::Hold => "Hold to loop",
    })
}

fn mode_help(m: PlayMode) -> &'static str {
    tr(match m {
        PlayMode::Overlap => "Each press plays a new copy on top",
        PlayMode::Restart => "A press restarts the sound from the beginning",
        PlayMode::Toggle => "Press to play, press again to stop",
        PlayMode::Hold => "Loops while the key is held, stops on release",
    })
}

fn route_label(r: Route) -> &'static str {
    tr(match r {
        Route::Both => "Everyone",
        Route::Mic => "Mic only",
        Route::Monitor => "Only me",
    })
}

/// Windows "Open" dialog for audio files (multi-select).
fn open_file_dialog() -> Vec<PathBuf> {
    let mut buf = vec![0u16; 64 * 1024];
    let filter: Vec<u16> = "Audio files (mp3, wav, ogg, flac)\0*.mp3;*.wav;*.ogg;*.flac;*.opus\0All files\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title: Vec<u16> = "Add sounds to Echo Ring\0".encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: windows::core::PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrTitle: windows::core::PCWSTR(title.as_ptr()),
        Flags: OFN_ALLOWMULTISELECT | OFN_EXPLORER | OFN_FILEMUSTEXIST,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        return Vec::new();
    }
    // Single file: "C:\dir\file.mp3\0\0". Several: "C:\dir\0a.mp3\0b.mp3\0\0".
    let parts: Vec<String> = buf
        .split(|&c| c == 0)
        .take_while(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect();
    match parts.len() {
        0 => Vec::new(),
        1 => vec![PathBuf::from(&parts[0])],
        _ => parts[1..].iter().map(|f| Path::new(&parts[0]).join(f)).collect(),
    }
}

/// Clear the "pressed since last call" bits, so a key pressed before recording
/// started (like the click on the button) is not taken as the new hotkey.
fn reset_key_latches() {
    for vk in 1..=0xFE {
        unsafe {
            GetAsyncKeyState(vk);
        }
    }
}

/// The first key or extra mouse button pressed since the last call, with the
/// modifiers held right now. Plain left/right clicks are ignored.
fn poll_pressed_key() -> Option<Hotkey> {
    use echo_ring::hotkey::{MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_WIN, Trigger, modifier_of_vk};
    let held = |vk: i32| unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000 != 0;
    let mut mods = 0;
    if held(0x11) {
        mods |= MOD_CTRL;
    }
    if held(0x12) {
        mods |= MOD_ALT;
    }
    if held(0x10) {
        mods |= MOD_SHIFT;
    }
    if held(0x5B) || held(0x5C) {
        mods |= MOD_WIN;
    }
    let mut found = None;
    for vk in 1..=0xFEu16 {
        // Read every key so all "pressed since" bits are consumed together.
        let state = unsafe { GetAsyncKeyState(vk as i32) } as u16;
        if found.is_some() || state & 0x8001 == 0 || modifier_of_vk(vk) != 0 {
            continue;
        }
        let trigger = match vk {
            0x01 => Trigger::Mouse(1),
            0x02 => Trigger::Mouse(2),
            0x04 => Trigger::Mouse(3),
            0x05 => Trigger::Mouse(4),
            0x06 => Trigger::Mouse(5),
            v => Trigger::Key(v),
        };
        if matches!(trigger, Trigger::Mouse(1) | Trigger::Mouse(2)) && mods == 0 {
            continue;
        }
        let h = Hotkey { mods, trigger };
        if Hotkey::parse(&h.to_string()).is_ok() {
            found = Some(h);
        }
    }
    found
}

/// egui's built-in fonts have no emoji: borrow Windows' own emoji and symbol
/// fonts as fallbacks (drawn in one colour), so sound icons show up here too.
fn install_emoji_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts");
    // Segoe UI (the Windows UI font) first, egui's own font as a fallback.
    if let Ok(bytes) = std::fs::read(dir.join("segoeui.ttf")) {
        fonts.font_data.insert("segoeui".into(), Arc::new(egui::FontData::from_owned(bytes)));
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "segoeui".into());
    }
    let semi = if dir.join("seguisb.ttf").exists() { "seguisb.ttf" } else { "segoeui.ttf" };
    if let Ok(bytes) = std::fs::read(dir.join(semi)) {
        fonts.font_data.insert("semibold".into(), Arc::new(egui::FontData::from_owned(bytes)));
        let mut fam = vec!["semibold".to_string()];
        fam.extend(fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default());
        fonts.families.insert(egui::FontFamily::Name("semibold".into()), fam);
    }
    for (name, file) in [("seguiemj", "seguiemj.ttf"), ("seguisym", "seguisym.ttf")] {
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace, egui::FontFamily::Name("semibold".into())] {
                fonts.families.entry(family).or_default().push(name.into());
            }
        }
    }
    ctx.set_fonts(fonts);
}

/// The Windows "Select folder" dialog. Runs on its own thread (it is modal).
fn pick_folder_dialog(start: &Path) -> Option<PathBuf> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
        SIGDN_FILESYSPATH,
    };
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dlg.GetOptions().ok()?;
        dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        let _ = dlg.SetTitle(windows::core::w!("Folder for replays"));
        if start.is_dir() {
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&windows::core::HSTRING::from(start.as_os_str()), None) {
                let _ = dlg.SetFolder(&item);
            }
        }
        dlg.Show(None).ok()?;
        let item = dlg.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        path.map(PathBuf::from)
    }
}

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

// ---- First-run setup ---------------------------------------------------------

/// Show the tour when the window opens? It starts right after the setup, but a restart (VB-Cable
/// asks for one) or closing the window can cut it off: then it comes back until it is finished or
/// skipped.
fn tour_is_due(setup_done: bool, cable_pending: bool, load_error: bool, tour_done: bool) -> bool {
    setup_done && !cable_pending && !load_error && !tour_done
}

#[cfg(test)]
mod tour_due_tests {
    use super::tour_is_due;

    #[test]
    fn the_tour_comes_back_until_it_was_seen() {
        assert!(tour_is_due(true, false, false, false), "cut off by the restart");
        assert!(!tour_is_due(true, false, false, true), "seen or skipped");
        assert!(!tour_is_due(false, false, false, false), "the setup comes first and starts it");
        assert!(!tour_is_due(true, true, false, false), "the setup goes on after the restart");
        assert!(!tour_is_due(true, false, true, false), "nothing can be saved");
    }
}

const WIZARD_STEPS: usize = 6;

impl SettingsApp {
    fn cable_device(&self) -> Option<String> {
        self.devices.outputs.iter().find(|d| d.to_lowercase().contains("cable input")).cloned()
    }

    /// Open the guided setup again (from General).
    fn start_wizard(&mut self) {
        self.wizard_step = Some(0);
    }

    /// A guided setup shown the first time Echo Ring runs (and from General later).
    fn wizard(&mut self, ctx: &egui::Context) {
        let Some(step) = self.wizard_step else { return };
        let mut next: Option<Option<usize>> = None;
        let accent = self.accent();
        dialog("setup-wizard").show(ctx, |ui| {
            ui.set_width(560.0);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                draw_logo(ui.painter(), r.center(), 15.0, accent);
                ui.label(RichText::new(tr("Set up Echo Ring")).size(20.0).family(egui::FontFamily::Name("semibold".into())));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format!("{} / {}", step + 1, WIZARD_STEPS)).weak());
                });
            });
            ui.add_space(10.0);
            match step {
                0 => {
                    ui.label(RichText::new(tr("Welcome!")).font(semibold(16.0)).color(pal().ink));
                    ui.label(tr("Echo Ring mixes your voice and your sounds into a virtual microphone. Discord or your game listens to that microphone, so your friends hear both. This takes about two minutes."));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(tr("Language:"));
                        let shown = match self.cfg.general.language.as_str() {
                            "en" => "English",
                            "fr" => "Français",
                            _ => tr("Same as Windows"),
                        };
                        egui::ComboBox::from_id_salt("wiz-lang").selected_text(shown).show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.cfg.general.language, String::new(), tr("Same as Windows"));
                            ui.selectable_value(&mut self.cfg.general.language, "en".to_string(), "English");
                            ui.selectable_value(&mut self.cfg.general.language, "fr".to_string(), "Français");
                        });
                    });
                }
                1 => {
                    ui.label(RichText::new(tr("The virtual cable")).font(semibold(16.0)).color(pal().ink));
                    self.cable_step(ui);
                }
                2 => {
                    ui.label(RichText::new(tr("Your microphone")).font(semibold(16.0)).color(pal().ink));
                    ui.label(tr("Pick your microphone, then say something: the bar should move."));
                    let ins = self.devices.inputs.clone();
                    Self::device_combo(ui, "wiz-mic", &mut self.cfg.audio.mic_input, &ins, &[("default", "Windows default (skips CABLE Output)"), ("none", "No microphone")]);
                    let level = self.meter_level(0);
                    Self::meter_bar(ui, "Your microphone", "", level);
                    ui.add_space(6.0);
                    if ui.checkbox(&mut self.cfg.voice.auto_level, tr("Automatic level: keep my voice as loud as my sounds")).changed() && self.cfg.voice.auto_level {
                        self.cfg.audio.mic_volume = 1.0;
                    }
                    ui.checkbox(&mut self.cfg.noise_reduction.enabled, tr("Noise reduction: remove background noise from my mic"));
                    let nvidia = self.cfg.audio.mic_input.to_lowercase().contains("nvidia broadcast");
                    if nvidia && self.cfg.noise_reduction.enabled {
                        ui.label(RichText::new(tr("NVIDIA Broadcast already removes noise. Use only one of the two: turn this off, or pick your real microphone.")).color(pal().warn));
                    } else {
                        ui.label(RichText::new(tr("If you use NVIDIA Broadcast, use its noise removal or this one, not both.")).small().weak());
                    }
                }
                3 => {
                    ui.label(RichText::new(tr("Your headphones")).font(semibold(16.0)).color(pal().ink));
                    ui.label(tr("Your sounds also play here, so you hear them too. Only the sounds: you won't hear your own voice."));
                    let outs = self.devices.outputs.clone();
                    let before = self.cfg.audio.monitor_output.clone();
                    Self::device_combo(ui, "wiz-mon", &mut self.cfg.audio.monitor_output, &outs, &[("default", "Windows default"), ("none", "Don't play sounds to me")]);
                    if self.cfg.audio.monitor_output != before {
                        self.preview = None;
                    }
                    if ui.button(format!("\u{25B6} {}", tr("Play a test sound"))).clicked() {
                        let chime = SoundEntry { id: "test-chime".into(), path: "sounds/test-chime.wav".into(), ..Default::default() };
                        self.preview(&chime);
                    }
                }
                4 => {
                    ui.label(RichText::new(tr("Discord or your game")).font(semibold(16.0)).color(pal().ink));
                    ui.label(tr("In Discord: User Settings > Voice & Video > Input Device: choose \"CABLE Output (VB-Audio Virtual Cable)\"."));
                    ui.label(tr("On the same page, choose Studio, or Custom with everything off. Otherwise Discord may cut your sounds."));
                    discord_pic::discord_picture(ui);
                    ui.label(tr("In a game with voice chat, choose \"CABLE Output\" as the microphone."));
                    ui.add_space(6.0);
                    ui.label(RichText::new(tr("Talk now: this bar shows what the others hear.")).weak());
                    let level = self.meter_level(1);
                    Self::meter_bar(ui, "What others hear (virtual mic)", "", level);
                }
                _ => {
                    ui.label(RichText::new(tr("All set!")).font(semibold(16.0)).color(pal().ink));
                    ui.label(tr("Click \"Add sounds\" or drop files on the window. Then give your sounds hotkeys and put them on your wheel."));
                    egui::Grid::new("wiz-keys").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                        ui.label(tr("Open the wheel"));
                        ui.label(RichText::new(&self.cfg.wheel.hotkey).monospace());
                        ui.end_row();
                        ui.label(tr("Save a replay"));
                        ui.label(RichText::new(&self.cfg.replay.hotkey).monospace());
                        ui.end_row();
                        ui.label(tr("Stop all sounds"));
                        ui.label(RichText::new(&self.cfg.hotkeys.stop_all).monospace());
                        ui.end_row();
                        ui.label(tr("Test chime"));
                        ui.label(RichText::new("Ctrl+Alt+1").monospace());
                        ui.end_row();
                    });
                    ui.label(RichText::new(tr("Closing the window keeps Echo Ring in the tray, next to the clock.")).small().weak());
                }
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                if step + 1 < WIZARD_STEPS && ui.button(tr("Skip setup")).clicked() {
                    next = Some(None);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let last = step + 1 == WIZARD_STEPS;
                    let label = if last { tr("Finish") } else { tr("Next") };
                    if ui.add(egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(accent)).clicked() {
                        next = Some(if last { None } else { Some(step + 1) });
                    }
                    if step > 0 && ui.button(tr("Back")).clicked() {
                        next = Some(Some(step - 1));
                    }
                });
            });
        });
        if let Some(n) = next {
            self.wizard_step = n;
            if n.is_none() {
                self.cfg.general.setup_done = true;
                self.tab = Tab::Sounds;
                if !self.cfg.setup.tour_done {
                    self.start_tour();
                }
            }
        }
    }

    /// Current level of meter 0 (mic) or 1 (virtual mic), decaying smoothly.
    fn meter_level(&mut self, i: usize) -> Option<f32> {
        let m = self.meters.as_mut()?;
        let meter = if i == 0 { m.mic.as_ref() } else { m.mix.as_ref() }?;
        let p = meter.take_peak();
        m.levels[i] = p.max(m.levels[i] * 0.82);
        Some(m.levels[i])
    }
}

// ---- VB-Cable install and Windows sound fix-ups -------------------------------

/// Official VB-Cable package; the guide downloads it from vb-audio.com, nothing is bundled with
/// Echo Ring. Older ones (Pack43) are signed with an old certificate that `signature` refuses.
const VBCABLE_URL: &str = "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip";

/// Windows sound devices as last read (see `sound_fixups`).
#[derive(Clone)]
struct SoundSnapshot {
    cur_out: Option<echo_ring::winaudio::Endpoint>,
    cur_in: Option<echo_ring::winaudio::Endpoint>,
    outs: Vec<echo_ring::winaudio::Endpoint>,
    ins: Vec<echo_ring::winaudio::Endpoint>,
    quiet: Vec<echo_ring::winaudio::Endpoint>,
}

#[derive(Clone, Debug, PartialEq)]
enum InstallMsg {
    Downloading,
    Unpacking,
    /// The VB-Cable setup window is open.
    Installing,
    /// The setup closed; Windows needs a restart.
    Finished,
    Failed(String),
}

/// Download, unpack and run the official VB-Cable setup (as administrator), then wait for it.
fn install_vbcable(tx: Sender<InstallMsg>) {
    let fail = |tx: &Sender<InstallMsg>, e: String| {
        let _ = tx.send(InstallMsg::Failed(e));
    };
    let dir = std::env::temp_dir().join("EchoRing-VBCable");
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fail(&tx, e.to_string());
    }
    let _ = tx.send(InstallMsg::Downloading);
    let zip = echo_ring::shareclient::fetch_file(VBCABLE_URL, 20 * 1024 * 1024).ok().filter(|z| z.len() > 100_000);
    let Some(zip) = zip else {
        return fail(&tx, tr("The download from vb-audio.com failed. Check your internet connection, or install it from the website.").to_string());
    };
    let _ = tx.send(InstallMsg::Unpacking);
    let out = dir.join("pack");
    let unpacked = echo_ring::unzip::unpack(&zip, &out);
    let setup = out.join(if cfg!(target_arch = "aarch64") { "VBCABLE_Setup_ARM64.exe" } else { "VBCABLE_Setup_x64.exe" });
    if unpacked.is_err() || !setup.exists() {
        return fail(&tx, tr("The VB-Cable package could not be unpacked.").to_string());
    }
    // It gets administrator rights: only the real one, unchanged.
    let Some(setup) = echo_ring::signature::vb_audio(&setup) else {
        let _ = std::fs::remove_dir_all(&dir);
        return fail(&tx, tr("The VB-Cable setup was not started: Windows could not confirm that it comes from VB-Audio. The downloaded files were deleted. Please get it from the official website.").to_string());
    };
    let _ = tx.send(InstallMsg::Installing);
    match run_as_admin_and_wait(&setup) {
        Ok(()) => {
            let _ = tx.send(InstallMsg::Finished);
        }
        Err(e) => fail(&tx, e),
    }
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
use std::os::windows::process::CommandExt;
use std::sync::atomic::{AtomicBool, Ordering};

/// Start a checked program with the Windows administrator prompt and wait until it closes.
fn run_as_admin_and_wait(exe: &echo_ring::signature::Checked) -> Result<(), String> {
    let exe = exe.path();
    use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    let file = windows::core::HSTRING::from(exe.as_os_str());
    let dir = windows::core::HSTRING::from(exe.parent().map(|p| p.as_os_str()).unwrap_or_default());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: windows::core::w!("runas"),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        lpDirectory: windows::core::PCWSTR(dir.as_ptr()),
        nShow: windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info).map_err(|_| tr("The VB-Cable setup was not started (the administrator prompt was refused?).").to_string())?;
        if !info.hProcess.is_invalid() {
            WaitForSingleObject(info.hProcess, INFINITE);
            let _ = windows::Win32::Foundation::CloseHandle(info.hProcess);
        }
    }
    Ok(())
}

impl SettingsApp {
    /// Step 1 of the guide: the virtual cable.
    fn cable_step(&mut self, ui: &mut egui::Ui) {
        // Background install progress.
        if let Some(rx) = &self.install_rx {
            for m in rx.try_iter() {
                self.install_state = Some(m);
            }
            if matches!(self.install_state, Some(InstallMsg::Finished) | Some(InstallMsg::Failed(_))) {
                self.install_rx = None;
            }
        }
        let green = pal().ok;
        let amber = pal().warn;
        match (&self.install_state, self.cable_device()) {
            (Some(InstallMsg::Downloading), _) => {
                ui.label(tr("Downloading VB-Cable from vb-audio.com..."));
                ui.add(egui::Spinner::new());
            }
            (Some(InstallMsg::Unpacking), _) => {
                ui.label(tr("Unpacking..."));
                ui.add(egui::Spinner::new());
            }
            (Some(InstallMsg::Installing), _) => {
                ui.label(RichText::new(tr("The VB-Cable setup is open: click \"Yes\" on the Windows prompt, then \"Install Driver\".")).strong());
                ui.label(RichText::new(tr("This window continues when the VB-Cable setup is closed.")).weak());
                ui.add(egui::Spinner::new());
            }
            (Some(InstallMsg::Finished), None) => {
                ui.label(RichText::new(tr("VB-Cable is installed. Windows needs a restart to finish.")).color(green));
                ui.label(tr("Echo Ring opens again after the restart and finishes the setup: your previous mic and speakers can be put back as Windows defaults."));
                ui.horizontal(|ui| {
                    if ui.button(tr("Restart now")).clicked() {
                        self.confirm_restart = true;
                    }
                    if ui.button(tr("Check again")).clicked() {
                        self.refresh_devices();
                    }
                });
                ui.label(RichText::new(tr("Or restart later: the setup continues at your next sign-in.")).small().weak());
            }
            (Some(InstallMsg::Failed(e)), None) => {
                ui.label(RichText::new(e.clone()).color(amber));
                self.manual_cable_help(ui);
            }
            (_, Some(dev)) => {
                ui.label(RichText::new(tr("VB-Audio Virtual Cable is installed.")).color(green));
                ui.label(tr("Echo Ring sends your voice and sounds to \"CABLE Input\"."));
                if !self.cfg.audio.mix_output.to_lowercase().contains("cable input") {
                    self.cfg.audio.mix_output = dev;
                }
                ui.add_space(6.0);
                self.sound_fixups(ui);
            }
            (_, None) if self.cfg.setup.cable_pending => {
                ui.label(RichText::new(tr("VB-Cable is not there yet. If you haven't restarted Windows since installing it, restart now.")).color(amber));
                ui.horizontal(|ui| {
                    if ui.button(tr("Restart now")).clicked() {
                        self.confirm_restart = true;
                    }
                    if ui.button(tr("Install VB-Cable again")).clicked() {
                        self.start_cable_install();
                    }
                    if ui.button(tr("Check again")).clicked() {
                        self.refresh_devices();
                    }
                });
            }
            (_, None) => {
                ui.label(RichText::new(tr("VB-Audio Virtual Cable was not found.")).color(amber));
                ui.label(tr("It is free and needed: it creates the virtual microphone. Echo Ring can download it from vb-audio.com and start its setup for you. Your current Windows mic and speakers are remembered, so they can be put back afterwards."));
                if ui
                    .add(egui::Button::new(RichText::new(tr("Install VB-Cable for me (recommended)")).color(Color32::WHITE)).fill(self.accent()))
                    .clicked()
                {
                    self.start_cable_install();
                }
                ui.add_space(4.0);
                self.manual_cable_help(ui);
            }
        }
        self.restart_modal(ui.ctx());
    }

    fn manual_cable_help(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(tr("To do it yourself: download it, unzip it, right-click VBCABLE_Setup_x64.exe, choose \"Run as administrator\", then \"Install Driver\", and restart Windows.")).small().weak());
        ui.horizontal(|ui| {
            if ui.button(tr("Open the VB-Cable website")).clicked() {
                let _ = std::process::Command::new("explorer").arg("https://vb-audio.com/Cable/").spawn();
            }
            if ui.button(tr("Check again")).clicked() {
                self.refresh_devices();
            }
        });
    }

    fn refresh_devices(&mut self) {
        if let Ok(d) = engine::list_devices() {
            self.devices = d;
        }
    }

    /// Remember the Windows defaults, mark the install as pending (it survives the
    /// restart), make sure Echo Ring opens after the restart, and start the download.
    fn start_cable_install(&mut self) {
        let keep = |e: Option<echo_ring::winaudio::Endpoint>| e.filter(|e| !echo_ring::winaudio::is_cable(e));
        if let Some(o) = keep(echo_ring::winaudio::default_endpoint(true)) {
            self.cfg.setup.prev_output_id = o.id;
            self.cfg.setup.prev_output_name = o.name;
        }
        if let Some(i) = keep(echo_ring::winaudio::default_endpoint(false)) {
            self.cfg.setup.prev_input_id = i.id;
            self.cfg.setup.prev_input_name = i.name;
        }
        self.cfg.setup.cable_pending = true;
        self.save_now();
        if let Err(e) = echo_ring::autostart::run_once("--resume-setup") {
            self.status = e.to_string();
        }
        let (tx, rx) = crossbeam_channel::unbounded();
        self.install_rx = Some(rx);
        self.install_state = Some(InstallMsg::Downloading);
        std::thread::spawn(move || install_vbcable(tx));
    }

    fn save_now(&mut self) {
        if self.load_error.is_none() {
            self.cfg.sanitize();
            if self.cfg.save(&self.path).is_ok() {
                self.saved = self.cfg.clone();
                self.disk_stamp = file_stamp(&self.path);
            }
        }
    }

    /// After VB-Cable is installed: offer to put the previous Windows default devices
    /// back and to set the cable volumes to 100 %. Nothing changes without "Apply".
    fn sound_fixups(&mut self, ui: &mut egui::Ui) {
        use echo_ring::winaudio::{Endpoint, default_endpoint, endpoints, is_cable, set_default_endpoint, set_volume, volume};
        if let Some(done) = &self.fix_done {
            ui.label(RichText::new(done.clone()).color(pal().ok));
            return;
        }
        // Reading the Windows devices takes a few milliseconds: refresh every 2 s only.
        if self.fix_cache.as_ref().is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(2)) {
            let snap = SoundSnapshot {
                cur_out: default_endpoint(true),
                cur_in: default_endpoint(false),
                outs: endpoints(true).into_iter().filter(|e| !is_cable(e)).collect(),
                ins: endpoints(false).into_iter().filter(|e| !is_cable(e)).collect(),
                quiet: endpoints(true)
                    .into_iter()
                    .chain(endpoints(false))
                    .filter(|e| is_cable(e) && !e.name.contains("16ch"))
                    .filter(|e| volume(&e.id).is_some_and(|v| v < 0.99))
                    .collect(),
            };
            self.fix_cache = Some((Instant::now(), snap));
        }
        let Some((_, snap)) = &self.fix_cache else { return };
        let SoundSnapshot { cur_out, cur_in, outs, ins, quiet } = snap.clone();
        // What to suggest: the saved device if it still exists, else the first real one.
        let suggest = |cur: &Option<Endpoint>, prev_id: &str, list: &[Endpoint]| -> Option<String> {
            if !cur.as_ref().is_some_and(is_cable) {
                return None; // the Windows default is already a real device
            }
            list.iter().find(|e| e.id == prev_id).or(list.first()).map(|e| e.id.clone())
        };
        if self.fix_out.is_none() {
            self.fix_out = Some(suggest(&cur_out, &self.cfg.setup.prev_output_id, &outs).unwrap_or_default());
        }
        if self.fix_in.is_none() {
            self.fix_in = Some(suggest(&cur_in, &self.cfg.setup.prev_input_id, &ins).unwrap_or_default());
        }
        let need_out = cur_out.as_ref().is_some_and(is_cable);
        let need_in = cur_in.as_ref().is_some_and(is_cable);
        if !need_out && !need_in && quiet.is_empty() {
            if self.cfg.setup.cable_pending {
                self.cfg.setup.cable_pending = false;
                echo_ring::autostart::clear_run_once();
            }
            return;
        }
        ui.label(RichText::new(tr("Recommended Windows sound settings")).strong());
        let name_of = |list: &[Endpoint], id: &str| list.iter().find(|e| e.id == id).map(|e| e.name.clone()).unwrap_or_else(|| tr("(no change)").to_string());
        if need_out {
            ui.label(tr("Your Windows speakers are set to the cable, so you would hear nothing. Use instead:"));
            let cur = self.fix_out.clone().unwrap_or_default();
            egui::ComboBox::from_id_salt("fix-out").width(360.0).selected_text(name_of(&outs, &cur)).show_ui(ui, |ui| {
                let v = self.fix_out.get_or_insert_with(String::new);
                ui.selectable_value(v, String::new(), tr("(no change)"));
                for e in &outs {
                    ui.selectable_value(v, e.id.clone(), &e.name);
                }
            });
        }
        if need_in {
            ui.label(tr("Your Windows microphone is set to the cable, so other apps would hear Echo Ring instead of you. Use instead:"));
            let cur = self.fix_in.clone().unwrap_or_default();
            egui::ComboBox::from_id_salt("fix-in").width(360.0).selected_text(name_of(&ins, &cur)).show_ui(ui, |ui| {
                let v = self.fix_in.get_or_insert_with(String::new);
                ui.selectable_value(v, String::new(), tr("(no change)"));
                for e in &ins {
                    ui.selectable_value(v, e.id.clone(), &e.name);
                }
            });
            ui.label(RichText::new(tr("Discord and games still use \"CABLE Output\": you pick it in their own settings.")).small().weak());
        }
        if !quiet.is_empty() {
            ui.checkbox(&mut self.fix_volume, tr("Set CABLE Input and CABLE Output to 100 % (recommended, otherwise everything on the cable is quieter)"));
        }
        if ui.button(tr("Apply")).clicked() {
            let mut errors = Vec::new();
            for id in [self.fix_out.clone(), self.fix_in.clone()].into_iter().flatten().filter(|id| !id.is_empty()) {
                if let Err(e) = set_default_endpoint(&id) {
                    errors.push(e.to_string());
                }
            }
            if self.fix_volume {
                for e in &quiet {
                    if let Err(err) = set_volume(&e.id, 1.0) {
                        errors.push(err.to_string());
                    }
                }
            }
            self.cfg.setup.cable_pending = false;
            echo_ring::autostart::clear_run_once();
            self.fix_cache = None;
            self.fix_done = Some(if errors.is_empty() { tr("Done: Windows sound settings updated.").to_string() } else { errors.join("; ") });
        }
    }

    fn restart_modal(&mut self, ctx: &egui::Context) {
        if !self.confirm_restart {
            return;
        }
        let text = tr("Save your work in other apps first. Echo Ring opens again after the restart to finish the setup.");
        let Some(yes) = confirm(ctx, "confirm-restart", tr("Restart Windows now?"), text, tr("Restart now"), false) else { return };
        self.confirm_restart = false;
        if yes {
            self.save_now();
            let _ = std::process::Command::new("shutdown.exe").args(["/r", "/t", "5"]).creation_flags(CREATE_NO_WINDOW).spawn();
        }
    }

}

// ---- Colour icons and the icon picker ----------------------------------------

impl SettingsApp {
    /// The colour image of an icon (emoji or short text), as an egui texture.
    fn icon_texture(&mut self, ctx: &egui::Context, text: &str) -> Option<egui::TextureId> {
        let key = text.trim().to_string();
        if key.is_empty() {
            return None;
        }
        if let Some(t) = self.icon_tex.get(&key) {
            return t.as_ref().map(|t| t.id());
        }
        let tex = echo_ring::emoji::render(&key, 64).map(|img| {
            let image = egui::ColorImage::from_rgba_premultiplied([img.size as usize, img.size as usize], &img.rgba);
            ctx.load_texture(format!("icon-{key}"), image, egui::TextureOptions::LINEAR)
        });
        let id = tex.as_ref().map(|t| t.id());
        self.icon_tex.insert(key, tex);
        id
    }

    fn open_icon_picker(&mut self, id: &str) {
        self.icon_picker = Some(id.to_string());
        self.icon_search.clear();
        self.icon_custom = self.cfg.sound(id).and_then(|s| s.icon.clone()).filter(|i| i.is_ascii() && !echo_ring::iconpack::is_pack_id(i)).unwrap_or_default();
    }

    fn icon_picker_ui(&mut self, ctx: &egui::Context) {
        let Some(id) = self.icon_picker.clone() else { return };
        let Some(label) = self.cfg.sound(&id).map(|s| s.label().to_string()) else {
            self.icon_picker = None;
            return;
        };
        let mut chosen: Option<Option<String>> = None;
        let mut close = false;
        let accent = self.accent();
        dialog("icon-picker").show(ctx, |ui| {
            ui.set_width(696.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Icon for \"{}\"").replace("{}", &label)).size(18.0).family(egui::FontFamily::Name("semibold".into())));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Close")).clicked() {
                        close = true;
                    }
                });
            });
            ui.add(egui::TextEdit::singleline(&mut self.icon_search).hint_text(tr("Search: fire, cat, laugh, music...")).desired_width(f32::INFINITY));
            let searching = !self.icon_search.trim().is_empty();
            let list: Vec<&'static str> = if searching {
                echo_ring::iconpack::search(&self.icon_search)
            } else {
                ui.horizontal_wrapped(|ui| {
                    for (i, c) in echo_ring::iconpack::CATEGORIES.iter().enumerate() {
                        if ui.selectable_label(self.icon_cat == i, tr(c)).clicked() {
                            self.icon_cat = i;
                        }
                    }
                });
                let cat = echo_ring::iconpack::CATEGORIES[self.icon_cat.min(echo_ring::iconpack::CATEGORIES.len() - 1)];
                echo_ring::iconpack::in_category(cat)
            };
            ui.add_space(4.0);
            let current = self.cfg.sound(&id).and_then(|s| s.icon.clone()).unwrap_or_default();
            if list.is_empty() {
                ui.label(RichText::new(tr("No icon matches.")).weak());
            }
            // Thousands of icons: only the lines in view are drawn, and new pictures are read for a few
            // milliseconds per frame so that scrolling stays smooth.
            const CELL: f32 = 48.0;
            let columns = ((ui.available_width() - 14.0) / CELL).floor().max(1.0) as usize;
            // What is above, the buttons and credits below, and the frame keep their room.
            let height = (ctx.content_rect().height() - ui.min_rect().height() - 180.0).clamp(100.0, 380.0);
            let started = Instant::now();
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                let from = if searching { &self.icon_search } else { echo_ring::iconpack::CATEGORIES[self.icon_cat.min(echo_ring::iconpack::CATEGORIES.len() - 1)] };
                let area = egui::ScrollArea::vertical().id_salt(("icons", from)).max_height(height).auto_shrink([false, true]);
                area.show_rows(ui, CELL, list.len().div_ceil(columns), |ui, rows| {
                    for row in rows {
                        ui.horizontal(|ui| {
                            for e in list.iter().skip(row * columns).take(columns) {
                                let (rect, r) = ui.allocate_exact_size(egui::vec2(CELL, CELL), egui::Sense::click());
                                let words = echo_ring::iconpack::get(e).map(|i| i.words.split(' ').take(4).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                                r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, current == *e, &words));
                                let back = rect.shrink(1.0);
                                if current == *e {
                                    ui.painter().rect_filled(back, 9.0, accent);
                                } else if r.hovered() || r.has_focus() {
                                    ui.painter().rect_filled(back, 9.0, pal().hover);
                                }
                                if !self.icon_tex.contains_key(*e) && started.elapsed() > Duration::from_millis(8) {
                                    ctx.request_repaint();
                                } else if let Some(t) = self.icon_texture(ctx, e) {
                                    ui.painter().image(t, egui::Rect::from_center_size(rect.center(), egui::vec2(38.0, 38.0)), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                                }
                                if r.on_hover_text(words).clicked() {
                                    chosen = Some(Some(e.to_string()));
                                }
                            }
                        });
                    }
                });
            });
            ui.add_space(6.0);
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr("No icon")).clicked() {
                    chosen = Some(None);
                }
                ui.add_space(16.0);
                ui.label(tr("Or short text:"));
                ui.add(egui::TextEdit::singleline(&mut self.icon_custom).hint_text("GG").desired_width(70.0).char_limit(4));
                if ui.add_enabled(!self.icon_custom.trim().is_empty(), egui::Button::new(RichText::new(tr("Use")).color(Color32::WHITE)).fill(accent)).clicked() {
                    chosen = Some(Some(self.icon_custom.trim().to_string()));
                }
            });
            ui.label(RichText::new(tr("Icons: our own, game-icons.net (CC BY 3.0), Fluent Emoji (MIT) and OpenMoji (CC BY-SA 4.0). Tip: Win + . types any emoji.")).small().weak());
        });
        if let Some(icon) = chosen {
            if let Some(s) = self.cfg.sounds.iter_mut().find(|s| s.id == id) {
                s.icon = icon;
            }
            close = true;
        }
        if close {
            self.icon_picker = None;
            // Do not keep the pictures of everything that was scrolled past.
            if self.icon_tex.len() > 500 {
                self.icon_tex.clear();
            }
        }
    }
}

// ---- Random hotkeys, trim & fade editor -------------------------------------

/// "3 min ago", "2 h ago", "yesterday"... from a Unix time.
fn ago(t: u64) -> String {
    let now = SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(t);
    let d = now.saturating_sub(t);
    if d < 60 {
        tr("just now").to_string()
    } else if d < 3600 {
        tr("{} min ago").replace("{}", &(d / 60).to_string())
    } else if d < 86_400 {
        tr("{} h ago").replace("{}", &(d / 3600).to_string())
    } else if d < 2 * 86_400 {
        tr("yesterday").to_string()
    } else {
        tr("{} days ago").replace("{}", &(d / 86_400).to_string())
    }
}

/// The trim & fade editor of one sound.
struct Editor {
    id: String,
    name: String,
    /// The whole file, without edits.
    full: Arc<Sound>,
    /// Min/max of each of the 1000 columns of the waveform.
    peaks: Vec<(f32, f32)>,
    start_ms: f32,
    end_ms: f32,
    fade_in_ms: f32,
    fade_out_ms: f32,
    /// Playing in the headphones: started when, from which point (ms).
    playing: Option<(Instant, f32, f32)>,
    drag: Option<Handle>,
}

#[derive(Clone, Copy, PartialEq)]
enum Handle {
    Start,
    End,
    FadeIn,
    FadeOut,
}

impl Editor {
    fn total_ms(&self) -> f32 {
        self.full.duration_secs() * 1000.0
    }
}

impl SettingsApp {
    fn random_hotkeys(&mut self, ui: &mut egui::Ui, conflicts: &HashMap<Hotkey, Vec<String>>) {
        let tags = self.cfg.tags();
        let counts: Vec<usize> = tags.iter().map(|t| self.cfg.sounds_tagged(t).len()).collect();
        if tags.is_empty() {
            ui.label(RichText::new(tr("Give some sounds a tag first (for example \"meme\").")).weak());
            return;
        }
        let mut remove: Option<usize> = None;
        for i in 0..self.cfg.randoms.len() {
            ui.horizontal(|ui| {
                let cur = self.cfg.randoms[i].tag.clone();
                egui::ComboBox::from_id_salt(("random-tag", i)).width(160.0).selected_text(if cur.is_empty() { tr("Choose a tag").to_string() } else { cur.clone() }).show_ui(ui, |ui| {
                    for (t, n) in tags.iter().zip(&counts) {
                        ui.selectable_value(&mut self.cfg.randoms[i].tag, t.clone(), format!("{t} ({n})"));
                    }
                });
                let hk = self.cfg.randoms[i].hotkey.clone();
                if let Some(v) = self.hotkey_button(ui, &hk, Capture::Random(i), conflicts) {
                    self.cfg.randoms[i].hotkey = v.unwrap_or_default();
                }
                if ui.small_button(tr("Remove")).clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.cfg.randoms.remove(i);
        }
        if ui.button(tr("+ Add a random hotkey")).clicked() {
            self.cfg.randoms.push(echo_ring::config::RandomHotkey { tag: tags[0].clone(), hotkey: String::new() });
        }
    }

    fn open_editor(&mut self, e: &SoundEntry) {
        let path = self.resolve(&e.path);
        let full = match self.preview_cache.get(&path) {
            Some(s) => s.clone(),
            None => match Sound::load(&path) {
                Ok(s) => {
                    let s = Arc::new(s);
                    self.keep_preview(path.clone(), &s);
                    s
                }
                Err(err) => {
                    self.status = tr("Cannot play {}: {e}").replace("{}", e.label()).replace("{e}", &err.to_string());
                    return;
                }
            },
        };
        // Waveform: min and max of each column (mono mix).
        let frames = full.frames().max(1);
        let cols = 1000usize;
        let peaks = (0..cols)
            .map(|c| {
                let a = c * frames / cols;
                let b = ((c + 1) * frames / cols).max(a + 1).min(frames);
                let (mut lo, mut hi) = (0.0f32, 0.0f32);
                for f in a..b {
                    let v = (full.samples[f * 2] + full.samples[f * 2 + 1]) * 0.5;
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                (lo, hi)
            })
            .collect();
        let total = full.duration_secs() * 1000.0;
        self.editor = Some(Editor {
            id: e.id.clone(),
            name: e.label().to_string(),
            peaks,
            start_ms: (e.trim_start_ms as f32).min(total),
            end_ms: if e.trim_end_ms == 0 { total } else { (e.trim_end_ms as f32).min(total) },
            fade_in_ms: e.fade_in_ms as f32,
            fade_out_ms: e.fade_out_ms as f32,
            full,
            playing: None,
            drag: None,
        });
    }

    /// Play part of a sound in the headphones (the editor's preview).
    fn preview_sound(&mut self, sound: Arc<Sound>, gain: f32) {
        if self.preview.is_none() {
            let out = match self.cfg.audio.monitor_output.trim() {
                "" | "none" | "None" => "default".to_string(),
                o => o.to_string(),
            };
            let settings = EngineSettings {
                mic_input: "none".into(),
                mix_output: out,
                monitor_output: "none".into(),
                max_voices: 4,
                mic_volume: 0.0,
                mic_muted: true,
                sounds_volume: self.cfg.audio.monitor_volume.max(0.2),
                monitor_volume: 0.0,
            };
            match Engine::start(settings) {
                Ok(e) => self.preview = Some(e),
                Err(e) => {
                    self.status = tr("Preview unavailable: {e}").replace("{e}", &e.to_string());
                    return;
                }
            }
        }
        if let Some(e) = &self.preview {
            e.stop_all();
            e.play_with(sound, PlayParams { gain, ..PlayParams::default() });
        }
    }

    fn editor_ui(&mut self, ctx: &egui::Context) {
        let Some(mut ed) = self.editor.take() else { return };
        let accent = self.accent();
        let volume = self.cfg.sound(&ed.id).map_or(1.0, |s| s.volume);
        let mut close = false;
        let mut save = false;
        let mut play_from: Option<f32> = None;
        let mut stop = false;
        let total = ed.total_ms().max(1.0);
        dialog("sound-editor").show(ctx, |ui| {
            ui.set_width(780.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Trim & fade: {}").replace("{}", &ed.name)).size(18.0).family(egui::FontFamily::Name("semibold".into())));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format!("{} {}", tr("Length:"), fmt_secs((ed.end_ms - ed.start_ms).max(0.0)))).weak());
                });
            });
            ui.label(RichText::new(tr("Drag the edges to cut, the round handles to fade. Click the waveform to listen from there. Space plays or stops.")).small().weak());
            ui.add_space(6.0);

            // ---- waveform
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 170.0), egui::Sense::click_and_drag());
            let x_of = |ms: f32| rect.left() + rect.width() * (ms / total).clamp(0.0, 1.0);
            let ms_of = |x: f32| ((x - rect.left()) / rect.width()).clamp(0.0, 1.0) * total;
            let p = ui.painter_at(rect.expand(8.0));
            p.rect_filled(rect, 8.0, Color32::from_rgb(16, 18, 23));
            let mid = rect.center().y;
            let h = rect.height() * 0.46;
            let n = ed.peaks.len().max(1);
            for (i, (lo, hi)) in ed.peaks.iter().enumerate() {
                let x = rect.left() + rect.width() * (i as f32 + 0.5) / n as f32;
                let ms = total * (i as f32 + 0.5) / n as f32;
                let inside = ms >= ed.start_ms && ms <= ed.end_ms;
                // Show the fade's effect on the bars.
                let mut g = 1.0;
                if inside && ed.fade_in_ms > 0.0 && ms < ed.start_ms + ed.fade_in_ms {
                    g = (ms - ed.start_ms) / ed.fade_in_ms;
                }
                if inside && ed.fade_out_ms > 0.0 && ms > ed.end_ms - ed.fade_out_ms {
                    g = g.min((ed.end_ms - ms) / ed.fade_out_ms);
                }
                let col = if inside { Color32::from_rgb(143, 160, 255) } else { Color32::from_gray(70) };
                let (y0, y1) = (mid - hi.abs().max(0.004) * h * g.max(0.05), mid + lo.abs().max(0.004) * h * g.max(0.05));
                p.line_segment([egui::pos2(x, y0), egui::pos2(x, y1)], egui::Stroke::new((rect.width() / n as f32).max(1.0), col));
            }
            // Dim the parts that are cut.
            let (xs, xe) = (x_of(ed.start_ms), x_of(ed.end_ms));
            p.rect_filled(egui::Rect::from_min_max(rect.min, egui::pos2(xs, rect.bottom())), 8.0, Color32::from_black_alpha(120));
            p.rect_filled(egui::Rect::from_min_max(egui::pos2(xe, rect.top()), rect.max), 8.0, Color32::from_black_alpha(120));
            // Fade lines.
            let (xfi, xfo) = (x_of(ed.start_ms + ed.fade_in_ms), x_of(ed.end_ms - ed.fade_out_ms));
            let stroke = egui::Stroke::new(1.5, Color32::from_rgb(250, 200, 60));
            p.line_segment([egui::pos2(xs, rect.bottom() - 4.0), egui::pos2(xfi, rect.top() + 10.0)], stroke);
            p.line_segment([egui::pos2(xfo, rect.top() + 10.0), egui::pos2(xe, rect.bottom() - 4.0)], stroke);
            // Edge handles and fade handles.
            for x in [xs, xe] {
                p.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], egui::Stroke::new(2.0, Color32::WHITE));
                p.rect_filled(egui::Rect::from_center_size(egui::pos2(x, rect.center().y), egui::vec2(8.0, 30.0)), 3.0, Color32::WHITE);
            }
            for x in [xfi, xfo] {
                p.circle_filled(egui::pos2(x, rect.top() + 10.0), 6.0, Color32::from_rgb(250, 200, 60));
            }
            // Time marks every second (or every 5 s on long sounds).
            let step = if total > 20_000.0 { 5000.0 } else { 1000.0 };
            let mut t = step;
            while t < total {
                let x = x_of(t);
                p.line_segment([egui::pos2(x, rect.bottom() - 6.0), egui::pos2(x, rect.bottom())], egui::Stroke::new(1.0, Color32::from_gray(90)));
                p.text(egui::pos2(x + 2.0, rect.bottom() - 4.0), egui::Align2::LEFT_BOTTOM, format!("{}s", (t / 1000.0) as u32), egui::FontId::proportional(10.0), Color32::from_gray(110));
                t += step;
            }
            // Playhead.
            if let Some((started, from, until)) = ed.playing {
                let pos = from + started.elapsed().as_secs_f32() * 1000.0;
                if pos >= until {
                    ed.playing = None;
                } else {
                    let x = x_of(pos);
                    p.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], egui::Stroke::new(2.0, Color32::from_rgb(90, 220, 140)));
                    ui.ctx().request_repaint();
                }
            }

            // ---- dragging and clicking
            let near = |x: f32, target: f32| (x - target).abs() < 10.0;
            if resp.drag_started() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let top = pos.y < rect.top() + 24.0;
                    ed.drag = if top && near(pos.x, xfi) {
                        Some(Handle::FadeIn)
                    } else if top && near(pos.x, xfo) {
                        Some(Handle::FadeOut)
                    } else if near(pos.x, xs) {
                        Some(Handle::Start)
                    } else if near(pos.x, xe) {
                        Some(Handle::End)
                    } else if (pos.x - xs).abs() < (pos.x - xe).abs() {
                        Some(Handle::Start)
                    } else {
                        Some(Handle::End)
                    };
                }
            }
            if let (Some(hd), Some(pos)) = (ed.drag, resp.interact_pointer_pos()) {
                if resp.dragged() {
                    let ms = ms_of(pos.x);
                    let len = ed.end_ms - ed.start_ms;
                    match hd {
                        Handle::Start => ed.start_ms = ms.min(ed.end_ms - 50.0).max(0.0),
                        Handle::End => ed.end_ms = ms.max(ed.start_ms + 50.0).min(total),
                        Handle::FadeIn => ed.fade_in_ms = (ms - ed.start_ms).clamp(0.0, len - ed.fade_out_ms),
                        Handle::FadeOut => ed.fade_out_ms = (ed.end_ms - ms).clamp(0.0, len - ed.fade_in_ms),
                    }
                }
            }
            if resp.drag_stopped() {
                ed.drag = None;
            }
            if resp.clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    play_from = Some(ms_of(pos.x).clamp(ed.start_ms, ed.end_ms));
                }
            }
            // Cursor hint over handles.
            if let Some(pos) = resp.hover_pos() {
                if near(pos.x, xs) || near(pos.x, xe) || (pos.y < rect.top() + 24.0 && (near(pos.x, xfi) || near(pos.x, xfo))) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
            }

            // ---- numbers
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let len = ed.end_ms - ed.start_ms;
                let num = |ui: &mut egui::Ui, label: &str, v: &mut f32, lo: f32, hi: f32| {
                    ui.label(tr(label));
                    let mut secs = *v / 1000.0;
                    if ui.add(egui::DragValue::new(&mut secs).range(lo / 1000.0..=hi / 1000.0).speed(0.01).fixed_decimals(2).suffix(" s")).changed() {
                        *v = secs * 1000.0;
                    }
                    ui.add_space(10.0);
                };
                num(ui, "Start", &mut ed.start_ms, 0.0, (ed.end_ms - 50.0).max(0.0));
                num(ui, "End", &mut ed.end_ms, ed.start_ms + 50.0, total);
                num(ui, "Fade in", &mut ed.fade_in_ms, 0.0, (len - ed.fade_out_ms).max(0.0));
                num(ui, "Fade out", &mut ed.fade_out_ms, 0.0, (len - ed.fade_in_ms).max(0.0));
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let playing = ed.playing.is_some();
                let label = if playing { format!("\u{25A0} {}", tr("Stop")) } else { format!("\u{25B6} {}", tr("Play")) };
                if ui.add(egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(accent).min_size(egui::vec2(90.0, 30.0))).clicked() {
                    if playing {
                        stop = true;
                    } else {
                        play_from = Some(ed.start_ms);
                    }
                }
                if ui.button(tr("Reset")).on_hover_text(tr("Back to the whole sound, no fades")).clicked() {
                    ed.start_ms = 0.0;
                    ed.end_ms = total;
                    ed.fade_in_ms = 0.0;
                    ed.fade_out_ms = 0.0;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new(tr("Save")).color(Color32::WHITE)).fill(accent).min_size(egui::vec2(90.0, 30.0))).clicked() {
                        save = true;
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        close = true;
                    }
                });
            });
            if ui.input(|i| i.key_pressed(egui::Key::Space)) {
                if ed.playing.is_some() {
                    stop = true;
                } else {
                    play_from = Some(ed.start_ms);
                }
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                close = true;
            }
        });

        // Playback in the headphones, with the edit applied.
        if stop {
            if let Some(e) = &self.preview {
                e.stop_all();
            }
            ed.playing = None;
        }
        if let Some(from) = play_from {
            let fade_in = if from <= ed.start_ms + 1.0 { ed.fade_in_ms } else { 0.0 };
            if let Some(part) = ed.full.edited(from as u32, ed.end_ms as u32, fade_in as u32, ed.fade_out_ms as u32) {
                let norm = self.cfg.audio.loudness_gain(ed.full.loudness_lufs);
                self.preview_sound(Arc::new(part), volume * norm);
                ed.playing = Some((Instant::now(), from, ed.end_ms));
            }
        }
        if save {
            if let Some(s) = self.cfg.sounds.iter_mut().find(|s| s.id == ed.id) {
                let total = ed.total_ms();
                s.trim_start_ms = ed.start_ms.round() as u32;
                s.trim_end_ms = if ed.end_ms >= total - 1.0 { 0 } else { ed.end_ms.round() as u32 };
                s.fade_in_ms = ed.fade_in_ms.round() as u32;
                s.fade_out_ms = ed.fade_out_ms.round() as u32;
            }
            self.status = tr("Saved. Echo Ring applies changes within a second.").to_string();
            close = true;
        }
        if close {
            if let Some(e) = &self.preview {
                e.stop_all();
            }
        } else {
            self.editor = Some(ed);
        }
    }
}

/// "1.25 s", "1:03.4".
fn fmt_secs(ms: f32) -> String {
    let s = ms / 1000.0;
    if s < 60.0 { format!("{s:.2} s") } else { format!("{}:{:04.1}", (s / 60.0) as u32, s % 60.0) }
}

/// A rounded on/off button with a sliding knob.
fn pill_toggle(ui: &mut egui::Ui, on: &mut bool, text: &str, accent: Color32) -> egui::Response {
    let font = egui::FontId::proportional(13.5);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, Color32::PLACEHOLDER);
    let size = egui::vec2(galley.size().x + 58.0, 28.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let p = ui.painter();
    let bg = lerp_color(if resp.hovered() { pal().hover } else { pal().ctl }, accent, t);
    p.rect_filled(rect, 14.0, bg);
    // Switch on the right.
    let sw = egui::Rect::from_center_size(egui::pos2(rect.right() - 24.0, rect.center().y), egui::vec2(30.0, 16.0));
    p.rect_filled(sw, 8.0, Color32::from_black_alpha(90));
    let kx = sw.left() + 8.0 + (sw.width() - 16.0) * t;
    p.circle_filled(egui::pos2(kx, sw.center().y), 6.0, Color32::WHITE);
    p.galley(egui::pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0), galley, lerp_color(pal().ink, Color32::WHITE, t));
    resp
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// A clickable mini wheel showing a theme's colours.
fn theme_chip(ui: &mut egui::Ui, theme: &str, selected: bool, accent: Color32) -> egui::Response {
    let th = echo_ring::wheel::theme(theme);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(92.0, 92.0), egui::Sense::click());
    let p = ui.painter();
    let col4 = |c: [u8; 4]| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
    p.rect_filled(rect, 10.0, if resp.hovered() { pal().hover } else { pal().card });
    if selected {
        p.rect_stroke(rect, 10.0, egui::Stroke::new(2.0, accent), egui::StrokeKind::Inside);
    }
    let c = rect.center() - egui::vec2(0.0, 8.0);
    let (r_out, r_in) = (28.0, 11.0);
    // A checker behind see-through themes, so "glass" looks like glass.
    p.circle_filled(c, r_out, Color32::from_rgb(90, 110, 90));
    p.circle_filled(c, r_out, col4(th.bg));
    let half = std::f32::consts::PI / 8.0;
    fill_sector(p, c, r_in + 2.0, r_out - 2.0, -half, half, accent.gamma_multiply(th.highlight_alpha as f32 / 255.0));
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::TAU / 8.0 + half;
        p.line_segment([c + egui::vec2(a.sin(), -a.cos()) * r_in, c + egui::vec2(a.sin(), -a.cos()) * r_out], egui::Stroke::new(1.0, col4(th.line)));
    }
    p.circle_stroke(c, r_out - 0.5, egui::Stroke::new(1.5, accent.gamma_multiply(th.ring_alpha as f32 / 255.0)));
    p.circle_filled(c, r_in, col4(th.inner));
    let name = match theme {
        "glass" => tr("Glass"),
        "neon" => tr("Neon"),
        "light" => tr("Light"),
        "retro" => tr("Retro"),
        "candy" => tr("Candy"),
        _ => tr("Midnight"),
    };
    p.text(rect.center_bottom() - egui::vec2(0.0, 10.0), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(12.5), if selected { pal().ink } else { pal().soft });
    resp
}

// ---- Share boards (.echoring) ------------------------------------------------

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

enum ShareMsg {
    /// A share link was clicked in the browser.
    OpenLink(String),
    /// The answer of a worker thread, with the number of its job.
    Finished(u64, links::Finished),
    /// A page of published boards: job, whether it goes under the others, the page.
    Browsed(u64, bool, Result<echo_ring::publish::Page, echo_ring::shareclient::NetError>),
    /// A sound to listen to, with its volume.
    Listen(u64, Option<(f32, Arc<Sound>)>),
    /// A published sound: its id, whether to add it (or listen to it), and what is in it.
    Single(String, bool, Result<echo_ring::board::Board, String>),
    /// The answer to a vote: the item, whether it was added, the votes it has now.
    Voted(String, bool, Result<u32, echo_ring::shareclient::NetError>),
    /// One of several separate sounds is online: its job, and how to delete it.
    PublishedOne(u64, links::MyShare),
    /// The latest Echo Ring there is.
    Latest(Result<echo_ring::update::Version, echo_ring::shareclient::NetError>),
    ImportFrom(PathBuf),
    ExportTo(PathBuf),
}

enum Share {
    /// `from`: the name of the file, or where else it came from.
    /// `public`: the id of a published board, from somebody the person may not know.
    /// `private`: the id of a private link, to report it.
    Import { public: Option<String>, private: Option<String>, from: String, board: echo_ring::board::Board, with_hotkeys: bool },
    /// What happened, whether it went well, and the file to show.
    Done(String, bool, Option<PathBuf>),
    /// Private links have windows of their own.
    Link(links::Step),
}

/// Windows open/save dialog for .echoring files (runs on its own thread).
fn board_file_dialog(save: bool, default_name: &str) -> Option<PathBuf> {
    let mut buf = vec![0u16; 1024];
    for (i, c) in default_name.encode_utf16().take(200).enumerate() {
        buf[i] = c;
    }
    let filter: Vec<u16> = "Echo Ring file (*.echoring)\0*.echoring\0\0".encode_utf16().collect();
    let ext: Vec<u16> = "echoring\0".encode_utf16().collect();
    let title: Vec<u16> = format!("{}\0", if save { tr("Save as a file") } else { tr("Open an Echo Ring file") }).encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: windows::core::PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrTitle: windows::core::PCWSTR(title.as_ptr()),
        lpstrDefExt: windows::core::PCWSTR(ext.as_ptr()),
        Flags: OFN_EXPLORER | if save { OFN_OVERWRITEPROMPT } else { OFN_FILEMUSTEXIST },
        ..Default::default()
    };
    let ok = unsafe { if save { GetSaveFileNameW(&mut ofn) } else { GetOpenFileNameW(&mut ofn) } }.as_bool();
    if !ok {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..end])))
}

impl SettingsApp {
    fn do_export(&mut self, out: PathBuf) {
        let Some(Share::Link(links::Step::New { kind: sharing::Kind::File, name, ids, pages, .. })) = &self.share else { return };
        let choice = echo_ring::board::ExportChoice { name: name.trim(), sound_ids: ids.clone(), pages: links::ticked_pages(pages) };
        let dir = self.config_dir();
        let res = echo_ring::board::export(&out, &self.cfg, &choice, |p| {
            let pb = PathBuf::from(p);
            if pb.is_absolute() { pb } else { dir.join(pb) }
        });
        let ok = res.is_ok();
        let msg = match res {
            Ok((n, bytes)) => tr("Saved on this PC: {n} sounds, {mb} MB, in {path}. Nothing went online. Send the file to a friend, who opens it with Echo Ring.")
                .replace("{n}", &n.to_string())
                .replace("{mb}", &format!("{:.1}", bytes as f32 / 1_048_576.0))
                .replace("{path}", &out.display().to_string()),
            Err(e) => format!("{}: {e}", tr("Cannot save")),
        };
        if ok {
            self.ticks.clear();
        }
        self.share = Some(Share::Done(msg, ok, ok.then_some(out)));
    }

    /// Copy the sounds of a board into the settings folder and the library.
    fn add_board(&mut self, board: &echo_ring::board::Board, with_hotkeys: bool) -> Result<echo_ring::board::ImportReport, echo_ring::Error> {
        let folder = echo_ring::config::slugify(&board.manifest.name);
        let dir = self.config_dir();
        let dest = dir.join("sounds").join(if echo_ring::board::is_safe_name(&folder) { folder } else { "board".to_string() });
        echo_ring::board::import(board, &mut self.cfg, &dest, with_hotkeys, |p| {
            let pb = PathBuf::from(p);
            if pb.is_absolute() { pb } else { dir.join(pb) }
        })
    }

    fn share_ui(&mut self, ctx: &egui::Context) {
        if self.share.is_none() {
            return;
        }
        if matches!(self.share, Some(Share::Link(_))) {
            return self.link_ui(ctx);
        }
        let accent = self.accent();
        let c = pal();
        let mut close = false;
        let mut import_click = false;
        let mut listen = None;
        let mut add_one = None;
        let mut report = false;
        if let Some(until) = self.listening.as_ref().and_then(|l| l.until) {
            match until.checked_duration_since(Instant::now()) {
                Some(left) => ctx.request_repaint_after(left),
                None => self.listening = None,
            }
        }
        let Some(mut share) = self.share.take() else { return };
        let room = ctx.content_rect().height();
        dialog("share-board").show(ctx, |ui| {
            ui.set_width(if matches!(share, Share::Done(..)) { 420.0 } else { 560.0 });
            // What is chosen on the left, the buttons on the right.
            let foot = |ui: &mut egui::Ui, text: &str, action: &str| {
                let (mut go, mut cancel) = (false, false);
                ui.add_space(12.0);
                let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
                ui.painter().hline(line.x_range(), line.center().y, egui::Stroke::new(1.0, c.line));
                ui.add_space(8.0);
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 38.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let main = |t: &str| egui::Button::new(RichText::new(t).font(semibold(14.5)).color(Color32::WHITE)).fill(accent).stroke(egui::Stroke::NONE).min_size(egui::vec2(110.0, 38.0));
                    go = ui.add(main(action)).clicked();
                    cancel = ui.add(egui::Button::new(RichText::new(tr("Cancel")).size(14.5)).min_size(egui::vec2(96.0, 38.0))).clicked();
                    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 38.0), egui::Sense::hover());
                    paint_text(ui.painter(), r, text, egui::FontId::proportional(14.0), c.soft);
                });
                (go, cancel)
            };
            match &mut share {
                Share::Import { public, private, from, board, with_hotkeys } => {
                    let m = &board.manifest;
                    ui.label(RichText::new(if m.name.trim().is_empty() { tr("Add sounds") } else { m.name.trim() }).font(semibold(20.0)).color(c.ink));
                    ui.add_space(8.0);
                    sharing::kind_strip(ui, if public.is_some() { sharing::Kind::Public } else if private.is_some() { sharing::Kind::Link } else { sharing::Kind::File }, from);

                    ui.add_space(8.0);
                    // Icons are only made for the lines in view.
                    let height = (room - 330.0).clamp(80.0, 260.0);
                    egui::Frame::new().fill(c.card).corner_radius(10).inner_margin(10).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical().max_height(height).auto_shrink([false, true]).show_rows(ui, 34.0, m.sounds.len(), |ui, rows| {
                            for i in rows {
                                let s = &m.sounds[i];
                                let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::hover());
                                self.shared_picture(ui, s.icon.as_deref(), egui::Rect::from_center_size(egui::pos2(r.left() + 16.0, r.center().y), egui::vec2(26.0, 26.0)));
                                paint_text(ui.painter(), egui::Rect::from_min_max(egui::pos2(r.left() + 40.0, r.top()), egui::pos2(r.right() - if public.is_some() { 204.0 } else { 14.0 }, r.bottom())), s.label(), egui::FontId::proportional(14.5), c.ink);
                                if public.is_some() {
                                    let on = self.listening.as_ref().is_some_and(|l| l.what == i.to_string());
                                    let b = egui::Rect::from_center_size(egui::pos2(r.right() - 146.0, r.center().y), egui::vec2(84.0, 28.0));
                                    let text = RichText::new(if on { tr("Stop") } else { tr("Listen") }).size(13.5);
                                    if ui.put(b, egui::Button::new(if on { text.color(Color32::WHITE) } else { text }).fill(if on { accent } else { c.bg })).clicked() {
                                        listen = Some(i);
                                    }
                                    let b = b.translate(egui::vec2(92.0, 0.0));
                                    if self.added_rows.contains(&i) {
                                        ui.painter().text(b.center(), egui::Align2::CENTER_CENTER, tr("Added"), semibold(13.5), c.ok);
                                    } else if ui.put(b, egui::Button::new(RichText::new(tr("Add")).size(13.5)).fill(c.bg)).clicked() {
                                        add_one = Some(i);
                                    }
                                }
                            }
                        });
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if public.is_some() {
                            ui.label(RichText::new(tr("You alone hear them when you listen here.")).size(13.5).color(c.soft));
                        } else {
                            pill_toggle(ui, with_hotkeys, tr("Use its keys too"), accent).on_hover_text(tr("Only the keys that you don't use already."));
                        }
                        if public.is_some() || private.is_some() {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                report = ui.add(egui::Button::new(RichText::new(tr("Report or claim copyright...")).size(13.5).color(c.danger)).frame(false)).on_hover_text(tr("Tell the owner of the service that something is wrong with these sounds, or that one is yours")).clicked();
                            });
                        }
                    });
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(tr("Sounds you already have are not added twice. The files are copied into your settings folder.")).size(13.5).color(c.soft)).wrap());
                    let text = [
                        sharing::sounds_text(m.sounds.len()),
                        match m.pages.len() {
                            0 => String::new(),
                            1 => tr("1 wheel page").to_string(),
                            p => tr("{} wheel pages").replace("{}", &p.to_string()),
                        },
                        sharing::mb_text(board.total_bytes()),
                    ]
                    .into_iter()
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
                    (import_click, close) = foot(ui, &text, tr("Add to this PC"));
                }
                Share::Link(_) => {}
                Share::Done(msg, ok, file) => {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 16.0;
                        let (r, _) = ui.allocate_exact_size(egui::vec2(46.0, 46.0), egui::Sense::hover());
                        let col = if *ok { c.ok } else { c.danger };
                        let v = |x: f32, y: f32| r.center() + egui::vec2(x, y);
                        let s = egui::Stroke::new(3.0, col);
                        ui.painter().circle_filled(r.center(), 23.0, col.gamma_multiply(0.16));
                        if *ok {
                            ui.painter().line(vec![v(-8.0, 0.5), v(-2.5, 6.5), v(8.5, -6.0)], s);
                        } else {
                            ui.painter().line_segment([v(0.0, -9.0), v(0.0, 2.5)], s);
                            ui.painter().circle_filled(v(0.0, 8.0), 2.0, col);
                        }
                        ui.add(egui::Label::new(RichText::new(msg.as_str()).size(14.5).color(c.ink)).wrap());
                    });
                    ui.add_space(16.0);
                    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 38.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        close = ui.add(egui::Button::new(RichText::new(tr("Close")).size(14.5)).min_size(egui::vec2(96.0, 38.0))).clicked();
                        if let Some(f) = file {
                            if ui.add(egui::Button::new(RichText::new(tr("Show in folder")).size(14.5)).min_size(egui::vec2(96.0, 38.0))).clicked() {
                                let _ = std::process::Command::new("explorer").arg(format!("/select,{}", f.display())).spawn();
                            }
                        }
                    });
                }
            }
        });
        if close || import_click || report {
            self.stop_listening();
        }
        if let (Some(i), Share::Import { board, .. }) = (listen, &share) {
            let s = &board.manifest.sounds[i];
            if let Some(f) = board.files.get(&s.path) {
                self.listen(ctx, &i.to_string(), s.path.rsplit('.').next().unwrap_or_default(), f, s.volume);
            }
        }
        if let (Some(i), Share::Import { board, .. }) = (add_one, &share) {
            let s = board.manifest.sounds[i].clone();
            let files = board.files.get(&s.path).map(|f| (s.path.clone(), f.clone())).into_iter().collect();
            let one = echo_ring::board::Board { manifest: echo_ring::board::Manifest { name: board.manifest.name.clone(), sounds: vec![s], ..Default::default() }, files };
            match self.add_board(&one, false) {
                Ok(_) => {
                    // It counts for this sound, and not for the collection.
                    if let Share::Import { public: Some(id), .. } = &share {
                        browse::count_download(format!("{id}/{i}"));
                    }
                    self.added_rows.push(i);
                }
                Err(e) => self.status = format!("{}: {e}", tr("Cannot add")),
            }
        }
        if report {
            if let Share::Import { public: Some(id), private, board, .. } | Share::Import { public: private @ None, private: Some(id), board, .. } = share {
                self.share = Some(Share::Link(links::Step::Report { id, private: private.is_none(), name: board.manifest.name, text: String::new() }));
            }
            return;
        }
        if !close {
            self.share = Some(share);
        }
        if import_click {
            if let Some(Share::Import { public, board, with_hotkeys, .. }) = self.share.take() {
                // Keys never come from strangers.
                let with_hotkeys = with_hotkeys && public.is_none();
                let res = self.add_board(&board, with_hotkeys);
                let ok = res.is_ok();
                if let (true, Some(id)) = (ok, &public) {
                    browse::count_download(id.clone());
                }
                let msg = match res {
                    Ok(r) if public.is_some() => tr("Added: {a} new sounds, {b} already here.").replace("{a}", &r.sounds_added.to_string()).replace("{b}", &r.sounds_already_there.to_string()),
                    Ok(r) => tr("Added to this PC: {a} new sounds, {b} already here, {p} wheel pages, {h} hotkeys.")
                        .replace("{a}", &r.sounds_added.to_string())
                        .replace("{b}", &r.sounds_already_there.to_string())
                        .replace("{p}", &r.pages_added.to_string())
                        .replace("{h}", &r.hotkeys_kept.to_string()),
                    Err(e) => format!("{}: {e}", tr("Cannot add")),
                };
                self.share = Some(Share::Done(msg, ok, None));
            }
        }
    }
}

/// A soft rounded box grouping related settings.
fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    // The frame adds its margin around the content: keep the whole card inside the panel.
    let inner = (ui.available_width() - 20.0).max(100.0);
    egui::Frame::new()
        .fill(pal().card)
        .corner_radius(10)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(inner);
            ui.set_max_width(inner);
            add(ui)
        })
        .inner
}

fn sort_label(sort: &str) -> &'static str {
    match sort {
        "newest" => tr("Last added"),
        "name" => tr("Name"),
        "tag" => tr("Tag"),
        "most" => tr("Most played"),
        "recent" => tr("Recently played"),
        "length" => tr("Length"),
        _ => tr("First added"),
    }
}

/// "Only in your headphones", 16 px wide.
/// The headphones button of the bottom bar, with its name where there is room.
fn bar_hear(ui: &mut egui::Ui, on: bool, name: Option<&str>) -> egui::Response {
    let g = ui.painter().layout_no_wrap(name.unwrap_or_default().to_string(), egui::FontId::proportional(14.0), Color32::WHITE);
    let (rect, r) = ui.allocate_exact_size(egui::vec2(if name.is_some() { g.size().x + 46.0 } else { 38.0 }, 32.0), egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, on, tr("Hear myself")));
    let p = ui.painter();
    p.rect_filled(rect, 8.0, if on { BAR_ACCENT } else { Color32::from_rgb(44, 48, 62) });
    if r.hovered() || r.has_focus() {
        p.rect_stroke(rect, 8.0, egui::Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Inside);
    }
    headphones(p, egui::pos2(rect.left() + 19.0, rect.center().y - 1.0), Color32::WHITE);
    p.galley(egui::pos2(rect.left() + 35.0, rect.center().y - g.size().y / 2.0), g, Color32::WHITE);
    r
}

/// One of several choices, as a box: a name, a line under it and a round mark.
fn choice_card(ui: &mut egui::Ui, width: f32, title: &str, sub: &str, on: bool, accent: Color32) -> egui::Response {
    let c = pal();
    let (rect, r) = ui.allocate_exact_size(egui::vec2(width, 56.0), egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, title));
    let p = ui.painter();
    p.rect_filled(rect, 10.0, if on { c.pick } else if r.hovered() { c.hover } else { c.card });
    let edge = if on || r.has_focus() { egui::Stroke::new(2.0, accent) } else { egui::Stroke::new(1.0, c.line) };
    p.rect_stroke(rect, 10.0, edge, egui::StrokeKind::Inside);
    let dot = egui::pos2(rect.left() + 22.0, rect.center().y);
    if on {
        p.circle_filled(dot, 8.0, accent);
        p.circle_filled(dot, 3.2, Color32::WHITE);
    } else {
        p.circle_stroke(dot, 7.5, egui::Stroke::new(1.5, c.soft));
    }
    let line = |top: f32, h: f32| egui::Rect::from_min_max(egui::pos2(rect.left() + 42.0, rect.top() + top), egui::pos2(rect.right() - 10.0, rect.top() + top + h));
    paint_text(p, line(9.0, 20.0), title, semibold(14.5), c.ink);
    paint_text(p, line(29.0, 18.0), sub, egui::FontId::proportional(13.0), c.soft);
    r
}

/// A block to tick, with a number after its name. `ink` and `back`: its colours when ticked.
fn check_chip(ui: &mut egui::Ui, on: &mut bool, text: &str, count: usize, ink: Color32, back: Color32) {
    let c = pal();
    let name = ui.painter().layout_no_wrap(ellipsize(text, 28), semibold(13.5), Color32::PLACEHOLDER);
    let num = ui.painter().layout_no_wrap(count.to_string(), egui::FontId::proportional(13.0), Color32::PLACEHOLDER);
    let (rect, r) = ui.allocate_exact_size(egui::vec2(name.size().x + num.size().x + 50.0, 34.0), egui::Sense::click());
    if r.clicked() {
        *on = !*on;
    }
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, text));
    let p = ui.painter();
    let ink = if *on { ink } else { c.soft };
    p.rect_filled(rect, 8.0, if *on { back } else if r.hovered() { c.hover } else { c.card });
    p.rect_stroke(rect, 8.0, egui::Stroke::new(if r.has_focus() { 2.0 } else { 1.0 }, if r.has_focus() { ink } else if *on || r.hovered() { ink.gamma_multiply(0.45) } else { c.line }), egui::StrokeKind::Inside);
    let m = egui::pos2(rect.left() + 18.0, rect.center().y);
    if *on {
        p.line(vec![m + egui::vec2(-5.0, 0.0), m + egui::vec2(-1.5, 3.8), m + egui::vec2(5.0, -4.0)], egui::Stroke::new(2.0, ink));
    } else {
        p.rect_stroke(egui::Rect::from_center_size(m, egui::vec2(11.0, 11.0)), 3.0, egui::Stroke::new(1.3, ink), egui::StrokeKind::Inside);
    }
    let x = rect.left() + 30.0;
    let after = x + name.size().x + 8.0;
    p.galley(egui::pos2(x, rect.center().y - name.size().y / 2.0), name, ink);
    p.galley(egui::pos2(after, rect.center().y - num.size().y / 2.0), num, c.soft);
}

/// A window on top of everything: room around its content, and the page behind it dimmed.
fn dialog(id: &str) -> egui::Modal {
    let c = pal();
    let shadow = egui::epaint::Shadow { offset: [0, 10], blur: 36, spread: 0, color: Color32::from_black_alpha(110) };
    egui::Modal::new(egui::Id::unique(id)).frame(egui::Frame::new().fill(c.bg).stroke(egui::Stroke::new(1.0, c.edge)).corner_radius(16).shadow(shadow).inner_margin(22))
}

/// Ask before something big. Some(true): go on. Some(false): Cancel, Esc or a click next to it.
fn confirm(ctx: &egui::Context, id: &str, title: &str, text: &str, action: &str, danger: bool) -> Option<bool> {
    let c = pal();
    let mut answer = None;
    let r = dialog(id).show(ctx, |ui| {
        ui.set_width(400.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            if danger {
                let (r, _) = ui.allocate_exact_size(egui::vec2(46.0, 46.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 23.0, c.danger.gamma_multiply(0.16));
                trash(ui.painter(), r.center(), c.danger);
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add(egui::Label::new(RichText::new(title).font(semibold(18.0)).color(c.ink)).wrap());
                ui.add(egui::Label::new(RichText::new(text).size(14.5).color(c.soft)).wrap());
            });
        });
        ui.add_space(20.0);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 38.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let fill = if danger { Color32::from_rgb(198, 48, 48) } else { c.accent };
            let yes = egui::Button::new(RichText::new(action).font(semibold(14.5)).color(Color32::WHITE)).fill(fill).stroke(egui::Stroke::NONE).min_size(egui::vec2(104.0, 38.0));
            if ui.add(yes).clicked() {
                answer = Some(true);
            }
            if ui.add(egui::Button::new(RichText::new(tr("Cancel")).size(14.5)).min_size(egui::vec2(104.0, 38.0))).clicked() {
                answer = Some(false);
            }
        });
    });
    if answer.is_none() && r.should_close() {
        answer = Some(false);
    }
    answer
}

fn trash(p: &egui::Painter, at: egui::Pos2, col: Color32) {
    let s = egui::Stroke::new(1.5, col);
    let v = |x: f32, y: f32| at + egui::vec2(x, y);
    p.line_segment([v(-7.0, -4.5), v(7.0, -4.5)], s);
    p.add(egui::Shape::line(vec![v(-2.5, -4.5), v(-2.5, -7.0), v(2.5, -7.0), v(2.5, -4.5)], s));
    p.add(egui::Shape::line(vec![v(-5.5, -4.5), v(-4.7, 7.0), v(4.7, 7.0), v(5.5, -4.5)], s));
    for x in [-1.8, 1.8] {
        p.line_segment([v(x, -1.5), v(x, 4.0)], s);
    }
}

fn headphones(p: &egui::Painter, at: egui::Pos2, col: Color32) {
    let band = (0..=16).map(|i| at + egui::vec2(0.0, 1.0) + 7.0 * egui::Vec2::angled(std::f32::consts::PI * (1.0 + i as f32 / 16.0))).collect();
    p.add(egui::Shape::line(band, egui::Stroke::new(1.6, col)));
    for x in [-6.0, 6.0] {
        p.rect_filled(egui::Rect::from_center_size(at + egui::vec2(x, 4.0), egui::vec2(4.0, 7.0)), 1.5, col);
    }
}

/// Width of the names on the Shortcuts page.
const KEY_LABELS: f32 = 200.0;

fn key_label(ui: &mut egui::Ui, text: &str) {
    ui.scope(|ui| {
        ui.set_min_width(KEY_LABELS);
        ui.label(tr(text));
    });
}

/// A group of the Shortcuts page: its heading and an explanation, then the keys.
fn key_box(ui: &mut egui::Ui, title: &str, note: &str, add: impl FnOnce(&mut egui::Ui)) {
    let c = pal();
    let width = ui.available_width().min(680.0);
    egui::Frame::new().fill(c.card).stroke(egui::Stroke::new(1.0, c.line)).corner_radius(12).inner_margin(egui::Margin { left: 16, right: 16, top: 12, bottom: 14 }).show(ui, |ui| {
        ui.set_width(width - 34.0);
        ui.label(RichText::new(tr(title)).font(semibold(17.0)).color(c.link));
        if !note.is_empty() {
            ui.label(RichText::new(tr(note)).small().weak());
        }
        ui.add_space(8.0);
        add(ui);
    });
    ui.add_space(12.0);
}

/// Echo Ring presses the key for the player: some games do not accept that.
const PTT_NOTE: &str = "Echo Ring presses the key for you. Some games ignore that, for example Valorant: there, hold the key yourself while the sound plays.";

/// A sound that was just removed, and all it takes to bring it back.
struct Removed {
    sound: SoundEntry,
    at: usize,
    /// (page, slot) on the wheel.
    slots: Vec<(usize, usize)>,
    when: Instant,
}

/// The effects of a sound: five tall sliders next to each other, like a mixer.
fn effects_ui(ui: &mut egui::Ui, fx: &mut SoundFx, width: f32) {
    const GAP: f32 = 6.0;
    let c = pal();
    let cell = egui::vec2((width - 4.0 * GAP) / 5.0, 196.0);
    let (all, _) = ui.allocate_exact_size(egui::vec2(width, cell.y), egui::Sense::hover());
    let mut at = 0.0;
    let mut one = |name: &str, value: String, v: &mut f32, range: std::ops::RangeInclusive<f32>, step: f64| {
        let r = egui::Rect::from_min_size(all.min + egui::vec2(at, 0.0), cell);
        at += cell.x + GAP;
        ui.painter().rect_filled(r, 10.0, c.side);
        ui.painter().text(egui::pos2(r.center().x, r.top() + 18.0), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(if cell.x < 88.0 { 12.0 } else { 13.5 }), c.ink);
        ui.painter().text(egui::pos2(r.center().x, r.bottom() - 18.0), egui::Align2::CENTER_CENTER, value, semibold(14.5), c.ink);
        let slot = egui::Rect::from_center_size(r.center(), egui::vec2(22.0, 124.0));
        let mut col = ui.new_child(egui::UiBuilder::new().id_salt(name).max_rect(slot).layout(egui::Layout::top_down(egui::Align::Center)));
        col.spacing_mut().slider_width = 124.0;
        let s = col.add(egui::Slider::new(v, range).step_by(step).vertical().show_value(false));
        s.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, name));
        s.changed()
    };
    let mut pct = fx.speed * 100.0;
    if one(tr("Speed"), format!("{pct:.0} %"), &mut pct, 50.0..=200.0, 5.0) {
        fx.speed = pct / 100.0;
    }
    one(tr("Pitch"), if fx.pitch == 0.0 { "0".into() } else { format!("{:+.0}", fx.pitch) }, &mut fx.pitch, -12.0..=12.0, 1.0);
    one(tr("Bass"), format!("+{:.0} dB", fx.bass), &mut fx.bass, 0.0..=15.0, 1.0);
    let mut pct = fx.fried * 100.0;
    if one(tr("Fried"), format!("{pct:.0} %"), &mut pct, 0.0..=100.0, 5.0) {
        fx.fried = pct / 100.0;
    }
    let mut pct = fx.reverb * 100.0;
    if one(tr("Reverb"), format!("{pct:.0} %"), &mut pct, 0.0..=100.0, 5.0) {
        fx.reverb = pct / 100.0;
    }
    ui.label(RichText::new(tr("Fried is distortion, like in loud memes. More bass makes it break up more.")).small().weak());
    ui.horizontal(|ui| {
        ui.checkbox(&mut fx.reverse, tr("Play backwards"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add_enabled(!fx.is_none(), egui::Button::new(tr("Reset"))).on_hover_text(tr("No effects. The file itself is never changed.")).clicked() {
                *fx = SoundFx::default();
            }
        });
    });
}

fn dark() -> bool {
    DARK.load(std::sync::atomic::Ordering::Relaxed)
}

/// Height of a tag.
const TAG_H: f32 = 26.0;

thread_local! {
    /// Colour number of each tag (lower case).
    static TAG_COLORS: std::cell::RefCell<HashMap<String, usize>> = Default::default();
}

/// Give every new tag a colour: the one of its name, or the next one that no other tag has. A tag keeps
/// its colour while the window is open.
fn pick_tag_colors<'a>(tags: impl Iterator<Item = &'a String>) {
    TAG_COLORS.with_borrow_mut(|map| {
        for t in tags {
            let t = t.to_lowercase();
            if map.contains_key(&t) {
                continue;
            }
            let first = tag_color_of_name(&t);
            let free = (0..TAG_COLOR_COUNT).map(|i| (first + i) % TAG_COLOR_COUNT).find(|n| !map.values().any(|v| v == n));
            map.insert(t, free.unwrap_or(first));
        }
    });
}

const TAG_COLOR_COUNT: usize = 12;

fn tag_color_of_name(lower: &str) -> usize {
    let h = lower.bytes().fold(0x811C_9DC5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    (h ^ (h >> 15)) as usize % TAG_COLOR_COUNT
}

/// Text and background of a tag, the same everywhere in the window.
fn tag_colors(tag: &str, dark: bool) -> (Color32, Color32) {
    const fn rgb(v: u32) -> Color32 {
        Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }
    // Light text, light back, dark text, dark back.
    const COLORS: [[Color32; 4]; TAG_COLOR_COUNT] = [
        [rgb(0x1B5FB0), rgb(0xD3E8FF), rgb(0x8CC2FF), rgb(0x1F3A5C)],
        [rgb(0x8F3388), rgb(0xFADCF6), rgb(0xEFA3E6), rgb(0x4E2A4B)],
        [rgb(0xA83A17), rgb(0xFFDDD2), rgb(0xFFA98C), rgb(0x562E22)],
        [rgb(0x0B6B73), rgb(0xC9F2F4), rgb(0x74D3DA), rgb(0x15434A)],
        [rgb(0x23702B), rgb(0xD5F1D3), rgb(0x8FD48F), rgb(0x24452A)],
        [rgb(0x6141B5), rgb(0xE8E0FF), rgb(0xC3AEFF), rgb(0x3B3061)],
        [rgb(0x7D5600), rgb(0xFBE8B8), rgb(0xE9C467), rgb(0x4A3A15)],
        [rgb(0xA62D55), rgb(0xFFDBE5), rgb(0xFF9DBA), rgb(0x55283A)],
        [rgb(0x4B5568), rgb(0xDDE1E9), rgb(0xC3CAD8), rgb(0x3F4657)],
        [rgb(0x556B00), rgb(0xE8F2B4), rgb(0xC9DC62), rgb(0x3B4714)],
        [rgb(0x7A4A2B), rgb(0xEEDCCB), rgb(0xDDB08D), rgb(0x4A3425)],
        [rgb(0x2C3A9E), rgb(0xDCE0FF), rgb(0xAEB9FF), rgb(0x2C3568)],
    ];
    let t = tag.to_lowercase();
    let c = COLORS[TAG_COLORS.with_borrow(|m| m.get(&t).copied()).unwrap_or_else(|| tag_color_of_name(&t))];
    if dark { (c[2], c[3]) } else { (c[0], c[1]) }
}

fn tag_size(p: &egui::Painter, tag: &str, font: f32) -> egui::Vec2 {
    egui::vec2(p.layout_no_wrap(tag.to_string(), semibold(font), Color32::WHITE).size().x.min(160.0) + 20.0, TAG_H)
}

/// A flat, nearly square block. `right` = room kept free at the right end.
fn paint_tag(p: &egui::Painter, rect: egui::Rect, tag: &str, font: f32, text: Color32, back: Color32, right: f32) {
    p.rect_filled(rect, 5.0, back);
    paint_text(p, egui::Rect::from_min_max(egui::pos2(rect.left() + 10.0, rect.top()), egui::pos2(rect.right() - right + 1.0, rect.bottom())), tag, semibold(font), text);
}

/// A tag to click, in the colours of the page.
fn tag_button(ui: &mut egui::Ui, tag: &str) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(tag_size(ui.painter(), tag, 13.5), egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tag));
    let (text, back) = tag_colors(tag, dark());
    paint_tag(ui.painter(), rect, tag, 13.5, text, back, 10.0);
    if r.hovered() || r.has_focus() {
        ui.painter().rect_stroke(rect, 5.0, egui::Stroke::new(1.5, text), egui::StrokeKind::Inside);
    }
    r
}

/// The volume Windows has for the microphone, read again every two seconds.
struct MicVolume {
    read: Instant,
    /// Name of the microphone this is about.
    name: String,
    /// Its Windows id, volume (0..1) and whether it is muted.
    now: Option<(String, f32, bool)>,
}

impl MicVolume {
    fn of(name: String) -> Self {
        use echo_ring::winaudio as w;
        let now = w::endpoints(false).into_iter().find(|e| e.name == name).and_then(|e| Some((w::volume(&e.id)?, w::muted(&e.id).unwrap_or(false), e.id))).map(|(v, m, id)| (id, v, m));
        Self { read: Instant::now(), name, now }
    }
}

/// "Volume in Windows  70 %  [Set to 100 %]". Changes it only on a click; returns what went wrong.
fn mic_volume_row(ui: &mut egui::Ui, mic: Option<String>, seen: &mut Option<MicVolume>) -> Option<String> {
    let mic = mic?;
    if seen.as_ref().is_none_or(|s| s.name != mic || s.read.elapsed() > Duration::from_secs(2)) {
        *seen = Some(MicVolume::of(mic.clone()));
    }
    let (id, volume, muted) = seen.as_ref()?.now.clone()?;
    let c = pal();
    let mut error = None;
    ui.label(tr("Volume in Windows"));
    ui.horizontal(|ui| {
        let pct = format!("{:.0} %", volume * 100.0);
        if !muted && volume > 0.995 {
            ui.label(RichText::new(format!("\u{2714}  {pct}")).color(c.ok));
        } else {
            ui.label(RichText::new(if muted { tr("Muted in Windows").to_string() } else { pct }).font(semibold(14.5)).color(c.warn));
            let b = egui::Button::new(RichText::new(tr("Set to 100 %")).color(Color32::WHITE)).fill(c.accent).stroke(egui::Stroke::NONE);
            if ui.add(b).on_hover_text(tr("Turns this microphone up in the Windows sound settings, for every app. A quiet microphone then sends a stronger signal.")).clicked() {
                error = echo_ring::winaudio::set_volume(&id, 1.0).err().map(|e| e.to_string());
                *seen = None;
            }
        }
    });
    ui.end_row();
    error
}

/// What Windows says about Discord's sound, read again every two seconds while the check is open.
struct DiscordCheck {
    read: Instant,
    /// Devices Discord listens to and plays into (true = right now).
    mics: Vec<(echo_ring::winaudio::Endpoint, bool)>,
    outs: Vec<(echo_ring::winaudio::Endpoint, bool)>,
    /// Cable devices that are muted or not at full volume in Windows.
    quiet: Vec<echo_ring::winaudio::Endpoint>,
    cable: bool,
    lowers: bool,
}

impl DiscordCheck {
    fn now() -> Self {
        use echo_ring::winaudio as w;
        let apps = w::apps();
        let of = |listens: bool| {
            let mut v: Vec<(w::Endpoint, bool)> = apps.iter().filter(|a| a.listens == listens && a.app.starts_with("discord")).map(|a| (a.device.clone(), a.active)).collect();
            // Devices in use count; the others are only what Discord used before.
            if v.iter().any(|d| d.1) {
                v.retain(|d| d.1);
            }
            v.dedup();
            v
        };
        let cables: Vec<w::Endpoint> = [true, false].into_iter().flat_map(w::endpoints).filter(w::is_cable).collect();
        Self {
            read: Instant::now(),
            mics: of(true),
            outs: of(false),
            quiet: cables.iter().filter(|c| w::muted(&c.id) == Some(true) || w::volume(&c.id).is_some_and(|v| v < 0.95)).cloned().collect(),
            cable: !cables.is_empty(),
            lowers: w::lowers_sounds_in_calls(),
        }
    }
}

/// One line of the check: a green tick, a red cross, or a grey dot when it cannot be known.
fn check_line(ui: &mut egui::Ui, ok: Option<bool>, title: &str, detail: &str) {
    let c = pal();
    ui.horizontal_top(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
        let (p, m) = (ui.painter(), r.center());
        let col = match ok {
            Some(true) => c.ok,
            Some(false) => c.danger,
            None => c.soft,
        };
        let s = egui::Stroke::new(2.2, col);
        match ok {
            Some(true) => {
                p.line_segment([m + egui::vec2(-5.0, 0.0), m + egui::vec2(-1.5, 4.0)], s);
                p.line_segment([m + egui::vec2(-1.5, 4.0), m + egui::vec2(5.5, -4.5)], s);
            }
            Some(false) => {
                p.line_segment([m + egui::vec2(-4.0, -4.0), m + egui::vec2(4.0, 4.0)], s);
                p.line_segment([m + egui::vec2(-4.0, 4.0), m + egui::vec2(4.0, -4.0)], s);
            }
            None => {
                p.circle_filled(m, 3.0, col);
            }
        }
        ui.vertical(|ui| {
            ui.label(RichText::new(title).font(semibold(14.5)));
            if !detail.is_empty() {
                ui.label(RichText::new(detail).size(13.0).weak());
            }
        });
    });
    ui.add_space(6.0);
}

impl SettingsApp {
    /// "Check Discord": what Echo Ring can see by itself, then what only Discord shows.
    fn discord_ui(&mut self, ctx: &egui::Context) {
        use echo_ring::winaudio::is_cable;
        let Some(d) = &mut self.discord else { return };
        if d.read.elapsed() > Duration::from_secs(2) {
            *d = DiscordCheck::now();
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        let mut close = false;
        let mut full = false;
        let r = dialog("discord-check").show(ctx, |ui| {
            ui.set_width(560.0);
            // As high as the window allows: without the minimum it stays at the height it opened with.
            let height = ui.ctx().content_rect().height() - 84.0;
            egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height).show(ui, |ui| {
            ui.heading(tr("Check Discord"));
            ui.label(RichText::new(tr("Join a voice channel, or start the mic test in Discord's Voice & Video settings. This list follows along.")).weak());
            ui.add_space(10.0);
            let names = |v: &[(echo_ring::winaudio::Endpoint, bool)]| v.iter().map(|d| d.0.name.clone()).collect::<Vec<_>>().join(", ");
            if !d.cable {
                check_line(ui, Some(false), tr("The virtual cable is not installed"), tr("Settings, General, Run the setup again installs it."));
            }
            let live = d.mics.iter().any(|m| m.1);
            if !live {
                check_line(ui, None, tr("Discord is not listening to a microphone right now"), tr("Join a voice channel to see which one it uses. It must be CABLE Output."));
            } else if d.mics.iter().all(|m| is_cable(&m.0)) {
                check_line(ui, Some(true), tr("Discord listens to Echo Ring"), &names(&d.mics));
            } else {
                check_line(ui, Some(false), &tr("Discord listens to {}").replace("{}", &names(&d.mics)), tr("In Discord: User Settings, Voice & Video, Input Device: choose CABLE Output."));
            }
            if d.outs.iter().any(|o| is_cable(&o.0)) {
                check_line(ui, Some(false), tr("Discord plays your friends into the virtual cable"), tr("They hear themselves. In Discord: Voice & Video, Output Device: choose your headphones."));
            } else if !d.outs.is_empty() {
                check_line(ui, Some(true), tr("Discord does not play into the virtual cable"), &tr("You hear your friends on {}").replace("{}", &names(&d.outs)));
            }
            if d.cable {
                if d.quiet.is_empty() {
                    check_line(ui, Some(true), tr("The virtual cable is at full volume"), "");
                } else {
                    check_line(ui, Some(false), tr("The virtual cable is turned down or muted in Windows"), tr("Your friends hear you too quietly, or not at all."));
                    ui.horizontal(|ui| {
                        ui.add_space(30.0);
                        full = ui.button(tr("Set it to 100 %")).clicked();
                    });
                    ui.add_space(6.0);
                }
            }
            if d.lowers {
                check_line(ui, None, tr("Windows may turn your sounds down during a call"), tr("In the Windows sound settings, tab Communications, choose Do nothing."));
                ui.horizontal(|ui| {
                    ui.add_space(30.0);
                    if ui.button(tr("Open the Windows sound settings")).clicked() {
                        let _ = std::process::Command::new("control").arg("mmsys.cpl,,3").spawn();
                    }
                });
                ui.add_space(6.0);
            }
            ui.separator();
            ui.add_space(4.0);
            ui.label(RichText::new(tr("Look at these yourself")).strong());
            ui.label(RichText::new(tr("Echo Ring cannot see them. In Discord: User Settings, Voice & Video.")).small().weak());
            ui.add_space(6.0);
            discord_pic::discord_picture(ui);
            ui.add_space(10.0);
            check_line(ui, None, tr("Studio is the simplest"), tr("Discord then sends your voice and sounds as they are. If your room is noisy, turn on the noise reduction in Echo Ring: it only touches your voice."));
            check_line(ui, None, tr("Or Custom, with these off"), tr("Noise suppression and echo cancellation can cut your sounds. Automatic gain control, if you see it, turns your voice down after a loud sound."));
            check_line(ui, None, tr("With Custom, is the start of quiet sounds cut?"), tr("Turn off the automatic sensitivity and set it low."));
            ui.add_space(4.0);
            if ui.button(tr("Close")).clicked() {
                close = true;
            }
            });
        });
        if full {
            for c in &d.quiet {
                if let Err(e) = echo_ring::winaudio::set_volume(&c.id, 1.0) {
                    self.status = e.to_string();
                }
            }
            *d = DiscordCheck::now();
        }
        if close || r.should_close() {
            self.discord = None;
        }
    }
}

/// A selectable rounded button (one of a group).
fn chip(ui: &mut egui::Ui, text: &str, selected: bool, accent: Color32, width: f32) -> egui::Response {
    let b = egui::Button::new(RichText::new(text).size(12.5).color(if selected { Color32::WHITE } else { pal().ink }))
        .fill(if selected { accent } else { pal().ctl })
        .stroke(egui::Stroke::NONE)
        .corner_radius(8)
        .min_size(egui::vec2(width, 30.0));
    ui.add(b)
}

impl SettingsApp {
    /// Ask the tray app to play a sound for everyone (like its hotkey).
    fn play_live(&mut self, id: &str) {
        if echo_ring::ipc::play(id) {
            self.playing = Some((id.to_string(), Instant::now()));
            self.status = tr("Playing {} for everyone").replace("{}", self.cfg.sound(id).map(|s| s.label()).unwrap_or(id));
        } else {
            self.status = tr("Echo Ring is not running in the tray, so it cannot play for everyone.").to_string();
        }
    }
}

// ---- Look and small widgets ----------------------------------------------------

static DARK: AtomicBool = AtomicBool::new(true);

/// Most sounds listed under "Recently played" and "Most played".
const PLAYED_MAX: usize = 40;
/// Switches and sliders on the dark bottom bar.
const BAR_ACCENT: Color32 = Color32::from_rgb(77, 102, 255);

/// The window's colours, in its light or dark look.
struct Pal {
    bg: Color32,
    side: Color32,
    card: Color32,
    /// Text fields and meters.
    deep: Color32,
    ctl: Color32,
    hover: Color32,
    /// Selected line.
    pick: Color32,
    line: Color32,
    edge: Color32,
    ink: Color32,
    soft: Color32,
    /// Filled buttons (white text on it).
    accent: Color32,
    /// The accent as text or thin shapes.
    link: Color32,
    bar: Color32,
    danger: Color32,
    warn: Color32,
    ok: Color32,
    star: Color32,
}

static LIGHT_PAL: Pal = Pal {
    bg: Color32::from_rgb(255, 255, 255),
    side: Color32::from_rgb(241, 242, 245),
    card: Color32::from_rgb(246, 247, 249),
    deep: Color32::from_rgb(241, 242, 245),
    ctl: Color32::from_rgb(232, 234, 239),
    hover: Color32::from_rgb(232, 234, 239),
    pick: Color32::from_rgb(224, 230, 255),
    line: Color32::from_rgb(227, 229, 234),
    edge: Color32::from_rgb(190, 194, 204),
    ink: Color32::from_rgb(18, 20, 28),
    soft: Color32::from_rgb(92, 97, 112),
    accent: Color32::from_rgb(31, 61, 245),
    link: Color32::from_rgb(31, 61, 245),
    bar: Color32::from_rgb(18, 20, 28),
    danger: Color32::from_rgb(179, 38, 30),
    warn: Color32::from_rgb(148, 88, 0),
    ok: Color32::from_rgb(22, 122, 62),
    star: Color32::from_rgb(214, 146, 0),
};

static DARK_PAL: Pal = Pal {
    bg: Color32::from_rgb(22, 24, 31),
    side: Color32::from_rgb(30, 33, 42),
    card: Color32::from_rgb(30, 33, 42),
    deep: Color32::from_rgb(14, 16, 21),
    ctl: Color32::from_rgb(44, 48, 60),
    hover: Color32::from_rgb(38, 42, 53),
    pick: Color32::from_rgb(43, 49, 80),
    line: Color32::from_rgb(44, 48, 60),
    edge: Color32::from_rgb(78, 84, 102),
    ink: Color32::from_rgb(242, 243, 247),
    soft: Color32::from_rgb(169, 174, 189),
    accent: Color32::from_rgb(70, 94, 245),
    link: Color32::from_rgb(143, 160, 255),
    bar: Color32::from_rgb(11, 12, 17),
    danger: Color32::from_rgb(255, 154, 138),
    warn: Color32::from_rgb(240, 180, 80),
    ok: Color32::from_rgb(110, 210, 140),
    star: Color32::from_rgb(250, 200, 60),
};

fn pal() -> &'static Pal {
    if dark() { &DARK_PAL } else { &LIGHT_PAL }
}

fn semibold(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("semibold".into()))
}

/// One line of text, centred vertically in `rect` and cut with "…" when it is too long.
/// What a line of the sidebar is.
#[derive(Clone, Copy)]
enum NavKind {
    List(usize),
    Tag(usize),
    Page(Tab),
    /// Something online, with its number.
    Online(sharing::Kind, Option<usize>),
}

/// The icon of a page in the sidebar, about 18 px wide.
fn nav_icon(p: &egui::Painter, tab: Tab, at: egui::Pos2, col: Color32) {
    let s = egui::Stroke::new(1.6, col);
    let v = |x: f32, y: f32| at + egui::vec2(x, y);
    match tab {
        Tab::Wheel => {
            p.circle_stroke(at, 8.0, s);
            p.circle_stroke(at, 2.6, s);
            for i in 0..6 {
                let d = egui::Vec2::angled(std::f32::consts::TAU * i as f32 / 6.0);
                p.line_segment([at + d * 2.6, at + d * 8.0], s);
            }
        }
        Tab::QuickSearch => {
            p.circle_stroke(v(-1.5, -1.5), 5.8, s);
            p.line_segment([v(2.8, 2.8), v(7.5, 7.5)], egui::Stroke::new(2.2, col));
        }
        Tab::Shortcuts => {
            // A keyboard
            p.rect_stroke(egui::Rect::from_center_size(at, egui::vec2(18.0, 12.0)), 3.0, s, egui::StrokeKind::Inside);
            for x in [-5.0, -1.7, 1.7, 5.0] {
                p.circle_filled(v(x, -2.0), 1.1, col);
            }
            p.line_segment([v(-4.0, 2.4), v(4.0, 2.4)], s);
        }
        Tab::Browse => {
            // A globe
            p.circle_stroke(at, 8.0, s);
            p.add(egui::epaint::EllipseShape::stroke(at, egui::vec2(3.6, 8.0), s));
            p.line_segment([v(-8.0, 0.0), v(8.0, 0.0)], s);
        }
        _ => {
            for (y, x) in [(-5.5, 3.0), (0.0, -3.5), (5.5, 1.0)] {
                p.line_segment([v(-8.0, y), v(8.0, y)], s);
                p.circle_filled(v(x, y), 2.8, col);
            }
        }
    }
}

fn paint_text(p: &egui::Painter, rect: egui::Rect, text: &str, font: egui::FontId, col: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, col);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width().max(1.0));
    let g = p.layout_job(job);
    p.galley(egui::pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, col);
}

/// A label on the left and its control on the right.
fn side_line(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add);
    });
}

/// A switch and its name on the bottom bar.
fn bar_switch(ui: &mut egui::Ui, on: bool, label: &str) -> egui::Response {
    let g = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::proportional(14.5), Color32::WHITE);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(46.0 + g.size().x, 42.0), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, on, label));
    let t = ui.ctx().animate_bool(resp.id, on);
    let p = ui.painter();
    let track = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - 10.0), egui::vec2(36.0, 20.0));
    p.rect_filled(track, 10.0, lerp_color(Color32::from_rgb(90, 96, 114), BAR_ACCENT, t));
    if resp.hovered() || resp.has_focus() {
        p.rect_stroke(track, 10.0, egui::Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Outside);
    }
    p.circle_filled(egui::pos2(track.left() + 10.0 + 16.0 * t, track.center().y), 7.0, Color32::WHITE);
    p.galley(egui::pos2(rect.left() + 46.0, rect.center().y - g.size().y / 2.0), g, Color32::WHITE);
    resp
}

/// What a click on a line of the sounds list does.
enum RowAct {
    Live,
    Stop,
    Preview,
    Edit,
    Star,
    Remove,
}

/// A sound's shape (0..1 per bar) and its length after trimming.
struct Wave {
    bars: Vec<f32>,
    ms: f32,
}

impl Wave {
    fn of(s: &Sound) -> Self {
        const BARS: usize = 56;
        let frames = s.frames().max(1);
        let mut bars: Vec<f32> = (0..BARS)
            .map(|b| {
                let (from, to) = (b * frames / BARS, ((b + 1) * frames / BARS).min(s.frames()));
                s.samples.get(from * 2..to * 2).unwrap_or(&[]).iter().fold(0.0f32, |m, v| m.max(v.abs()))
            })
            .collect();
        let top = bars.iter().fold(0.0f32, |m, v| m.max(*v));
        if top > 0.0 {
            bars.iter_mut().for_each(|b| *b /= top);
        }
        Self { bars, ms: s.duration_secs() * 1000.0 }
    }
}

impl SoundFilter {
    fn title(&self) -> String {
        match self {
            SoundFilter::All => tr("All sounds").to_string(),
            SoundFilter::Favorites => tr("Favourites").to_string(),
            SoundFilter::Recent => tr("Recently played").to_string(),
            SoundFilter::MostPlayed => tr("Most played").to_string(),
            SoundFilter::Replays => tr("Replays").to_string(),
            SoundFilter::Tag(t) => t.clone(),
            SoundFilter::Online(sharing::Kind::Public) => tr("My public sounds").to_string(),
            SoundFilter::Online(_) => tr("My private links").to_string(),
        }
    }
}
