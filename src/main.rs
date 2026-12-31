//! Echo Ring tray app: global hotkeys play sounds into the virtual mic,
//! settings are read from `%APPDATA%\Echo Ring\config.toml` and reloaded
//! automatically when the file changes.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use crossbeam_channel::{Receiver, Sender, select};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MSG, MessageBoxW, PM_REMOVE, PeekMessageW,
    SW_SHOWNORMAL, TranslateMessage, WM_QUIT,
};
use windows::core::{HSTRING, w};

use echo_ring::autostart;
use echo_ring::i18n::tr;
use echo_ring::config::{Config, LAST_REPLAY_SLOT, RANDOM_SLOT_PREFIX, REPLAY_ICON, SAVE_LONG_REPLAY_SLOT, SAVE_REPLAY_SLOT, STOP_ALL_SLOT, STOP_ICON, SoundEntry, parse_color};
use echo_ring::replay::{Recorder, ReplaySettings};
use echo_ring::voicefx::LiveVoice;
use echo_ring::toast::Toast;
use echo_ring::engine::{Engine, EngineSettings};
use echo_ring::hotkey::Hotkey;
use echo_ring::input::{InputEvent, InputHooks};
use echo_ring::library::{Library, tag_for};
use echo_ring::mixer::{PlayMode, PlayParams};
use echo_ring::overlay::{Overlay, PageView, SlotView, Style};
use echo_ring::quicksearch::{self, EmptyShows};
use echo_ring::search_overlay::{SearchOverlay, SearchStyle, SearchView};
use echo_ring::mixer::Route;
use echo_ring::ptt::PushToTalk;
use echo_ring::wheel::{WHEEL, slot_for_n};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use echo_ring::sound::Sound;
use echo_ring::{SAMPLE_RATE, log};

#[derive(Debug, Clone, PartialEq)]
enum Action {
    Play(String),
    StopAll,
    ToggleMute,
    /// Hold to show the wheel (optionally straight on a given page).
    Wheel(Option<usize>),
    /// Save the last seconds of PC audio as an MP3 (true: the longer one).
    Replay(bool),
    /// Turn a live voice on, or back to normal.
    Voice(LiveVoice),
    /// Play a random sound with this tag.
    Random(String),
    /// Open Quick Search.
    Search,
}

/// Quick Search while it is open.
struct QuickSearch {
    query: String,
    items: Vec<echo_ring::quicksearch::Item>,
    selected: usize,
    scroll: usize,
    last_input: Instant,
}

struct EmptyWheel {
    binding: usize,
    since: Instant,
    released: bool,
}

impl EmptyWheel {
    /// A tap must leave time to read. The upper limit is for a release that never arrives (the
    /// bindings changed meanwhile).
    fn is_over(&self, shown: Duration) -> bool {
        shown >= Duration::from_secs(if self.released { 3 } else { 10 })
    }
}

#[cfg(test)]
mod empty_wheel_tests {
    use super::{Duration, EmptyWheel, Instant};

    #[test]
    fn a_tap_leaves_time_to_read_and_it_always_ends() {
        let mut e = EmptyWheel { binding: 0, since: Instant::now(), released: true };
        assert!(!e.is_over(Duration::from_secs(2)));
        assert!(e.is_over(Duration::from_secs(3)));
        e.released = false;
        assert!(!e.is_over(Duration::from_secs(5)), "still held");
        assert!(e.is_over(Duration::from_secs(10)), "the release never arrived");
    }
}

struct Decoded {
    id: String,
    /// Cache key (file + trim), see `Library::cache_key`.
    path: PathBuf,
    result: Result<Arc<Sound>, String>,
}

struct Tray {
    icon: TrayIcon,
    /// The right-click menu, shown by us (see `show_tray_menu`).
    menu: Menu,
    /// Hidden window that owns the menu while it is open.
    menu_owner: windows::Win32::Foundation::HWND,
    settings: MenuItem,
    status: MenuItem,
    mute: CheckMenuItem,
    stop: MenuItem,
    replay: MenuItem,
    replays: MenuItem,
    edit: MenuItem,
    folder: MenuItem,
    reload: MenuItem,
    quit: MenuItem,
}

struct App {
    config_path: PathBuf,
    config: Config,
    config_stamp: Option<(SystemTime, u64)>,
    engine: Option<Engine>,
    engine_key: Option<(String, String, String, usize)>,
    engine_error_shown: bool,
    next_engine_try: Instant,
    library: Library,
    hooks: InputHooks,
    actions: Vec<Action>,
    decode_tx: Sender<(SoundEntry, PathBuf, PathBuf)>,
    tray: Tray,
    config_error: Option<String>,
    ptt: PushToTalk,
    overlay: Option<Overlay>,
    /// Binding index of the wheel key currently held, if the wheel is open.
    wheel_held: Option<usize>,
    /// The "your wheel is empty" message, while it is on screen.
    empty_wheel: Option<EmptyWheel>,
    /// Page the wheel was on when it last closed.
    last_page: usize,
    search: Option<SearchOverlay>,
    qs: Option<QuickSearch>,
    tray_state: Option<(String, [u8; 3])>,
    recorder: Option<Recorder>,
    toast: Option<Toast>,
    replay_tx: Sender<Result<PathBuf, String>>,
    replay_saving: bool,
    /// The live voice that is on. Not kept: Echo Ring starts with the normal voice.
    live_voice: LiveVoice,
    toast_token: u32,
    tick: Arc<Sound>,
    stats: echo_ring::stats::PlayStats,
    stats_path: PathBuf,
    stats_saved: Instant,
    /// Small random number generator for random slots (xorshift).
    rng: u64,
    /// Last sound a random slot played, per tag (to avoid the same twice in a row).
    last_random: std::collections::HashMap<String, String>,
}

mod settings;

/// Started by a click on a share link: `EchoRing.exe --open-link <link>`, and nothing else on the
/// line. The text comes from a website, so any other shape is refused rather than read as options.
fn clicked_link(args: &[String]) -> Option<Result<String, ()>> {
    if args.get(1).map(String::as_str) != Some("--open-link") {
        return None;
    }
    Some(match args {
        [_, _, link] if link.len() < 300 && (echo_ring::share::Link::parse(link).is_ok() || echo_ring::publish::parse_link(link).is_some()) => Ok(link.clone()),
        _ => Err(()),
    })
}

#[cfg(test)]
mod link_tests {
    use super::clicked_link;

    #[test]
    fn a_website_can_only_give_a_link() {
        let run = |a: &[&str]| clicked_link(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let good = echo_ring::share::Link { id: "0b6f2c1e-1c55-4b0e-9d2a-7f1f4b1f9a10".into(), key: [7; 16] }.url("https://share.example");
        assert_eq!(run(&["x.exe"]), None);
        assert_eq!(run(&["x.exe", "--settings"]), None);
        assert_eq!(run(&["x.exe", "--open-link", &good]), Some(Ok(good.clone())));
        let public = "echoring://p/0b6f2c1e-1c55-4b0e-9d2a-7f1f4b1f9a10";
        assert_eq!(run(&["x.exe", "--open-link", public]), Some(Ok(public.into())));
        assert_eq!(run(&["x.exe", "--open-link"]), Some(Err(())));
        assert_eq!(run(&["x.exe", "--open-link", "echoring://s/x"]), Some(Err(())));
        assert_eq!(run(&["x.exe", "--open-link", &good, "--import", "C:\\a.echoring"]), Some(Err(())));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let link = match clicked_link(&args) {
        Some(Ok(l)) if echo_ring::shareclient::server().is_some() => Some(l),
        Some(_) => return,
        None => None,
    };
    if let Some(l) = &link {
        if echo_ring::ipc::open_link(l) {
            settings::to_front();
            return;
        }
    }
    let link = link.as_deref();
    if std::env::args().any(|a| a == "--settings") {
        settings::run();
        return;
    }
    let config_path = Config::default_path();
    let config_dir = config_path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let migrated = migrate_from_soundwheel(&config_dir);
    log::init(&config_dir.join("echo-ring.log"));
    log!("Echo Ring {} starting", env!("CARGO_PKG_VERSION"));
    if let Some(old) = migrated {
        log!("settings, sounds and replays copied from {}", old.display());
    }
    // Started by Windows at log-in: tray only. Started by the user: also show the window.
    let show_window = !std::env::args().any(|a| a == "--tray");

    // One instance only: two copies would install the hooks twice and fight over devices.
    unsafe {
        // ECHO_RING_INSTANCE lets a test copy run next to the real one.
        let name = format!("Local\\EchoRingSingleInstance{}", std::env::var("ECHO_RING_INSTANCE").unwrap_or_default());
        let _ = CreateMutexW(None, true, &HSTRING::from(name));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Already in the tray: opening the exe again just shows the window.
            if show_window {
                open_settings(link);
            }
            return;
        }
    }
    // Before the window opens: without the file it would take this for a finished setup, and show
    // neither the setup nor the tour.
    if !config_path.exists() {
        if let Err(e) = first_run_setup(&config_path, &config_dir) {
            log!("first run: {e}");
        }
    }
    if show_window {
        open_settings(link);
    }
    // Links in the browser open this copy of Echo Ring. Not for test copies.
    if echo_ring::shareclient::server().is_some() && std::env::var("ECHO_RING_INSTANCE").is_err() {
        if let Err(e) = std::env::current_exe().map_err(Into::into).and_then(|exe| echo_ring::autostart::register_links(&exe)) {
            log!("{e}");
        }
    }

    if let Err(e) = run(config_path, config_dir) {
        log!("fatal: {e}");
        message_box(&format!("Echo Ring could not start:\n\n{e}"), true);
    }
    log!("Echo Ring stopped");
}

fn run(config_path: PathBuf, config_dir: PathBuf) -> Result<(), echo_ring::Error> {
    // Real pixels on every monitor, so the wheel is sharp and centred at any display scaling.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    if !config_path.exists() {
        first_run_setup(&config_path, &config_dir)?;
    }
    let (config, config_error) = match Config::load(&config_path) {
        Ok(c) => {
            echo_ring::i18n::set_language(&c.general.language);
            (c, None)
        }
        Err(e) => {
            log!("config error: {e}; using defaults until it is fixed");
            (Config::default(), Some(e.to_string()))
        }
    };

