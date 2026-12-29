//! Does quitting crash after the wheel and Quick Search were shown? Same order as the app: show both, hide
//! them, end their threads, leave. Fully transparent, so nothing appears on the screen.
//!   cargo run --release --example quit_check -- [main]     (main: also draw icons on the main thread)
use echo_ring::overlay::{Overlay, PageView, SlotView, Style};
use echo_ring::quicksearch::Item;
use echo_ring::search_overlay::{SearchOverlay, SearchStyle, SearchView};
use std::time::{Duration, Instant};

fn main() {
    let icons = ["act:stop", "act:last", "act:save:5:30", "om:1F3BA", "\u{1F525}"];
    let slots = icons.iter().map(|i| Some(SlotView { icon: Some(i.to_string()), label: "Test".into() })).collect();
    let items = icons.iter().map(|i| Item { id: "x".into(), label: "Test".into(), detail: String::new(), icon: Some(i.to_string()), hotkey: None, matched: vec![] }).collect();
    let wheel = Overlay::start().unwrap();
    let search = SearchOverlay::start().unwrap();
    wheel.open(std::sync::Arc::new(vec![PageView { slots, ..Default::default() }]), Style { opacity: 0.0, ..Style::classic(200, [79, 163, 255]) }, Instant::now());
    let style = SearchStyle { theme: echo_ring::wheel::theme("midnight"), accent: [79, 163, 255], opacity: 0.0, size: 1.0, position: 0, rows: 5 };
    search.show(SearchView { items, numbers: true, ..Default::default() }, style);
    std::thread::sleep(Duration::from_millis(400));
    if std::env::args().any(|a| a == "main") {
        assert!(icons.iter().all(|i| echo_ring::emoji::render(i, 64).is_some()));
    }
    wheel.close();
    search.hide();
    std::thread::sleep(Duration::from_millis(50));
    drop((wheel, search));
}
