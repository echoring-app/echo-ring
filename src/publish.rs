//! Published sounds: the format of `POST /api/shares` with `x-public: 1`, and of the public list.
//!
//! "ERPB", u32 LE length of the JSON, the JSON, then every audio file one after the other.
//! Whatever arrives is from a stranger. The server checks it, and this checks it again: a server
//! that lies must not be able to do harm. There are no file names in the format, so the app picks
//! its own (see [`Sound::file_name`]) and nothing can point outside the import folder.

use serde::{Deserialize, Serialize};
use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};

const MAGIC: &[u8; 4] = b"ERPB";
const MAX_HEADER: usize = 128 * 1024;
pub const MAX_PACK: usize = 20 * 1024 * 1024;
pub const MAX_SOUNDS: usize = 200;
const EXTENSIONS: [&str; 5] = ["mp3", "wav", "ogg", "opus", "flac"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sound {
    pub name: String,
    pub ext: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trim_start_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trim_end_ms: Option<u32>,
}

impl Sound {
    pub fn new(name: &str, ext: &str) -> Self {
        Sound { name: name.into(), ext: ext.to_ascii_lowercase(), size: 0, icon: None, volume: None, trim_start_ms: None, trim_end_ms: None }
    }

    /// The name of its file on this PC: ours, never the sender's.
    pub fn file_name(&self, index: usize) -> String {
        format!("sound-{:03}.{}", index + 1, self.ext)
    }

    fn is_valid(&self) -> bool {
        const HOUR: u32 = 3_600_000;
        is_clean(&self.name, 80)
            && EXTENSIONS.contains(&self.ext.as_str())
            && self.icon.as_deref().is_none_or(|i| is_clean(i, 40))
            && self.volume.is_none_or(|v| (0.0..=2.0).contains(&v))
            && self.trim_start_ms.is_none_or(|t| t <= HOUR)
            && self.trim_end_ms.is_none_or(|t| t <= HOUR)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    v: u32,
    name: String,
    sounds: Vec<Sound>,
}

#[derive(Debug, PartialEq)]
pub struct Pack {
    pub name: String,
    pub sounds: Vec<(Sound, Vec<u8>)>,
}

/// Visible characters only: nothing that hides, reverses or breaks up what the reader sees.
/// Same rule as HIDDEN in the service's pack.ts.
fn is_visible(c: char) -> bool {
    use GeneralCategory as G;
    !matches!(c.general_category(), G::Control | G::PrivateUse | G::Unassigned | G::LineSeparator | G::ParagraphSeparator)
        && !matches!(c, '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}' | '\u{200C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{E0000}'..='\u{E001F}')
}

fn is_mark(c: char) -> bool {
    c.general_category_group() == GeneralCategoryGroup::Mark
}

/// Accents allowed in a row: enough for real languages, not for text that spills over its neighbours.
const MAX_MARKS: usize = 3;

fn is_clean(s: &str, max: usize) -> bool {
    let mut marks = 0;
    !s.is_empty()
        && s.encode_utf16().count() <= max
        && s.trim() == s
        && s.chars().all(|c| {
            marks = if is_mark(c) { marks + 1 } else { 0 };
            is_visible(c) && marks <= MAX_MARKS
        })
}

/// Make a name fit for publishing: use it on the user's own names before [`pack`].
pub fn tidy(name: &str, max: usize) -> String {
    let mut out = String::new();
    let (mut units, mut marks) = (0, 0);
    for c in name.trim().chars().filter(|c| is_visible(*c)) {
        marks = if is_mark(c) { marks + 1 } else { 0 };
        if marks > MAX_MARKS {
            continue;
        }
        units += c.len_utf16();
        if units > max {
            break;
        }
        out.push(c);
    }
    let out = out.trim().to_string();
    if out.is_empty() { "Sound".into() } else { out }
}

/// `None` if a name, a setting or a size would be refused.
pub fn pack(name: &str, sounds: Vec<(Sound, Vec<u8>)>) -> Option<Vec<u8>> {
    let (mut heads, files): (Vec<Sound>, Vec<Vec<u8>>) = sounds.into_iter().unzip();
    for (h, f) in heads.iter_mut().zip(&files) {
        h.size = f.len() as u64;
    }
    let json = serde_json::to_vec(&Header { v: 1, name: name.into(), sounds: heads }).ok()?;
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    for f in &files {
        out.extend_from_slice(f);
    }
    unpack(&out).map(|_| out)
}

/// `None` if anything at all is out of place.
pub fn unpack(b: &[u8]) -> Option<Pack> {
    if b.len() > MAX_PACK || b.get(..4)? != MAGIC {
        return None;
    }
    let n = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?) as usize;
    if n > MAX_HEADER {
        return None;
    }
    let head: Header = serde_json::from_slice(b.get(8..8 + n)?).ok()?;
    if head.v != 1 || !is_clean(&head.name, 60) || head.sounds.is_empty() || head.sounds.len() > MAX_SOUNDS {
        return None;
    }
    let mut rest = &b[8 + n..];
    let mut sounds = Vec::with_capacity(head.sounds.len());
    for s in head.sounds {
        let size = usize::try_from(s.size).ok()?;
        if !s.is_valid() || size > rest.len() {
            return None;
        }
        let (file, after) = rest.split_at(size);
        let looks_right = match s.ext.as_str() {
            "wav" => file.starts_with(b"RIFF") && file.get(8..12) == Some(b"WAVE"),
            "flac" => file.starts_with(b"fLaC"),
            "mp3" => file.starts_with(b"ID3") || file.iter().take(4096).any(|&x| x == 0xFF),
            _ => file.starts_with(b"OggS"),
        };
        if !looks_right {
            return None;
        }
        sounds.push((s, file.to_vec()));
        rest = after;
    }
    rest.is_empty().then_some(Pack { name: head.name, sounds })
}

/// One page of `GET /api/public?q=<search>&before=<next>`.
#[derive(Debug, Deserialize)]
pub struct Page {
    pub items: Vec<Listed>,
    pub next: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Listed {
    pub id: String,
    pub name: String,
    /// How many sounds; `sounds` holds the first few names.
    pub count: u32,
    pub sounds: Vec<String>,
    pub size: u64,
    /// Milliseconds since 1970.
    pub at: u64,
    /// "sound" or "collection". Older services do not say it.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    /// Of a collection: the pictures of the first sounds, in the order of `sounds`.
    #[serde(default)]
    pub icons: Vec<Option<String>>,
    /// Of a sound inside a collection: its place there, and the collection's name. `id` is then
    /// the collection's.
    #[serde(default)]
    pub n: Option<u32>,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub downloads: Option<u32>,
    #[serde(default)]
    pub votes: Option<u32>,
}

impl Listed {
    /// What tells it from every other item: `id`, or `id/n` for a sound inside a collection.
    pub fn key(&self) -> String {
        self.n.map_or_else(|| self.id.clone(), |n| format!("{}/{n}", self.id))
    }

    /// One sound on its own, and not a collection.
    pub fn is_sound(&self) -> bool {
        self.kind.as_deref().map_or(self.count == 1, |k| k == "sound")
    }
}

/// The order of the public list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Downloads,
    Votes,
    New,
}

/// Entries that are not clean are dropped, so the app can show the others as they are.
pub fn read_page(json: &[u8]) -> Option<Page> {
    let mut p: Page = serde_json::from_slice(json).ok()?;
    p.items.truncate(100);
    for x in &mut p.items {
        x.icon = x.icon.take().filter(|i| is_clean(i, 40));
        x.icons.truncate(5);
        x.icons.iter_mut().for_each(|i| *i = i.take().filter(|i| is_clean(i, 40)));
    }
    // A sound has its name from the pack, which may be longer than the name of a collection.
    let inside = |x: &Listed| x.n.is_some_and(|n| (n as usize) < MAX_SOUNDS) && x.is_sound() && x.from.as_deref().is_some_and(|f| is_clean(f, 60));
    p.items.retain(|x| is_id(&x.id) && is_clean(&x.name, if x.is_sound() { 80 } else { 60 }) && (x.n.is_none() && x.from.is_none() || inside(x)) && x.sounds.len() <= 5 && x.sounds.iter().all(|s| is_clean(s, 80)));
    Some(p)
}

fn is_id(s: &str) -> bool {
    s.len() == 36 && s.bytes().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == b'-' } else { matches!(c, b'0'..=b'9' | b'a'..=b'f') })
}