    let (input_tx, input_rx) = crossbeam_channel::unbounded::<InputEvent>();
    let hooks = InputHooks::start(input_tx)?;

    let (menu_tx, menu_rx) = crossbeam_channel::unbounded::<MenuEvent>();
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        let _ = menu_tx.send(e);
    }));
    let (tray_tx, tray_rx) = crossbeam_channel::unbounded::<TrayIconEvent>();
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        let _ = tray_tx.send(e);
    }));

    let (decode_tx, decode_rx) = crossbeam_channel::unbounded::<(SoundEntry, PathBuf, PathBuf)>();
    let (decoded_tx, decoded_rx) = crossbeam_channel::unbounded::<Decoded>();
    spawn_decoder(decode_rx, decoded_tx);

    let (replay_tx, replay_rx) = crossbeam_channel::unbounded::<Result<PathBuf, String>>();
    let (hover_tx, hover_rx) = crossbeam_channel::bounded::<()>(4);
    // The settings window can ask us to play a sound for real.
    let (remote_tx, remote_rx) = crossbeam_channel::unbounded::<String>();
    if let Err(e) = echo_ring::ipc::listen(remote_tx) {
        log!("{e}");
    }
    Overlay::set_hover_sender(hover_tx);
    let (click_tx, _click_rx) = crossbeam_channel::unbounded::<u32>();
    let toast = Toast::start(click_tx)
        .map_err(|e| log!("notifications unavailable: {e}"))
        .ok();

    let tray = build_tray(config.audio.mic_muted)?;
    let mut app = App {
        recorder: None,
        toast,
        replay_tx,
        replay_saving: false,
        live_voice: LiveVoice::Normal,
        toast_token: 0,
        tick: Arc::new(Sound::tick()),
        stats: echo_ring::stats::PlayStats::load(&echo_ring::stats::PlayStats::path(&config_dir)),
        stats_path: echo_ring::stats::PlayStats::path(&config_dir),
        stats_saved: Instant::now(),
        rng: SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1,
        last_random: std::collections::HashMap::new(),
        library: Library::new(config_dir, config.audio.cache_mb),
        config_stamp: file_stamp(&config_path),
        config_path,
        config: Config::default(),
        engine: None,
        engine_key: None,
        engine_error_shown: false,
        next_engine_try: Instant::now(),
        hooks,
        actions: Vec::new(),
        decode_tx,
        tray,
        config_error,
        ptt: PushToTalk::new(),
        overlay: match Overlay::start() {
            Ok(o) => Some(o),
            Err(e) => {
                log!("wheel overlay unavailable: {e}");
                None
            }
        },
        wheel_held: None,
        empty_wheel: None,
        last_page: 0,
        search: match SearchOverlay::start() {
            Ok(o) => Some(o),
            Err(e) => {
                log!("quick search unavailable: {e}");
                None
            }
        },
        qs: None,
        tray_state: None,
    };
    let mut initial = Config::default();
    initial.audio.mic_muted = !config.audio.mic_muted; // force the mute state to apply
    app.config = initial;
    app.apply_config(config);

    event_loop(&mut app, &input_rx, &menu_rx, &tray_rx, &decoded_rx, &replay_rx, &hover_rx, &remote_rx);
    app.ptt.release();
    Ok(())
}

fn event_loop(
    app: &mut App,
    input_rx: &Receiver<InputEvent>,
    menu_rx: &Receiver<MenuEvent>,
    tray_rx: &Receiver<TrayIconEvent>,
    decoded_rx: &Receiver<Decoded>,
    replay_rx: &Receiver<Result<PathBuf, String>>,
    hover_rx: &Receiver<()>,
    remote_rx: &Receiver<String>,
) {
    let mut next_tick = Instant::now();
    loop {
        app.hooks.heartbeat();
        // The input hooks gave the mouse / keyboard back because this loop stalled: tidy up.
        if app.hooks.take_watchdog() {
            log!("watchdog: the app did not answer for 2 s, wheel / Quick Search closed");
            if app.qs.is_some() {
                app.close_search();
            }
            if app.wheel_held.is_some() {
                app.close_wheel(false);
            }
        }
        // The tray icon lives on this thread: keep its window messages flowing.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        select! {
            recv(input_rx) -> ev => match ev {
                Ok(InputEvent::Pressed(i)) => {
                    if let Some(a) = app.actions.get(i).cloned() {
                        if let Action::Wheel(page) = a {
                            if app.wheel_held.is_some() && app.config.wheel.stay_open {
                                // The wheel key again closes a "stay open" wheel.
                                app.close_wheel(false);
                            } else if app.qs.is_none() {
                                app.open_wheel(i, page);
                            }
                        } else if a == Action::Search {
                            if app.qs.is_some() {
                                app.close_search();
                            } else if app.wheel_held.is_none() {
                                app.close_empty_wheel(true);
                                app.open_search();
                            }
                        } else if let (Action::Voice(v), true) = (&a, app.config.live_voices.hold) {
                            app.set_live_voice(*v, false);
                        } else {
                            app.run_action(&a);
                        }
                    }
                }
                Ok(InputEvent::Released(i)) if app.wheel_held == Some(i) => {
                    // "Stay open": releasing the key keeps the wheel up.
                    if !app.config.wheel.stay_open {
                        app.close_wheel(true);
                    }
                }
                Ok(InputEvent::WheelClick) => {
                    // A click in the middle (no slot aimed at) closes a "stay open" wheel: a way
                    // out with the mouse alone.
                    if app.wheel_held.is_some() && app.wheel_aimed_slot().is_some() {
                        app.wheel_play_aimed();
                    } else {
                        app.close_wheel(false);
                    }
                }
                Ok(InputEvent::Released(i)) if app.empty_wheel.as_ref().is_some_and(|e| e.binding == i) => {
                    if let Some(e) = &mut app.empty_wheel {
                        e.released = true;
                    }
                }
                // Always close, even if the app lost track of the wheel: the hooks must let go.
                Ok(InputEvent::WheelEscape) => app.close_wheel(false),
                Ok(InputEvent::Released(i)) => {
                    if let (Some(Action::Voice(v)), true) = (app.actions.get(i).cloned(), app.config.live_voices.hold) {
                        // Another voice's key may have been pressed since: that one stays.
                        if app.live_voice == v {
                            app.set_live_voice(LiveVoice::Normal, false);
                        }
                    }
                    if let Some(Action::Play(id)) = app.actions.get(i) {
                        if let (Some(e), Some(entry)) = (&app.engine, app.library.entry(id)) {
                            if entry.mode == PlayMode::Hold {
                                e.release(tag_for(id));
                            }
                        }
                    }
                }
                Ok(InputEvent::SearchKey { vk, shift, .. }) => app.on_search_key(vk, shift),
                Ok(InputEvent::SearchScroll(d)) => app.search_move(d),
                Ok(InputEvent::SearchClick { left }) => {
                    if left {
                        let mut p = windows::Win32::Foundation::POINT::default();
                        unsafe {
                            let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p);
                        }
                        // A click on a row (mouse not frozen) plays that row, elsewhere the selected one.
                        let row = if app.config.quick_search.lock_mouse { None } else { echo_ring::search_overlay::row_at(p.x, p.y) };
                        let i = match (row, &app.qs) {
                            (Some(r), Some(q)) => q.scroll + r,
                            (_, Some(q)) => q.selected,
                            _ => 0,
                        };
                        app.search_pick(i, false);
                    } else {
                        app.close_search();
                    }
                }
                Ok(InputEvent::Captured(_)) | Err(_) => {}
            },
            recv(tray_rx) -> ev => match ev {
                Ok(TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }) => open_settings(None),
                Ok(TrayIconEvent::Click { button: MouseButton::Right, button_state: MouseButtonState::Up, .. }) => show_tray_menu(&app.tray),
                _ => {}
            },
            recv(menu_rx) -> ev => if let Ok(ev) = ev {
                if !app.on_menu(&ev) {
                    return;
                }
            },
            recv(decoded_rx) -> d => if let Ok(d) = d {
                app.on_decoded(d);
            },
            recv(remote_rx) -> id => if let Ok(id) = id {
                app.on_window_request(&id);
            },
            recv(hover_rx) -> _ => if app.config.wheel.hover_sound && app.wheel_held.is_some() {
                if let Some(e) = &app.engine {
                    e.play_with(app.tick.clone(), PlayParams { gain: 0.6, tag: 0x7469_636B, mode: PlayMode::Restart, route: echo_ring::mixer::Route::Monitor });
                }
            },
            recv(replay_rx) -> r => if let Ok(r) = r {
                app.on_replay_saved(r);
            },
            default(Duration::from_millis(if app.ptt.is_held() { 20 } else { 50 })) => {}
        }
        app.close_empty_wheel(false);
        if app.ptt.is_held() {
            let v = app.engine.as_ref().map(|e| e.meters().mic_voices).unwrap_or(0);
            app.ptt.update(v);
        }
        // Safety net: never keep the keyboard from the game if the box was forgotten.
        if app.qs.as_ref().is_some_and(|q| q.last_input.elapsed() > Duration::from_secs(60)) {
            log!("quick search: closed after 60 s without input");
            app.close_search();
        }
        if Instant::now() >= next_tick {
            next_tick = Instant::now() + Duration::from_secs(1);
            app.tick();
        }
    }
}

