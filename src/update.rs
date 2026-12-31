//! Is there a newer Echo Ring? Asks GitHub for the number of the latest release, nothing more:
//! nothing is downloaded or installed. Slow: call it on a worker thread.

use crate::shareclient::{self, NetError};

/// Opened by the button of the notice. Never an address from the answer.
pub const DOWNLOAD_PAGE: &str = "https://github.com/echoring-app/echo-ring/releases/latest";
const LATEST: &str = "https://api.github.com/repos/echoring-app/echo-ring/releases/latest";
/// The answer is about 5 KB, with the text of the release.
const MAX: usize = 512 * 1024;

pub type Version = [u32; 3];

/// "v1.2.3" or "1.2.3". Anything else, such as a test version, is not a release.
pub fn parse(text: &str) -> Option<Version> {
    let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
    let mut next = || parts.next().filter(|p| p.bytes().all(|c| c.is_ascii_digit())).and_then(|p| p.parse().ok());
    let v = [next()?, next()?, next()?];
    parts.next().is_none().then_some(v)
}

pub fn text(v: Version) -> String {
    format!("{}.{}.{}", v[0], v[1], v[2])
}

/// The version of this program.
pub fn current() -> Version {
    parse(env!("CARGO_PKG_VERSION")).unwrap_or_default()
}

/// The latest published release.
pub fn latest() -> Result<Version, NetError> {
    version_in(&shareclient::fetch_file(LATEST, MAX)?).ok_or(NetError::Broken)
}

fn version_in(json: &[u8]) -> Option<Version> {
    parse(serde_json::from_slice::<serde_json::Value>(json).ok()?.get("tag_name")?.as_str()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_as_numbers() {
        assert_eq!(parse("v1.0.2"), Some([1, 0, 2]));
        assert!(parse("1.0.10") > parse("v1.0.9") && parse("2.0.0") > parse("1.9.9"));
        for bad in ["", "v", "1.0", "1.0.0.1", "1.0.0-beta", "1..0", "1.0.+2", "1.0.99999999999", "latest"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_ne!(current(), [0; 3]);
        assert_eq!(parse(&text([3, 20, 1])), Some([3, 20, 1]));
    }

    #[test]
    fn only_a_release_number_is_taken_from_the_answer() {
        assert_eq!(version_in(br#"{"tag_name":"v1.4.0","html_url":"https://example.com"}"#), Some([1, 4, 0]));
        for bad in [&b"{}"[..], b"<html>", br#"{"tag_name":5}"#, br#"{"tag_name":"v1.4.0 <b>"}"#, b"[]"] {
            assert_eq!(version_in(bad), None);
        }
    }

    #[test]
    #[ignore = "asks GitHub"]
    fn the_real_answer() {
        assert!(latest().unwrap() >= [1, 0, 1]);
    }
}
