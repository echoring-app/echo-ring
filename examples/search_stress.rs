//! Runs Quick Search over a real config.toml with many queries and draws every result list
//! (looking for a crash or a slow case):
//!   cargo run --release --example search_stress -- "%APPDATA%\Echo Ring"
use echo_ring::config::Config;
use echo_ring::quicksearch::{EmptyShows, Options, search};
use echo_ring::search_overlay::{SearchStyle, SearchView, render_offscreen};
use echo_ring::stats::PlayStats;

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("config folder"));
    let cfg = Config::load(&dir.join("config.toml")).expect("config");
    let stats = PlayStats::load(&PlayStats::path(&dir));
    let opt = Options { search_tags: true, search_files: true, include_actions: true, empty: EmptyShows::Favorites, empty_actions: true, limit: 200 };
    let style = SearchStyle { theme: echo_ring::wheel::theme(&cfg.wheel.theme), accent: [79, 163, 255], opacity: 0.95, size: 1.0, position: 0, rows: 8 };
    let mut queries: Vec<String> = vec![String::new()];
    for s in &cfg.sounds {
        let l: Vec<char> = s.label().chars().collect();
        for n in 1..=l.len().min(8) {
            queries.push(l[..n].iter().collect());
        }
    }
    for c in 'a'..='z' {
        queries.push(c.to_string());
        queries.push(format!("{c}{c}"));
    }
    queries.extend(["é", "ç", " ", "  a", "1", "-", "_", "'", "\u{1F600}"].map(String::from));
    queries.sort();
    queries.dedup();
    let mut worst = (0.0, String::new());
    for q in &queries {
        eprint!("\r{q:20}");
        let t = std::time::Instant::now();
        let items = search(&cfg, &stats, q, &opt, &|s| s.to_string());
        let n = items.len();
        for scroll in [0usize, n.saturating_sub(3)] {
            let view = SearchView { query: q.clone(), placeholder: "x".into(), items: items.clone(), selected: scroll, scroll, counter: if n == 0 { String::new() } else { format!("1 / {n}") }, empty_text: "none".into(), hints: "hints".into(), numbers: true };
            render_offscreen(&view, &style);
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if ms > worst.0 {
            worst = (ms, q.clone());
        }
    }
    eprintln!();
    println!("{} queries ok, slowest {:.1} ms for {:?}", queries.len(), worst.0, worst.1);
}