impl App {
    /// What a wheel slot shows; `None` = nothing to play there.
    fn slot_view(&self, id: &str) -> Option<SlotView> {
        let view = |label: String, icon: String| Some(SlotView { label, icon: Some(icon) });
        if id == STOP_ALL_SLOT {
            view(tr("Stop all").into(), STOP_ICON.into())
        } else if id == LAST_REPLAY_SLOT {
            view(tr("Last replay").into(), REPLAY_ICON.into())
        } else if id == SAVE_REPLAY_SLOT {
            view(tr("Save replay").into(), self.config.replay.save_icon(false))
        } else if id == SAVE_LONG_REPLAY_SLOT {
            view(tr("Save long replay").into(), self.config.replay.save_icon(true))
        } else if let Some(l) = LiveVoice::from_slot(id) {
            view(tr(l.label()).into(), l.icon().into())
        } else if let Some(tag) = id.strip_prefix(RANDOM_SLOT_PREFIX) {
            view(format!("{} {tag}", tr("Random")), "om:1F3B2".into())
        } else {
            self.library.entry(id).map(|e| SlotView { label: e.label().to_string(), icon: e.icon.clone() })
        }
    }

    /// Nothing on any page of the wheel (or no page yet).
    fn wheel_is_empty(&self) -> bool {
        let w = &self.config.wheel;
        w.pages.iter().all(|p| p.slots.iter().take(w.slot_count()).all(|id| self.slot_view(id).is_none()))
    }

    fn wheel_style(&self) -> Style {
        let w = &self.config.wheel;
        let dead_zone = w.dead_zone as f32;
        Style {
            radius: w.size,
            opacity: w.opacity,
            color: parse_color(&w.color).unwrap_or([79, 163, 255]),
            dead_zone,
            max_aim: (dead_zone * 3.0).max(120.0),
            theme: echo_ring::wheel::theme(&w.theme),
            label_px: w.label_size as f32,
            icon_px: w.icon_size as f32,
            show_labels: w.show_labels,
            center: w.center_size as f32 / 100.0,
            gap: w.gap as f32,
            highlight: match w.highlight.as_str() {
                "outline" => 1,
                "glow" => 2,
                _ => 0,
            },
        }
    }

    /// The wheel key was pressed but there is nothing to choose: show the empty wheel and say what
    /// to do. Only a picture: the mouse and the keys stay with the game.
    fn show_empty_wheel(&mut self, binding: usize) {
        let Some(overlay) = &self.overlay else { return };
        log!("wheel: empty (add sounds on the Wheel page)");
        let view = PageView {
            name: tr("Your wheel is empty").into(),
            message: tr("Open Echo Ring, go to Wheel, and click a sound to put it here.").into(),
            slots: vec![None; self.config.wheel.slot_count()],
            ..Default::default()
        };
        // Room for the text, whatever the size of the user's wheel.
        let mut style = self.wheel_style();
        style.center = 0.55;
        style.radius = style.radius.max(200);
        overlay.open(Arc::new(vec![view]), style, Instant::now());
        self.empty_wheel = Some(EmptyWheel { binding, since: Instant::now(), released: false });
    }

    /// Put the empty wheel away once the key is up and there was time to read it.
    fn close_empty_wheel(&mut self, now: bool) {
        let Some(e) = &self.empty_wheel else { return };
        if now || e.is_over(e.since.elapsed()) {
            self.empty_wheel = None;
            if let Some(o) = &self.overlay {
                o.close();
            }
        }
    }

    fn open_wheel(&mut self, binding: usize, page: Option<usize>) {
        if self.wheel_held.is_some() {
            return;
        }
        if self.wheel_is_empty() {
            self.show_empty_wheel(binding);
            return;
        }
        self.empty_wheel = None;
        let since = Instant::now();
        let w = &self.config.wheel;
        let Some(overlay) = &self.overlay else { return };
        // "Q  <   >  E": the page keys, shown under the page dots.
        let key_name = |k: &str| Hotkey::parse(k).map(|h| h.to_string()).unwrap_or_default();
        let hint = if w.pages.len() > 1 {
            // In "stay open" mode the left click plays, so it is not a page key.
            let page_key = |k: &str| if w.stay_open && k.trim() == "Mouse1" { String::new() } else { key_name(k) };
            let (p, n) = (page_key(&w.prev_page), page_key(&w.next_page));
            match (p.is_empty(), n.is_empty()) {
                (true, true) => "mouse wheel: pages".to_string(),
                _ => format!("{p}  \u{25C0}   \u{25B6}  {n}").trim().to_string(),
            }
        } else {
            String::new()
        };
        let hint = if w.stay_open {
            let close = tr("click: play  ·  middle or Esc: close").to_string();
            if hint.is_empty() { close } else { format!("{hint}  \u{00B7}  {close}") }
        } else {
            hint
        };
        let n = w.slot_count();
        let views: Vec<PageView> = w
            .pages
            .iter()
            .map(|p| {
                let mut slots = vec![None; n];
                for (slot, id) in slots.iter_mut().zip(&p.slots) {
                    *slot = self.slot_view(id);
                }
                PageView { name: p.name.clone(), hint: hint.clone(), slots, ..Default::default() }
            })
            .collect();
        let style = self.wheel_style();
        let start = page.unwrap_or(if w.remember_page { self.last_page.min(views.len().saturating_sub(1)) } else { 0 });
        self.hooks.set_wheel_sticky(w.stay_open);
        self.hooks.open_wheel(start, views.len(), style.max_aim as i32, w.lock_mouse);
        overlay.open(Arc::new(views), style, since);
        self.wheel_held = Some(binding);
    }

