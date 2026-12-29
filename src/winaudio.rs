//! Windows sound settings that the setup guide can change for the user (always
//! after asking): the default playback / recording devices, and device volume.
//!
//! Setting the default device uses `IPolicyConfig`, an interface Windows itself
//! uses for the Sound control panel. It is not documented, but sound tools have
//! relied on it since Windows 7.

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, ERole, IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eCommunications, eConsole,
    eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, PWSTR};

use crate::Error;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Endpoint {
    /// Windows device id (stable across restarts).
    pub id: String,
    pub name: String,
}

fn com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator, Error> {
    com();
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| format!("audio devices: {e}").into()) }
}

fn describe(dev: &IMMDevice) -> Option<Endpoint> {
    unsafe {
        let id_p = dev.GetId().ok()?;
        let id = id_p.to_string().ok();
        CoTaskMemFree(Some(id_p.0 as *const _));
        let store = dev.OpenPropertyStore(STGM_READ).ok()?;
        let name = store.GetValue(&PKEY_Device_FriendlyName).ok().map(|v| v.to_string()).unwrap_or_default();
        Some(Endpoint { id: id?, name })
    }
}

/// The current Windows default playback (`render = true`) or recording device.
pub fn default_endpoint(render: bool) -> Option<Endpoint> {
    let e = enumerator().ok()?;
    let dev = unsafe { e.GetDefaultAudioEndpoint(if render { eRender } else { eCapture }, eConsole) }.ok()?;
    describe(&dev)
}

/// All active playback or recording devices.
pub fn endpoints(render: bool) -> Vec<Endpoint> {
    let Ok(e) = enumerator() else { return Vec::new() };
    unsafe {
        let Ok(list) = e.EnumAudioEndpoints(if render { eRender } else { eCapture }, DEVICE_STATE_ACTIVE) else { return Vec::new() };
        let n = list.GetCount().unwrap_or(0);
        (0..n).filter_map(|i| list.Item(i).ok()).filter_map(|d| describe(&d)).collect()
    }
}

/// Is this one of the VB-Audio cable devices?
pub fn is_cable(e: &Endpoint) -> bool {
    let n = e.name.to_lowercase();
    n.contains("vb-audio") || n.contains("cable input") || n.contains("cable output")
}

/// `IPolicyConfig` (undocumented, used by the Sound control panel). Only the one
/// method we need is called, through the raw vtable: IUnknown's 3 methods, then
/// GetMixFormat, GetDeviceFormat, ResetDeviceFormat, SetDeviceFormat,
/// GetProcessingPeriod, SetProcessingPeriod, GetShareMode, SetShareMode,
/// GetPropertyValue, SetPropertyValue, then SetDefaultEndpoint (slot 13).
const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const SET_DEFAULT_ENDPOINT_SLOT: usize = 13;

/// Make a device the Windows default for every role (games, music, calls).
pub fn set_default_endpoint(id: &str) -> Result<(), Error> {
    com();
    unsafe {
        let unk: IUnknown = CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL).map_err(|e| format!("sound settings: {e}"))?;
        let mut raw: *mut core::ffi::c_void = std::ptr::null_mut();
        unk.query(&IID_POLICY_CONFIG, &mut raw).ok().map_err(|e| format!("sound settings: {e}"))?;
        if raw.is_null() {
            return Err("sound settings: interface not available".into());
        }
        type SetDefault = unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR, ERole) -> HRESULT;
        type Release = unsafe extern "system" fn(*mut core::ffi::c_void) -> u32;
        let vtbl = *(raw as *const *const usize);
        let set_default: SetDefault = std::mem::transmute(*vtbl.add(SET_DEFAULT_ENDPOINT_SLOT));
        let release: Release = std::mem::transmute(*vtbl.add(2));
        let wid = HSTRING::from(id);
        let mut result = Ok(());
        for role in [eConsole, eMultimedia, eCommunications] {
            if let Err(e) = set_default(raw, PCWSTR(wid.as_ptr()), role).ok() {
                result = Err(format!("cannot set the default device: {e}").into());
                break;
            }
        }
        release(raw);
        result
    }
}

