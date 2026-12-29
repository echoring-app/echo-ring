//! The icons built into Echo Ring: 80 of our own, game-icons.net icons (CC BY 3.0, stored as masks
//! and drawn on coloured tiles), Fluent Emoji (MIT) and some OpenMoji (CC BY-SA 4.0), packed by
//! `tools/icon-pack` into `assets/icons.pack`. See `assets/ICON_CREDITS.md`.
//!
//! An icon is stored in a sound's settings as its id: `er:...` (our own), `om:1F525` (emoji, by
//! code point) or `gi:lorc/crossed-swords` (game-icons.net, by author/name).

use std::collections::HashMap;
use std::sync::OnceLock;

/// The icon pack, read once from `assets/icons.pack` next to the executable. If it is missing the
/// program still runs; there are simply no built-in icons to choose from.
fn pack() -> &'static [u8] {
    static PACK: OnceLock<&'static [u8]> = OnceLock::new();
    *PACK.get_or_init(|| match std::fs::read(crate::asset_path("icons.pack")) {
        Ok(b) => {
            let leaked: &'static [u8] = Box::leak(b.into_boxed_slice());
            leaked
        }
        Err(e) => {
            crate::log!("icon pack not found ({e}); no built-in icons");
            &[]
        }
    })
}

pub struct PackIcon {
    pub id: &'static str,
    /// Empty: an old id that still works, but is no longer offered.
    pub category: &'static str,
    /// Lower-case English search words.
    pub words: &'static str,
    /// Colours of the tile the PNG (a grey mask) is drawn on; `None`: a PNG in full colour.
    pub tile: Option<u8>,
    pub png: &'static [u8],
}

/// Picker order of the categories.
pub const CATEGORIES: [&str; 21] = [
    "Popular games",
    "Streaming & pop culture",
    "Weapons & armour",
    "Explosions & fire",
    "Danger & combat",
    "Magic & monsters",
    "Loot & rewards",
    "Health & food",
    "Tech & weather",
    "People & places",
    "More game icons",
    "Smileys",
    "People & gestures",
    "Games",
    "Activities",
    "Animals & nature",
    "Food & drink",
    "Travel & places",
    "Objects",
    "Symbols",
    "Flags",
];

pub fn all() -> &'static [PackIcon] {
    static ICONS: OnceLock<Vec<PackIcon>> = OnceLock::new();
    ICONS.get_or_init(|| parse(pack()).unwrap_or_default())
}

fn parse(b: &'static [u8]) -> Option<Vec<PackIcon>> {
    if b.len() < 12 || &b[..4] != b"ERIP" {
        return None;
    }
    let u32_at = |i: usize| -> Option<u32> { Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?)) };
    if u32_at(4)? != 2 {
        return None;
    }
    let count = u32_at(8)? as usize;
    let mut pos = 12;
    let mut out = Vec::with_capacity(count);
    let text = |pos: &mut usize| -> Option<&'static str> {
        let n = u16::from_le_bytes(b.get(*pos..*pos + 2)?.try_into().ok()?) as usize;
        let s = std::str::from_utf8(b.get(*pos + 2..*pos + 2 + n)?).ok()?;
        *pos += 2 + n;
        Some(s)
    };
    for _ in 0..count {
        let id = text(&mut pos)?;
        let category = text(&mut pos)?;
        let words = text(&mut pos)?;
        let tile = Some(*b.get(pos)?).filter(|c| *c != 255);
        pos += 1;
        let n = u32_at(pos)? as usize;
        let png = b.get(pos + 4..pos + 4 + n)?;
        pos += 4 + n;
        out.push(PackIcon { id, category, words, tile, png });
    }
    Some(out)
}

pub fn get(id: &str) -> Option<&'static PackIcon> {
    static BY_ID: OnceLock<HashMap<&'static str, &'static PackIcon>> = OnceLock::new();
    BY_ID.get_or_init(|| all().iter().map(|i| (i.id, i)).collect()).get(id).copied()
}

