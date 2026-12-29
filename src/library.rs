//! Sound library: config entries + decoded clips in an LRU cache capped in MB.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::SoundEntry;
use crate::sound::Sound;
use crate::Error;

/// Least-recently-used cache of decoded sounds, bounded by total PCM size.
pub struct SoundCache {
    cap_bytes: usize,
    used_bytes: usize,
    clock: u64,
    items: HashMap<String, (Arc<Sound>, PathBuf, u64)>,
}

impl SoundCache {
    pub fn new(cap_bytes: usize) -> Self {
        Self { cap_bytes, used_bytes: 0, clock: 0, items: HashMap::new() }
    }

    pub fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn set_capacity(&mut self, cap_bytes: usize) {
        self.cap_bytes = cap_bytes;
        self.evict(None);
    }

    pub fn has_room_for(&self, bytes: usize) -> bool {
        self.used_bytes + bytes <= self.cap_bytes
    }

    /// Cached clip for `id`, if it was decoded from `path`.
    pub fn get(&mut self, id: &str, path: &Path) -> Option<Arc<Sound>> {
        self.clock += 1;
        let clock = self.clock;
        match self.items.get_mut(id) {
            Some((s, p, used)) if p == path => {
                *used = clock;
                Some(s.clone())
            }
            _ => None,
        }
    }

    pub fn contains(&self, id: &str, path: &Path) -> bool {
        self.items.get(id).is_some_and(|(_, p, _)| p == path)
    }

    pub fn insert(&mut self, id: &str, path: &Path, sound: Arc<Sound>) {
        self.remove(id);
        self.clock += 1;
        self.used_bytes += sound.memory_bytes();
        self.items.insert(id.to_string(), (sound, path.to_path_buf(), self.clock));
        self.evict(Some(id));
    }

    pub fn remove(&mut self, id: &str) {
        if let Some((s, _, _)) = self.items.remove(id) {
            self.used_bytes -= s.memory_bytes();
        }
    }

    /// Drop least-recently-used clips until under the cap (never `keep`).
    /// A clip still playing stays alive through the mixer's reference.
    fn evict(&mut self, keep: Option<&str>) {
        while self.used_bytes > self.cap_bytes {
            let victim = self
                .items
                .iter()
                .filter(|(k, _)| Some(k.as_str()) != keep)
                .min_by_key(|(_, (_, _, used))| *used)
                .map(|(k, _)| k.clone());
            match victim {
                Some(k) => self.remove(&k),
                None => break,
            }
        }
    }
}

/// Stable non-zero tag for a sound id (FNV-1a), used by the mixer for restart/toggle/hold.
pub fn tag_for(id: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in id.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h.max(1)
}

pub struct Library {
    base_dir: PathBuf,
    entries: Vec<SoundEntry>,
    pub cache: SoundCache,
}

impl Library {
    /// `base_dir` resolves relative sound paths (the config folder).
    pub fn new(base_dir: PathBuf, cache_mb: u32) -> Self {
        Self { base_dir, entries: Vec::new(), cache: SoundCache::new(cache_mb as usize * 1_048_576) }
    }

    pub fn set_entries(&mut self, entries: Vec<SoundEntry>, cache_mb: u32) {
        // Forget cached clips whose id disappeared; changed paths miss naturally in `get`.
        let ids: Vec<String> = self.cache.items.keys().cloned().collect();
        for id in ids {
            if !entries.iter().any(|e| e.id == id) {
                self.cache.remove(&id);
            }
        }
        self.entries = entries;
        self.cache.set_capacity(cache_mb as usize * 1_048_576);
    }

    pub fn entries(&self) -> &[SoundEntry] {
        &self.entries
    }

    pub fn entry(&self, id: &str) -> Option<&SoundEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn resolve(&self, path: &str) -> PathBuf {
        let p = PathBuf::from(path);
        if p.is_absolute() { p } else { self.base_dir.join(p) }
    }

    /// Cache key of a sound: its file plus its trim, fades and effects, so an edit is a cache miss.
    pub fn cache_key(&self, e: &SoundEntry) -> PathBuf {
        PathBuf::from(e.edit_key(&self.resolve(&e.path).to_string_lossy()))
    }

    /// Decoded clip, decoding it now if it is not cached.
    pub fn get(&mut self, id: &str) -> Result<(Arc<Sound>, f32), Error> {
        let entry = self.entry(id).ok_or_else(|| format!("no sound with id \"{id}\""))?;
        let volume = entry.volume;
        let entry = entry.clone();
        let path = self.resolve(&entry.path);
        let key = self.cache_key(&entry);
        if let Some(s) = self.cache.get(id, &key) {
            return Ok((s, volume));
        }
        let sound = Arc::new(Sound::load_for(&path, &entry)?);
        self.cache.insert(id, &key, sound.clone());
        Ok((sound, volume))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(frames: usize) -> Arc<Sound> {
        Arc::new(Sound::from_stereo("t", vec![0.0; frames * 2]))
    }

    #[test]
    fn lru_evicts_least_recently_used_when_over_cap() {
        let mb = 1_048_576;
        let mut c = SoundCache::new(3 * mb);
        let one_mb = mb / 8; // frames: 2 ch * 4 bytes
        let p = Path::new("x");
        c.insert("a", p, clip(one_mb));
        c.insert("b", p, clip(one_mb));
        c.insert("c", p, clip(one_mb));
        assert!(c.get("a", p).is_some()); // a is now most recent
        c.insert("d", p, clip(one_mb)); // evicts b
        assert!(c.get("b", p).is_none());
        assert!(c.get("a", p).is_some() && c.get("c", p).is_some() && c.get("d", p).is_some());
        assert_eq!(c.used_bytes(), 3 * mb);
    }

    #[test]
    fn oversized_clip_is_kept_alone() {
        let mut c = SoundCache::new(1_000);
        let p = Path::new("x");
        c.insert("small", p, clip(10));
        c.insert("huge", p, clip(10_000));
        assert!(c.get("huge", p).is_some(), "the clip just inserted is never evicted");
        assert!(c.get("small", p).is_none());
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn changed_path_is_a_miss() {
        let mut c = SoundCache::new(1 << 20);
        c.insert("a", Path::new("old.wav"), clip(10));
        assert!(c.get("a", Path::new("new.wav")).is_none());
        assert!(c.contains("a", Path::new("old.wav")));
    }

    #[test]
    fn relative_paths_resolve_against_config_dir() {
        let lib = Library::new(PathBuf::from(r"C:\cfg"), 64);
        assert_eq!(lib.resolve("sounds/a.mp3"), PathBuf::from(r"C:\cfg").join("sounds/a.mp3"));
        assert_eq!(lib.resolve(r"D:\x\b.wav"), PathBuf::from(r"D:\x\b.wav"));
    }
}
