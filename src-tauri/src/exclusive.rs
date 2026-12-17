// Bit-Perfect output: WASAPI Exclusive rendering in Rust, mirroring the
// official PC app's native backend (desktop/native/wasapi_exclusive.cpp):
// the device is opened exclusively at the source's own sample rate and bit
// depth (no resampling, no mixing), decoded by Symphonia. Any failure
// (device busy, format unsupported, no eligible external device) reports
// ok:false with a fallbackReason so the player falls back to shared output.
//
// WASAPI interfaces have no binding in windows-sys, so their vtables are
// called directly (slots verified against the SDK headers).

#[cfg(windows)]
use std::ffi::c_void;
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(windows)]
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(windows)]
use std::time::Duration;

use serde_json::{json, Value};
use tauri::AppHandle;

use crate::{http_client, read_json_file, store_path};

// ---------------------------------------------------------------------------
// small helpers

#[cfg(windows)]
fn guid_from_str(s: &str) -> windows_sys::core::GUID {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    let part = |a: usize, b: usize| u64::from_str_radix(&hex[a..b], 16).unwrap_or(0);
    windows_sys::core::GUID {
        data1: part(0, 8) as u32,
        data2: part(8, 12) as u16,
        data3: part(12, 16) as u16,
        data4: [
            part(16, 18) as u8,
            part(18, 20) as u8,
            part(20, 22) as u8,
            part(22, 24) as u8,
            part(24, 26) as u8,
            part(26, 28) as u8,
            part(28, 30) as u8,
            part(30, 32) as u8,
        ],
    }
}


fn idle_state() -> Value {
    json!({
        "active": false, "paused": false, "ended": false, "deviceLost": false,
        "clockFlowing": false, "deviceId": "", "deviceName": "",
        "currentTimeSec": 0.0, "durationSec": 0.0, "sourceSampleRateHz": 0,
        "sourceBitDepth": 0, "sourceChannels": 0, "outputSampleRateHz": 0,
        "outputBitDepth": 0, "outputContainerBits": 0, "bufferFrames": 0,
        "latencyMs": 0.0, "error": "",
    })
}

pub fn exclusive_supported() -> bool {
    cfg!(windows)
}

pub fn exclusive_capabilities() -> Value {
    json!({
        "platform": "win32",
        "osName": "Windows",
        "backend": if cfg!(windows) { "wasapi" } else { "none" },
        "backendLabel": if cfg!(windows) { "WASAPI Exclusive" } else { "None" },
        "decoderLabel": "Symphonia (Rust)",
        "supported": cfg!(windows),
    })
}

// ---------------------------------------------------------------------------
// decoding (Symphonia): whole track to interleaved f32

#[cfg(windows)]
struct Decoded {
    samples: Vec<f32>,
    sample_rate: u32,
    channels: u16,
    source_bits: u16,
    skipped_frames: u64,
}

#[cfg(windows)]
fn decode_bytes(bytes: Vec<u8>, extension: Option<String>, start_sec: f64) -> Result<Decoded, String> {
    use std::io::Cursor;
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
    use symphonia::core::errors::Error as SymError;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let mss = MediaSourceStream::new(
        Box::new(Cursor::new(bytes)),
        Default::default(),
    );
    let mut hint = Hint::new();
    if let Some(ext) = extension {
        if !ext.is_empty() {
            hint.with_extension(&ext);
        }
    }
    let mut format = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| format!("decode probe: {e}"))?
        .format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| "no decodable audio track".to_string())?
        .clone();
    let sample_rate = track.codec_params.sample_rate.unwrap_or(44100);
    let mut channels: u16 = track
        .codec_params
        .channels
        .map(|c| c.count() as u16)
        .unwrap_or(2);
    let source_bits = track.codec_params.bits_per_sample.unwrap_or(16) as u16;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("decoder: {e}"))?;

    let mut samples: Vec<f32> = Vec::new();
    let mut sample_buffer: Option<SampleBuffer<f32>> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(_)) => break,
            Err(_) => break,
        };
        if packet.track_id() != track.id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(_) => continue,
        };
        if sample_buffer.is_none() {
            channels = decoded.spec().channels.count() as u16;
        }
        let buf = sample_buffer.get_or_insert_with(|| {
            SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec())
        });
        buf.copy_interleaved_ref(decoded);
        samples.extend_from_slice(buf.samples());
    }
    if samples.is_empty() {
        return Err("decoded no audio samples".to_string());
    }
    let mut skipped_frames: u64 = 0;
    if start_sec > 0.0 && channels > 0 {
        let skip = ((start_sec * sample_rate as f64) as usize) * channels as usize;
        if skip > 0 && skip < samples.len() {
            samples.drain(..skip);
            skipped_frames = (skip / channels as usize) as u64;
        }
    }
    Ok(Decoded {
        samples,
        sample_rate,
        channels,
        source_bits,
        skipped_frames,
    })
}

// ---------------------------------------------------------------------------
// WASAPI plumbing (vtable calls)