/// Set a device's Windows volume (0..1) and unmute it.
pub fn set_volume(id: &str, level: f32) -> Result<(), Error> {
    let e = enumerator()?;
    unsafe {
        let dev = e.GetDevice(&HSTRING::from(id)).map_err(|e| format!("device not found: {e}"))?;
        let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).map_err(|e| format!("volume: {e}"))?;
        vol.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null()).map_err(|e| format!("volume: {e}"))?;
        vol.SetMute(false, std::ptr::null()).map_err(|e| format!("volume: {e}"))?;
    }
    Ok(())
}

/// Current Windows volume of a device (0..1).
pub fn volume(id: &str) -> Option<f32> {
    let e = enumerator().ok()?;
    unsafe {
        let dev = e.GetDevice(&HSTRING::from(id)).ok()?;
        let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
        vol.GetMasterVolumeLevelScalar().ok()
    }
}

/// Is the device muted in Windows?
pub fn muted(id: &str) -> Option<bool> {
    let e = enumerator().ok()?;
    unsafe {
        let dev = e.GetDevice(&HSTRING::from(id)).ok()?;
        let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
        vol.GetMute().ok().map(|m| m.as_bool())
    }
}

/// A program that has a device open, as the Windows volume mixer sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppAudio {
    /// Name of its exe in lower case, such as "discord.exe".
    pub app: String,
    pub device: Endpoint,
    /// True: it listens to this device (a mic). False: it plays into it.
    pub listens: bool,
    /// Sound is flowing right now (for a mic: in a call, or in a mic test).
    pub active: bool,
}

/// Which programs listen to or play into which device. Only reads.
pub fn apps() -> Vec<AppAudio> {
    let mut out = Vec::new();
    let Ok(e) = enumerator() else { return out };
    for listens in [true, false] {
        unsafe {
            let Ok(list) = e.EnumAudioEndpoints(if listens { eCapture } else { eRender }, DEVICE_STATE_ACTIVE) else { continue };
            for dev in (0..list.GetCount().unwrap_or(0)).filter_map(|i| list.Item(i).ok()) {
                let Some(device) = describe(&dev) else { continue };
                let Ok(manager) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
                let Ok(sessions) = manager.GetSessionEnumerator() else { continue };
                for i in 0..sessions.GetCount().unwrap_or(0) {
                    let Some(s) = sessions.GetSession(i).ok().and_then(|s| s.cast::<IAudioSessionControl2>().ok()) else { continue };
                    let Some(app) = s.GetProcessId().ok().and_then(exe_name) else { continue };
                    let active = s.GetState().is_ok_and(|s| s == AudioSessionStateActive);
                    out.push(AppAudio { app, device: device.clone(), listens, active });
                }
            }
        }
    }
    out
}

fn exe_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None; // Windows' own sounds
    }
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(p);
        ok.then(|| String::from_utf16_lossy(&buf[..n as usize]).rsplit('\\').next().unwrap_or_default().to_lowercase())
    }
}

/// Does Windows turn other sounds down (or off) during a call? It does unless "Do nothing" is
/// chosen in Sound > Communications.
pub fn lowers_sounds_in_calls() -> bool {
    let mut value = 1u32;
    let mut size = 4u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Multimedia\\Audio"),
            windows::core::w!("UserDuckingPreference"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        );
    }
    value != 3
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read-only: lists devices and reads the defaults and volumes, changes nothing.
    #[test]
    fn reads_devices_without_changing_anything() {
        let outs = endpoints(true);
        let ins = endpoints(false);
        if let Some(d) = default_endpoint(true) {
            assert!(outs.iter().any(|e| e.id == d.id), "default output is in the list");
            assert!(volume(&d.id).is_some_and(|v| (0.0..=1.0).contains(&v)));
        }
        if let Some(d) = default_endpoint(false) {
            assert!(ins.iter().any(|e| e.id == d.id), "default input is in the list");
        }
        for a in apps() {
            assert!(a.app.ends_with(".exe") && (if a.listens { &ins } else { &outs }).contains(&a.device), "{a:?}");
        }
        lowers_sounds_in_calls();
        assert!(is_cable(&Endpoint { id: String::new(), name: "CABLE Input (VB-Audio Virtual Cable)".into() }));
        assert!(!is_cable(&Endpoint { id: String::new(), name: "Casque (WH-1000XM3)".into() }));
    }
}