    /// Close the wheel; `play` = play the slot aimed at (hold mode release).
    fn close_wheel(&mut self, play: bool) {
        if play {
            self.wheel_play_aimed();
        }
        self.wheel_held = None;
        self.last_page = WHEEL.page();
        self.hooks.close_wheel();
        if let Some(o) = &self.overlay {
            o.close();
        }
        if !play {
            log!("wheel: closed");
        }
    }

    /// The slot the wheel is aimed at, if any (outside the dead zone).
    fn wheel_aimed_slot(&self) -> Option<usize> {
        let (ax, ay) = WHEEL.aim();
        slot_for_n(ax, ay, self.config.wheel.dead_zone as f32, self.config.wheel.slot_count())
    }

    /// Play the slot the wheel is aimed at (the wheel itself is left as it is).
    fn wheel_play_aimed(&mut self) {
        let (ax, ay) = WHEEL.aim();
        let page = WHEEL.page();
        let open_ms = echo_ring::overlay::LAST_OPEN_US.load(std::sync::atomic::Ordering::Relaxed) as f32 / 1000.0;
        let slot = slot_for_n(ax, ay, self.config.wheel.dead_zone as f32, self.config.wheel.slot_count());
        let id = slot.and_then(|s| self.config.wheel.pages.get(page).and_then(|p| p.slots.get(s)).cloned());
        match id.filter(|id| !id.is_empty()) {
            Some(id) if id == STOP_ALL_SLOT => {
                log!("wheel: page {} slot {} -> stop all", page + 1, slot.unwrap_or(0) + 1);
                self.run_action(&Action::StopAll);
            }
            Some(id) if id.starts_with(RANDOM_SLOT_PREFIX) => {
                let tag = id[RANDOM_SLOT_PREFIX.len()..].to_string();
                self.play_random(&tag, true);
            }
            Some(id) if id == SAVE_REPLAY_SLOT => {
                log!("wheel: page {} slot {} -> save replay", page + 1, slot.unwrap_or(0) + 1);
                self.run_action(&Action::Replay(false));
            }
            Some(id) if id == SAVE_LONG_REPLAY_SLOT => {
                log!("wheel: page {} slot {} -> save long replay", page + 1, slot.unwrap_or(0) + 1);
                self.run_action(&Action::Replay(true));
            }
            Some(id) if LiveVoice::from_slot(&id).is_some() => self.run_action(&Action::Voice(LiveVoice::from_slot(&id).unwrap_or_default())),
            Some(id) if id == LAST_REPLAY_SLOT => match self.config.last_replay_id().map(str::to_string) {
                Some(id) => {
                    log!("wheel: page {} slot {} -> last replay ({id})", page + 1, slot.unwrap_or(0) + 1);
                    self.play(&id, true);
                }
                None => log!("wheel: no replay saved yet"),
            },
            Some(id) => {
                log!("wheel: page {} slot {} -> {id} (opened in {open_ms:.1} ms)", page + 1, slot.unwrap_or(0) + 1);
                self.play(&id, true);
            }
            None => log!("wheel: closed without a choice (opened in {open_ms:.1} ms)"),
        }
    }

    fn search_options(&self) -> quicksearch::Options {
        let q = &self.config.quick_search;
        quicksearch::Options {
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
        }
    }

    fn search_style(&self) -> SearchStyle {
        let q = &self.config.quick_search;
        SearchStyle {
            theme: echo_ring::wheel::theme(&self.config.wheel.theme),
            accent: parse_color(&self.config.wheel.color).unwrap_or([79, 163, 255]),
            opacity: q.opacity,
            size: match q.size.as_str() {
                "s" => 0.85,
                "l" => 1.2,
                _ => 1.0,
            },
            position: match q.position.as_str() {
                "center" => 1,
                "mouse" => 2,
                _ => 0,
            },
            rows: q.results as usize,
        }
    }

    /// Search again after the query changed.
    fn search_refresh(&mut self) {
        let opt = self.search_options();
        let Some(qs) = &mut self.qs else { return };
        let t = Instant::now();
        qs.items = quicksearch::search(&self.config, &self.stats, &qs.query, &opt, &|s| tr(s).to_string());
        qs.selected = 0;
        qs.scroll = 0;
        let us = t.elapsed().as_micros();
        if us > 2000 {
            log!("quick search: {} results in {:.1} ms", qs.items.len(), us as f32 / 1000.0);
        }
    }

    fn search_view(&self) -> SearchView {
        let Some(qs) = &self.qs else { return SearchView::default() };
        let c = &self.config.quick_search;
        let me_first = c.enter_plays == "me";
        let (enter, shift) = if me_first { (tr("only me"), tr("for everyone")) } else { (tr("for everyone"), tr("only me")) };
        let mut hints = format!("\u{2191}\u{2193} {}   Enter {enter}   Shift+Enter {shift}", tr("move"));
        if c.number_keys {
            hints += "   1-9";
        }
        hints.push_str(&format!("   Esc {}", tr("close")));
        let counter = if qs.query.trim().is_empty() {
            match c.empty_shows.as_str() {
                "recent" => tr("Recently played").to_string(),
                "most" => tr("Most played").to_string(),
                _ => tr("Favourites").to_string(),
            }
        } else if qs.items.is_empty() {
            String::new()
        } else {
            format!("{} / {}", qs.selected + 1, qs.items.len())
        };
        let empty_text = if self.config.sounds.is_empty() {
            tr("No sounds yet: add some in Echo Ring").to_string()
        } else if qs.query.trim().is_empty() {
            tr("No favourites yet: type to search").to_string()
        } else {
            tr("No match").to_string()
        };
        SearchView {
            query: qs.query.clone(),
            placeholder: tr("Search a sound...").to_string(),
            items: qs.items.clone(),
            selected: qs.selected,
            scroll: qs.scroll,
            counter,
            empty_text,
            hints,
            numbers: c.number_keys,
        }
    }

    fn open_search(&mut self) {
        if self.search.is_none() {
            return;
        }
        let t = Instant::now();
        self.qs = Some(QuickSearch { query: String::new(), items: Vec::new(), selected: 0, scroll: 0, last_input: Instant::now() });
        self.search_refresh();
        self.hooks.open_search(self.config.quick_search.lock_mouse);
        let (view, style) = (self.search_view(), self.search_style());
        if let Some(o) = &self.search {
            o.show(view, style);
        }
        log!("quick search: open ({:.2} ms)", t.elapsed().as_secs_f32() * 1000.0);
    }

    fn close_search(&mut self) {
        if self.qs.take().is_some() {
            self.hooks.close_search();
            if let Some(o) = &self.search {
                o.hide();
            }
        }
    }

    fn search_redraw(&mut self) {
        if let Some(q) = &mut self.qs {
            q.last_input = Instant::now();
        }
        let v = self.search_view();
        if let Some(o) = &self.search {
            o.update(v);
        }
    }

    /// Move the selection (mouse wheel, arrows), scrolling to keep it visible.
    fn search_move(&mut self, delta: i32) {
        let rows = self.config.quick_search.results as usize;
        let Some(qs) = &mut self.qs else { return };
        if qs.items.is_empty() {
            return;
        }
        let n = qs.items.len() as i32;
        qs.selected = (qs.selected as i32 + delta).clamp(0, n - 1) as usize;
        if qs.selected < qs.scroll {
            qs.scroll = qs.selected;
        } else if qs.selected >= qs.scroll + rows {
            qs.scroll = qs.selected + 1 - rows;
        }
        self.search_redraw();
    }

    /// Play result `i` (Enter, click, number key). `other` = Shift held: the other route.
    fn search_pick(&mut self, i: usize, other: bool) {
        let Some(item) = self.qs.as_ref().and_then(|q| q.items.get(i).cloned()) else { return };
        let me = (self.config.quick_search.enter_plays == "me") != other;
        let route = me.then_some(Route::Monitor);
        let id = item.id.clone();
        if id == STOP_ALL_SLOT {
            self.run_action(&Action::StopAll);
        } else if id == SAVE_REPLAY_SLOT {
            self.run_action(&Action::Replay(false));
        } else if id == SAVE_LONG_REPLAY_SLOT {
            self.run_action(&Action::Replay(true));
        } else if let Some(l) = LiveVoice::from_slot(&id) {
            self.run_action(&Action::Voice(l));
        } else if id == LAST_REPLAY_SLOT {
            match self.config.last_replay_id().map(str::to_string) {
                Some(r) => self.play_routed(&r, true, route),
                None => log!("quick search: no replay saved yet"),
            }
        } else if let Some(tag) = id.strip_prefix(RANDOM_SLOT_PREFIX) {
            let tag = tag.to_string();
            self.play_random_routed(&tag, true, route);
        } else {
            log!("quick search -> {id}{}", if me { " (only me)" } else { "" });
            self.play_routed(&id, true, route);
        }
        if self.config.quick_search.close_after_play {
            self.close_search();
        } else {
            self.search_redraw();
        }
    }

