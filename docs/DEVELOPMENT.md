# Echo Ring: development notes

How the engine works, the test tools, and what was measured. The user guide is the [README](../README.md).

## Test tools

- `EchoRing.exe --settings --shot out.bmp [--size 1180x760] [--tab wheel] [--select id]`: saves a picture of the
  window, drawn off the screen. Set `APPDATA` to a copy and `ECHO_RING_INSTANCE` to keep it away from the real app.
- `echo-ring-cli` drives the audio engine from a terminal: `devices`, `selftest` (listens to
  CABLE Output and checks that mic and sound arrive without clipping), `run [FILES]`, `chime`, `config`.
- `cargo run --release --example <name>`: `hotkey_test` (presses a hotkey with SendInput and times
  the sound on CABLE Output), `wheel_test` (holds Mouse4, aims, screenshots the overlay),
  `replay_test` (records CABLE Input by loopback while playing a chime into it, saves and decodes
  the MP3), `capture_test`, `decode`, `probe`, `logo`, `search_shot` (draws the Quick Search box
  to a BMP; add `bench` to time the search and a redraw).
- `ECHO_RING_INSTANCE=Test` lets a second copy run next to the real one (use another `APPDATA`).
- `tools/soak.ps1` watches the CPU, memory and handles of running copies for hours.

## How the engine works

- 48 kHz float32 inside. Clips (MP3, WAV, OGG/Vorbis, Opus, FLAC) are decoded with `symphonia` and
  converted to 48 kHz stereo with a 128-tap sinc resampler (`rubato`).
- A sound is at most 15 minutes long (10 with effects). The limit holds while decoding, because a
  small file can unfold into gigabytes. Sounds from links and `.echoring` files are decoded once
  before they are shown, and refused if one of them is over the limit.
- The virtual-mic output callback is the real-time thread: it pulls the mic from a lock-free
  ring buffer, mixes up to 8 clips, and runs a stereo-linked soft limiter with a -1 dBFS ceiling.
  It never allocates or locks. Finished clips are freed on another thread.
- Every device runs on its own clock, so the mic and headphone paths each go through a small
  adaptive sinc resampler (±0.4 %) that keeps their buffers at a few milliseconds. Long sessions
  don't crackle and latency doesn't creep up. The same stage converts 44.1 kHz mics to 48 kHz.
- If a device disappears (USB unplugged, driver restart), the engine rebuilds its streams every
  2 seconds until it is back. A missing mic or headphone output is picked up as soon as it shows up.
- The replay recorder keeps the last seconds in memory only. While the mic is muted it keeps
  silence instead of the mic. WASAPI loopback sends nothing while the PC is silent, so the
  recorder fills those gaps with silence too.
- Each recording session runs on a fresh thread with multithreaded COM: after some device changes, a
  thread that already used WASAPI can no longer open a stream (`RPC_E_CHANGED_MODE`).
- MP3 encoding uses LAME through the `mp3lame-encoder` crate, which builds LAME (LGPL) into the exe.
  See [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md) for what that means for the licence.
- Echo Ring does not use exclusive-fullscreen overlays, DLL injection or game hooks.

## Measurements

Taken during development on one Windows 11 PC with VB-Cable. The version is the one that was measured;
later versions can differ a little.

### Audio and latency (early versions)

| Check | Result |
| --- | --- |
| Mic and chime arrive on CABLE Output | yes (`selftest`) |
| 8 clips at 200 % at once | peak -1.00 dBFS out of Echo Ring, no clipping |
| Mic latency added by Echo Ring | 19 to 26 ms, usually 19 |
| Hotkey to sound on CABLE Output (includes the VB-Cable driver) | 100 to 120 ms, same as a direct play command |
| Wheel open time (key press to first frame) | 2 to 12 ms |
| Saving a 5 s replay: copy from memory, then encode and write | 0.2 ms, then 12 to 14 ms in the background |
| Settings window open (its own process) | 33 to 47 MB |

The mic latency is Echo Ring's buffer plus the 10 ms WASAPI output buffer. It varies by run because the
mic and the cable tick on independent 10 ms clocks. VB-Cable's driver adds its own buffer on
top (WASAPI reports about 40 ms for the whole cable output); you can lower that in the VB-Cable
control panel.

### Tray app, idle

30 s average with few sounds. The two rows of a pair were measured in the same session; the pairs are not
comparable with each other, because the PC was busier during the second.

| Version | CPU (one core) | Private memory |
| --- | --- | --- |
| 0.6 | 0.73 % | 10.1 MB |
| 0.7 | 0.42 % | 10.7 MB |
| 0.7 (second session) | 1.61 % | 10.8 MB |
| 0.8 | 1.35 % | 10.1 MB |

### Quick Search (0.9)

Quick Search costs nothing while closed: its window thread sleeps in `GetMessage` and the
input hooks only check one flag. While open, work happens only on a key press, on its own thread:

| Step | Time |
| --- | --- |
| Search 2,010 sounds (per key, tags on, actions on) | 2.5 ms |
| Redraw the box (shapes, text, icons, buffer) | 2.6 ms |

Measured with `search_shot bench`.

### 8 h endurance test (0.9.1)

`tools/soak.ps1` with two copies: one in normal use and then idle, and a silent one that played a random
sound every 30 s (952 plays). Sampled every minute.

| | Normal use | Playing all the time |
| --- | --- | --- |
| Crashes / exits | 0 | 0 |
| CPU (one core), average / max | 0.49 % / 2.7 % | 0.51 % / 2.2 % |
| Private memory, start / end / max | 72 / 74 / 74 MB | 70 / 76 / 80 MB |
| Handles, start / end | 341 / 343 | 344 / 306 |
| GDI / USER objects, max | 8 / 30 | 8 / 30 |

Memory, handles and GDI/USER objects stay flat. Most of the memory is the cache of decoded sounds, capped by
`cache_mb` (64 MB in this test).
