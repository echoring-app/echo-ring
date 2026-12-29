//! Ask a running Echo Ring tray app to play a sound id (as the window's ▶ does).
//!   cargo run --release --example ipc_play -- <sound id>
fn main() {
    let id = std::env::args().nth(1).unwrap_or_else(|| "no-such-sound".into());
    println!("delivered: {}", echo_ring::ipc::play(&id));
}
