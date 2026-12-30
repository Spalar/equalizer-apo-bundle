//! MMDevice enumeration and shared-mode WASAPI playback on an explicit render ID.
use crate::wide;
use eqapo_core::DeviceFlow;
use std::{ ptr::null_mut, ffi::c_void, time::Duration };
type Ptr = *mut c_void;
#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);
const ENUMERATOR: Guid = Guid(
    0xbcde0395,
    0xe52f,
    0x467c,
    [0x8e, 0x3d, 0xc4, 0x57, 0x92, 0x91, 0x69, 0x2e]
);
const IMM_ENUM: Guid = Guid(
    0xa95664d2,
    0x9614,
    0x4f35,
    [0xa7, 0x46, 0xde, 0x8d, 0xb6, 0x36, 0x17, 0xe6]
);
const AUDIO: Guid = Guid(
    0x1cb9ad4c,
    0xdbfa,
    0x4c32,
    [0xb1, 0x78, 0xc2, 0xf5, 0x68, 0xa7, 0x03, 0xb2]
);
const RENDER: Guid = Guid(
    0xf294acfc,
    0x3146,
    0x4483,
    [0xa7, 0xbf, 0xad, 0xdc, 0xa7, 0xc2, 0x60, 0xe2]
);
#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(p: Ptr, flags: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        class: *const Guid,
        outer: Ptr,
        context: u32,
        id: *const Guid,
        out: *mut Ptr
    ) -> i32;
    fn CoTaskMemFree(p: Ptr);
}
struct Apartment(bool);
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}
struct Com(Ptr);
impl Drop for Com {
    fn drop(&mut self) {
        unsafe {
            let release: unsafe extern "system" fn(Ptr) -> u32 = self.method(2);
            release(self.0);
        }
    }
}

impl Com {
    // SAFETY: callers select the SDK slot and exact ABI of the acquired interface.
    unsafe fn method<T: Copy>(&self, index: usize) -> T {
        let table = *(self.0 as *const *const Ptr);
        std::mem::transmute_copy(&*table.add(index))
    }

    fn get(call: impl FnOnce(*mut Ptr) -> i32) -> Result<Self, String> {
        let mut raw = null_mut();
        hr(call(&mut raw))?;
        if raw.is_null() {
            return Err("No audio interface".into());
        }
        Ok(Self(raw))
    }

    fn id(&self) -> Result<String, String> {
        unsafe {
            let get: unsafe extern "system" fn(Ptr, *mut *mut u16) -> i32 = self.method(5);
            let mut id = null_mut();
            hr(get(self.0, &mut id))?;
            let mut n = 0;
            while n <= 256 && *id.add(n) != 0 {
                n += 1;
            }
            let value = String::from_utf16(std::slice::from_raw_parts(id, n));
            CoTaskMemFree(id.cast());
            value.map_err(|e| e.to_string())
        }
    }
}

fn hr(code: i32) -> Result<(), String> {
    if code == (0x88890004u32 as i32) || code == (0x80070490u32 as i32) {
        return Err("endpoint_removed".into());
    }
    if code < 0 {
        Err(format!("WASAPI error {code:#x}"))
    } else {
        Ok(())
    }
}

fn enumerate<T>(f: impl FnOnce(&Com) -> Result<T, String>) -> Result<T, String> {
    unsafe {
        let code = CoInitializeEx(null_mut(), 0);
        if code != (0x80010106u32 as i32) {
            hr(code)?;
        }
        let _apt = Apartment(code >= 0);
        let en = Com::get(|out| CoCreateInstance(&ENUMERATOR, null_mut(), 1, &IMM_ENUM, out))?;
        f(&en)
    }
}

pub fn endpoints() -> Result<Vec<(String, DeviceFlow, bool)>, String> {
    enumerate(|en| unsafe {
        let mut result = Vec::new();
        for (flow, kind) in [
            (0, DeviceFlow::Playback),
            (1, DeviceFlow::Capture),
        ] {
            let default: unsafe extern "system" fn(Ptr, u32, u32, *mut Ptr) -> i32 = en.method(4);
            let primary = Com::get(|out| default(en.0, flow, 1, out))
                .and_then(|d| d.id())
                .ok();
            let list: unsafe extern "system" fn(Ptr, u32, u32, *mut Ptr) -> i32 = en.method(3);
            let items = Com::get(|out| list(en.0, flow, 1, out))?;
            let count: unsafe extern "system" fn(Ptr, *mut u32) -> i32 = items.method(3);
            let item: unsafe extern "system" fn(Ptr, u32, *mut Ptr) -> i32 = items.method(4);
            let mut n = 0;
            hr(count(items.0, &mut n))?;
            for i in 0..n {
                let id = Com::get(|out| item(items.0, i, out))?.id()?;
                let active = primary.as_ref() == Some(&id);
                result.push((id, kind, active));
            }
        }
        Ok(result)
    })
}

