//! Lists active Windows audio output devices (Core Audio `IMMDeviceEnumerator`)
//! and switches the default playback device in 1 click via `IPolicyConfig`.

use std::ffi::c_void;

use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        Media::Audio::{
            DEVICE_STATE_ACTIVE, ERole, IMMDeviceEnumerator, MMDeviceEnumerator, eCommunications,
            eConsole, eMultimedia, eRender,
        },
        System::Com::{
            CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize, STGM_READ,
        },
    },
    core::{GUID, HRESULT, IUnknown, PCWSTR},
};

const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

#[derive(Clone, Debug)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

/// Minimal vtable layout of `IPolicyConfig` up to `SetDefaultEndpoint` (slot 13).
#[repr(C)]
struct IPolicyConfigVtbl {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_mix_format: usize,
    get_device_format: usize,
    reset_device_format: usize,
    set_device_format: usize,
    get_processing_period: usize,
    set_processing_period: usize,
    get_share_mode: usize,
    set_share_mode: usize,
    get_property_value: usize,
    set_property_value: usize,
    set_default_endpoint:
        unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT,
}

/// Pairs a successful `CoInitializeEx` (also `S_FALSE`, which counts too) with
/// `CoUninitialize`. Declare it before any COM object: locals drop in reverse
/// order, so the objects are released first.
struct ComGuard(bool);

impl ComGuard {
    fn init() -> Self {
        // SAFETY: Initializes COM for this thread; undone in `Drop` if it worked.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Balances the successful `CoInitializeEx` of `init`.
            unsafe { CoUninitialize() };
        }
    }
}

/// Releases a raw `IPolicyConfig` obtained from `QueryInterface`.
struct PolicyConfig(*mut c_void);

impl Drop for PolicyConfig {
    fn drop(&mut self) {
        // SAFETY: `0` holds one reference to a live `IPolicyConfig`.
        unsafe {
            let vtbl = &*(*(self.0 as *const *const IPolicyConfigVtbl));
            (vtbl.release)(self.0);
        }
    }
}

pub fn list_output_devices() -> Vec<AudioDevice> {
    let mut devices = Vec::new();
    let _com = ComGuard::init();
    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return devices;
        };

        let default_id = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()
            .and_then(|dev| dev.GetId().ok())
            .map(|pw| {
                let s = pw.to_string().unwrap_or_default();
                CoTaskMemFree(Some(pw.0.cast()));
                s
            })
            .unwrap_or_default();

        let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return devices;
        };
        let count = collection.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(dev) = collection.Item(i) else {
                continue;
            };
            let Ok(pw_id) = dev.GetId() else {
                continue;
            };
            let id = pw_id.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pw_id.0.cast()));

            let name = dev
                .OpenPropertyStore(STGM_READ)
                .ok()
                .and_then(|store| store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME).ok())
                .map(|val| val.to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Dispositivo {}", i + 1));

            let is_default = !default_id.is_empty() && id == default_id;
            devices.push(AudioDevice {
                id,
                name,
                is_default,
            });
        }
    }
    devices
}

pub fn set_default_output_device(id: &str) -> bool {
    let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
    let _com = ComGuard::init();
    unsafe {
        let Ok(unknown): Result<IUnknown, _> =
            CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)
        else {
            return false;
        };
        let mut raw: *mut c_void = std::ptr::null_mut();
        let hr = (windows::core::Interface::vtable(&unknown).QueryInterface)(
            windows::core::Interface::as_raw(&unknown),
            &IID_IPOLICY_CONFIG,
            &mut raw,
        );
        if hr.is_err() || raw.is_null() {
            return false;
        }
        let policy = PolicyConfig(raw);
        let vtbl = &*(*(raw as *const *const IPolicyConfigVtbl));
        let mut ok = true;
        for role in [eConsole, eMultimedia, eCommunications] {
            let res = (vtbl.set_default_endpoint)(raw, PCWSTR(wide.as_ptr()), role);
            if res.is_err() {
                ok = false;
            }
        }
        drop(policy);
        ok
    }
}
