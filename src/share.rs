//! Encrypted shares: what is uploaded, and the links that open it.
//!
//! Envelope v1: "ERSH", version 1, flags (bit 0 = password), 16-byte salt, 24-byte nonce,
//! then XChaCha20-Poly1305 of the `.echoring` bytes with those 46 header bytes authenticated.
//! Key = HKDF-SHA256(salt, link key [+ Argon2id(password, salt)]).

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::XChaCha20Poly1305;

const MAGIC: &[u8; 4] = b"ERSH";
const HEADER: usize = 46;
const HAS_PASSWORD: u8 = 1;
/// Largest upload the service takes.
pub const MAX_SEALED: usize = 20 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareError {
    /// Not an Echo Ring share, or a damaged link.
    Invalid,
    /// Made by a newer Echo Ring.
    TooNew,
    TooLarge,
    PasswordNeeded,
    /// Wrong password or link, or the data was changed.
    CannotOpen,
    /// Windows could not give random numbers or memory.
    System,
}

pub type LinkKey = [u8; 16];

pub fn new_link_key() -> Result<LinkKey, ShareError> {
    random()
}

fn random<const N: usize>() -> Result<[u8; N], ShareError> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|_| ShareError::System)?;
    Ok(b)
}

fn derive(link: &LinkKey, password: Option<&str>, salt: &[u8]) -> Result<[u8; 32], ShareError> {
    let mut ikm = link.to_vec();
    if let Some(p) = password {
        // 64 MiB, 3 passes: slow to guess, well under a second on a gaming PC.
        let params = Params::new(64 * 1024, 3, 1, Some(32)).map_err(|_| ShareError::System)?;
        let mut stretched = [0u8; 32];
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(p.as_bytes(), salt, &mut stretched)
            .map_err(|_| ShareError::System)?;
        ikm.extend_from_slice(&stretched);
    }
    let mut key = [0u8; 32];
    hkdf::Hkdf::<sha2::Sha256>::new(Some(salt), &ikm).expand(b"echo-ring share v1", &mut key).map_err(|_| ShareError::System)?;
    Ok(key)
}

fn some_password(p: Option<&str>) -> Option<&str> {
    p.filter(|p| !p.is_empty())
}

pub fn seal(board: &[u8], link: &LinkKey, password: Option<&str>) -> Result<Vec<u8>, ShareError> {
    let password = some_password(password);
    if board.len() + HEADER + 16 > MAX_SEALED {
        return Err(ShareError::TooLarge);
    }
    let salt: [u8; 16] = random()?;
    let nonce: [u8; 24] = random()?;
    let mut out = Vec::with_capacity(board.len() + HEADER + 16);
    out.extend_from_slice(MAGIC);
    out.push(1);
    out.push(if password.is_some() { HAS_PASSWORD } else { 0 });
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    let key = derive(link, password, &salt)?;
    let body = XChaCha20Poly1305::new(&key.into())
        .encrypt(&nonce.into(), Payload { msg: board, aad: &out })
        .map_err(|_| ShareError::System)?;
    out.extend_from_slice(&body);
    Ok(out)
}

/// Does this share ask for a password? Call it before showing the password box.
pub fn needs_password(sealed: &[u8]) -> Result<bool, ShareError> {
    if sealed.len() > MAX_SEALED {
        return Err(ShareError::TooLarge);
    }
    if sealed.len() < HEADER + 16 || &sealed[..4] != MAGIC {
        return Err(ShareError::Invalid);
    }
    if sealed[4] != 1 || sealed[5] & !HAS_PASSWORD != 0 {
        return Err(ShareError::TooNew);
    }
    Ok(sealed[5] & HAS_PASSWORD != 0)
}

pub fn open(sealed: &[u8], link: &LinkKey, password: Option<&str>) -> Result<Vec<u8>, ShareError> {
    let password = match (needs_password(sealed)?, some_password(password)) {
        (true, None) => return Err(ShareError::PasswordNeeded),
        (true, p) => p,
        (false, _) => None,
    };
    let (head, body) = sealed.split_at(HEADER);
    let key = derive(link, password, &head[6..22])?;
    let nonce: [u8; 24] = head[22..46].try_into().map_err(|_| ShareError::Invalid)?;
    XChaCha20Poly1305::new(&key.into()).decrypt(&nonce.into(), Payload { msg: body, aad: head }).map_err(|_| ShareError::CannotOpen)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Lowercase UUID.
    pub id: String,
    pub key: LinkKey,
}

impl Link {
    /// `server` like `https://share.example`.
    pub fn url(&self, server: &str) -> String {
        format!("{}/s/{}#{}", server.trim_end_matches('/'), self.id, b64(&self.key))
    }

    /// Reads a pasted `https://.../s/<id>#<key>` or a clicked `echoring://s/<id>/<key>`.
    /// The website in the link is ignored on purpose: downloads only use the configured server.
    pub fn parse(text: &str) -> Result<Link, ShareError> {
        let t = text.trim();
        let (id, key) = if let Some(rest) = t.strip_prefix("echoring://s/") {
            rest.split_once('/').ok_or(ShareError::Invalid)?
        } else if t.starts_with("https://") {
            let (page, key) = t.split_once('#').ok_or(ShareError::Invalid)?;
            (page.rsplit_once("/s/").ok_or(ShareError::Invalid)?.1, key)
        } else {
            return Err(ShareError::Invalid);
        };
        // Some browsers add a slash at the end of custom links.
        let key = unb64(key.trim_end_matches('/')).ok_or(ShareError::Invalid)?;
        let uuid = id.len() == 36
            && id.bytes().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == b'-' } else { matches!(c, b'0'..=b'9' | b'a'..=b'f') });
        if uuid { Ok(Link { id: id.to_string(), key }) } else { Err(ShareError::Invalid) }
    }
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn b64(key: &LinkKey) -> String {
    let n = u128::from_be_bytes(*key);
    // 22 characters of 6 bits: 128 bits of key, then 4 zero bits.
    (0..22).map(|i| if i < 21 { (n >> (122 - 6 * i)) & 63 } else { (n & 3) << 4 }).map(|v| ALPHABET[v as usize] as char).collect()
}

