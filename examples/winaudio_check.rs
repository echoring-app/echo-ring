//! Checks the Windows sound-settings calls without changing anything: makes the
//! current default devices the default again and sets their volume to what it is.
fn main() {
    use echo_ring::winaudio::*;
    for render in [true, false] {
        let kind = if render { "playback" } else { "recording" };
        let Some(d) = default_endpoint(render) else {
            println!("{kind}: no default device");
            continue;
        };
        let v = volume(&d.id);
        println!("{kind} default: {} (volume {:?})", d.name, v);
        println!("  set as default again: {:?}", set_default_endpoint(&d.id));
        if let Some(v) = v {
            println!("  volume set to the same {v:.2}: {:?}", set_volume(&d.id, v));
        }
        println!("  still default: {}", default_endpoint(render).is_some_and(|x| x.id == d.id));
    }
    for e in endpoints(true).iter().chain(endpoints(false).iter()).filter(|e| is_cable(e)) {
        println!("cable device: {} volume {:?}", e.name, volume(&e.id));
    }
}
