//! How often and when each sound was played, for "Recently played" and "Most played".
//! Kept in its own small file (`play-stats.toml`) so playing a sound never rewrites
//! the settings file; the tray app writes it at most every few seconds.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Stat {
    pub count: u32,
    /// Seconds since 1970 of the last play.
    pub last: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayStats {
    pub plays: HashMap<String, Stat>,
    #[serde(skip)]
    dirty: bool,
}

impl PlayStats {
    pub fn path(config_dir: &Path) -> PathBuf {
        config_dir.join("play-stats.toml")
    }

    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn record(&mut self, id: &str) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let s = self.plays.entry(id.to_string()).or_default();
        s.count = s.count.saturating_add(1);
        s.last = now;
        self.dirty = true;
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Write if anything changed (atomic: temp file + rename).
    pub fn save(&mut self, path: &Path) -> std::io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let text = toml::to_string(self).unwrap_or_default();
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        self.dirty = false;
        Ok(())
    }

    pub fn get(&self, id: &str) -> Stat {
        self.plays.get(id).copied().unwrap_or_default()
    }

    /// Forget sounds that no longer exist.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        let before = self.plays.len();
        self.plays.retain(|k, _| keep(k));
        if self.plays.len() != before {
            self.dirty = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("echo-ring-stats-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = PlayStats::path(&dir);
        let mut s = PlayStats::default();
        s.record("airhorn");
        s.record("airhorn");
        s.record("bruh");
        assert!(s.is_dirty());
        s.save(&p).unwrap();
        assert!(!s.is_dirty());
        let back = PlayStats::load(&p);
        assert_eq!(back.get("airhorn").count, 2);
        assert!(back.get("bruh").last > 0);
        assert_eq!(back.get("nope").count, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