    fn on_search_key(&mut self, vk: u16, shift: bool) {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        if self.qs.is_none() {
            return;
        }
        let ctrl = unsafe { GetAsyncKeyState(0x11) } as u16 & 0x8000 != 0;
        let alt = unsafe { GetAsyncKeyState(0x12) } as u16 & 0x8000 != 0;
        let rows = self.config.quick_search.results as i32;
        let empty = self.qs.as_ref().is_some_and(|q| q.query.is_empty());
        match vk {
            0x1B => self.close_search(),
            0x0D => {
                let sel = self.qs.as_ref().map(|q| q.selected).unwrap_or(0);
                self.search_pick(sel, shift);
            }
            0x26 => self.search_move(-1),
            0x28 => self.search_move(1),
            0x09 => self.search_move(if shift { -1 } else { 1 }),
            0x21 => self.search_move(-rows),
            0x22 => self.search_move(rows),
            0x24 if empty => self.search_move(-10_000),
            0x23 if empty => self.search_move(10_000),
            0x31..=0x39 | 0x61..=0x69 if self.config.quick_search.number_keys && !ctrl && !alt => {
                let n = (if vk >= 0x61 { vk - 0x61 } else { vk - 0x31 }) as usize;
                let i = self.qs.as_ref().map(|q| q.scroll + n).unwrap_or(n);
                self.search_pick(i, shift);
            }
            0x08 => {
                if let Some(q) = &mut self.qs {
                    if ctrl {
                        // Ctrl+Backspace: the last word.
                        let t = q.query.trim_end().to_string();
                        let cut = t.rfind(' ').map(|i| i + 1).unwrap_or(0);
                        q.query = t[..cut].to_string();
                    } else {
                        q.query.pop();
                    }
                }
                self.search_refresh();
                self.search_redraw();
            }
            _ if !ctrl || alt => {
                if let Some(text) = key_text(vk, shift) {
                    if let Some(q) = &mut self.qs {
                        if q.query.chars().count() < 60 {
                            q.query.push_str(&text);
                        }
                    }
                    self.search_refresh();
                    self.search_redraw();
                }
            }
            _ => {}
        }
    }

    /// Play a sound; from the wheel a "hold" sound plays once (there is no key to hold).
    fn play(&mut self, id: &str, from_wheel: bool) {
        self.play_routed(id, from_wheel, None);
    }

    /// `route` overrides the sound's own route (Quick Search "only me").
    fn play_routed(&mut self, id: &str, from_wheel: bool, route: Option<Route>) {
        let t = Instant::now();
        let Some(entry) = self.library.entry(id).cloned() else { return };
        let mode = if from_wheel && entry.mode == PlayMode::Hold { PlayMode::Overlap } else { entry.mode };
        match self.library.get(id) {
            Ok((sound, volume)) => {
                let norm = self.config.audio.loudness_gain(sound.loudness_lufs);
                let params = PlayParams { gain: volume * norm, tag: tag_for(id), mode, route: route.unwrap_or(entry.route) };
                if let Some(e) = &self.engine {
                    if entry.route.to_mic() {
                        self.ptt.sound_started();
                    }
                    e.play_with(sound, params);
                }
                self.stats.record(id);
                let ms = t.elapsed().as_secs_f32() * 1000.0;
                if ms > 5.0 {
                    log!("played {id} (decoded on demand in {ms:.0} ms)");
                } else {
                    log!("played {id}");
                }
            }
            Err(e) => log!("cannot play {id}: {e}"),
        }
    }

    /// Play a random sound tagged `tag`, not the same one twice in a row.
    fn play_random(&mut self, tag: &str, from_wheel: bool) {
        self.play_random_routed(tag, from_wheel, None);
    }

    fn play_random_routed(&mut self, tag: &str, from_wheel: bool, route: Option<Route>) {
        let ids: Vec<String> = self.config.sounds_tagged(tag).into_iter().map(str::to_string).collect();
        if ids.is_empty() {
            log!("random: no sound tagged \"{tag}\"");
            return;
        }
        let last = self.last_random.get(tag).cloned();
        let pool: Vec<&String> = if ids.len() > 1 { ids.iter().filter(|i| Some(*i) != last.as_ref()).collect() } else { ids.iter().collect() };
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        let id = pool[(self.rng % pool.len() as u64) as usize].clone();
        log!("random \"{tag}\" -> {id}");
        self.last_random.insert(tag.to_string(), id.clone());
        self.play_routed(&id, from_wheel, route);
    }

    fn run_action(&mut self, action: &Action) {
        match action {
            Action::Random(tag) => {
                let tag = tag.clone();
                self.play_random(&tag, false);
            }
            Action::Wheel(_) | Action::Search => {}
            Action::Play(id) => {
                let id = id.clone();
                self.play(&id, false);
            }
            Action::StopAll => {
                if let Some(e) = &self.engine {
                    e.stop_all();
                }
                log!("stop all");
            }
            Action::ToggleMute => {
                let muted = !self.engine.as_ref().map(|e| e.mic_muted()).unwrap_or(self.config.audio.mic_muted);
                self.set_muted(muted);
                log!("mic {}", if muted { "muted" } else { "live" });
            }
            Action::Replay(long) => self.save_replay(*long),
            Action::Voice(v) => {
                let to = if self.live_voice == *v { LiveVoice::Normal } else { *v };
                self.set_live_voice(to, true);
            }
        }
    }

    fn replay_folder(&self) -> PathBuf {
        let f = PathBuf::from(self.config.replay.folder.trim());
        if f.is_absolute() {
            f
        } else {
            self.config_path.parent().map(Path::to_path_buf).unwrap_or_default().join(f)
        }
    }

    fn notify(&mut self, title: &str, detail: &str, button: Option<&str>) -> u32 {
        self.toast_token = self.toast_token.wrapping_add(1);
        if let (Some(t), true) = (&self.toast, self.config.general.notifications) {
            t.show(title, detail, button, self.toast_token, if button.is_some() { 7 } else { 3 });
        }
        self.toast_token
    }

    /// `tell`: show it in a small notification.
    fn set_live_voice(&mut self, v: LiveVoice, tell: bool) {
        if v == self.live_voice {
            return;
        }
        self.live_voice = v;
        echo_ring::ipc::publish_voice(v);
        if let Some(e) = &self.engine {
            e.set_live_voice(v);
        }
        log!("live voice: {}", v.id());
        if tell {
            self.notify(tr(v.label()), if v == LiveVoice::Normal { "" } else { tr("Your friends hear you like this until you turn it off") }, None);
        }
    }

    fn save_replay(&mut self, long: bool) {
        let Some(rec) = &self.recorder else {
            log!("replay: recorder is off (Settings > Replays)");
            self.notify(tr("Replay is turned off"), tr("Turn it on in Settings, Replays"), None);
            return;
        };
        if self.replay_saving {
            return;
        }
        let t = Instant::now();
        // The recorder keeps silence while the mic is muted.
        let include_mic = self.config.replay.include_mic;
        let r = &self.config.replay;
        let seconds = if long && r.long { r.long_seconds } else { r.seconds };
        let Some((mut clip, mic)) = rec.snapshot(seconds, include_mic) else {
            log!("replay: nothing recorded yet");
            self.notify(tr("Nothing to save yet"), tr("The recorder has not started"), None);
            return;
        };
        let folder = self.replay_folder();
        let kbps = self.config.replay.bitrate_kbps;
        let tx = self.replay_tx.clone();
        let (noise, voice, live, mic_volume) = (self.config.noise_reduction.clone(), self.config.voice, self.live_voice, self.config.audio.mic_volume);
        self.replay_saving = true;
        let secs = clip.samples.len() as f32 / 2.0 / clip.rate as f32;
        log!("replay: saving {secs:.1} s (copied in {:.1} ms)", t.elapsed().as_secs_f32() * 1000.0);
        let _ = std::thread::Builder::new().name("echo-ring-replay-save".into()).spawn(move || {
            let t = Instant::now();
            if let Some(mic) = mic {
                mic.add_to(&mut clip, &noise, voice, live, mic_volume);
            }
            let r = echo_ring::replay::save_clip(&clip, &folder, kbps).map_err(|e| e.to_string());
            if r.is_ok() {
                log!("replay: encoded in {:.0} ms", t.elapsed().as_secs_f32() * 1000.0);
            }
            let _ = tx.send(r);
        });
    }