#[cfg(windows)]
mod wasapi {
    use super::*;
    use windows_sys::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER};

    pub type Obj = *mut c_void;

    pub fn com_init() -> bool {
        // STA like the Electron main thread: MMDevApi property stores fault
        // when queried from an MTA thread on some builds.
        let hr = unsafe { CoInitializeEx(std::ptr::null(), 2) }; // COINIT_APARTMENTTHREADED
        hr >= 0
    }

    pub fn com_uninit() {
        unsafe { CoUninitialize() };
    }

    pub unsafe fn release(obj: Obj) {
        if !obj.is_null() {
            let f: unsafe extern "system" fn(Obj) -> u32 = vtbl(obj, 2);
            f(obj);
        }
    }

    pub unsafe fn vtbl<T: Sized>(obj: Obj, idx: usize) -> T {
        let vt = *(obj as *mut *mut *mut c_void);
        std::ptr::read(vt.add(idx) as *const T)
    }

    pub fn guid(s: &str) -> windows_sys::core::GUID {
        super::guid_from_str(s)
    }

    pub const CLSID_MMDEVICE_ENUMERATOR: &str = "BCDE0395-E52F-467C-8E3D-C4579291692E";
    pub const IID_IMMDEVICE_ENUMERATOR: &str = "A95664D2-9614-4F35-A746-DE8DB63617E6";
    pub const IID_IMMDEVICE_COLLECTION: &str = "0BD7A1BE-7A1A-44DB-8397-CC5392387B5E";
    pub const IID_IMMDEVICE: &str = "D666063F-1587-4E43-81F1-B948E807363F";
    pub const IID_IPropertyStore: &str = "886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99";
    pub const IID_IAUDIOCLIENT: &str = "1CB9AD4C-DBFA-4C32-B178-C2F568A703B2";
    pub const IID_IAUDIORCLIENT: &str = "F294ACFC-3146-4483-A7BF-ADDCA7C260E2";

    pub fn create_enumerator() -> Option<Obj> {
        unsafe {
            let clsid = guid(CLSID_MMDEVICE_ENUMERATOR);
            let iid = guid(IID_IMMDEVICE_ENUMERATOR);
            let mut ptr: Obj = std::ptr::null_mut();
            let hr = CoCreateInstance(
                &clsid,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &iid,
                &mut ptr,
            );
            if hr < 0 || ptr.is_null() {
                None
            } else {
                Some(ptr)
            }
        }
    }

    pub unsafe fn read_wide(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut n = 0usize;
        while n < 1024 && *p.add(n) != 0 {
            n += 1;
        }
        let slice = std::slice::from_raw_parts(p, n);
        String::from_utf16_lossy(slice)
    }

    pub unsafe fn free_taskmem(p: *mut c_void) {
        if !p.is_null() {
            CoTaskMemFree(p);
        }
    }

    #[repr(C)]
    pub struct PropertyKey {
        pub fmtid: windows_sys::core::GUID,
        pub pid: u32,
    }

    #[repr(C)]
    pub struct PropVariant {
        pub vt: u16,
        pub _reserved: [u16; 3],
        pub union: u64,
        // PROPVARIANT is 24 bytes on x64 (the union holds a DECIMAL);
        // GetValue writes the full struct.
        pub _tail: [u8; 8],
    }

    pub const PKEY_DEVICE_FRIENDLY_NAME: PropertyKey = PropertyKey {
        fmtid: windows_sys::core::GUID {
            data1: 0xA45C254E,
            data2: 0xDF1C,
            data3: 0x4EFD,
            data4: [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0],
        },
        pid: 14,
    };

    pub const PKEY_DEVICE_ENUMERATOR_NAME: PropertyKey = PropertyKey {
        fmtid: windows_sys::core::GUID {
            data1: 0xA45C254E,
            data2: 0xDF1C,
            data3: 0x4EFD,
            data4: [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0],
        },
        pid: 24,
    };

    pub const PKEY_AUDIO_ENDPOINT_FORM_FACTOR: PropertyKey = PropertyKey {
        fmtid: windows_sys::core::GUID {
            data1: 0x1DA5D803,
            data2: 0xD492,
            data3: 0x4EDD,
            data4: [0x8C, 0x23, 0xE0, 0xC0, 0xFF, 0xEE, 0x7F, 0x0E],
        },
        pid: 0,
    };

    // EndpointFormFactor values (MMDeviceAPI.h)
    pub const FF_SPEAKERS: u32 = 1;
    pub const FF_LINE_LEVEL: u32 = 2;
    pub const FF_HEADPHONES: u32 = 3;
    pub const FF_HEADSET: u32 = 5;
    pub const FF_UNKNOWN_DIGITAL: u32 = 7;
    pub const FF_SPDIF: u32 = 8;
    pub const FF_DIGITAL_DISPLAY: u32 = 9;

    /// Friendly name / enumerator / form factor from the MMDevices registry
    /// backing store (the same values the property store would return).
    /// IPropertyStore::GetValue faults on this machine's MMDevApi build, so
    /// the registry is read directly instead.
    pub fn registry_endpoint_props(endpoint_id: &str) -> Option<(String, String, u32)> {
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_LOCAL_MACHINE,
        };

        let guid = endpoint_id.rsplit('.').next()?;
        if guid.len() < 36 {
            return None;
        }
        let subkey: Vec<u16> = format!(
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\MMDevices\\Audio\\Render\\{guid}\\Properties"
        )
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

        unsafe fn open_props(subkey: &[u16]) -> Option<*mut c_void> {
            use windows_sys::Win32::System::Registry::RegOpenKeyExW;
            let mut h: *mut c_void = std::ptr::null_mut();
            // KEY_QUERY_VALUE = 0x0001
            let hr = RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                subkey.as_ptr(),
                0,
                0x0001,
                &mut h,
            );
            if hr == 0 && !h.is_null() {
                Some(h)
            } else {
                None
            }
        }

        unsafe fn reg_string(hkey: *mut c_void, name: &str) -> Option<String> {
            use windows_sys::Win32::System::Registry::RegQueryValueExW;
            let wide_name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let mut need: u32 = 0;
            let first = RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut need,
            );
            // ERROR_MORE_DATA (234) is the expected answer to a sizing call.
            if (first != 0 && first != 234) || need == 0 {
                return None;
            }
            let mut buf = vec![0u8; need as usize];
            let second = RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                buf.as_mut_ptr(),
                &mut need,
            );
            if second != 0 {
                return None;
            }
            let units: &[u16] = std::slice::from_raw_parts(buf.as_ptr() as *const u16, (need as usize) / 2);
            let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
            Some(String::from_utf16_lossy(&units[..end]))
        }

        unsafe fn reg_dword(hkey: *mut c_void, name: &str) -> Option<u32> {
            use windows_sys::Win32::System::Registry::RegQueryValueExW;
            let wide_name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let mut buf = [0u8; 4];
            let mut need: u32 = 4;
            let hr = RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                buf.as_mut_ptr(),
                &mut need,
            );
            if hr != 0 || need < 4 {
                return None;
            }
            Some(u32::from_le_bytes(buf))
        }

        let hkey = unsafe { open_props(&subkey) }?;
        let friendly = unsafe { reg_string(hkey, "{a45c254e-df1c-4efd-8020-67d146a850e0},14") }
            .or_else(|| unsafe { reg_string(hkey, "{a45c254e-df1c-4efd-8020-67d146a850e0},2") })
            .unwrap_or_default();
        let enumerator =
            unsafe { reg_string(hkey, "{a45c254e-df1c-4efd-8020-67d146a850e0},24") }.unwrap_or_default();
        let form_factor =
            unsafe { reg_dword(hkey, "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},0") }.unwrap_or(10);
        unsafe {
            RegCloseKey(hkey);
        }
        Some((friendly, enumerator, form_factor))
    }

    pub fn form_factor_name(ff: u32) -> &'static str {
        match ff {
            0 => "network",
            1 => "speakers",
            2 => "line",
            3 => "headphones",
            4 => "microphone",
            5 => "headset",
            6 => "handset",
            7 => "digital",
            8 => "spdif",
            9 => "hdmi",
            _ => "unknown",
        }
    }

    pub fn is_bluetooth(name: &str, enumerator: &str) -> bool {
        let e = enumerator.to_lowercase();
        let n = name.to_lowercase();
        e.starts_with("bth") || e.contains("bluetooth") || n.contains("bluetooth") || n.contains("hands-free ag")
    }

    pub fn classify_external(name: &str, enumerator: &str, form_factor: u32) -> bool {
        if is_bluetooth(name, enumerator) {
            return false;
        }
        let e = enumerator.to_lowercase();
        let n = name.to_lowercase();
        if e.contains("usb") {
            return true;
        }
        if matches!(form_factor, FF_SPDIF | FF_UNKNOWN_DIGITAL | FF_DIGITAL_DISPLAY | FF_LINE_LEVEL) {
            return true;
        }
        const KEYWORDS: &[&str] = &[
            "dac", "usb", "external", "spdif", "optical", "coaxial", "hdmi", "displayport", "topping",
            "ifi", "fiio", "focusrite", "schiit", "smsl", "moondrop",
        ];
        if KEYWORDS.iter().any(|k| n.contains(k)) {
            return true;
        }
        if form_factor == FF_HEADPHONES && !e.contains("hdaudio") {
            return true;
        }
        false
    }

    #[derive(Clone)]
    pub struct DevInfo {
        pub id: String,
        pub name: String,
        pub kind: String,
        pub enumerator: String,
        pub is_default: bool,
        pub is_external: bool,
        pub is_bluetooth: bool,
        pub sample_rate: u32,
        pub channels: u16,
        pub bits: u16,
    }

    impl DevInfo {
        pub fn to_json(&self) -> Value {
            json!({
                "id": self.id,
                "name": self.name,
                "kind": self.kind,
                "enumerator": self.enumerator,
                "isDefault": self.is_default,
                "isExternal": self.is_external,
                "isBluetooth": self.is_bluetooth,
                "defaultSampleRateHz": self.sample_rate,
                "defaultChannels": self.channels,
                "defaultBitDepth": self.bits,
            })
        }
    }

    // WAVEFORMATEX byte offsets (also the head of WAVEFORMATEXTENSIBLE)
    pub fn fmt_fields(ptr: *const u8) -> (u16, u16, u32, u16, u16) {
        unsafe {
            let tag = u16::from_le_bytes([*ptr, *ptr.add(1)]);
            let ch = u16::from_le_bytes([*ptr.add(2), *ptr.add(3)]);
            let sr = u32::from_le_bytes([*ptr.add(4), *ptr.add(5), *ptr.add(6), *ptr.add(7)]);
            let bits = u16::from_le_bytes([*ptr.add(14), *ptr.add(15)]);
            let valid = if tag == 0xFFFE {
                let v = u16::from_le_bytes([*ptr.add(18), *ptr.add(19)]);
                if v != 0 { v } else { bits }
            } else {
                bits
            };
            (tag, ch, sr, bits, valid)
        }
    }
}

