//! Is this really VB-Audio's installer? Windows itself checks the digital signature of the file.

use std::fs::{File, OpenOptions};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CERT_E_REVOCATION_FAILURE, CRYPT_E_NO_REVOCATION_CHECK, CRYPT_E_REVOCATION_OFFLINE, HANDLE, HWND};
use windows::Win32::Security::Cryptography::{CERT_CONTEXT, CERT_NAME_ATTR_TYPE, CertGetNameStringW};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_DISABLE_MD2_MD4,
    WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT, WTD_REVOKE_NONE, WTD_REVOKE_WHOLECHAIN, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY,
    WTD_UI_NONE, WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows::core::{HRESULT, PCWSTR};

/// VB-Audio signs as its author, Vincent Burel: name and French company number in the certificate.
const VB_AUDIO: (&str, &str) = ("BUREL VINCENT Entrepreneur individuel", "423 734 177");

/// A file that passed the check. While this is kept, nobody can change, replace or delete the file, so
/// what runs is what was checked.
#[derive(Debug)]
pub struct Checked {
    path: PathBuf,
    _lock: File,
}

impl Checked {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// The file, if VB-Audio signed it and nothing in it changed since. None for everything else.
pub fn vb_audio(path: &Path) -> Option<Checked> {
    signed_by(path, VB_AUDIO)
}

fn signed_by(path: &Path, (name, number): (&str, &str)) -> Option<Checked> {
    let lock = open_locked(path)?;
    let (n, c) = signer(path, &lock)?;
    (n == name && c == number).then(|| Checked { path: path.to_path_buf(), _lock: lock })
}

/// Others may read (and start) the file, not write or delete it.
fn open_locked(path: &Path) -> Option<File> {
    const FILE_SHARE_READ: u32 = 1;
    OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path).ok()
}

/// Organisation and its number in the certificate that signed the file, if Windows trusts the signature.
fn signer(path: &Path, file: &File) -> Option<(String, String)> {
    match verify(path, file, true) {
        Ok(who) => who,
        // The list of withdrawn certificates can't be reached (a firewall, for example): a withdrawn one is
        // refused when Windows knows about it, but this alone is no reason to refuse.
        Err(e) if [CERT_E_REVOCATION_FAILURE, CRYPT_E_REVOCATION_OFFLINE, CRYPT_E_NO_REVOCATION_CHECK].contains(&e) => verify(path, file, false).ok()?,
        Err(_) => None,
    }
}

fn verify(path: &Path, file: &File, revocation: bool) -> Result<Option<(String, String)>, HRESULT> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide.as_ptr()),
        hFile: HANDLE(file.as_raw_handle()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: if revocation { WTD_REVOKE_WHOLECHAIN } else { WTD_REVOKE_NONE },
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: if revocation { WTD_DISABLE_MD2_MD4 | WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT } else { WTD_DISABLE_MD2_MD4 },
        ..Default::default()
    };
    let no_window = HWND(-1isize as *mut _);
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    unsafe {
        let result = HRESULT(WinVerifyTrust(no_window, &mut action, &mut data as *mut _ as *mut _));
        let who = if result.0 == 0 { certificate(&data).map(|c| (field(c, c"2.5.4.10"), field(c, c"2.5.4.5"))) } else { None };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(no_window, &mut action, &mut data as *mut _ as *mut _);
        if result.0 == 0 { Ok(who) } else { Err(result) }
    }
}

/// The certificate that signed the file. Valid until the check is closed.
unsafe fn certificate(data: &WINTRUST_DATA) -> Option<*const CERT_CONTEXT> {
    unsafe {
        let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
        if provider.is_null() {
            return None;
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, false, 0);
        if signer.is_null() {
            return None;
        }
        let cert = WTHelperGetProvCertFromChain(signer, 0);
        (!cert.is_null() && !(*cert).pCert.is_null()).then(|| (*cert).pCert)
    }
}

/// One field of the owner of a certificate. Empty if it is not there.
unsafe fn field(cert: *const CERT_CONTEXT, oid: &std::ffi::CStr) -> String {
    let mut text = [0u16; 256];
    let n = unsafe { CertGetNameStringW(cert, CERT_NAME_ATTR_TYPE, 0, Some(oid.as_ptr() as *const _), Some(&mut text)) } as usize;
    String::from_utf16_lossy(&text[..n.saturating_sub(1).min(text.len())])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Signed inside the file, on every Windows.
    const SOMEONE_ELSE: &str = r"C:\Windows\explorer.exe";

    fn temp(name: &str, data: &[u8]) -> PathBuf {
        let p = std::env::temp_dir().join(format!("echo-ring-signature-{}-{name}", std::process::id()));
        std::fs::write(&p, data).unwrap();
        p
    }

    fn who(p: &Path) -> Option<(String, String)> {
        signer(p, &open_locked(p)?)
    }

    #[test]
    fn only_a_good_signature_of_vb_audio() {
        // Signed by someone else: a good signature, but not theirs.
        let other = who(Path::new(SOMEONE_ELSE)).expect("signed by Microsoft");
        assert_eq!(other.0, "Microsoft Corporation");
        assert!(vb_audio(Path::new(SOMEONE_ELSE)).is_none());
        assert!(signed_by(Path::new(SOMEONE_ELSE), (&other.0, "another number")).is_none());
        // The same file with one changed byte.
        let mut data = std::fs::read(SOMEONE_ELSE).unwrap();
        let good = temp("same.exe", &data);
        assert_eq!(who(&good), Some(other));
        let at = data.len() / 2;
        data[at] ^= 1;
        let changed = temp("changed.exe", &data);
        assert_eq!(who(&changed), None);
        // Not signed, not a program, not there.
        let unsigned = std::env::current_exe().unwrap();
        assert_eq!(who(&unsigned), None);
        assert!(vb_audio(&unsigned).is_none());
        let text = temp("text.exe", b"not a program");
        assert!(vb_audio(&text).is_none() && vb_audio(Path::new(r"C:\no such file.exe")).is_none());
        for p in [good, changed, text] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn a_checked_file_cannot_change() {
        let p = temp("lock.exe", &std::fs::read(r"C:\Windows\System32\whoami.exe").unwrap());
        let lock = open_locked(&p).unwrap();
        assert!(std::fs::write(&p, b"x").is_err());
        assert!(std::fs::remove_file(&p).is_err());
        assert!(std::fs::rename(&p, p.with_extension("old")).is_err());
        assert!(std::process::Command::new(&p).output().unwrap().status.success(), "it still starts");
        drop(lock);
        std::fs::remove_file(&p).unwrap();
    }

    /// The real package: VBCABLE_ZIP=<file> cargo test real_package -- --ignored. Starts nothing.
    #[test]
    #[ignore]
    fn real_package() {
        let zip = std::fs::read(std::env::var("VBCABLE_ZIP").unwrap()).unwrap();
        let dir = std::env::temp_dir().join(format!("echo-ring-signature-pack-{}", std::process::id()));
        crate::unzip::unpack(&zip, &dir).unwrap();
        let setup = dir.join("VBCABLE_Setup_x64.exe");
        println!("{:?}", who(&setup));
        let checked = vb_audio(&setup).expect("signed by VB-Audio");
        assert!(std::fs::write(checked.path(), b"x").is_err());
        drop(checked);
        let mut data = std::fs::read(&setup).unwrap();
        for at in [0x200, data.len() / 3, data.len() / 2] {
            data[at] ^= 1;
            std::fs::write(&setup, &data).unwrap();
            assert!(vb_audio(&setup).is_none(), "changed at {at}");
            data[at] ^= 1;
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
