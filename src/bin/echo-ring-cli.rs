//! Echo Ring M1 test CLI: mixes your mic with sound clips into the virtual mic.
//!
//!   echo-ring-cli devices
//!   echo-ring-cli run [options] [FILE ...]
//!   echo-ring-cli selftest [options]
//!   echo-ring-cli chime OUT.wav
//!   echo-ring-cli denoise IN OUT.wav [--strength X] [--level] [--studio] [--studio-strength X]
//!   echo-ring-cli config

use std::io::BufRead;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use echo_ring::config::Config;
use echo_ring::engine::{self, Engine, EngineSettings, MeterSnapshot};
use echo_ring::sound::Sound;
use echo_ring::{Error, SAMPLE_RATE, to_dbfs};

const HELP: &str = "\
Echo Ring M1 - audio engine test tool

USAGE:
  echo-ring-cli devices                 List audio inputs and outputs
  echo-ring-cli run [OPTIONS] [FILE...] Mix your mic + sounds into the virtual mic
  echo-ring-cli selftest [OPTIONS]      Check the mix arrives in VB-Cable and never clips
  echo-ring-cli chime OUT.wav           Write the built-in test sound to a WAV file
  echo-ring-cli denoise IN OUT.wav      Clean a recording the way noise reduction cleans the mic
                                        (--strength 0.0 - 1.0, default 1.0; --level: auto level,
                                        --studio: studio voice, --studio-strength 0.0 - 1.0)
  echo-ring-cli config                  Show the config file path and contents

OPTIONS (override config.toml):
  --mic NAME           Capture device (part of the name is enough), or \"default\"
  --out NAME           Virtual-mic output (default \"CABLE Input\")
  --monitor NAME       Headphones for the sounds, \"default\" or \"none\"
  --mic-volume X       0.0 - 2.0
  --sounds-volume X    0.0 - 2.0 (sounds into the virtual mic)
  --monitor-volume X   0.0 - 2.0 (sounds into your headphones)
  --every SECS         run: play sound 1 automatically every SECS seconds
  --duration SECS      run: quit after SECS seconds
  --config PATH        Use another config file

While `run` is going, type a command and press Enter:
  <Enter> or 1..9  play sound 1..9 (sound 1 is the built-in chime if no FILE is given)
  t                play the built-in chime
  s                stop all sounds
  m                mute / unmute the mic
  q                quit
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("devices") => cmd_devices(),
        Some("run") => cmd_run(&args[1..]),
        Some("selftest") => cmd_selftest(&args[1..]),
        Some("chime") => cmd_chime(&args[1..]),
        Some("denoise") => cmd_denoise(&args[1..]),
        Some("config") => cmd_config(&args[1..]),
        Some("-h") | Some("--help") | Some("help") | None => {
            print!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("unknown command \"{other}\" (try --help)").into()),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

struct Opts {
    settings: EngineSettings,
    files: Vec<PathBuf>,
    every: Option<f32>,
    duration: Option<f32>,
}

fn parse_opts(args: &[String]) -> Result<Opts, Error> {
    let mut config_path = Config::default_path();
    // First pass: find --config so the file is loaded before overrides apply.
    for w in args.windows(2) {
        if w[0] == "--config" {
            config_path = PathBuf::from(&w[1]);
        }
    }
    let cfg = Config::load(&config_path)?;
    let mut s = EngineSettings::from(&cfg.audio);
    let mut files = Vec::new();
    let mut every = None;
    let mut duration = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| -> Result<String, Error> {
            it.next().cloned().ok_or_else(|| format!("{name} needs a value").into())
        };
        let num = |v: String| -> Result<f32, Error> { v.parse::<f32>().map_err(|_| format!("not a number: {v}").into()) };
        match a.as_str() {
            "--mic" => s.mic_input = val("--mic")?,
            "--out" => s.mix_output = val("--out")?,
            "--monitor" => s.monitor_output = val("--monitor")?,
            "--mic-volume" => s.mic_volume = num(val(a)?)?.clamp(0.0, 2.0),
            "--sounds-volume" => s.sounds_volume = num(val(a)?)?.clamp(0.0, 2.0),
            "--monitor-volume" => s.monitor_volume = num(val(a)?)?.clamp(0.0, 2.0),
            "--every" => every = Some(num(val(a)?)?.max(0.5)),
            "--duration" => duration = Some(num(val(a)?)?),
            "--config" => {
                val(a)?;
            }
            x if x.starts_with("--") => return Err(format!("unknown option {x}").into()),
            f => files.push(PathBuf::from(f)),
        }
    }
    Ok(Opts { settings: s, files, every, duration })
}

