//! Quick Search: find a sound by typing a few letters. Pure logic (no Windows calls),
//! so it is unit-tested; the overlay draws what [`search`] returns.

use crate::config::{Config, LAST_REPLAY_SLOT, RANDOM_SLOT_PREFIX, REPLAY_ICON, SAVE_LONG_REPLAY_SLOT, SAVE_REPLAY_SLOT, STOP_ALL_SLOT, STOP_ICON};
use crate::stats::PlayStats;
use crate::voicefx::LiveVoice;

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// A sound id, or a special action ("@stop", "@save-replay", "@random:tag", "@last-replay").
    pub id: String,
    pub label: String,
    /// Small grey line: tags, play count...
    pub detail: String,
    pub icon: Option<String>,
    pub hotkey: Option<String>,
    /// Positions (in chars) of `label` that matched, to highlight.
    pub matched: Vec<usize>,
}

/// What the list shows before anything is typed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EmptyShows {
    Favorites,
    Recent,
    MostPlayed,
}

pub struct Options {
    pub search_tags: bool,
    pub search_files: bool,
    pub include_actions: bool,
    pub empty: EmptyShows,
    /// Before typing: the replay actions and Stop all come first.
    pub empty_actions: bool,
    pub limit: usize,
}

/// Lower-case and strip common accents, so "eclair" finds "Éclair".
fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'â' | 'ä' | 'á' | 'ã' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' | 'í' | 'ì' => 'i',
            'ô' | 'ö' | 'ó' | 'ò' | 'õ' => 'o',
            'û' | 'ü' | 'ú' | 'ù' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

/// How well `query` matches `text` (higher is better), with the matched positions.
/// Order: whole word start > anywhere > first letters of words > letters in order.
pub fn score(query: &str, text: &str) -> Option<(i32, Vec<usize>)> {
    let q: Vec<char> = fold(query).chars().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return None;
    }
    let t: Vec<char> = fold(text).chars().collect();
    let qs: String = q.iter().collect();
    let ts: String = t.iter().collect();
    let word_start = |i: usize| i == 0 || !t[i - 1].is_alphanumeric();
    // 1. Substring (best at the very start, then at a word start).
    if let Some(byte) = ts.find(&qs) {
        let i = ts[..byte].chars().count();
        let base = if i == 0 { 1000 } else if word_start(i) { 900 } else { 700 };
        return Some((base - i as i32 - t.len() as i32 / 4, (i..i + q.len()).collect()));
    }
    // 2. First letters of words ("ah" -> "Air Horn").
    let starts: Vec<usize> = (0..t.len()).filter(|&i| word_start(i) && t[i].is_alphanumeric()).collect();
    if q.len() >= 2 && q.len() <= starts.len() {
        let mut k = 0;
        let mut pos = Vec::new();
        for &i in &starts {
            if k < q.len() && t[i] == q[k] {
                pos.push(i);
                k += 1;
            }
        }
        if k == q.len() {
            return Some((600 - t.len() as i32 / 4, pos));
        }
    }
    // 3. Letters in order, fewer gaps is better ("ahorn" -> "airhorn").
    let mut pos = Vec::with_capacity(q.len());
    let mut j = 0;
    for (i, c) in t.iter().enumerate() {
        if j < q.len() && *c == q[j] {
            pos.push(i);
            j += 1;
        }
    }
    if j == q.len() {
        let span = (pos[pos.len() - 1] - pos[0] + 1) as i32;
        let gaps = span - q.len() as i32;
        if gaps <= q.len() as i32 * 3 {
            return Some((400 - gaps * 10 - pos[0] as i32, pos));
        }
    }
    None
}

fn sound_item(cfg: &Config, stats: &PlayStats, id: &str, matched: Vec<usize>) -> Option<Item> {
    let s = cfg.sound(id)?;
    let st = stats.get(id);
    let mut detail: Vec<String> = s.tags.clone();
    if st.count > 0 {
        detail.push(format!("\u{00D7}{}", st.count));
    }
    Some(Item {
        id: s.id.clone(),
        label: s.label().to_string(),
        detail: detail.join(" \u{00B7} "),
        icon: s.icon.clone().or_else(|| s.tags.iter().any(|t| t == crate::config::REPLAY_TAG).then(|| REPLAY_ICON.to_string())),
        hotkey: s.hotkey.clone(),
        matched,
    })
}