pub fn present(id: &str) -> bool {
    endpoints().is_ok_and(|all| all.iter().any(|d| d.0 == id))
}
#[repr(C, packed(2))]
struct WaveFormat {
    tag: u16,
    channels: u16,
    rate: u32,
    bytes: u32,
    align: u16,
    bits: u16,
    extra: u16,
}

/// Render a quiet, ramped test tone. Never open the default endpoint.
pub fn play(id: &str) -> Result<(), String> {
    if !id.starts_with("{0.0.0.") || !present(id) {
        return Err("endpoint_removed".into());
    }
    stream(id, true)
}

/// Activate the selected render or capture graph without producing a tone.
pub fn probe(id: &str) -> Result<(), String> {
    if !present(id) { return Err("endpoint_removed".into()); }
    stream(id, false)
}

fn stream(id: &str, tone: bool) -> Result<(), String> {
    enumerate(|en| unsafe {
        let get: unsafe extern "system" fn(Ptr, *const u16, *mut Ptr) -> i32 = en.method(5);
        let device = Com::get(|out| get(en.0, wide(id).as_ptr(), out))?;
        if device.id()? != id {
            return Err("endpoint_removed".into());
        }
        let activate: unsafe extern "system" fn(
            Ptr,
            *const Guid,
            u32,
            Ptr,
            *mut Ptr
        ) -> i32 = device.method(3);
        let client = Com::get(|out| activate(device.0, &AUDIO, 1, null_mut(), out))?;
        let init: unsafe extern "system" fn(
            Ptr,
            u32,
            u32,
            i64,
            i64,
            *const WaveFormat,
            *const Guid
        ) -> i32 = client.method(3);
        let format = WaveFormat {
            tag: 1,
            channels: 2,
            rate: 48000,
            bytes: 192000,
            align: 4,
            bits: 16,
            extra: 0,
        };
        hr(init(client.0, 0, 0x80000000, 10_000_000, 0, &format, null_mut()))?;
        if !tone {
            let start: unsafe extern "system" fn(Ptr) -> i32 = client.method(10);
            let stop: unsafe extern "system" fn(Ptr) -> i32 = client.method(11);
            hr(start(client.0))?;
            std::thread::sleep(Duration::from_millis(120));
            return hr(stop(client.0));
        }
        let service: unsafe extern "system" fn(Ptr, *const Guid, *mut Ptr) -> i32 = client.method(
            14
        );
        let render = Com::get(|out| service(client.0, &RENDER, out))?;
        let buffer: unsafe extern "system" fn(Ptr, u32, *mut *mut i16) -> i32 = render.method(3);
        let release: unsafe extern "system" fn(Ptr, u32, u32) -> i32 = render.method(4);
        let mut samples = null_mut();
        let frames = 36000;
        hr(buffer(render.0, frames, &mut samples))?;
        for i in 0..frames {
            let ramp = (i.min(frames - i).min(960) as f32) / 960.0;
            let sample = (ramp *
                3000.0 *
                ((std::f32::consts::TAU * 440.0 * (i as f32)) / 48000.0).sin()) as i16;
            *samples.add(2 * (i as usize)) = sample;
            *samples.add(2 * (i as usize) + 1) = sample;
        }
        hr(release(render.0, frames, 0))?;
        if !present(id) {
            return Err("endpoint_removed".into());
        }
        let start: unsafe extern "system" fn(Ptr) -> i32 = client.method(10);
        let stop: unsafe extern "system" fn(Ptr) -> i32 = client.method(11);
        hr(start(client.0))?;
        std::thread::sleep(Duration::from_millis(800));
        hr(stop(client.0))?;
        if !present(id) {
            return Err("endpoint_removed".into());
        }
        Ok(())
    })
}