fn cmd_devices() -> Result<(), Error> {
    let d = engine::list_devices()?;
    let mark = |name: &str, def: &Option<String>| if def.as_deref() == Some(name) { "  (default)" } else { "" };
    println!("Inputs (use with --mic):");
    for n in &d.inputs {
        println!("  {n}{}", mark(n, &d.default_input));
    }
    println!("\nOutputs (use with --out / --monitor):");
    for n in &d.outputs {
        println!("  {n}{}", mark(n, &d.default_output));
    }
    let has_cable = d.outputs.iter().any(|n| n.to_lowercase().contains("cable input"));
    println!();
    if has_cable {
        println!("VB-Audio Virtual Cable found: in Discord pick \"CABLE Output\" as your input device.");
    } else {
        println!("VB-Audio Virtual Cable NOT found. Get it at https://vb-audio.com/Cable/ (install as admin, reboot).");
    }
    Ok(())
}

fn print_status(engine: &Engine) {
    let st = engine.status();
    println!("Mic       : {}  [{}]", st.mic.as_deref().unwrap_or("(none)"), st.mic_format);
    println!("Virtual mic: {}  [{}]", st.mix.as_deref().unwrap_or("(none)"), st.mix_format);
    println!("Monitor   : {}", st.monitor.as_deref().unwrap_or("(none)"));
    for w in &st.warnings {
        println!("warning: {w}");
    }
}

fn meter_line(m: &MeterSnapshot, muted: bool) -> String {
    format!(
        "mic {:>6.1} dBFS{} | mix {:>6.1} dBFS | limiter {:>4.1} dB | voices {} | mic latency added {:>4.1} ms (cable driver {:.0} ms) | underruns mic {} monitor {}",
        to_dbfs(m.mic_peak),
        if muted { " (MUTED)" } else { "" },
        to_dbfs(m.mix_peak),
        to_dbfs(m.limiter_gain.max(1e-6)),
        m.voices,
        m.added_mic_latency_ms(),
        m.mix_output_ms,
        m.mic_underruns, m.monitor_underruns,
    )
}

fn load_sounds(files: &[PathBuf]) -> Result<Vec<Arc<Sound>>, Error> {
    let mut sounds = Vec::new();
    for f in files {
        let t = Instant::now();
        let s = Sound::load(f)?;
        println!(
            "Loaded {} ({:.1} s, {:.1} MB) in {} ms",
            s.name,
            s.duration_secs(),
            s.memory_bytes() as f32 / 1_048_576.0,
            t.elapsed().as_millis()
        );
        sounds.push(Arc::new(s));
    }
    if sounds.is_empty() {
        sounds.push(Arc::new(Sound::test_chime()));
    }
    Ok(sounds)
}