/// Is this a built-in icon id (rather than typed text or an emoji)?
pub fn is_pack_id(s: &str) -> bool {
    s.starts_with("er:") || s.starts_with("om:") || s.starts_with("gi:")
}

pub fn in_category(cat: &str) -> Vec<&'static str> {
    all().iter().filter(|i| i.category == cat).map(|i| i.id).collect()
}

/// "🔥" -> "om:1F525" (OpenMoji names files by code points, without FE0F).
pub fn openmoji_id(emoji: &str) -> String {
    let hex: Vec<String> = emoji.chars().filter(|c| *c != '\u{FE0F}').map(|c| format!("{:X}", c as u32)).collect();
    format!("om:{}", hex.join("-"))
}

/// Icons matching every word of `query`: English words from the pack, plus the
/// French (and English) words of the curated emoji list.
pub fn search(query: &str) -> Vec<&'static str> {
    let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<&'static str> = all()
        .iter()
        .filter(|i| !i.category.is_empty())
        .filter(|i| words.iter().all(|w| i.words.split(' ').any(|k| k.starts_with(w.as_str())) || i.id.contains(w.as_str())))
        .map(|i| i.id)
        .collect();
    for e in crate::emoji_list::search(query) {
        if let Some(icon) = get(&openmoji_id(e)) {
            if !icon.category.is_empty() && !out.contains(&icon.id) {
                out.push(icon.id);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_loads_with_both_sets() {
        let all = all();
        assert!(all.len() > 5000, "{} icons", all.len());
        assert_eq!(all.iter().filter(|i| i.id.starts_with("er:")).count(), 80);
        assert!(all.iter().filter(|i| i.id.starts_with("gi:")).count() > 300);
        assert!(get("om:1F525").is_some(), "fire");
        for c in CATEGORIES {
            assert!(!in_category(c).is_empty(), "empty category {c}");
        }
        assert!(all.iter().all(|i| i.category.is_empty() || CATEGORIES.contains(&i.category)));
        assert!(all.iter().all(|i| i.tile.is_none_or(|t| t <= 8) && is_pack_id(i.id)));
    }

    #[test]
    fn search_in_english_and_french() {
        assert!(search("fire").contains(&"om:1F525"));
        assert!(search("feu").contains(&"om:1F525"));
        assert!(search("sword").iter().any(|i| i.starts_with("gi:")));
        assert_eq!(openmoji_id("❤️"), "om:2764");
    }

    #[test]
    fn pack_icons_decode() {
        for id in ["om:1F525", "om:1F602"] {
            let img = crate::emoji::render(id, 48).expect(id);
            assert!(img.rgba.chunks_exact(4).any(|p| p[3] > 200));
        }
        let gi = all().iter().find(|i| i.id.starts_with("gi:")).unwrap();
        // A game icon is a tile: clear corners, a dark ground and a bright shape.
        let t = crate::emoji::render(gi.id, 48).unwrap();
        assert!(gi.tile.is_some());
        assert_eq!(t.rgba[3], 0);
        let lum = |p: &[u8]| p[0] as u32 + p[1] as u32 + p[2] as u32;
        let solid = || t.rgba.chunks_exact(4).filter(|p| p[3] == 255).map(lum);
        assert!(solid().max().unwrap() > solid().min().unwrap() + 250);
    }

    /// Every icon can be drawn, the old ids included.
    #[test]
    fn whole_pack_decodes() {
        for part in all().chunks(all().len().div_ceil(8)).map(|c| std::thread::spawn(move || c.iter().filter(|i| crate::emoji::render(i.id, 24).is_none()).map(|i| i.id).collect::<Vec<_>>())).collect::<Vec<_>>() {
            assert_eq!(part.join().unwrap(), Vec::<&str>::new());
        }
    }
}