// ---------------------------------------------------------------------------
// device enumeration

#[cfg(windows)]
fn list_devices_sync() -> Vec<wasapi::DevInfo> {
    use wasapi::*;
    use windows_sys::Win32::System::Com::CLSCTX_INPROC_SERVER;

    let inited = com_init();
    let mut out: Vec<DevInfo> = Vec::new();
    unsafe {
        let Some(enumerator) = create_enumerator() else {
            if inited {
                com_uninit();
            }
            return out;
        };
        // default endpoint id
        let mut default_id = String::new();
        {
            let mut def: Obj = std::ptr::null_mut();
            let f: unsafe extern "system" fn(Obj, i32, i32, *mut Obj) -> i32 = vtbl(enumerator, 4);
            if f(enumerator, 0, 0, &mut def) >= 0 && !def.is_null() {
                let mut wid: *mut u16 = std::ptr::null_mut();
                let gf: unsafe extern "system" fn(Obj, *mut *mut u16) -> i32 = vtbl(def, 5);
                if gf(def, &mut wid) >= 0 && !wid.is_null() {
                    default_id = read_wide(wid);
                    free_taskmem(wid as *mut c_void);
                }
                release(def);
            }
        }
        let mut collection: Obj = std::ptr::null_mut();
        let ef: unsafe extern "system" fn(Obj, i32, u32, *mut Obj) -> i32 = vtbl(enumerator, 3);
        if ef(enumerator, 0, 1, &mut collection) < 0 || collection.is_null() {
            release(enumerator);
            if inited {
                com_uninit();
            }
            return out;
        }
        let mut count: u32 = 0;
        let cf: unsafe extern "system" fn(Obj, *mut u32) -> i32 = vtbl(collection, 3);
        let _ = cf(collection, &mut count);
        for i in 0..count {
            let mut dev: Obj = std::ptr::null_mut();
            let itf: unsafe extern "system" fn(Obj, u32, *mut Obj) -> i32 = vtbl(collection, 4);
            if itf(collection, i, &mut dev) < 0 || dev.is_null() {
                continue;
            }
            let mut id_str = String::new();
            {
                let mut wid: *mut u16 = std::ptr::null_mut();
                let gf: unsafe extern "system" fn(Obj, *mut *mut u16) -> i32 = vtbl(dev, 5);
                if gf(dev, &mut wid) >= 0 && !wid.is_null() {
                    id_str = read_wide(wid);
                    free_taskmem(wid as *mut c_void);
                }
            }
            let mut enumerator_str = id_str
                .rsplit_once('.')
                .map(|(a, _)| a.to_string())
                .unwrap_or_default();
            let mut name = String::new();
            let mut form_factor: u32 = 10; // UnknownFormFactor
            if let Some((friendly, enumerator_name, ff)) = registry_endpoint_props(&id_str) {
                name = friendly;
                if !enumerator_name.is_empty() {
                    enumerator_str = enumerator_name;
                }
                form_factor = ff;
            }
            if name.is_empty() {
                name = id_str.clone();
            }
            let (mut sr, mut ch, mut bits) = (0u32, 0u16, 0u16);
            {
                let mut client: Obj = std::ptr::null_mut();
                let iid = guid(IID_IAUDIOCLIENT);
                let af: unsafe extern "system" fn(Obj, *const windows_sys::core::GUID, u32, *mut c_void, *mut Obj) -> i32 =
                    vtbl(dev, 3);
                if af(dev, &iid, CLSCTX_INPROC_SERVER, std::ptr::null_mut(), &mut client) >= 0
                    && !client.is_null()
                {
                    let mut fmtp: *mut u8 = std::ptr::null_mut();
                    let mf: unsafe extern "system" fn(Obj, *mut *mut u8) -> i32 = vtbl(client, 8);
                    if mf(client, &mut fmtp) >= 0 && !fmtp.is_null() {
                        let (_, c, s, _, valid) = fmt_fields(fmtp);
                        ch = c;
                        sr = s;
                        bits = valid;
                        free_taskmem(fmtp as *mut c_void);
                    }
                    release(client);
                }
            }
            out.push(DevInfo {
                is_default: !default_id.is_empty() && id_str == default_id,
                is_external: classify_external(&name, &enumerator_str, form_factor),
                is_bluetooth: is_bluetooth(&name, &enumerator_str),
                kind: form_factor_name(form_factor).to_string(),
                id: id_str,
                name,
                enumerator: enumerator_str,
                sample_rate: sr,
                channels: ch,
                bits,
            });
            release(dev);
        }
        release(collection);
        release(enumerator);
    }
    if inited {
        com_uninit();
    }
    out
}