/// Any bytes, in the same alphabet and without padding.
fn b64_all(bytes: &[u8]) -> String {
    let mut out = String::new();
    for part in bytes.chunks(3) {
        let n = part.iter().fold(0u32, |n, &b| n << 8 | b as u32) << (8 * (3 - part.len()));
        (0..=part.len()).for_each(|i| out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char));
    }
    out
}

/// What the votes of this PC are made from: 64 hex digits that never leave it.
pub fn new_vote_secret() -> Result<String, ShareError> {
    Ok(random::<32>()?.iter().map(|b| format!("{b:02x}")).collect())
}

/// SHA-256(secret, id): another code for every item, that says nothing about the secret.
pub fn vote_code(secret: &str, id: &str) -> Option<String> {
    use sha2::Digest;
    if secret.len() != 64 || !secret.is_ascii() {
        return None;
    }
    let mut h = sha2::Sha256::new();
    for i in (0..64).step_by(2) {
        h.update([u8::from_str_radix(&secret[i..i + 2], 16).ok()?]);
    }
    h.update(id.as_bytes());
    Some(b64_all(&h.finalize()))
}

fn unb64(s: &str) -> Option<LinkKey> {
    if s.len() != 22 {
        return None;
    }
    let mut n = 0u128;
    for (i, c) in s.bytes().enumerate() {
        let v = ALPHABET.iter().position(|&a| a == c)? as u128;
        if i < 21 {
            n = n << 6 | v;
        } else if v & 15 != 0 {
            return None;
        } else {
            n = n << 2 | v >> 4;
        }
    }
    Some(n.to_be_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0b6f2c1e-1c55-4b0e-9d2a-7f1f4b1f9a10";

    #[test]
    fn seal_and_open() {
        let k = new_link_key().unwrap();
        let s = seal(b"ERBD board", &k, None).unwrap();
        assert!(!needs_password(&s).unwrap());
        assert_eq!(open(&s, &k, None).unwrap(), b"ERBD board");
        assert_eq!(open(&s, &new_link_key().unwrap(), None), Err(ShareError::CannotOpen));
        assert_ne!(s, seal(b"ERBD board", &k, None).unwrap(), "same board, different bytes each time");
    }

    #[test]
    fn password() {
        let k = new_link_key().unwrap();
        let s = seal(b"board", &k, Some("été 🔒")).unwrap();
        assert!(needs_password(&s).unwrap());
        assert_eq!(open(&s, &k, None), Err(ShareError::PasswordNeeded));
        assert_eq!(open(&s, &k, Some("nope")), Err(ShareError::CannotOpen));
        assert_eq!(open(&s, &k, Some("été 🔒")).unwrap(), b"board");
        assert!(!needs_password(&seal(b"board", &k, Some("")).unwrap()).unwrap());
    }

    #[test]
    fn any_changed_byte_is_refused() {
        let k = new_link_key().unwrap();
        let s = seal(b"board", &k, None).unwrap();
        for i in 0..s.len() {
            let mut t = s.clone();
            t[i] ^= 1;
            assert!(open(&t, &k, None).is_err(), "byte {i}");
            assert!(open(&s[..i], &k, None).is_err());
        }
    }

    #[test]
    fn too_large() {
        assert_eq!(seal(&vec![0; MAX_SEALED], &[0; 16], None), Err(ShareError::TooLarge));
        assert_eq!(seal(&vec![0; MAX_SEALED - 62], &[0; 16], None).unwrap().len(), MAX_SEALED);
    }

    #[test]
    fn links() {
        for key in [[0u8; 16], [255; 16], *b"0123456789abcdef", new_link_key().unwrap()] {
            let l = Link { id: ID.into(), key };
            let url = l.url("https://share.example/");
            assert_eq!(Link::parse(&format!(" {url}\n")).unwrap(), l);
            let k = url.split_once('#').unwrap().1;
            assert_eq!(k.len(), 22);
            assert_eq!(Link::parse(&format!("echoring://s/{ID}/{k}/")).unwrap(), l);
        }
        assert_eq!(b64(b"0123456789abcdef"), "MDEyMzQ1Njc4OWFiY2RlZg", "standard base64url");
        assert_eq!(b64_all(b"0123456789abcdef"), "MDEyMzQ1Njc4OWFiY2RlZg");
        // SHA-256 of 32 zero bytes, as any other tool gives it.
        assert_eq!(vote_code(&"00".repeat(32), "").unwrap(), "Zmh6rfhivXdsj8GLjp-OIAiXFIVu4jOzkCpZHQ1fKSU");
        assert!(vote_code("", "x").is_none());
        let k = "MDEyMzQ1Njc4OWFiY2RlZg";
        for bad in [
            format!("https://x/s/{ID}"),
            format!("https://x/s/{ID}#short"),
            format!("https://x/s/../etc#{k}"),
            format!("echoring://s/{ID}?x=1/{k}"),
            format!("echoring://run/{ID}/{k}"),
            format!("file:///s/{ID}#{k}"),
            format!("https://x/s/{ID}#MDEyMzQ1Njc4OWFiY2RlZh"),
        ] {
            assert_eq!(Link::parse(&bad), Err(ShareError::Invalid), "{bad}");
        }
    }
}