    fn on_replay_saved(&mut self, r: Result<PathBuf, String>) {
        self.replay_saving = false;
        match r {
            Ok(path) => {
                log!("replay: saved {}", path.display());
                self.add_replay_to_sounds(&path);
            }
            Err(e) => {
                log!("replay: cannot save: {e}");
                self.notify(tr("Replay not saved"), &e, None);
            }
        }
    }

    /// Add the newest replay to the sound list (written to config.toml, picked up by the reload).
    fn add_replay_to_sounds(&mut self, path: &Path) {
        let mut cfg = match Config::load(&self.config_path) {
            Ok(c) => c,
            Err(e) => {
                self.notify(tr("Replay saved"), tr("Not added to your sounds: config.toml has an error"), None);
                log!("replay: not added, config error: {e}");
                return;
            }
        };
        let p = path.to_string_lossy().into_owned();
        if !cfg.sounds.iter().any(|s| s.path == p) {
            // "EchoRing_2026-11-15_04-12-09" -> "Replay 04:12:09"
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let time = stem.rsplit('_').next().unwrap_or("").replace('-', ":");
            let name = format!("Replay {time}");
            let id = cfg.unique_sound_id(&name);
            cfg.sounds.push(SoundEntry { id, name: Some(name.clone()), path: p, tags: vec![echo_ring::config::REPLAY_TAG.into()], ..Default::default() });
            if let Err(e) = cfg.save(&self.config_path) {
                log!("replay: not added: {e}");
                self.notify(tr("Cannot add the replay"), &e.to_string(), None);
                return;
            }
            log!("replay: added to the sounds as \"{name}\"");
            self.notify(tr("Replay saved"), &tr("Added to your sounds as \"{}\"").replace("{}", &name), None);
            self.config_stamp = None; // reload now
            self.tick();
        }
    }

    fn apply_replay(&mut self) {
        let r = &self.config.replay;
        let wanted = r.enabled.then(|| ReplaySettings {
            source: if r.source.trim().is_empty() { "default".into() } else { r.source.clone() },
            mic: r.include_mic.then(|| self.config.audio.mic_input.clone()),
            seconds: r.keep_seconds(),
        });
        if self.recorder.as_ref().map(|x| x.settings()) != wanted.as_ref() {
            self.recorder = None; // stop the old one first: it holds the device
            if let Some(s) = wanted {
                self.recorder = Some(Recorder::start(s, self.tray.mute.is_checked()));
            } else {
                log!("replay: off");
            }
        }
        let label = if r.enabled && !r.hotkey.trim().is_empty() { format!("{}  ({})", tr("Save replay"), r.hotkey) } else { tr("Save replay").into() };
        self.tray.replay.set_text(label);
        self.tray.replay.set_enabled(r.enabled);
    }

    /// The window asks for a sound (its id) or one of the bottom bar's actions.
    fn on_window_request(&mut self, id: &str) {
        match id {
            STOP_ALL_SLOT => {
                self.run_action(&Action::StopAll);
            }
            v if LiveVoice::from_slot(v).is_some() => self.set_live_voice(LiveVoice::from_slot(v).unwrap_or_default(), false),
            SAVE_REPLAY_SLOT => {
                self.run_action(&Action::Replay(false));
            }
            SAVE_LONG_REPLAY_SLOT => {
                self.run_action(&Action::Replay(true));
            }
            echo_ring::ipc::MIC_ON => self.set_muted(false),
            echo_ring::ipc::MIC_OFF => self.set_muted(true),
            _ => {
                log!("play from the window: {id}");
                // Like the wheel: a "hold" sound plays once (no key to let go of).
                self.play(id, true);
            }
        }
    }

    fn set_muted(&mut self, muted: bool) {
        echo_ring::ipc::publish_muted(muted);
        if let Some(e) = &self.engine {
            e.set_mic_muted(muted);
        }
        if let Some(r) = &self.recorder {
            r.set_mic_muted(muted);
        }
        self.tray.mute.set_checked(muted);
        self.refresh_tray();
    }

    fn muted(&self) -> bool {
        self.engine.as_ref().map(|e| e.mic_muted()).unwrap_or(self.config.audio.mic_muted)
    }

    /// Returns false to quit.
    fn on_menu(&mut self, ev: &MenuEvent) -> bool {
        let t = &self.tray;
        if ev.id == *t.quit.id() {
            return false;
        } else if ev.id == *t.settings.id() {
            open_settings(None);
        } else if ev.id == *t.mute.id() {
            self.run_action(&Action::ToggleMute);
        } else if ev.id == *t.stop.id() {
            self.run_action(&Action::StopAll);
        } else if ev.id == *t.replay.id() {
            self.run_action(&Action::Replay(false));
        } else if ev.id == *t.replays.id() {
            let dir = self.replay_folder();
            let _ = std::fs::create_dir_all(&dir);
            shell_open(&dir.to_string_lossy(), None);
        } else if ev.id == *t.edit.id() {
            shell_open("notepad.exe", Some(&self.config_path));
        } else if ev.id == *t.folder.id() {
            if let Some(dir) = self.config_path.parent() {
                shell_open(&dir.to_string_lossy(), None);
            }
        } else if ev.id == *t.reload.id() {
            self.config_stamp = None; // force
            self.tick();
        }
        true
    }

    fn on_decoded(&mut self, d: Decoded) {
        let current = self.library.entry(&d.id).map(|e| self.library.cache_key(e));
        match d.result {
            Ok(s) if current.as_deref() == Some(d.path.as_path()) => {
                if self.library.cache.has_room_for(s.memory_bytes()) {
                    self.library.cache.insert(&d.id, &d.path, s);
                }
            }
            Ok(_) => {}
            Err(e) => log!("cannot load sound {}: {e}", d.id),
        }
    }

    /// Once a second: config hot-reload, engine retry, tray text.
    fn tick(&mut self) {
        // Play counts: written at most every 5 s, never on each play.
        if self.stats.is_dirty() && self.stats_saved.elapsed() >= Duration::from_secs(5) {
            self.stats_saved = Instant::now();
            if let Err(e) = self.stats.save(&self.stats_path) {
                log!("play stats not saved: {e}");
            }
        }
        let stamp = file_stamp(&self.config_path);
        if stamp != self.config_stamp {
            self.config_stamp = stamp;
            match Config::load(&self.config_path) {
                Ok(c) => {
                    log!("config reloaded");
                    self.config_error = None;
                    self.apply_config(c);
                }
                Err(e) => {
                    log!("config not reloaded, fix the file: {e}");
                    self.config_error = Some(e.to_string());
                }
            }
        }
        if self.engine.is_none() && Instant::now() >= self.next_engine_try {
            self.start_engine();
        }
        self.refresh_tray();
    }