// ---------------------------------------------------------------------------
// format negotiation

#[cfg(windows)]
#[derive(Clone, Copy)]
struct ChosenFmt {
    sample_rate: u32,
    channels: u16,
    container_bits: u16,
    valid_bits: u16,
    is_float: bool,
}

#[cfg(windows)]
fn fmt_bytes(fmt: &ChosenFmt) -> Vec<u8> {
    let bytes_per_sample = (fmt.container_bits / 8) as u32;
    let block = fmt.channels as u32 * bytes_per_sample;
    let mut b = vec![0u8; 40];
    let put16 = |b: &mut [u8], off: usize, v: u16| b[off..off + 2].copy_from_slice(&v.to_le_bytes());
    let put32 = |b: &mut [u8], off: usize, v: u32| b[off..off + 4].copy_from_slice(&v.to_le_bytes());
    put16(&mut b, 0, 0xFFFE); // WAVE_FORMAT_EXTENSIBLE
    put16(&mut b, 2, fmt.channels);
    put32(&mut b, 4, fmt.sample_rate);
    put32(&mut b, 8, fmt.sample_rate * block);
    put16(&mut b, 12, block as u16);
    put16(&mut b, 14, fmt.container_bits);
    put16(&mut b, 16, 22); // cbSize
    put16(&mut b, 18, fmt.valid_bits);
    let mask: u32 = match fmt.channels {
        1 => 0x4,
        2 => 0x3,
        _ => 0,
    };
    put32(&mut b, 20, mask);
    // SubFormat GUID at 24: PCM {00000001-0000-0010-8000-00AA00389B71} or IEEE float {...0003...}
    put32(&mut b, 24, if fmt.is_float { 3 } else { 1 });
    put16(&mut b, 28, 0);
    put16(&mut b, 30, 0x0010);
    b[32..40].copy_from_slice(&[0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71]);
    b
}