/// Address of a published item on the service, from [`Listed::key`]. None if it is not one.
pub fn item_path(key: &str) -> Option<String> {
    match key.split_once('/') {
        None => is_id(key).then(|| format!("/api/shares/{key}")),
        Some((id, n)) => {
            let n = n.parse::<usize>().ok().filter(|i| *i < MAX_SOUNDS && i.to_string() == n)?;
            is_id(id).then(|| format!("/api/shares/{id}/sounds/{n}"))
        }
    }
}

/// Address of a list request. The search is percent-encoded whole, so it can't add anything to the request.
pub fn browse_path(search: &str, sounds: bool, sort: Sort, before: Option<u64>) -> String {
    let kind = if sounds { "sound" } else { "collection" };
    let sort = match sort {
        Sort::Downloads => "downloads",
        Sort::Votes => "votes",
        Sort::New => "new",
    };
    // Also the sounds inside collections, one by one. Older services do not know it.
    let each = if sounds { "&each=1" } else { "" };
    let mut p = format!("/api/public?kind={kind}{each}&sort={sort}&q=");
    for b in search.trim().chars().take(60).collect::<String>().bytes() {
        if b.is_ascii_alphanumeric() { p.push(b as char) } else { p.push_str(&format!("%{b:02X}")) }
    }
    if let Some(n) = before {
        p.push_str(&format!("&before={n}"));
    }
    p
}

