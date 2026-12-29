//! Picture of the Quick Search box (to check the look without a game):
//!   cargo run --release --example search_shot -- out.bmp [theme] [query]
use echo_ring::config::{Config, SoundEntry};
use echo_ring::quicksearch::{EmptyShows, Options, search};
use echo_ring::search_overlay::{SearchStyle, SearchView, render_offscreen};
use echo_ring::stats::PlayStats;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let theme = a.get(1).cloned().unwrap_or_else(|| "midnight".into());
    let query = a.get(2).cloned().unwrap_or_default();
    let mut cfg = Config::default();
    for (name, icon, tags, hk) in [
        ("Airhorn", Some("om:1F4EF"), "meme", Some("Ctrl+Alt+1")),
        ("Air raid siren", Some("om:1F6A8"), "alarm", None),
        ("Bruh", None, "meme", None),
        ("Sad trombone", Some("om:1F3BA"), "fail", None),
        ("Victory fanfare", Some("gi:lorc/trophy"), "win", Some("Ctrl+Alt+2")),
        ("Rimshot", Some("om:1F941"), "joke", None),
        ("Éclair", Some("om:26A1"), "meteo", None),
        ("Wow", None, "meme", None),
        ("Applause", Some("om:1F44F"), "win", None),
        ("Air guitar", Some("om:1F3B8"), "music", None),
    ] {
        let id = cfg.unique_sound_id(name);
        cfg.sounds.push(SoundEntry { id, name: Some(name.into()), path: "x.mp3".into(), icon: icon.map(String::from), tags: vec![tags.into()], hotkey: hk.map(String::from), favorite: true, ..Default::default() });
    }
    let mut stats = PlayStats::default();
    for _ in 0..12 {
        stats.record(&cfg.sounds[0].id);
    }
    let opt = Options { search_tags: true, search_files: false, include_actions: true, empty: EmptyShows::Favorites, empty_actions: true, limit: 200 };
    let items = search(&cfg, &stats, &query, &opt, &|s| s.to_string());
    let n = items.len();
    let view = SearchView {
        query: query.clone(),
        placeholder: "Search a sound...".into(),
        items,
        selected: if query.is_empty() { 0 } else { 1.min(n.saturating_sub(1)) },
        scroll: 0,
        counter: if query.is_empty() { "Favourites".into() } else { format!("2 / {n}") },
        empty_text: "No match".into(),
        hints: "\u{2191}\u{2193} move   Enter for everyone   Shift+Enter only me   1-9   Esc close".into(),
        numbers: true,
    };
    let style = SearchStyle { theme: echo_ring::wheel::theme(&theme), accent: [79, 163, 255], opacity: 0.95, size: 1.0, position: 0, rows: 8 };
    let (w, h, rgba) = render_offscreen(&view, &style);
    if a.get(3).is_some_and(|x| x == "bench") {
        // Search time with a big board, and the cost of one redraw (what each key press does).
        let mut big = cfg.clone();
        for i in 0..2000 {
            let mut s = cfg.sounds[i % cfg.sounds.len()].clone();
            s.id = format!("s{i}");
            s.name = Some(format!("{} {i}", s.label()));
            big.sounds.push(s);
        }
        let t = std::time::Instant::now();
        for q in ["a", "ai", "air", "airh", "airho", "bru", "zzz", "vic fan"] {
            std::hint::black_box(search(&big, &stats, q, &opt, &|s| s.to_string()));
        }
        println!("search, 2010 sounds: {:.2} ms per key", t.elapsed().as_secs_f64() * 1000.0 / 8.0);
        let t = std::time::Instant::now();
        for _ in 0..20 {
            std::hint::black_box(render_offscreen(&view, &style));
        }
        println!("redraw (incl. window buffer setup): {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / 20.0);
    }
    // On a grey-green "game" background.
    let mut b = Vec::new();
    b.extend_from_slice(b"BM");
    for v in [54 + w * h * 4, 0, 54, 40, w, h] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    b.extend_from_slice(&[0u8; 24]);
    let bg = [70u32, 88, 76];
    for y in (0..h).rev() {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let al = rgba[i + 3] as u32;
            let c = |k: usize| (rgba[i + k] as u32 + bg[k] * (255 - al) / 255).min(255) as u8;
            b.extend_from_slice(&[c(2), c(1), c(0), 255]);
        }
    }
    std::fs::write(&a[0], b).unwrap();
}