#[cfg(windows)]
fn find_device(enumerator: wasapi::Obj, device_id: Option<&str>) -> Option<wasapi::Obj> {
    use wasapi::*;
    unsafe {
        let mut dev: Obj = std::ptr::null_mut();
        match device_id {
            Some(id) => {
                let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
                let gf: unsafe extern "system" fn(Obj, *const u16, *mut Obj) -> i32 =
                    vtbl(enumerator, 5);
                if gf(enumerator, wide.as_ptr(), &mut dev) >= 0 && !dev.is_null() {
                    Some(dev)
                } else {
                    None
                }
            }
            None => {
                let gf: unsafe extern "system" fn(Obj, i32, i32, *mut Obj) -> i32 =
                    vtbl(enumerator, 4);
                if gf(enumerator, 0, 0, &mut dev) >= 0 && !dev.is_null() {
                    Some(dev)
                } else {
                    None
                }
            }
        }
    }
}

#[cfg(windows)]
fn probe_format(device_id: Option<&str>, desired: &ChosenFmt) -> Result<ChosenFmt, String> {
    use wasapi::*;
    use windows_sys::Win32::System::Com::CLSCTX_INPROC_SERVER;

    let inited = com_init();
    let result = (|| -> Result<ChosenFmt, String> {
        let enumerator = create_enumerator().ok_or_else(|| "MMDeviceEnumerator unavailable".to_string())?;
        let cleanup = |objects: &[Obj]| unsafe {
            for o in objects {
                release(*o);
            }
        };
        let dev = match find_device(enumerator, device_id) {
            Some(d) => d,
            None => {
                cleanup(&[enumerator]);
                return Err("output device not found".to_string());
            }
        };
        let mut client: Obj = std::ptr::null_mut();
        let iid = guid(IID_IAUDIOCLIENT);
        let af: unsafe extern "system" fn(Obj, *const windows_sys::core::GUID, u32, *mut c_void, *mut Obj) -> i32 =
            unsafe { vtbl(dev, 3) };
        if unsafe { af(dev, &iid, CLSCTX_INPROC_SERVER, std::ptr::null_mut(), &mut client) } < 0 || client.is_null() {
            cleanup(&[dev, enumerator]);
            return Err("could not activate audio client".to_string());
        }
        let bytes = fmt_bytes(desired);
        let mut closest: *mut u8 = std::ptr::null_mut();
        let isf: unsafe extern "system" fn(Obj, i32, *const u8, *mut *mut u8) -> i32 =
            unsafe { vtbl(client, 7) };
        let hr = unsafe { isf(client, 1, bytes.as_ptr(), &mut closest) };
        let out = if hr == 0 {
            Ok(*desired)
        } else if hr == 1 && !closest.is_null() {
            let (tag, ch, sr, bits, valid) = unsafe { fmt_fields(closest) };
            let is_float = tag == 0xFFFE && {
                let d1 = u32::from_le_bytes(unsafe {
                    [ *closest.add(24), *closest.add(25), *closest.add(26), *closest.add(27) ]
                });
                d1 == 3
            };
            let chosen = ChosenFmt {
                sample_rate: sr,
                channels: ch,
                container_bits: bits,
                valid_bits: valid,
                is_float,
            };
            if sr == desired.sample_rate && ch == desired.channels && valid == desired.valid_bits {
                Ok(chosen)
            } else {
                Err(format!(
                    "device does not offer the source format ({} Hz / {} ch / {} bit)",
                    sr, ch, valid
                ))
            }
        } else {
            Err(format!("IsFormatSupported failed (0x{:08X})", hr as u32))
        };
        if !closest.is_null() {
            unsafe { free_taskmem(closest as *mut c_void) };
        }
        cleanup(&[client, dev, enumerator]);
        out
    })();
    if inited {
        com_uninit();
    }
    result
}

// ---------------------------------------------------------------------------
// render thread

#[cfg(windows)]
struct Shared {
    dec: Decoded,
    fmt: ChosenFmt,
    device_id: String,
    device_name: String,
    paused: AtomicBool,
    stop: AtomicBool,
    seek_target: AtomicU64,
    seek_pending: AtomicBool,
    released: AtomicU64,
    padding: AtomicU64,
    buffer_frames: AtomicU64,
    ended: AtomicBool,
    device_lost: AtomicBool,
    clock_flowing: AtomicBool,
    error: Mutex<String>,
}