    fn apply_config(&mut self, new: Config) {
        let old = std::mem::replace(&mut self.config, new);
        let a = self.config.audio.clone();

        // Audio engine: restart only if devices or voice count changed.
        let key = (a.mic_input.clone(), a.mix_output.clone(), a.monitor_output.clone(), a.max_voices);
        if self.engine_key.as_ref() != Some(&key) || self.engine.is_none() {
            if self.engine_key.as_ref() != Some(&key) {
                self.engine_error_shown = false;
            }
            self.engine = None;
            self.engine_key = Some(key);
            self.start_engine();
        } else if let Some(e) = &self.engine {
            e.set_mic_volume(a.mic_volume);
            e.set_sounds_volume(a.sounds_volume);
            e.set_monitor_volume(a.monitor_volume);
            e.set_noise_reduction(self.config.noise_reduction.enabled, self.config.noise_reduction.strength);
            e.set_voice(self.config.voice);
            e.set_hear_mic(self.config.general.hear_mic);
        }
        if a.mic_muted != old.audio.mic_muted {
            self.set_muted(a.mic_muted);
        }

        echo_ring::i18n::set_language(&self.config.general.language);
        self.library.set_entries(self.config.sounds.clone(), self.config.audio.cache_mb);
        self.bind_hotkeys();
        self.apply_replay();
        let page_key = |s: &str, what: &str| {
            if s.trim().is_empty() {
                return None;
            }
            Hotkey::parse(s).map(|h| h.trigger).map_err(|e| log!("bad {what} key: {e}")).ok()
        };
        let (prev, next) = (page_key(&self.config.wheel.prev_page, "previous page"), page_key(&self.config.wheel.next_page, "next page"));
        self.hooks.set_page_keys(prev, next);
        self.prefetch();

        let p = &self.config.ptt;
        let key = if p.enabled && !p.key.trim().is_empty() {
            match Hotkey::parse(&p.key) {
                Ok(h) => Some(h),
                Err(e) => {
                    log!("bad push-to-talk key: {e}");
                    None
                }
            }
        } else {
            None
        };
        self.ptt.configure(key, p.tail_ms);
        if self.config.general.start_with_windows != old.general.start_with_windows {
            if let Err(e) = autostart::set(self.config.general.start_with_windows) {
                log!("start with Windows: {e}");
            }
        }
    }

    fn start_engine(&mut self) {
        self.next_engine_try = Instant::now() + Duration::from_secs(5);
        let settings = EngineSettings::from(&self.config.audio);
        match Engine::start(settings) {
            Ok(e) => {
                let st = e.status();
                log!(
                    "audio: mic {} -> virtual mic {}, monitor {}",
                    st.mic.as_deref().unwrap_or("(none)"),
                    st.mix.as_deref().unwrap_or("(none)"),
                    st.monitor.as_deref().unwrap_or("(none)")
                );
                for w in &st.warnings {
                    log!("audio warning: {w}");
                }
                e.set_noise_reduction(self.config.noise_reduction.enabled, self.config.noise_reduction.strength);
                e.set_voice(self.config.voice);
                e.set_mic_muted(self.tray.mute.is_checked());
                e.set_live_voice(self.live_voice);
                e.set_hear_mic(self.config.general.hear_mic);
                self.engine = Some(e);
            }
            Err(e) => {
                log!("audio engine not started: {e}");
                // During the first setup the window explains what is missing instead.
                let in_setup = !self.config.general.setup_done || self.config.setup.cable_pending;
                if !self.engine_error_shown && !in_setup {
                    self.engine_error_shown = true;
                    // Tell the user once per configuration, then keep retrying quietly.
                    message_box(&format!("{e}\n\nEcho Ring keeps running in the tray and retries every 5 seconds."), true);
                }
            }
        }
    }

    fn bind_hotkeys(&mut self) {
        let mut bindings: Vec<Hotkey> = Vec::new();
        let mut actions: Vec<Action> = Vec::new();
        let mut swallow: Vec<bool> = Vec::new();
        let wheel_empty = self.wheel_is_empty();
        let mut add = |text: &str, action: Action, what: &str| {
            if text.trim().is_empty() {
                return;
            }
            match Hotkey::parse(text) {
                Ok(h) => {
                    if let Some(i) = bindings.iter().position(|b| *b == h) {
                        log!("hotkey conflict: {h} is used by {:?} and {what}; keeping the first", actions[i]);
                    } else {
                        bindings.push(h);
                        // The wheel and search keys are only for us: hide them from the game / browser.
                        // An empty wheel only shows a message: its key (the middle button by
                        // default) keeps working everywhere.
                        swallow.push(match action {
                            Action::Wheel(_) => !wheel_empty,
                            Action::Search => true,
                            _ => false,
                        });
                        actions.push(action);
                    }
                }
                Err(e) => log!("bad hotkey for {what}: {e}"),
            }
        };
        let hk = self.config.hotkeys.clone();
        add(&hk.stop_all, Action::StopAll, "stop all");
        add(&hk.mute_mic, Action::ToggleMute, "mute mic");
        for r in self.config.randoms.clone() {
            add(&r.hotkey, Action::Random(r.tag.clone()), &format!("random \"{}\"", r.tag));
        }
        if self.config.replay.enabled {
            let r = self.config.replay.hotkey.clone();
            add(&r, Action::Replay(false), "replay");
        }
        for v in LiveVoice::ALL {
            add(self.config.live_voices.key(v), Action::Voice(v), v.label());
        }
        for s in &self.config.sounds {
            if let Some(h) = &s.hotkey {
                add(h, Action::Play(s.id.clone()), &format!("sound \"{}\"", s.id));
            }
        }
        let wheel = self.config.wheel.clone();
        add(&wheel.hotkey, Action::Wheel(None), "the wheel");
        for (i, p) in wheel.pages.iter().enumerate() {
            if let Some(h) = &p.hotkey {
                add(h, Action::Wheel(Some(i)), &format!("wheel page {}", i + 1));
            }
        }
        if self.config.quick_search.enabled {
            let k = self.config.quick_search.hotkey.clone();
            add(&k, Action::Search, "quick search");
        }
        // Last: its key is on by default, and must not take one that was already in use.
        if self.config.replay.enabled && self.config.replay.long {
            let k = self.config.replay.long_hotkey.clone();
            add(&k, Action::Replay(true), "long replay");
        }
        log!("{} sounds, {} hotkeys active", self.config.sounds.len(), bindings.len());
        self.hooks.set_bindings_with(bindings, swallow);
        self.actions = actions;

        let label = |base: &str, key: &str| if key.trim().is_empty() { base.to_string() } else { format!("{base}  ({key})") };
        self.tray.mute.set_text(label(tr("Mute mic"), &hk.mute_mic));
        self.tray.stop.set_text(label(tr("Stop all sounds"), &hk.stop_all));
        let t = &self.tray;
        t.settings.set_text(tr("Open Echo Ring"));
        t.replays.set_text(tr("Open replays folder"));
        t.edit.set_text(tr("Edit settings (config.toml)"));
        t.folder.set_text(tr("Open settings folder"));
        t.reload.set_text(tr("Reload settings"));
        t.quit.set_text(tr("Quit Echo Ring"));
        self.tray_state = None;
    }

    /// Decode sounds that have a hotkey in the background, so the first press is instant.
    fn prefetch(&mut self) {
        let mut budget = self.config.audio.cache_mb as u64 * 1_048_576;
        let on_wheel = |id: &str| self.config.wheel.pages.iter().any(|p| p.slots.iter().any(|s| s == id));
        for e in self.library.entries().iter().filter(|e| e.hotkey.is_some() || on_wheel(&e.id)) {
            let path = self.library.resolve(&e.path);
            let key = self.library.cache_key(e);
            if !self.library.cache.contains(&e.id, &key) {
                // Rough size estimate from the file is unknown before decoding; the
                // worker result is only kept if it fits (see on_decoded).
                if budget == 0 {
                    break;
                }
                budget = budget.saturating_sub(1);
                let _ = self.decode_tx.send((e.clone(), path, key));
            }
        }
    }

    fn refresh_tray(&mut self) {
        let muted = self.muted();
        let (text, color) = match (&self.engine, &self.config_error) {
            (None, _) => (tr("Virtual mic not available, retrying").to_string(), [150, 150, 150]),
            (Some(_), Some(err)) => (format!("{} {}", tr("Config error:"), first_line(err)), [240, 170, 40]),
            (Some(e), None) => {
                let st = e.status();
                let mic = st.mic.as_deref().map(short_name).unwrap_or(tr("no mic"));
                let out = st.mix.as_deref().map(short_name).unwrap_or("?");
                (
                    format!("{}{mic} + {} -> {out}", if muted { tr("MUTED: ") } else { "" }, tr("sounds")),
                    if muted { [230, 80, 80] } else { [80, 160, 255] },
                )
            }
        };
        if self.tray_state.as_ref() == Some(&(text.clone(), color)) {
            return;
        }
        self.tray_state = Some((text.clone(), color));
        self.tray.status.set_text(&text);
        let tip: String = format!("Echo Ring\n{text}").chars().take(127).collect();
        let _ = self.tray.icon.set_tooltip(Some(tip));
        let _ = self.tray.icon.set_icon(Some(make_icon(color)));
    }
}