pub fn url(server: &str, id: &str) -> String {
    format!("{}/p/{id}", server.trim_end_matches('/'))
}

/// The id in a pasted `https://.../p/<id>` or a clicked `echoring://p/<id>`. The website is ignored.
pub fn parse_link(text: &str) -> Option<String> {
    let t = text.trim();
    let id = match t.strip_prefix("echoring://p/") {
        Some(id) => id.trim_end_matches('/'),
        None => t.strip_prefix("https://")?.split_once("/p/")?.1,
    };
    is_id(id).then(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0b6f2c1e-1c55-4b0e-9d2a-7f1f4b1f9a10";

    fn wav() -> Vec<u8> {
        let mut w = b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0data\x04\0\0\0".to_vec();
        w.extend([1, 2, 3, 4]);
        w
    }

    fn raw(json: &str, tail: &[u8]) -> Vec<u8> {
        let mut b = b"ERPB".to_vec();
        b.extend((json.len() as u32).to_le_bytes());
        b.extend(json.as_bytes());
        b.extend(tail);
        b
    }

    #[test]
    fn round_trip() {
        let mut s = Sound::new("Corne 📢", "WAV");
        s.volume = Some(1.5);
        let b = pack("Été", vec![(s, wav()), (Sound::new("b", "wav"), wav())]).unwrap();
        let p = unpack(&b).unwrap();
        assert_eq!((p.name.as_str(), p.sounds.len()), ("Été", 2));
        assert_eq!(p.sounds[1].1, wav());
        assert_eq!(p.sounds[0].0.file_name(0), "sound-001.wav");
        for i in 0..b.len() {
            assert!(unpack(&b[..i]).is_none(), "cut at {i}");
        }
        let _ = (0..b.len()).map(|i| { let mut c = b.clone(); c[i] ^= 0x80; unpack(&c).is_some() }).count(); // must not panic
    }

    #[test]
    fn hostile_packs() {
        let w = wav();
        let one = |extra: &str, name: &str, ext: &str| format!(r#"{{"v":1,"name":"{name}","sounds":[{{"name":"a","ext":"{ext}","size":{}{extra}}}]}}"#, w.len());
        assert!(unpack(&raw(&one("", "ok", "wav"), &w)).is_some());
        for (extra, name, ext) in [
            (r#","path":"C:\\x""#, "ok", "wav"),
            (r#","hotkey":"Ctrl+A""#, "ok", "wav"),
            (r#","volume":99"#, "ok", "wav"),
            (r#","volume":1e999"#, "ok", "wav"),
            ("", "ok", "exe"),
            ("", "ok", "../wav"),
            ("", "ok", "mp4"),
            ("", "a\\nb", "wav"),
            ("", "a\\u202Eb", "wav"),
            ("", "", "wav"),
        ] {
            assert!(unpack(&raw(&one(extra, name, ext), &w)).is_none(), "{extra} {name} {ext}");
        }
        let mut more = w.clone();
        more.push(0);
        assert!(unpack(&raw(&one("", "ok", "wav"), &more)).is_none(), "bytes after the last sound");
        assert!(unpack(&raw(r#"{"v":1,"name":"a","sounds":[{"name":"a","ext":"wav","size":18446744073709551615}]}"#, &w)).is_none());
        assert!(unpack(&raw(&"[".repeat(100_000), &w)).is_none());
        assert!(pack("a", vec![(Sound::new("a", "wav"), b"MZ program program program".to_vec())]).is_none());
    }

    #[test]
    fn names() {
        assert_eq!(tidy("  a\n\u{202E}b  c ", 80), "ab  c");
        assert_eq!(tidy("\u{200B}", 80), "Sound");
        assert_eq!(tidy(&"é".repeat(99), 60).chars().count(), 60);
        assert_eq!(tidy("📢📢", 3), "📢");
        // Four accents in a row are refused by the service, three are fine. Unassigned characters go too.
        let marks = |n| format!("a{}b", "\u{301}".repeat(n));
        assert!(is_clean(&marks(3), 80) && !is_clean(&marks(4), 80));
        assert_eq!(tidy(&marks(9), 80), marks(3));
        assert_eq!(tidy("a\u{301}\u{200B}\u{301}\u{301}\u{301}", 80), "a\u{301}\u{301}\u{301}");
        assert_eq!(tidy("a\u{378}b", 80), "ab");
        for s in ["Été", "👨\u{200D}👩\u{200D}👧", "ที่นี่", "नमस्ते", "❤\u{FE0F}"] {
            assert_eq!(tidy(s, 80), s);
            assert!(is_clean(s, 80), "{s}");
        }
    }

    #[test]
    fn list_and_links() {
        assert_eq!(browse_path("a&before=1 é\r\nHost: x", true, Sort::Votes, Some(7)), "/api/public?kind=sound&each=1&sort=votes&q=a%26before%3D1%20%C3%A9%0D%0AHost%3A%20x&before=7");
        let j = format!(r#"{{"items":[{{"id":"{ID}","name":"ok","count":1,"sounds":["a"],"size":1,"at":1}},{{"id":"../x","name":"ok","count":1,"sounds":[],"size":1,"at":1}},{{"id":"{ID}","name":"a\u202E","count":1,"sounds":[],"size":1,"at":1}}],"next":null}}"#);
        assert_eq!(read_page(j.as_bytes()).unwrap().items.len(), 1);
        // From an older service: no kind and no votes. Then from the new one.
        let old = format!(r#"{{"items":[{{"id":"{ID}","name":"a","count":1,"sounds":["a"],"size":9,"at":1}},{{"id":"{ID}","name":"b","count":2,"sounds":["a","b"],"size":9,"at":1}}],"next":null}}"#);
        let p = read_page(old.as_bytes()).unwrap();
        assert!(p.items[0].is_sound() && !p.items[1].is_sound() && p.items[0].votes.is_none());
        let new = format!(r#"{{"items":[{{"id":"{ID}","name":"a","kind":"sound","icon":"x\u202E","count":1,"sounds":["a"],"size":9,"at":1,"votes":3,"downloads":4}}],"next":7}}"#);
        let p = read_page(new.as_bytes()).unwrap();
        assert_eq!((p.items[0].votes, p.items[0].downloads, &p.items[0].icon, p.next), (Some(3), Some(4), &None, Some(7)));
        // A sound inside a collection, and one whose place or collection makes no sense.
        let one = |more: &str| format!(r#"{{"items":[{{"id":"{ID}","name":"a","kind":"sound","count":1,"sounds":["a"],"size":9,"at":1{more}}}],"next":null}}"#);
        let p = read_page(one(r#","n":0,"from":"b","icon":"om:1F9EA""#).as_bytes()).unwrap();
        assert_eq!((p.items[0].key(), p.items[0].icon.as_deref()), (format!("{ID}/0"), Some("om:1F9EA")));
        for bad in [r#","n":0"#, r#","from":"b""#, r#","n":200,"from":"b""#, r#","n":1,"from":"b\u202E""#] {
            assert!(read_page(one(bad).as_bytes()).unwrap().items.is_empty(), "{bad}");
        }
        let p = read_page(new.replace(r#""kind":"sound""#, r#""kind":"collection","icons":["om:1F9EA",null,"x\u202E"]"#).as_bytes()).unwrap();
        assert_eq!(p.items[0].icons, [Some("om:1F9EA".to_string()), None, None]);
        assert_eq!(item_path(ID), Some(format!("/api/shares/{ID}")));
        assert_eq!(item_path(&format!("{ID}/12")), Some(format!("/api/shares/{ID}/sounds/12")));
        for bad in [format!("{ID}/"), format!("{ID}/200"), format!("{ID}/01"), format!("{ID}/+1"), format!("{ID}/1/vote"), "x/1".into(), "..".into()] {
            assert_eq!(item_path(&bad), None, "{bad}");
        }
        assert_eq!(parse_link(&url("https://x.dev/", ID)).as_deref(), Some(ID));
        assert_eq!(parse_link(&format!("echoring://p/{ID}/")).as_deref(), Some(ID));
        for bad in [format!("http://x/p/{ID}"), format!("https://x/p/{ID}?a"), "echoring://p/../../x".into(), format!("https://x/s/{ID}")] {
            assert_eq!(parse_link(&bad), None, "{bad}");
        }
    }
}

/// For comparing with the service, character by character: see README.
#[doc(hidden)]
pub fn accepts(s: &str) -> bool {
    is_clean(s, 80)
}
