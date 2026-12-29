//! Unpacks a small zip file into a folder: just what the VB-Cable package needs.
//! Everything is checked before anything is written.

use std::path::{Component, Path};

/// Most bytes that all the files may hold together.
const MAX_TOTAL: usize = 64 * 1024 * 1024;

fn u16_at(d: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(d.get(at..at.checked_add(2)?)?.try_into().ok()?) as usize)
}

fn u32_at(d: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(d.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |mut c, b| {
        c ^= *b as u32;
        for _ in 0..8 {
            c = (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg());
        }
        c
    })
}

/// The files of a zip: relative names (with `/`) and contents. None if anything is wrong with it.
pub fn read(zip: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    // The end record is the last thing in the file, before a comment of at most 64 KB.
    let first = zip.len().saturating_sub(22 + 0xFFFF);
    let end = (first..=zip.len().checked_sub(22)?).rev().find(|&i| zip[i..].starts_with(b"PK\x05\x06"))?;
    let count = u16_at(zip, end + 10)?;
    let mut at = u32_at(zip, end + 16)?;
    let mut files = Vec::new();
    let mut total = 0usize;
    for _ in 0..count {
        if !zip.get(at..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let (flags, method) = (u16_at(zip, at + 8)?, u16_at(zip, at + 10)?);
        let (crc, packed, size) = (u32_at(zip, at + 16)?, u32_at(zip, at + 20)?, u32_at(zip, at + 24)?);
        let (name_len, extra, comment) = (u16_at(zip, at + 28)?, u16_at(zip, at + 30)?, u16_at(zip, at + 32)?);
        let local = u32_at(zip, at + 42)?;
        let name = String::from_utf8_lossy(zip.get(at + 46..at + 46 + name_len)?).replace('\\', "/");
        at += 46 + name_len + extra + comment;
        if name.ends_with('/') {
            continue;
        }
        let plain = !name.contains(':') && Path::new(&name).components().all(|c| matches!(c, Component::Normal(_)));
        total = total.checked_add(size)?;
        if name.is_empty() || !plain || flags & 1 != 0 || total > MAX_TOTAL || !zip.get(local..)?.starts_with(b"PK\x03\x04") {
            return None;
        }
        let start = local + 30 + u16_at(zip, local + 26)? + u16_at(zip, local + 28)?;
        let raw = zip.get(start..start.checked_add(packed)?)?;
        let data = match method {
            0 => raw.to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(raw, size).ok()?,
            _ => return None,
        };
        if data.len() != size || crc32(&data) as usize != crc {
            return None;
        }
        files.push((name, data));
    }
    Some(files)
}

/// Write the files of a zip under `dir`.
pub fn unpack(zip: &[u8], dir: &Path) -> std::io::Result<()> {
    let files = read(zip).ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
    for (name, data) in files {
        let to = dir.join(name);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(to, data)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip(name: &str, data: &[u8], deflate: bool) -> Vec<u8> {
        let packed = if deflate { miniz_oxide::deflate::compress_to_vec(data, 6) } else { data.to_vec() };
        let method = if deflate { 8u16 } else { 0 };
        let mut common = Vec::new();
        common.extend([20, 0, 0, 0]);
        common.extend(method.to_le_bytes());
        common.extend([0; 4]);
        common.extend(crc32(data).to_le_bytes());
        common.extend((packed.len() as u32).to_le_bytes());
        common.extend((data.len() as u32).to_le_bytes());
        common.extend((name.len() as u16).to_le_bytes());
        common.extend([0, 0]);
        let mut z = b"PK\x03\x04".to_vec();
        z.extend(&common);
        z.extend(name.as_bytes());
        z.extend(&packed);
        let dir = z.len() as u32;
        z.extend(b"PK\x01\x02\x14\x00");
        z.extend(&common);
        z.extend([0; 14]);
        z.extend(name.as_bytes());
        let len = z.len() as u32 - dir;
        z.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
        z.extend(len.to_le_bytes());
        z.extend(dir.to_le_bytes());
        z.extend([0, 0]);
        z
    }

    #[test]
    fn reads_stored_and_deflated() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let data = b"hello hello hello hello".repeat(50);
        for deflate in [false, true] {
            assert_eq!(read(&zip("a/b.txt", &data, deflate)).unwrap(), [("a/b.txt".to_string(), data.clone())]);
        }
    }

    #[test]
    fn refuses_bad_files() {
        for name in ["../x", "a/../../x", "/x", "C:/x", "a\\..\\..\\x", "x:y", ""] {
            assert!(read(&zip(name, b"1", false)).is_none(), "{name}");
        }
        let good = zip("a", &[7; 1000], true);
        for cut in 0..good.len() {
            assert!(read(&good[..cut]).is_none());
        }
        let mut bad = zip("a", b"12345", false);
        bad[31] ^= 1;
        assert!(read(&bad).is_none(), "wrong checksum");
    }
}