/// The character a key types with the game's keyboard layout (AltGr included), or None.
fn key_text(vk: u16, shift: bool) -> Option<String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, GetKeyboardLayout, MAPVK_VK_TO_VSC_EX, MapVirtualKeyExW, ToUnicodeEx};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let layout = GetKeyboardLayout(thread);
        let mut state = [0u8; 256];
        if shift {
            state[0x10] = 0x80;
        }
        // AltGr is reported as Ctrl + Alt.
        if GetAsyncKeyState(0xA5) as u16 & 0x8000 != 0 {
            state[0x11] = 0x80;
            state[0x12] = 0x80;
        }
        if GetKeyState(0x14) & 1 != 0 {
            state[0x14] = 0x01;
        }
        let scan = MapVirtualKeyExW(vk as u32, MAPVK_VK_TO_VSC_EX, Some(layout));
        let mut buf = [0u16; 8];
        // Flag 4: do not change the keyboard state (dead keys keep working in the game).
        let n = ToUnicodeEx(vk as u32, scan, &state, &mut buf, 4, Some(layout));
        if n <= 0 {
            return None;
        }
        let s = String::from_utf16_lossy(&buf[..n as usize]);
        (!s.chars().any(char::is_control)).then_some(s)
    }
}

fn spawn_decoder(rx: Receiver<(SoundEntry, PathBuf, PathBuf)>, tx: Sender<Decoded>) {
    let _ = std::thread::Builder::new().name("echo-ring-decoder".into()).spawn(move || {
        for (entry, file, key) in rx {
            let result = Sound::load_for(&file, &entry).map(Arc::new).map_err(|e| e.to_string());
            if tx.send(Decoded { id: entry.id, path: key, result }).is_err() {
                break;
            }
        }
    });
}

fn build_tray(muted: bool) -> Result<Tray, echo_ring::Error> {
    let settings = MenuItem::new(tr("Open Echo Ring"), true, None);
    let status = MenuItem::new(tr("Starting..."), false, None);
    let mute = CheckMenuItem::new(tr("Mute mic"), true, muted, None);
    let stop = MenuItem::new(tr("Stop all sounds"), true, None);
    let replay = MenuItem::new(tr("Save replay"), true, None);
    let replays = MenuItem::new(tr("Open replays folder"), true, None);
    let edit = MenuItem::new(tr("Edit settings (config.toml)"), true, None);
    let folder = MenuItem::new(tr("Open settings folder"), true, None);
    let reload = MenuItem::new(tr("Reload settings"), true, None);
    let quit = MenuItem::new(tr("Quit Echo Ring"), true, None);
    let menu = Menu::new();
    let sep = || PredefinedMenuItem::separator();
    for item in [
        &settings as &dyn tray_icon::menu::IsMenuItem,
        &status,
        &sep(),
        &mute,
        &stop,
        &sep(),
        &replay,
        &replays,
        &sep(),
        &edit,
        &folder,
        &reload,
        &sep(),
        &quit,
    ] {
        menu.append(item).map_err(|e| format!("tray menu: {e}"))?;
    }
    // The menu is shown by `show_tray_menu` on a right click, not by tray-icon: it puts the menu
    // at the cursor, where it can end up under the taskbar.
    let icon = TrayIconBuilder::new()
        .with_tooltip("Echo Ring")
        .with_icon(make_icon([80, 160, 255]))
        .build()
        .map_err(|e| format!("tray icon: {e}"))?;
    let menu_owner = unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WS_EX_TOOLWINDOW, WS_POPUP};
        CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), w!("Echo Ring menu"), WS_POPUP, 0, 0, 0, 0, None, None, None, None)
            .map_err(|e| format!("tray menu window: {e}"))?
    };
    Ok(Tray { icon, menu, menu_owner, settings, status, mute, stop, replay, replays, edit, folder, reload, quit })
}

/// The tray menu, always above the taskbar: at the cursor, but never lower than the top of the
/// taskbar (nor past its side when the taskbar is on the left / right), so it can't hide under it.
fn show_tray_menu(tray: &Tray) {
    use tray_icon::menu::ContextMenu;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
            let w = mi.rcWork;
            p.x = p.x.clamp(w.left, w.right - 1);
            p.y = p.y.clamp(w.top, w.bottom - 1);
        }
        let pos = tray_icon::menu::dpi::Position::Physical(tray_icon::menu::dpi::PhysicalPosition::new(p.x, p.y));
        tray.menu.show_context_menu_for_hwnd(tray.menu_owner.0 as isize, Some(pos));
    }
}

/// The Echo Ring mark in the given colour (blue, red when muted, grey when the audio is down).
fn make_icon(rgb: [u8; 3]) -> Icon {
    Icon::from_rgba(echo_ring::logo_rgba(32, rgb), 32, 32).expect("valid icon")
}

/// Create a starter config with the built-in chime on Ctrl+Alt+1.
fn first_run_setup(config_path: &Path, config_dir: &Path) -> Result<(), echo_ring::Error> {
    let sounds_dir = config_dir.join("sounds");
    std::fs::create_dir_all(&sounds_dir)?;
    let chime = sounds_dir.join("test-chime.wav");
    let c = Sound::test_chime();
    echo_ring::wav::write_wav_i16(std::io::BufWriter::new(std::fs::File::create(&chime)?), SAMPLE_RATE, 2, &c.samples)?;
    let mut cfg = Config::default();
    cfg.general.setup_done = false; // the window shows the setup wizard
    cfg.sounds.push(SoundEntry {
        id: "test-chime".into(),
        name: Some("Test chime".into()),
        path: "sounds/test-chime.wav".into(),
        volume: 1.0,
        hotkey: Some("Ctrl+Alt+1".into()),
        tags: vec!["test".into()],
        ..Default::default()
    });
    cfg.save(config_path)?;
    log!("first run: created {}", config_path.display());
    Ok(())
}

/// First start after the rename: copy `%APPDATA%\Soundwheel` (settings, sounds, replays)
/// to the new folder, and point absolute paths in config.toml at the copies.
fn migrate_from_soundwheel(new_dir: &Path) -> Option<PathBuf> {
    let old = PathBuf::from(std::env::var_os("APPDATA")?).join("Soundwheel");
    if new_dir.join("config.toml").exists() || !old.join("config.toml").exists() {
        return None;
    }
    copy_dir(&old, new_dir).ok()?;
    let cfg = new_dir.join("config.toml");
    if let Ok(text) = std::fs::read_to_string(&cfg) {
        let (o, n) = (old.to_string_lossy().into_owned(), new_dir.to_string_lossy().into_owned());
        // TOML may store the path with escaped backslashes ("C:\\Users\\...") or literally.
        let text = text.replace(&o.replace('\\', "\\\\"), &n.replace('\\', "\\\\")).replace(&o, &n);
        let _ = std::fs::write(&cfg, text);
    }
    Some(old)
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let target = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &target)?;
        } else {
            std::fs::copy(e.path(), target)?;
        }
    }
    Ok(())
}

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

fn short_name(device: &str) -> &str {
    // "Microphone (NVIDIA Broadcast)" -> "NVIDIA Broadcast"; "CABLE Input (VB-Audio ...)" -> "CABLE Input"
    if let (Some(a), Some(b)) = (device.find('('), device.rfind(')')) {
        let inner = &device[a + 1..b];
        let outer = device[..a].trim();
        if outer.to_lowercase().starts_with("microphone") || outer.to_lowercase().starts_with("micro") {
            return inner;
        }
        return outer;
    }
    device
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").chars().take(80).collect()
}

fn shell_open(file: &str, arg: Option<&Path>) {
    let file = HSTRING::from(file);
    let params = HSTRING::from(arg.map(|p| format!("\"{}\"", p.display())).unwrap_or_default());
    unsafe {
        ShellExecuteW(None, w!("open"), &file, &params, None, SW_SHOWNORMAL);
    }
}

fn message_box(text: &str, error: bool) {
    let style = MB_OK | if error { MB_ICONERROR } else { MB_ICONINFORMATION };
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("Echo Ring"), style);
    }
}

/// Open the settings window (its own process; it brings itself to the front if already open),
/// on a share link if there is one.
fn open_settings(link: Option<&str>) {
    match std::env::current_exe() {
        Ok(exe) => {
            if let Err(e) = std::process::Command::new(exe).arg("--settings").args(link.map(|l| ["--open-link", l]).into_iter().flatten()).spawn() {
                log!("cannot open settings: {e}");
            }
        }
        Err(e) => log!("cannot open settings: {e}"),
    }
}