/// Special actions offered as results (name, id, icon).
pub fn actions(cfg: &Config, names: &dyn Fn(&str) -> String) -> Vec<Item> {
    let mut v = vec![
        Item { id: STOP_ALL_SLOT.into(), label: names("Stop all sounds"), detail: String::new(), icon: Some(STOP_ICON.into()), hotkey: Some(cfg.hotkeys.stop_all.clone()).filter(|h| !h.is_empty()), matched: vec![] },
        Item { id: SAVE_REPLAY_SLOT.into(), label: names("Save replay"), detail: String::new(), icon: Some(cfg.replay.save_icon(false)), hotkey: Some(cfg.replay.hotkey.clone()).filter(|h| !h.is_empty()), matched: vec![] },
        Item { id: LAST_REPLAY_SLOT.into(), label: names("Last replay"), detail: String::new(), icon: Some(REPLAY_ICON.into()), hotkey: None, matched: vec![] },
    ];
    let key = |k: &str| Some(k.to_string()).filter(|h| !h.is_empty());
    if cfg.replay.long {
        v.insert(2, Item { id: SAVE_LONG_REPLAY_SLOT.into(), label: names("Save long replay"), detail: String::new(), icon: Some(cfg.replay.save_icon(true)), hotkey: key(&cfg.replay.long_hotkey), matched: vec![] });
    }
    for l in LiveVoice::ALL {
        v.push(Item { id: l.slot(), label: names(l.label()), detail: String::new(), icon: Some(l.icon().into()), hotkey: key(cfg.live_voices.key(l)), matched: vec![] });
    }
    for t in cfg.tags() {
        v.push(Item { id: format!("{RANDOM_SLOT_PREFIX}{t}"), label: format!("{} {t}", names("Random")), detail: String::new(), icon: Some("om:1F3B2".into()), hotkey: None, matched: vec![] });
    }
    v
}

