//! English / French. Texts are written in English in the code and looked up with
//! [`tr`]; a missing translation falls back to English.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static FRENCH: AtomicBool = AtomicBool::new(false);

/// "en", "fr", or "" / "auto" for the Windows display language.
pub fn set_language(code: &str) {
    let fr = match code.trim().to_ascii_lowercase().as_str() {
        "fr" | "french" | "francais" | "français" => true,
        "en" | "english" => false,
        _ => system_is_french(),
    };
    FRENCH.store(fr, Ordering::Relaxed);
}

pub fn is_french() -> bool {
    FRENCH.load(Ordering::Relaxed)
}

/// Is Windows itself in French?
pub fn system_is_french() -> bool {
    let lang = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    lang & 0x3FF == 0x0C // LANG_FRENCH
}

/// The text in the current language.
pub fn tr(en: &str) -> &str {
    if !is_french() {
        return en;
    }
    table().get(en).copied().unwrap_or(en)
}

fn table() -> &'static HashMap<&'static str, &'static str> {
    static T: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    T.get_or_init(|| crate::i18n_fr::FR.iter().copied().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `tr("...")` in the window, tray and notifications has a French version.
    #[test]
    fn every_text_is_translated() {
        let sources = [include_str!("settings.rs"), include_str!("settings/links.rs"), include_str!("settings/browse.rs"), include_str!("settings/smartlist.rs"), include_str!("settings/sharing.rs"), include_str!("settings/votes.rs"), include_str!("settings/update.rs"), include_str!("settings/tour.rs"), include_str!("settings/discord_pic.rs"), include_str!("main.rs")];
        let mut missing = Vec::new();
        for src in sources {
            let mut rest = src;
            while let Some(i) = rest.find("tr(\"") {
                rest = &rest[i + 4..];
                let mut end = 0;
                let b = rest.as_bytes();
                while end < b.len() && !(b[end] == b'"' && (end == 0 || b[end - 1] != b'\\')) {
                    end += 1;
                }
                let lit = rest[..end].replace("\\\"", "\"").replace("\\n", "\n");
                if !table().contains_key(lit.as_str()) && !missing.contains(&lit) {
                    missing.push(lit);
                }
            }
        }
        for v in crate::voicefx::LiveVoice::ALL {
            assert!(table().contains_key(v.label()), "{}", v.label());
        }
        assert!(missing.is_empty(), "missing French for:\n{}", missing.join("\n"));
    }

    #[test]
    fn falls_back_to_english() {
        FRENCH.store(true, Ordering::Relaxed);
        assert_eq!(tr("Sounds"), "Sons");
        assert_eq!(tr("no such text"), "no such text");
        FRENCH.store(false, Ordering::Relaxed);
        assert_eq!(tr("Sounds"), "Sounds");
    }
}