fn cmd_run(args: &[String]) -> Result<(), Error> {
    let opts = parse_opts(args)?;
    let sounds = load_sounds(&opts.files)?;
    let chime = Arc::new(Sound::test_chime());
    let engine = Engine::start(opts.settings)?;
    print_status(&engine);
    println!("\nSounds:");
    for (i, s) in sounds.iter().enumerate().take(9) {
        println!("  {} = {}", i + 1, s.name);
    }
    println!("\nRunning. Type 1-9 / t / s / m / q and press Enter. In Discord, select \"CABLE Output\" as input.\n");

    let (line_tx, line_rx) = crossbeam_channel::unbounded::<String>();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            if line_tx.send(line).is_err() {
                break;
            }
        }
    });

    let start = Instant::now();
    let mut next_auto = opts.every.map(|_| Instant::now() + Duration::from_secs(1));
    let mut next_meter = Instant::now() + Duration::from_secs(1);
    loop {
        if opts.duration.is_some_and(|d| start.elapsed().as_secs_f32() >= d) {
            break;
        }
        if let (Some(at), Some(every)) = (next_auto, opts.every) {
            if Instant::now() >= at {
                engine.play(sounds[0].clone(), 1.0);
                next_auto = Some(at + Duration::from_secs_f32(every));
            }
        }
        if Instant::now() >= next_meter {
            println!("{}", meter_line(&engine.meters(), engine.mic_muted()));
            if let Some(e) = engine.status().last_error {
                println!("device problem: {e} (reconnecting automatically)");
            }
            next_meter += Duration::from_secs(1);
        }
        match line_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => {
                let cmd = line.trim().to_lowercase();
                match cmd.as_str() {
                    "" => engine.play(sounds[0].clone(), 1.0),
                    "t" => engine.play(chime.clone(), 1.0),
                    "s" => engine.stop_all(),
                    "m" => {
                        engine.set_mic_muted(!engine.mic_muted());
                        println!("mic {}", if engine.mic_muted() { "muted" } else { "live" });
                    }
                    "q" | "quit" | "exit" => break,
                    n => match n.parse::<usize>() {
                        Ok(i) if i >= 1 && i <= sounds.len() => engine.play(sounds[i - 1].clone(), 1.0),
                        _ => println!("? unknown command \"{n}\""),
                    },
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                // stdin closed (e.g. started without a console): keep running until --duration.
                if opts.duration.is_none() && opts.every.is_none() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    drop(engine);
    println!("Stopped.");
    Ok(())
}

fn cmd_chime(args: &[String]) -> Result<(), Error> {
    let out = args.first().ok_or("usage: echo-ring-cli chime OUT.wav")?;
    let c = Sound::test_chime();
    let f = std::fs::File::create(out).map_err(|e| format!("cannot create {out}: {e}"))?;
    echo_ring::wav::write_wav_i16(std::io::BufWriter::new(f), SAMPLE_RATE, 2, &c.samples)?;
    println!("Wrote {out} ({:.1} s)", c.duration_secs());
    Ok(())
}

fn cmd_denoise(args: &[String]) -> Result<(), Error> {
    let (input, out) = match args {
        [i, o, ..] => (i, o),
        _ => return Err("usage: echo-ring-cli denoise IN OUT.wav [--strength X] [--level] [--studio]".into()),
    };
    let mut strength = 1.0;
    let mut voice = echo_ring::config::VoiceConfig::default();
    let mut rest = args[2..].iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--strength" => {
                let v = rest.next().ok_or("--strength needs a number")?;
                strength = v.parse::<f32>().map_err(|_| format!("not a number: {v}"))?;
            }
            "--level" => voice.auto_level = true,
            "--studio" => voice.studio = true,
            "--studio-strength" => {
                let v = rest.next().ok_or("--studio-strength needs a number")?;
                voice.studio_strength = v.parse::<f32>().map_err(|_| format!("not a number: {v}"))?;
            }
            other => return Err(format!("unknown option \"{other}\"").into()),
        }
    }
    let s = Sound::load(std::path::Path::new(input))?;
    let mono: Vec<f32> = s.samples.chunks_exact(2).map(|f| 0.5 * (f[0] + f[1])).collect();
    let t = Instant::now();
    let mut clean = echo_ring::denoise::clean(&mono, strength)?;
    echo_ring::voice::enhance(&mut clean, voice);
    let took = t.elapsed().as_secs_f32();
    let f = std::fs::File::create(out).map_err(|e| format!("cannot create {out}: {e}"))?;
    echo_ring::wav::write_wav_i16(std::io::BufWriter::new(f), SAMPLE_RATE, 1, &clean)?;
    println!("Wrote {out} ({:.1} s, cleaned in {took:.2} s = {:.1} % of one core)", s.duration_secs(), 100.0 * took / s.duration_secs());
    Ok(())
}

