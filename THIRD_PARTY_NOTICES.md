# Third-party software in Echo Ring

Echo Ring itself is licensed under the GNU General Public License, version 3 (see [LICENSE](LICENSE)).

**Additional permission under section 7 of the GPL, version 3:** you may combine Echo Ring's own code with the
icons and fonts listed here, and distribute the result, while those icons and fonts stay under their own licences.

It is built with the libraries below. The full licence
texts of everything built into the exe are in [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt).

| Library | Used for | Licence |
| --- | --- | --- |
| [LAME](https://lame.sourceforge.io/) via `mp3lame-sys` / `mp3lame-encoder` | Encoding replays to MP3 | LGPL-2.0 (LAME), LGPL-3.0 (Rust wrapper) |
| [symphonia-opus](https://github.com/jiztastamablastamarang/symphonia-opus) | Decoding Opus (.ogg, .opus) | MPL-2.0 |
| [Symphonia](https://github.com/pdeljanov/Symphonia) | Decoding MP3, WAV, OGG Vorbis, FLAC | MPL-2.0 |
| [cpal](https://github.com/RustAudio/cpal) | Audio devices (WASAPI) | Apache-2.0 |
| [rubato](https://github.com/HEnquist/rubato) | Resampling | MIT |
| [realfft / RustFFT](https://github.com/HEnquist/realfft) | Fourier transforms (noise reduction) | MIT or Apache-2.0 |
| [RustCrypto](https://github.com/RustCrypto) (`argon2`, `chacha20poly1305`, `hkdf`, `sha2`), `getrandom` | Encryption of private links | MIT or Apache-2.0 |
| [serde_json](https://github.com/serde-rs/json) with `itoa` and `zmij`, `unicode-properties` | Published sounds: reading the list, checking names | MIT or Apache-2.0 (`zmij`: MIT) |
| [DeepFilterNet3](https://github.com/Rikorose/DeepFilterNet) model | Noise reduction for the mic | MIT or Apache-2.0 |
| [egui / eframe](https://github.com/emilk/egui) | Settings window | MIT or Apache-2.0 |
| [tiny-skia](https://github.com/RazrFalcon/tiny-skia) | Drawing the wheel | BSD-3-Clause |
| [tray-icon](https://github.com/tauri-apps/tray-icon) | Tray icon and menu | MIT or Apache-2.0 |
| [windows](https://github.com/microsoft/windows-rs) | Windows APIs | MIT or Apache-2.0 |
| ringbuf, crossbeam-channel, serde, toml, embed-resource | Plumbing | MIT and/or Apache-2.0 |
| Fonts that come with egui: Ubuntu Light, Hack, Noto Emoji, emoji-icon-font | Text in the settings window | Ubuntu Font Licence 1.0, MIT, OFL-1.1, MIT |
| [OpenMoji](https://openmoji.org/) 17.0.0 | 193 colour icons | CC BY-SA 4.0 |
| [Fluent Emoji](https://github.com/microsoft/fluentui-emoji) | 1,127 colour icons | MIT (text in assets/ICON_CREDITS.md) |
| [game-icons.net](https://game-icons.net/) | 3,969 game icons (drawn on coloured tiles) | CC BY 3.0 |

**Icons.** OpenMoji emoji are by the OpenMoji project (HfG Schwäbisch Gmünd and contributors),
CC BY-SA 4.0. Game icons are by game-icons.net authors (Lorc, Delapouite and others), CC BY 3.0.
The full list of authors is in [assets/ICON_CREDITS.md](assets/ICON_CREDITS.md);
The scripts in `tools/icon-pack` build the icon pack from the original downloads.

**DeepFilterNet3.** The noise reduction model in `assets/denoise.bin` is the official DeepFilterNet3
model by Hendrik Schröter, Tobias Rosenkranz, Alberto N. Escalante-B. and Andreas Maier, used under
the MIT licence (code and weights are dual-licensed MIT or Apache-2.0). Changed here: the weights
were converted to 8 bits by `examples/denoise_pack.rs`, and `src/denoise.rs` is a new
implementation of the network and of the signal processing around it. Paper:
[DeepFilterNet: Perceptually Motivated Real-Time Speech Enhancement](https://arxiv.org/abs/2305.08227).
Its licence:

> The MIT License (MIT)
> Copyright (c) 2021 Hendrik Schröter
>
> Permission is hereby granted, free of charge, to any person obtaining a copy of
> this software and associated documentation files (the "Software"), to deal in
> the Software without restriction, including without limitation the rights to
> use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
> the Software, and to permit persons to whom the Software is furnished to do so,
> subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
> FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
> COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
> IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
> CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

**LAME (LGPL).** In this version LAME is compiled into `EchoRing.exe`. Under the LGPL you may
replace it with your own build of LAME: the complete source of Echo Ring is available, so you
can rebuild the program against a modified LAME (`cargo build --release`). LAME's source is at
<https://lame.sourceforge.io/>.

**VB-CABLE** (VB-Audio Software) is not part of Echo Ring. The setup guide downloads the
official package from <https://vb-audio.com/Cable/> and starts its installer; VB-CABLE is
donationware with its own licence.