/// The results for `query`, best first.
pub fn search(cfg: &Config, stats: &PlayStats, query: &str, opt: &Options, names: &dyn Fn(&str) -> String) -> Vec<Item> {
    let q = query.trim();
    if q.is_empty() {
        let mut ids: Vec<&str> = match opt.empty {
            EmptyShows::Favorites => cfg.sounds.iter().filter(|s| s.favorite).map(|s| s.id.as_str()).collect(),
            EmptyShows::Recent => {
                let mut v: Vec<&str> = cfg.sounds.iter().filter(|s| stats.get(&s.id).last > 0).map(|s| s.id.as_str()).collect();
                v.sort_by_key(|id| std::cmp::Reverse(stats.get(id).last));
                v
            }
            EmptyShows::MostPlayed => {
                let mut v: Vec<&str> = cfg.sounds.iter().filter(|s| stats.get(&s.id).count > 0).map(|s| s.id.as_str()).collect();
                v.sort_by_key(|id| std::cmp::Reverse(stats.get(id).count));
                v
            }
        };
        // Not enough yet (favourites only stay favourites): fill with the most played, then the list order.
        if opt.empty != EmptyShows::Favorites || ids.is_empty() {
            let mut rest: Vec<&str> = cfg.sounds.iter().map(|s| s.id.as_str()).filter(|id| !ids.contains(id)).collect();
            rest.sort_by_key(|id| std::cmp::Reverse(stats.get(id).count));
            ids.extend(rest);
        }
        let mut first = Vec::new();
        if opt.empty_actions {
            let mut all = actions(cfg, names);
            for id in [LAST_REPLAY_SLOT, SAVE_REPLAY_SLOT, SAVE_LONG_REPLAY_SLOT, STOP_ALL_SLOT] {
                // Nothing to save while replays are off.
                if !cfg.replay.enabled && (id == SAVE_REPLAY_SLOT || id == SAVE_LONG_REPLAY_SLOT) {
                    continue;
                }
                if let Some(i) = all.iter().position(|a| a.id == id) {
                    first.push(all.swap_remove(i));
                }
            }
        }
        return first.into_iter().chain(ids.into_iter().filter_map(|id| sound_item(cfg, stats, id, vec![]))).take(opt.limit).collect();
    }
    let mut scored: Vec<(i32, u32, Item)> = Vec::new();
    for s in &cfg.sounds {
        let mut best = score(q, s.label()).map(|(sc, m)| (sc, m));
        if opt.search_tags {
            for t in &s.tags {
                if let Some((sc, _)) = score(q, t) {
                    if best.as_ref().is_none_or(|(b, _)| sc - 150 > *b) {
                        best = Some((sc - 150, vec![]));
                    }
                }
            }
        }
        if opt.search_files {
            let file = std::path::Path::new(&s.path).file_stem().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            if let Some((sc, _)) = score(q, &file) {
                if best.as_ref().is_none_or(|(b, _)| sc - 200 > *b) {
                    best = Some((sc - 200, vec![]));
                }
            }
        }
        if let Some((sc, m)) = best {
            if let Some(item) = sound_item(cfg, stats, &s.id, m) {
                scored.push((sc, stats.get(&s.id).count, item));
            }
        }
    }
    if opt.include_actions {
        for mut a in actions(cfg, names) {
            if let Some((sc, m)) = score(q, &a.label) {
                a.matched = m;
                scored.push((sc - 50, 0, a));
            }
        }
    }
    // Best score first; equal scores: the most played first.
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    scored.into_iter().map(|(_, _, i)| i).take(opt.limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SoundEntry;

    fn cfg() -> Config {
        let mut c = Config::default();
        for (id, name, tags) in [
            ("airhorn", "Airhorn", vec!["meme"]),
            ("airport", "Airport announcement", vec!["voice"]),
            ("onair", "On air jingle", vec!["radio"]),
            ("ah", "Air Horn Remix", vec![]),
            ("eclair", "Éclair", vec!["meteo"]),
            ("bruh", "Bruh", vec!["meme"]),
        ] {
            c.sounds.push(SoundEntry { id: id.into(), name: Some(name.into()), path: format!("sounds/{id}-file.mp3"), tags: tags.into_iter().map(String::from).collect(), ..Default::default() });
        }
        c
    }

    fn opts() -> Options {
        Options { search_tags: true, search_files: false, include_actions: true, empty: EmptyShows::MostPlayed, empty_actions: false, limit: 8 }
    }

    fn ids(v: &[Item]) -> Vec<&str> {
        v.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn ranking() {
        let c = cfg();
        let s = PlayStats::default();
        let n = |t: &str| t.to_string();
        let r = search(&c, &s, "air", &opts(), &n);
        assert_eq!(ids(&r)[0], "airhorn", "starts first, shortest first");
        assert!(ids(&r)[..3].contains(&"airport"));
        assert!(ids(&r).contains(&"onair"));
        // First letters and letters in order.
        assert_eq!(ids(&search(&c, &s, "ahr", &opts(), &n))[0], "ah");
        assert!(ids(&search(&c, &s, "ahorn", &opts(), &n)).contains(&"airhorn"));
        // Accents and tags.
        assert_eq!(ids(&search(&c, &s, "eclair", &opts(), &n))[0], "eclair");
        assert!(ids(&search(&c, &s, "meme", &opts(), &n)).contains(&"bruh"));
        // Actions.
        assert!(ids(&search(&c, &s, "stop", &opts(), &n)).contains(&STOP_ALL_SLOT));
        assert!(!ids(&search(&c, &s, "stop", &Options { include_actions: false, ..opts() }, &n)).contains(&STOP_ALL_SLOT));
        // File names only when asked.
        assert!(search(&c, &s, "file", &opts(), &n).is_empty());
        assert!(!search(&c, &s, "file", &Options { search_files: true, ..opts() }, &n).is_empty());
    }

    #[test]
    fn empty_query_shows_favourites_or_most_played() {
        let mut c = cfg();
        c.sounds[5].favorite = true;
        let mut s = PlayStats::default();
        s.record("onair");
        s.record("onair");
        s.record("airhorn");
        let n = |t: &str| t.to_string();
        assert_eq!(ids(&search(&c, &s, "", &Options { empty: EmptyShows::Favorites, ..opts() }, &n)), vec!["bruh"]);
        assert_eq!(&ids(&search(&c, &s, "", &opts(), &n))[..2], &["onair", "airhorn"]);
        assert_eq!(search(&c, &s, "", &Options { limit: 3, ..opts() }, &n).len(), 3);
    }

    #[test]
    fn actions_first_before_typing() {
        let mut c = cfg();
        c.sounds[5].favorite = true;
        c.replay.enabled = true;
        c.replay.long = true;
        let s = PlayStats::default();
        let n = |t: &str| t.to_string();
        let o = || Options { empty: EmptyShows::Favorites, empty_actions: true, ..opts() };
        assert_eq!(ids(&search(&c, &s, "", &o(), &n)), vec![LAST_REPLAY_SLOT, SAVE_REPLAY_SLOT, SAVE_LONG_REPLAY_SLOT, STOP_ALL_SLOT, "bruh"]);
        c.replay.long = false;
        assert_eq!(ids(&search(&c, &s, "", &o(), &n)), vec![LAST_REPLAY_SLOT, SAVE_REPLAY_SLOT, STOP_ALL_SLOT, "bruh"]);
        c.replay.enabled = false;
        assert_eq!(ids(&search(&c, &s, "", &o(), &n)), vec![LAST_REPLAY_SLOT, STOP_ALL_SLOT, "bruh"]);
        // Typing ranks as before.
        assert_eq!(ids(&search(&c, &s, "air", &o(), &n)), ids(&search(&c, &s, "air", &opts(), &n)));
    }

    #[test]
    fn matched_positions_for_highlighting() {
        assert_eq!(score("air", "Airhorn").unwrap().1, vec![0, 1, 2]);
        assert_eq!(score("ah", "Air Horn").unwrap().1, vec![0, 4]);
        assert!(score("zzz", "Airhorn").is_none());
    }
}
