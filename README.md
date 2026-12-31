# Echo Ring: free, open-source soundboard for Windows, Discord and games

[![Latest version](https://img.shields.io/github/v/release/echoring-app/echo-ring?label=version&color=2f6feb)](https://github.com/echoring-app/echo-ring/releases/latest)
[![Open source](https://img.shields.io/badge/open%20source-yes-2ea44f)](#build-from-source)
[![Licence: GPL 3.0](https://img.shields.io/badge/licence-GPL%203.0-4f83ff)](LICENSE)
[![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078d4)](#download)
[![Works with Discord](https://img.shields.io/badge/works%20with-Discord-5865f2?logo=discord&logoColor=white)](#3-point-discord-or-your-game-at-the-virtual-mic)
[![Free, no account](https://img.shields.io/badge/free-no%20account-8a63d2)](#what-makes-echo-ring-different)
[![Languages: English and French](https://img.shields.io/badge/languages-English%20%7C%20French-e07b39)](#set-up-5-minutes)
[![Made with Rust](https://img.shields.io/badge/made%20with-Rust-b7410e?logo=rust&logoColor=white)](#build-from-source)

**[Visit the Echo Ring website](https://echoring-app.github.io/echo-ring/)**

Echo Ring mixes your microphone with your sounds and sends the result to a virtual microphone. Pick that
microphone in Discord or in your game, and your friends hear your voice and your sounds together. You hear
the sounds in your headphones too.

https://github.com/user-attachments/assets/6876f167-ef76-4fe4-97f6-9edd3e21a4d6

- **Hotkeys**: a key or mouse button for each sound, anywhere in Windows.
- **Radial wheel**: hold a key over your game, aim with the mouse, release to play.
- **Quick Search**: press Ctrl+Space in game, type a few letters, press Enter.
- **Replays**: one key saves the last seconds of what your PC plays and adds them to your sounds.
- **Your voice**: noise reduction, automatic level, and live voices (robot, radio, deep, high, echo).
- **Sharing**: encrypted private links, and public sounds to browse and add.

## Download

**[Download Echo Ring for Windows](https://github.com/echoring-app/echo-ring/releases/latest/download/EchoRing-win64.zip)** (zip, Windows 10 or 11, 64-bit)

1. Unzip it anywhere, for example in *Documents*. There is no installer.
2. Run `EchoRing.exe` and follow the setup guide.

Echo Ring is not code-signed, so Windows may show *Windows protected your PC* the first time. If you
downloaded it from this page, click *More info*, then *Run anyway*. The SHA-256 of the zip is on the
[release page](https://github.com/echoring-app/echo-ring/releases/latest), and you can also [build it yourself](#build-from-source).

**Virus check:** each release is checked by dozens of antivirus programs on VirusTotal. The reports are linked in the
[notes of the latest release](https://github.com/echoring-app/echo-ring/releases/latest).

To remove it: turn off *Start Echo Ring with Windows* in the settings, quit it from the tray icon and delete the
folder. Your settings are in `%APPDATA%\Echo Ring`.

## What makes Echo Ring different

Looking for an alternative to **Voicemod** or **Resanance**? Echo Ring
is a good free choice, built around playing sounds without leaving your game:

- **Two ways to play without remembering hotkeys.** The wheel holds up to 10 pages of 6 to 14 sounds, and
  Quick Search finds any sound from a few letters.
- **Replays become sounds.** What just happened in your game or call is saved as an MP3, ready to play back,
  trim, or put on the wheel.
- **Private links are really private.** Sounds are encrypted on your PC before the upload. Even the admin of the
  service [can't listen to them](#online-sharing-and-your-data).
- **Free, with nothing to unlock.** Open source (GPL 3.0), with no account, no ads and no paid version.
- **Light.** Under 1 % of one CPU core while it waits in the tray (measured on one PC), and about 10 MB of memory plus up to 64 MB for sounds kept
  ready to play. Nothing is injected into your games.

Good to know: Echo Ring is for Windows only, and needs the free VB-CABLE driver, which the setup guide installs with you.

*Echo Ring is not affiliated with these products. Their names belong to their owners.*

## Contents

- [Set up (5 minutes)](#set-up-5-minutes)
- [Using Echo Ring](#using-echo-ring)
- [Online sharing and your data](#online-sharing-and-your-data)
- [Troubleshooting](#troubleshooting)
- [Build from source](#build-from-source)
- [Credits and licence](#credits-and-licence)

## Set up (5 minutes)

### 1. Follow the setup guide

The first time you run `EchoRing.exe`, a short guide opens:

1. **Language**: English or French.
2. **VB-Audio Virtual Cable** (free), which creates the virtual microphone. If it is missing, click
   *Install VB-Cable for me*: Echo Ring downloads the official package from vb-audio.com and starts its setup.
   Click *Yes* on the Windows prompt, then *Install Driver*, and restart Windows when asked. Echo Ring then
   opens again where it stopped.
3. **Windows sound settings**: installing VB-Cable often makes the cable your default speakers and mic. The
   guide offers to put your previous devices back. Nothing changes until you click *Apply*.
4. **Your microphone**, **your headphones**, and the **Discord** settings. A live level
   meter and a test sound show that both work.

A short tour then shows the main buttons. The guide and the tour are both in *Settings → General* if you want them again.

To install VB-Cable yourself, download it from <https://vb-audio.com/Cable/>, unzip it, right-click
`VBCABLE_Setup_x64.exe` → **Run as administrator** → **Install Driver**, and restart.

### 2. Check the devices

Echo Ring stays in the system tray (the ring icon near the clock) when you close the window.
In **Settings → Audio**, check:

| Setting | Pick |
| --- | --- |
| Your microphone | *Windows default* or your mic |
| Virtual mic output | **CABLE Input (VB-Audio Virtual Cable)** |
| Your headphones | *Windows default* or your headset |

The **Live levels** meters show your mic and *what others hear*: talk, and both should move.
Switch on **Hear myself** in the bottom bar to hear your own mic in your headphones.

### 3. Point Discord or your game at the virtual mic

1. In Discord, open *User Settings → Voice & Video → Input Device* and pick **CABLE Output (VB-Audio Virtual Cable)**.
2. On the same page, choose the **Studio** input profile, or **Custom** with *Noise Suppression* and *Echo Cancellation*
   turned **off**. Otherwise Discord may filter your sounds out.
3. Click *Let's Check*, talk and play a sound: the meter moves for both.

*Settings → Audio → Check Discord* shows whether Discord uses the right microphone, with a picture of the right settings.

In a game with its own voice chat, choose **CABLE Output** as the microphone. If the game uses push-to-talk, turn on
**Push-to-talk** in *Settings → Audio* so Echo Ring holds the talk key while a sound plays. Some games, such as
Valorant, ignore keys pressed by a program: there, hold the key yourself.

## Using Echo Ring

### Sounds

![Echo Ring's sound library, with a sound's hotkey, volume and options on the right](docs/images/library.png)

- **Add sounds**: the *Add sounds* button, or drop MP3, WAV, OGG (Vorbis or Opus) or FLAC files on the window.
- **Play**: the triangle plays the sound for everyone, the **headphones** only for you.
- **Click a line** to open the sound: name, **icon** (about 5,400 to choose from, or a short text), **hotkey**,
  volume, *who hears it* (*Everyone*, *Mic only*, *Only me*), what happens when *pressed again* (*Overlap*,
  *Restart*, *Toggle*, *Hold to loop*) and tags. *Preview* plays it in your headphones only.
- **Lists on the left**: All sounds, Favourites, Recently played, Most played, Replays, and one list per tag.
  Click the star on a line to make it a favourite. *Sort by* orders the list by date, name, tag, plays or length.
- **Trim & fade**: drag the edges of the waveform to cut the start or end, and the round handles to fade.
  Click the waveform to listen from there; *Reset* brings the whole sound back.
- **Random sound**: in *Shortcuts*, give a hotkey to a tag (for example "meme") and it plays a random
  sound with that tag, never the same twice in a row.
- **Bottom bar**: *Stop*, two volumes for all sounds (*others* and *me*), the *Mic* switch, *Live voice*,
  *Noise reduction*, and *Same loudness*, which brings all sounds to about the same level.
- **Removed a sound by mistake?** Click *Undo* (or Ctrl+Z) within 12 seconds.

Each sound also has **effects**: speed, pitch, bass, fried (distortion), reverb and *Play backwards*. Trimming and
effects never change the file itself.

![The effects of a sound: speed, pitch, bass, fried and reverb](docs/images/effects.png)

### The wheel

![The wheel editor: a page of sounds on the left, the list of sounds to add on the right](docs/images/wheel.png)

1. In **Wheel**, click sounds in the list: each one goes in the next free slot. You can also drag sounds onto
   the wheel, or a slot onto another to swap them. Slots can hold **Stop all sounds**, **Last replay** or **Save replay** too.
2. In game, hold the wheel key (**Mouse3**, the mouse wheel click, by default), move the mouse towards a slot, and
   release. Releasing in the centre plays nothing.
3. While it is open, **left and right click** or the mouse wheel change page. Those clicks don't reach the game.

You can choose the keys, 6 to 14 slots per page, up to 10 pages, a hotkey per page, six themes (Midnight, Glass, Neon,
Light, Retro, Candy), size, opacity and colour, and
freeze the mouse while aiming. The editor shows the look live.

To play several sounds in a row, turn on **Keep the wheel open**: press the wheel key once, then each left click plays the
slot you aim at. Esc or the wheel key closes it.

The wheel and Quick Search show over the desktop and over games in **borderless windowed** mode, not over
**exclusive fullscreen**: switch the game to borderless.

### Quick Search

![Quick Search settings, with a preview of the search box](docs/images/search.png)

Press **Ctrl+Space** in game and type the start of a name, the first letters of each word (*ah* for *Air Horn*) or
letters in order. **Enter** plays the sound, **Shift+Enter** plays it the other way (only for you, or for everyone),
**1 to 9** play a result straight away, and **Esc** closes. While the box is open, your keys
and the mouse wheel go to it and not to the game.

Before you type, it shows *Last replay*, *Save replay*, *Stop all* and your favourites. The key, place, size, number of
results and more can be changed on its page.

### Replays

![The Replays list, with buttons to save the last 5 or 30 seconds](docs/images/replays.png)

Echo Ring keeps the last seconds of what your PC plays, in memory. **Ctrl+Alt+R** saves the last 5 seconds and
**Ctrl+Alt+T** the last 30, as an MP3 added to your sounds. You can also use a wheel slot or the tray menu.
*Settings → Replays* sets both lengths (up to 120 seconds), the device to record, whether your
microphone is included, the MP3 quality and the folder. Replays are normal sounds: rename them, trim them, give them a key.

### Your voice

- **Noise reduction** (bottom bar) removes fans, keyboards and other background noise from your mic. It runs on your
  PC, is off by default, and adds 40 ms of delay to your voice while it is on. Use only one noise remover at a time,
  so turn off Krisp in Discord. It does not remove other people's voices.
  *Settings → Audio* sets its strength: lower it if your voice sounds thin.
- **Automatic level** (*Settings → Audio*) keeps your voice as loud as your sounds, even with a quiet mic.
- **Studio voice** (*Settings → Audio*) makes your voice fuller and clearer: less rumble, softer "s" sounds, and quiet
  and loud words closer together.
- **Live voices**: talk as a **robot**, on a **radio**, with a **deep** or **high** voice, or with an **echo**. Pick one in
  the bottom bar, give each a key, or put them on the wheel. The same key brings your
  normal voice back, and Echo Ring always starts with it. Deep and high add about 10 ms of delay.

### Share and browse sounds

![Browse public, with example sounds: listen, upvote and add](docs/images/browse.png)

*Example sounds and numbers.*

- **Share**: tick sounds in the library, then *Save as file* (one `.echoring` file you send yourself), *Private link*
  (encrypted, deleted after 1, 7 or 30 days, with an optional password) or *Publish* (open to everyone who uses Echo Ring).
- **Browse public**: sounds and collections that people published. Sort them, listen before you add, and upvote what you like.
  There are no accounts: your PC sends a different code for each vote, so your votes can't be linked to each other.
- **Add sounds** also opens Echo Ring files and private links. You see the list before anything is added, and
  sounds you already have are not added twice.
- *My private links* and *My public* list what you put online, with *Take offline*. That never touches the sounds on your PC.

### Keys and tray menu

**Shortcuts** lists every key in one place and shows the keys used twice. Default keys: **Ctrl+Alt+S** stops all sounds,
**Ctrl+Alt+M** mutes your mic, **Ctrl+Alt+R** and **Ctrl+Alt+T** save a replay, **Ctrl+Space** opens Quick Search.

Right-click the tray icon to mute the mic, stop all sounds, save a replay, open the window or quit. The icon is red
while your mic is muted and grey when the virtual mic is missing.

Settings are saved automatically in `%APPDATA%\Echo Ring\config.toml` (plain text). The log, `echo-ring.log`, is in the
same folder. *Settings → General → Look* switches between light and dark.

## Online sharing and your data

Private links and public sounds use a separate online service, which runs on Cloudflare. Its code is not part of this
repository. Echo Ring works without it: only *Private link*, *Publish* and *Browse public* need it.

- **Private links: not even the admin of the service can listen to your sounds.** They are encrypted on your PC
  before the upload, and the key is only in the link, which the service never receives. Only someone with the full link
  (and the password, if you set one) can open them, so be careful who you send it to. The encryption is in
  [src/share.rs](src/share.rs). For the strongest protection, paste the link into Echo Ring (*Add sounds*) instead of
  opening it in a browser, because that web page comes from the service.
- **What the admin can see of a private link**: its random ID, its size, its end date, whether it has a password, and
  any reports about it. Not the names, the sounds or how many there are. The admin can delete it, but not open it.
- **Published sounds** are not private: they are stored with their names, icons, volumes, votes and download counts,
  and anyone can get them. Tags and pictures inside the files are removed first.
- **Reports** are kept with the text you write.
- **IP addresses** are stored only as a hash whose salt changes every day, for the daily limits and votes.

**Update check**: when its window is open, Echo Ring asks GitHub for the number of the latest version, at most once a day,
and tells you if there is a newer one. Like any website, GitHub sees your IP address. Nothing is downloaded or installed,
and *Settings → General* turns the check off.

## Troubleshooting

- **Friends don't hear anything**: Discord's input must be *CABLE Output*, and Echo Ring's *Virtual mic output* must
  be *CABLE Input*. Check the *Live levels* meters.
- **Sounds are cut or quiet in Discord**: choose Discord's *Studio* input profile, or turn off its *Noise
  Suppression* and *Echo Cancellation*, and set the cable devices to volume 100 in Windows.
- **Hotkeys don't work in one game**: games running as administrator hide their keyboard from normal apps. Run Echo
  Ring as administrator too.
- **The wheel doesn't show in game**: switch the game from exclusive fullscreen to borderless.
- **The sound repeats or echoes in Discord**: don't select *CABLE Output* as your microphone in Echo Ring.

## Build from source

Requirements: Windows 10 or 11, Rust (stable, MSVC toolchain). `install-prereqs.ps1` installs the build tools.

```powershell
cargo build --release
cargo test --release
```

The app is `target\release\EchoRing.exe` (about 10 MB). To run it elsewhere, keep the `assets` folder beside it. How the engine works, the test tools and the measurements
are in [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

## Credits and licence

- Audio: [cpal](https://github.com/RustAudio/cpal), [Symphonia](https://github.com/pdeljanov/Symphonia),
  [symphonia-opus](https://github.com/jiztastamablastamarang/symphonia-opus), [rubato](https://github.com/HEnquist/rubato),
  and [LAME](https://lame.sourceforge.io/) (LGPL) for MP3. Window: [egui](https://github.com/emilk/egui).
  Wheel: [tiny-skia](https://github.com/RazrFalcon/tiny-skia). Noise reduction:
  [DeepFilterNet3](https://github.com/Rikorose/DeepFilterNet).
- Icons: 80 drawn for Echo Ring, [game-icons.net](https://game-icons.net/) (CC BY 3.0, authors in
  [assets/ICON_CREDITS.md](assets/ICON_CREDITS.md)), [Fluent Emoji](https://github.com/microsoft/fluentui-emoji)
  (MIT) and [OpenMoji](https://openmoji.org/) (CC BY-SA 4.0).
- VB-CABLE is made by VB-Audio Software and installed separately.

Copyright (C) 2026 Echo Ring contributors.

Echo Ring is free software under the [GNU General Public License, version 3](LICENSE). You can use, study,
change and share it, also commercially. If you distribute it or a changed version, you must pass on the
source code under the same licence. It comes without any warranty.

The libraries, icons, fonts and the noise reduction model keep their own licences: see
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md), with the full texts in
[THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt).