fn cmd_config(args: &[String]) -> Result<(), Error> {
    let path = args
        .windows(2)
        .find(|w| w[0] == "--config")
        .map(|w| PathBuf::from(&w[1]))
        .unwrap_or_else(Config::default_path);
    let cfg = Config::load(&path)?;
    if !path.exists() {
        cfg.save(&path)?;
        println!("Created {} with default settings.\n", path.display());
    } else {
        println!("{}\n", path.display());
    }
    print!("{}", cfg.to_toml()?);
    Ok(())
}

// ---------------------------------------------------------------------------
// Self-test: listen to the other end of the virtual cable.

fn cmd_selftest(args: &[String]) -> Result<(), Error> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    let opts = parse_opts(args)?;
    let engine = Engine::start(opts.settings.clone())?;
    print_status(&engine);
    let st = engine.status();
    let mix_name = st.mix.clone().unwrap_or_default();
    let listen_name = mix_name.replace("CABLE Input", "CABLE Output").replace("CABLE In ", "CABLE Out ");

    // Capture what Discord would hear.
    let host = cpal::default_host();
    let dev = host
        .input_devices()
        .map_err(|e| e.to_string())?
        .find(|d| d.description().map(|x| x.name() == listen_name).unwrap_or(false))
        .ok_or_else(|| format!("cannot find \"{listen_name}\" to listen to the cable"))?;
    let sc = dev.default_input_config().map_err(|e| e.to_string())?;
    if sc.sample_format() != cpal::SampleFormat::F32 {
        return Err(format!("unexpected cable format {}", sc.sample_format()).into());
    }
    let (tx, rx) = crossbeam_channel::unbounded::<(Instant, f32)>();
    let stream = dev
        .build_input_stream::<f32, _, _>(
            sc.config(),
            move |data: &[f32], _| {
                let peak = data.iter().fold(0.0f32, |m, x| m.max(x.abs()));
                let _ = tx.send((Instant::now(), peak));
            },
            |e| eprintln!("listen error: {e}"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    println!("\nListening on \"{listen_name}\" ({} Hz). Speak into your mic for the first 3 seconds...", sc.sample_rate());

    let collect = |rx: &crossbeam_channel::Receiver<(Instant, f32)>, secs: f32| -> Vec<(Instant, f32)> {
        let end = Instant::now() + Duration::from_secs_f32(secs);
        let mut v = Vec::new();
        while Instant::now() < end {
            if let Ok(x) = rx.recv_timeout(Duration::from_millis(20)) {
                v.push(x);
            }
        }
        v
    };
    let peak_of = |v: &[(Instant, f32)]| v.iter().fold(0.0f32, |m, x| m.max(x.1));

    // 1. Mic only.
    let _ = collect(&rx, 0.5); // let buffers settle
    let mut mic_meter = 0.0f32;
    let mut lat = Vec::new();
    let t_end = Instant::now() + Duration::from_secs(3);
    let mut mic_blocks = Vec::new();
    while Instant::now() < t_end {
        mic_blocks.extend(collect(&rx, 0.1));
        let m = engine.meters();
        mic_meter = mic_meter.max(m.mic_peak);
        lat.push(m.added_mic_latency_ms());
    }
    let cable_mic_peak = peak_of(&mic_blocks);

    // 2. Chime: does it arrive, how fast?
    while rx.try_recv().is_ok() {}
    let t_play = Instant::now();
    engine.play(Arc::new(Sound::test_chime()), 1.0);
    let mut chime_blocks = Vec::new();
    let mut engine_chime_peak = 0.0f32;
    for _ in 0..12 {
        chime_blocks.extend(collect(&rx, 0.1));
        engine_chime_peak = engine_chime_peak.max(engine.meters().mix_peak);
    }
    let chime_peak = peak_of(&chime_blocks);
    let cable_gain_db = to_dbfs(chime_peak) - to_dbfs(engine_chime_peak);
    let onset = chime_blocks
        .iter()
        .find(|(_, p)| *p > cable_mic_peak.max(0.02) * 1.5)
        .map(|(t, _)| t.duration_since(t_play).as_secs_f32() * 1000.0);

    // 3. Limiter: 8 chimes at 200 % on top of each other = about +12 dB over full scale.
    engine.set_sounds_volume(2.0);
    let loud = Arc::new(Sound::test_chime());
    for _ in 0..8 {
        engine.play(loud.clone(), 2.0);
    }
    let mut loud_blocks = Vec::new();
    let mut min_lim = 1.0f32;
    let mut engine_loud_peak = 0.0f32;
    for _ in 0..12 {
        loud_blocks.extend(collect(&rx, 0.1));
        let m = engine.meters();
        min_lim = min_lim.min(m.limiter_gain);
        engine_loud_peak = engine_loud_peak.max(m.mix_peak);
    }
    let loud_peak = peak_of(&loud_blocks);
    let m = engine.meters();
    drop(stream);

    // Skip the first half: the buffer is still settling right after start-up.
    let settled = &lat[lat.len() / 2..];
    let avg_lat = settled.iter().sum::<f32>() / settled.len().max(1) as f32;
    let ceiling = echo_ring::limiter::DEFAULT_CEILING;
    let ok_chime = chime_peak > 0.2;
    // Judge the limiter on our own output (the cable's Windows volume may lower it further).
    let ok_limit = engine_loud_peak <= ceiling * 1.0001 && loud_peak <= ceiling * 1.01;
    let ok_lat = avg_lat < 20.0;

    println!("\nResults");
    println!(
        "  Mic          : engine mic peak {:.1} dBFS, cable peak {:.1} dBFS{}",
        to_dbfs(mic_meter),
        to_dbfs(cable_mic_peak),
        if mic_meter < 0.003 { "  (mic was silent: speak during the test to check it)" } else { "" }
    );
    println!(
        "  Chime        : cable peak {:.1} dBFS, heard {} ms after the play command  [{}]",
        to_dbfs(chime_peak),
        onset.map(|x| format!("{x:.0}")).unwrap_or("?".into()),
        if ok_chime { "PASS" } else { "FAIL" }
    );
    println!(
        "  Limiter      : 8 chimes at 200% -> engine peak {:.2} dBFS (ceiling -1.00), cable peak {:.2} dBFS, max gain reduction {:.1} dB  [{}]",
        to_dbfs(engine_loud_peak),
        to_dbfs(loud_peak),
        -to_dbfs(min_lim.max(1e-6)),
        if ok_limit { "PASS" } else { "FAIL" }
    );
    if cable_gain_db < -1.0 {
        println!(
            "  Note         : the cable plays {:.1} dB quieter than Echo Ring sends. Set \"CABLE Input\" (Playback) and \
             \"CABLE Output\" (Recording) to 100 in Windows Sound settings.",
            -cable_gain_db
        );
    }
    println!(
        "  Mic latency  : {avg_lat:.1} ms added by Echo Ring (mic buffer {:.1} + {:.0} ms output buffer)  [{}]",
        m.mic_fifo_ms,
        engine::OUTPUT_BUFFER_MS,
        if ok_lat { "PASS" } else { "FAIL" },
    );
    println!(
        "                 WASAPI reports {:.1} ms in total on the cable output, most of it the VB-Cable driver's own buffer",
        m.mix_output_ms
    );
    println!("  Underruns    : mic {}, monitor {}, mic overflows {}", m.mic_underruns, m.monitor_underruns, m.mic_overflows);
    drop(engine);
    if ok_chime && ok_limit && ok_lat {
        println!("\nSELFTEST PASSED");
        Ok(())
    } else {
        Err("selftest failed".into())
    }
}