#[cfg(windows)]
impl Shared {
    fn total_frames(&self) -> u64 {
        let ch = self.dec.channels.max(1) as usize;
        (self.dec.samples.len() / ch) as u64
    }
    fn set_error(&self, msg: String) {
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = msg;
    }
    fn fail(&self, msg: String) {
        self.device_lost.store(true, Ordering::SeqCst);
        self.set_error(msg);
    }
}

#[cfg(windows)]
fn render_loop(shared: std::sync::Arc<Shared>, device_id: Option<String>) {
    use wasapi::*;
    use windows_sys::Win32::System::Com::CLSCTX_INPROC_SERVER;

    let inited = com_init();
    let mut cleanup_objs: Vec<Obj> = Vec::new();
    let run = (|| -> Result<(), String> {
        let enumerator = create_enumerator().ok_or_else(|| "MMDeviceEnumerator unavailable".to_string())?;
        cleanup_objs.push(enumerator);
        let dev = find_device(enumerator, device_id.as_deref())
            .ok_or_else(|| "output device not found".to_string())?;
        cleanup_objs.push(dev);
        let mut client: Obj = std::ptr::null_mut();
        let iid = guid(IID_IAUDIOCLIENT);
        let af: unsafe extern "system" fn(Obj, *const windows_sys::core::GUID, u32, *mut c_void, *mut Obj) -> i32 =
            unsafe { vtbl(dev, 3) };
        if unsafe { af(dev, &iid, CLSCTX_INPROC_SERVER, std::ptr::null_mut(), &mut client) } < 0 || client.is_null() {
            return Err("could not activate audio client (device may be in use)".to_string());
        }
        cleanup_objs.push(client);
        let bytes = fmt_bytes(&shared.fmt);
        let init_fn: unsafe extern "system" fn(Obj, i32, u32, i64, i64, *const u8, *const c_void) -> i32 =
            unsafe { vtbl(client, 3) };
        let hr = unsafe { init_fn(client, 1, 0, 0, 0, bytes.as_ptr(), std::ptr::null()) };
        if hr < 0 {
            return Err(format!("IAudioClient::Initialize failed (0x{:08X})", hr as u32));
        }
        let mut buf_frames: u32 = 0;
        let gbs: unsafe extern "system" fn(Obj, *mut u32) -> i32 = unsafe { vtbl(client, 4) };
        if unsafe { gbs(client, &mut buf_frames) } < 0 || buf_frames == 0 {
            return Err("GetBufferSize failed".to_string());
        }
        shared.buffer_frames.store(buf_frames as u64, Ordering::SeqCst);
        let mut render: Obj = std::ptr::null_mut();
        let iid_render = guid(IID_IAUDIORCLIENT);
        let gs: unsafe extern "system" fn(Obj, *const windows_sys::core::GUID, *mut *mut c_void) -> i32 =
            unsafe { vtbl(client, 14) };
        if unsafe { gs(client, &iid_render, &mut render as *mut Obj as *mut *mut c_void) } < 0 || render.is_null() {
            return Err("GetService(IAudioRenderClient) failed".to_string());
        }
        cleanup_objs.push(render);

        let start_fn: unsafe extern "system" fn(Obj) -> i32 = unsafe { vtbl(client, 10) };
        let stop_fn: unsafe extern "system" fn(Obj) -> i32 = unsafe { vtbl(client, 11) };
        let reset_fn: unsafe extern "system" fn(Obj) -> i32 = unsafe { vtbl(client, 12) };
        let pad_fn: unsafe extern "system" fn(Obj, *mut u32) -> i32 = unsafe { vtbl(client, 6) };
        let getbuf: unsafe extern "system" fn(Obj, u32, *mut *mut u8) -> i32 = unsafe { vtbl(render, 3) };
        let relbuf: unsafe extern "system" fn(Obj, u32, u32) -> i32 = unsafe { vtbl(render, 4) };

        if unsafe { start_fn(client) } < 0 {
            return Err("IAudioClient::Start failed".to_string());
        }
        shared.clock_flowing.store(true, Ordering::SeqCst);

        let ch = shared.dec.channels.max(1) as usize;
        let container_bytes = (shared.fmt.container_bits / 8).max(1) as usize;
        let scale: f32 = if shared.fmt.valid_bits >= 1 {
            (1u64 << (shared.fmt.valid_bits - 1)) as f32
        } else {
            32768.0
        };
        let mut cursor: u64 = 0;

        while !shared.stop.load(Ordering::SeqCst) {
            if shared.seek_pending.swap(false, Ordering::SeqCst) {
                cursor = shared.seek_target.load(Ordering::SeqCst).min(shared.total_frames());
                shared.released.store(shared.dec.skipped_frames + cursor, Ordering::SeqCst);
                unsafe {
                    let _ = reset_fn(client);
                    let _ = start_fn(client);
                }
            }
            if shared.paused.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            let mut padding: u32 = 0;
            if unsafe { pad_fn(client, &mut padding) } < 0 {
                shared.fail("GetCurrentPadding failed (device lost)".to_string());
                break;
            }
            shared.padding.store(padding as u64, Ordering::SeqCst);
            let buf_frames = shared.buffer_frames.load(Ordering::SeqCst);
            let free = buf_frames.saturating_sub(padding as u64);
            if free == 0 {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let total = shared.total_frames();
            if cursor >= total {
                shared.ended.store(true, Ordering::SeqCst);
                break;
            }
            let want = free.min(total - cursor) as u32;
            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            if unsafe { getbuf(render, want, &mut data_ptr) } < 0 || data_ptr.is_null() {
                shared.fail("GetBuffer failed (device lost)".to_string());
                break;
            }
            let base_idx = cursor as usize * ch;
            for f in 0..want as usize {
                for c in 0..ch {
                    let s = shared.dec.samples[base_idx + f * ch + c];
                    let dst = unsafe { data_ptr.add((f * ch + c) * container_bytes) };
                    if shared.fmt.is_float {
                        unsafe { *(dst as *mut f32) = s };
                    } else if shared.fmt.container_bits == 16 {
                        let v = (s * scale).clamp(-32768.0, 32767.0) as i16;
                        unsafe { *(dst as *mut i16) = v };
                    } else {
                        let v = (s * scale).clamp(-2147483648.0, 2147483647.0) as i32;
                        unsafe { *(dst as *mut i32) = v };
                    }
                }
            }
            if unsafe { relbuf(render, want, 0) } < 0 {
                shared.fail("ReleaseBuffer failed (device lost)".to_string());
                break;
            }
            cursor += want as u64;
            shared.released.fetch_add(want as u64, Ordering::SeqCst);
        }
        unsafe {
            let _ = stop_fn(client);
        }
        Ok(())
    })();
    if let Err(e) = run {
        shared.fail(e);
    }
    for o in cleanup_objs.iter().rev() {
        unsafe { release(*o) };
    }
    if inited {
        com_uninit();
    }
}

// ---------------------------------------------------------------------------
// session state + commands

#[cfg(windows)]
struct Session {
    shared: std::sync::Arc<Shared>,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[cfg(windows)]
fn session_slot() -> &'static Mutex<Option<Session>> {
    static SLOT: OnceLock<Mutex<Option<Session>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

#[cfg(windows)]
fn stop_session() {
    let session = session_slot().lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(mut session) = session {
        session.shared.stop.store(true, Ordering::SeqCst);
        if let Some(h) = session.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(windows)]
fn state_json() -> Value {
    let guard = session_slot().lock().unwrap_or_else(|e| e.into_inner());
    let Some(session) = guard.as_ref() else {
        return idle_state();
    };
    let s = &session.shared;
    let sr = s.fmt.sample_rate.max(1) as f64;
    let pos_frames = s
        .released
        .load(Ordering::SeqCst)
        .saturating_sub(s.padding.load(Ordering::SeqCst));
    let buffer_frames = s.buffer_frames.load(Ordering::SeqCst);
    json!({
        "active": !s.ended.load(Ordering::SeqCst) && !s.device_lost.load(Ordering::SeqCst),
        "paused": s.paused.load(Ordering::SeqCst),
        "ended": s.ended.load(Ordering::SeqCst),
        "deviceLost": s.device_lost.load(Ordering::SeqCst),
        "clockFlowing": s.clock_flowing.load(Ordering::SeqCst),
        "deviceId": s.device_id,
        "deviceName": s.device_name,
        "currentTimeSec": pos_frames as f64 / sr,
        "durationSec": (s.dec.skipped_frames + s.total_frames()) as f64 / sr,
        "sourceSampleRateHz": s.dec.sample_rate,
        "sourceBitDepth": s.dec.source_bits,
        "sourceChannels": s.dec.channels,
        "outputSampleRateHz": s.fmt.sample_rate,
        "outputBitDepth": s.fmt.valid_bits,
        "outputContainerBits": s.fmt.container_bits,
        "bufferFrames": buffer_frames,
        "latencyMs": buffer_frames as f64 / sr * 1000.0,
        "error": s.error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
    })
}

#[cfg(not(windows))]
fn state_json() -> Value {
    idle_state()
}

pub async fn exclusive_list_devices(_app: AppHandle) -> Value {
    #[cfg(windows)]
    {
        match tokio::time::timeout(
            std::time::Duration::from_secs(8),
            tokio::task::spawn_blocking(list_devices_sync),
        )
        .await
        {
            Ok(Ok(devices)) => Value::Array(devices.iter().map(|d| d.to_json()).collect()),
            Ok(Err(_)) => json!([]),
            Err(_) => {
                json!([])
            }
        }
    }
    #[cfg(not(windows))]
    {
        json!([])
    }
}

pub fn exclusive_state() -> Value {
    state_json()
}

pub async fn exclusive_start(app: AppHandle, options: Value) -> Value {
    #[cfg(not(windows))]
    {
        let _ = (app, options);
        return json!({ "ok": false, "error": "Bit-Perfect is Windows-only", "fallbackReason": "Bit-Perfect is Windows-only", "state": idle_state() });
    }
    #[cfg(windows)]
    {
        match start_inner_impl(app, options).await {
            Ok(v) => v,
            Err(msg) => json!({ "ok": false, "error": msg.clone(), "fallbackReason": msg, "state": idle_state() }),
        }
    }
}

pub fn exclusive_pause() {
    #[cfg(windows)]
    if let Some(s) = current_shared() {
        s.paused.store(true, Ordering::SeqCst);
    }
}

pub fn exclusive_resume() {
    #[cfg(windows)]
    if let Some(s) = current_shared() {
        s.paused.store(false, Ordering::SeqCst);
    }
}

pub fn exclusive_seek(sec: f64) {
    #[cfg(windows)]
    if let Some(s) = current_shared() {
        let sr = s.dec.sample_rate.max(1) as f64;
        let target_abs = (sec * sr) as u64;
        let cursor = target_abs.saturating_sub(s.dec.skipped_frames).min(s.total_frames());
        s.seek_target.store(cursor, Ordering::SeqCst);
        s.seek_pending.store(true, Ordering::SeqCst);
        s.ended.store(false, Ordering::SeqCst);
    }
}

pub fn exclusive_stop() {
    #[cfg(windows)]
    stop_session();
}

#[cfg(windows)]
fn current_shared() -> Option<std::sync::Arc<Shared>> {
    session_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|s| s.shared.clone())
}

#[cfg(windows)]
async fn start_inner_impl(app: AppHandle, options: Value) -> Result<Value, String> {
            let start_sec = options.get("startSec").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let paused_init = options.get("paused").and_then(|v| v.as_bool()).unwrap_or(false);
            let want_device = options
                .get("deviceId")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let auto_external_opt = options.get("autoExternalOnly").and_then(|v| v.as_bool());

            // gather source bytes
            let (bytes, extension) = if let Some(path) = options.get("path").and_then(|v| v.as_str()) {
                let ext = path.rsplit('.').next().filter(|e| !e.contains('/')).map(|s| s.to_string());
                let res = tokio::task::spawn_blocking({
                    let path = path.to_string();
                    move || std::fs::read(&path).map_err(|e| format!("read {path}: {e}"))
                })
                .await
                .map_err(|e| e.to_string())?;
                (res?, ext)
            } else if let Some(url) = options.get("url").and_then(|v| v.as_str()) {
                let ext = url
                    .split('?')
                    .next()
                    .and_then(|u| u.rsplit('.').next())
                    .filter(|e| !e.contains('/'))
                    .map(|s| s.to_string());
                let bytes = http_client(&app)
                    .get(url)
                    .send()
                    .await
                    .map_err(|e| format!("download: {e}"))?
                    .bytes()
                    .await
                    .map_err(|e| format!("download body: {e}"))?
                    .to_vec();
                (bytes, ext)
            } else if let Some(arr) = options.get("bytes").and_then(|v| v.as_array()) {
                (
                    arr.iter().filter_map(|v| v.as_u64().map(|n| n as u8)).collect::<Vec<u8>>(),
                    None,
                )
            } else {
                return Err("exclusive start needs path, url or bytes".to_string());
            };

            // settings fallback for device choice
            let settings = read_json_file(&store_path(&app, "desktop-settings.json"));
            let auto_external = auto_external_opt.unwrap_or_else(|| {
                settings
                    .get("bitPerfectAutoExternalOnly")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true)
            });
            let settings_device = settings
                .get("bitPerfectDeviceId")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let want_device = want_device.or(settings_device);

            let (decoded, devices) = tokio::task::spawn_blocking(move || {
                let decoded = decode_bytes(bytes, extension, start_sec)?;
                let devices = list_devices_sync();
                Ok::<_, String>((decoded, devices))
            })
            .await
            .map_err(|e| e.to_string())??;

            let device = if let Some(want) = &want_device {
                devices
                    .iter()
                    .find(|d| &d.id == want)
                    .cloned()
                    .ok_or_else(|| "configured output device not found".to_string())?
            } else if auto_external {
                devices
                    .iter()
                    .find(|d| d.is_external && !d.is_bluetooth)
                    .cloned()
                    .ok_or_else(|| {
                        "No external output device available for Bit-Perfect".to_string()
                    })?
            } else {
                devices
                    .iter()
                    .find(|d| d.is_default)
                    .or_else(|| devices.first())
                    .cloned()
                    .ok_or_else(|| "no output device available".to_string())?
            };

            let desired = ChosenFmt {
                sample_rate: decoded.sample_rate,
                channels: decoded.channels,
                container_bits: if decoded.source_bits <= 16 { 16 } else { 32 },
                valid_bits: decoded.source_bits,
                is_float: false,
            };
            let device_id_for_probe = device.id.clone();
            let chosen = tokio::task::spawn_blocking(move || probe_format(Some(&device_id_for_probe), &desired))
                .await
                .map_err(|e| e.to_string())??;

            // stop any previous session before taking exclusive ownership
            stop_session();

            let shared = std::sync::Arc::new(Shared {
                dec: decoded,
                fmt: chosen,
                device_id: device.id.clone(),
                device_name: device.name.clone(),
                paused: AtomicBool::new(paused_init),
                stop: AtomicBool::new(false),
                seek_target: AtomicU64::new(0),
                seek_pending: AtomicBool::new(true),
                released: AtomicU64::new(0),
                padding: AtomicU64::new(0),
                buffer_frames: AtomicU64::new(0),
                ended: AtomicBool::new(false),
                device_lost: AtomicBool::new(false),
                clock_flowing: AtomicBool::new(false),
                error: Mutex::new(String::new()),
            });
            // released starts at the skipped amount so position = track time
            shared
                .released
                .store(shared.dec.skipped_frames, Ordering::SeqCst);
            let shared2 = shared.clone();
            let dev_id = device.id.clone();
            let handle = std::thread::Builder::new()
                .name("wasapi-render".to_string())
                .spawn(move || render_loop(shared2, Some(dev_id)))
                .map_err(|e| format!("spawn render thread: {e}"))?;
            *session_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(Session {
                shared,
                handle: Some(handle),
            });
            Ok(json!({ "ok": true, "error": "", "fallbackReason": null, "state": state_json() }))
}
