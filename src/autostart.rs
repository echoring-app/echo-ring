//! "Start with Windows": a value under HKCU\...\CurrentVersion\Run.

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteKeyValueW, RegSetValueExW,
};
use windows::core::w;

/// Add or remove Echo Ring (this exe) from the programs started at log-in.
pub fn set(enabled: bool) -> Result<(), crate::Error> {
    // A test copy never replaces the entry of the real app.
    if std::env::var("ECHO_RING_INSTANCE").is_ok() {
        return Ok(());
    }
    let run_key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    unsafe {
        // The app used to be called Soundwheel: drop that entry, it points at the old exe.
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, run_key, w!("Soundwheel"));
        if !enabled {
            let r = RegDeleteKeyValueW(HKEY_CURRENT_USER, run_key, w!("Echo Ring"));
            return if r == ERROR_SUCCESS || r == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("cannot remove autostart entry ({})", r.0).into())
            };
        }
        let exe = std::env::current_exe()?;
        let value = format!("\"{}\" --tray", exe.display());
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
        let mut key = HKEY::default();
        let r = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            run_key,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        );
        if r != ERROR_SUCCESS {
            return Err(format!("cannot open the Run key ({})", r.0).into());
        }
        let r = RegSetValueExW(key, w!("Echo Ring"), None, REG_SZ, Some(bytes));
        let _ = RegCloseKey(key);
        if r != ERROR_SUCCESS {
            return Err(format!("cannot write autostart entry ({})", r.0).into());
        }
    }
    Ok(())
}

fn link_command(exe: &std::path::Path) -> String {
    format!("\"{}\" --open-link \"%1\"", exe.display())
}

/// Make this exe open `echoring://` links, for this user only. Called at every start: the app has
/// no installer, and its folder can move.
pub fn register_links(exe: &std::path::Path) -> Result<(), crate::Error> {
    let command = link_command(exe);
    let values = [
        (w!("Software\\Classes\\echoring"), w!(""), "URL:Echo Ring".to_string()),
        (w!("Software\\Classes\\echoring"), w!("URL Protocol"), String::new()),
        (w!("Software\\Classes\\echoring\\shell\\open\\command"), w!(""), command),
    ];
    for (path, name, value) in values {
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            let mut key = HKEY::default();
            let r = RegCreateKeyExW(HKEY_CURRENT_USER, path, None, None, REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut key, None);
            if r != ERROR_SUCCESS {
                return Err(format!("cannot open the key for links ({})", r.0).into());
            }
            let r = RegSetValueExW(key, name, None, REG_SZ, Some(bytes));
            let _ = RegCloseKey(key);
            if r != ERROR_SUCCESS {
                return Err(format!("cannot register links ({})", r.0).into());
            }
        }
    }
    Ok(())
}

/// Open Echo Ring once at the next sign-in (Windows deletes the entry after
/// using it). Used to finish the setup after the restart VB-Cable needs.
pub fn run_once(args: &str) -> Result<(), crate::Error> {
    let key_path = w!("Software\\Microsoft\\Windows\\CurrentVersion\\RunOnce");
    unsafe {
        let exe = std::env::current_exe()?;
        let value = format!("\"{}\" {args}", exe.display());
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
        let mut key = HKEY::default();
        let r = RegCreateKeyExW(HKEY_CURRENT_USER, key_path, None, None, REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut key, None);
        if r != ERROR_SUCCESS {
            return Err(format!("cannot open the RunOnce key ({})", r.0).into());
        }
        let r = RegSetValueExW(key, w!("Echo Ring setup"), None, REG_SZ, Some(bytes));
        let _ = RegCloseKey(key);
        if r != ERROR_SUCCESS {
            return Err(format!("cannot write the RunOnce entry ({})", r.0).into());
        }
    }
    Ok(())
}

/// Remove the one-time entry (the setup finished without a restart).
pub fn clear_run_once() {
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\RunOnce"), w!("Echo Ring setup"));
    }
}
