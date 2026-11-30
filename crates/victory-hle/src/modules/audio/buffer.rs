//! A longer audio buffer for the title under Wine (`VICTORY_AUDIO_BUFFER_MS`,
//! 200; 0: as the title asks). The title's mixer, one thread among dozens,
//! fills the shared-mode WASAPI buffer it asked for (short, as on the
//! console, where its thread is never late); a frame of 70 ms and more, with
//! every core busy loading the world, held it back longer than that, and the
//! sound tore, worst as the frame time jumped (2026-11-30). A longer buffer
//! is room it can fill ahead.
//!
//! Wine's audio clients share one method table (mmdevapi's), so its
//! `IAudioClient::Initialize` is replaced there, once, before the title
//! runs: a client of our own is made to find the table, and released.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows_sys::Win32::System::Memory::{PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualProtect};
use windows_sys::core::GUID;

const CLSID_MM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);
const IID_IMM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xA95664D2_9614_4F35_A746_DE8DB63617E6);
const IID_IAUDIO_CLIENT: GUID = GUID::from_u128(0x1CB9AD4C_DBFA_4C32_B178_C2F568A703B2);
/// `AUDCLNT_SHAREMODE_SHARED`.
const SHARED: i32 = 0;
/// `IAudioClient::Initialize`'s slot, after `IUnknown`'s three.
const INITIALIZE: usize = 3;

type Initialize = unsafe extern "system" fn(*mut c_void, i32, u32, i64, i64, *const c_void, *const GUID) -> i32;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// The least buffer given, in 100 ns units.
static LEAST: AtomicUsize = AtomicUsize::new(0);

fn least_ms() -> u32 {
    std::env::var("VICTORY_AUDIO_BUFFER_MS").ok().and_then(|v| v.trim().parse().ok()).filter(|v| *v <= 2000).unwrap_or(200)
}

unsafe extern "system" fn initialize(
    this: *mut c_void,
    share: i32,
    flags: u32,
    duration: i64,
    period: i64,
    format: *const c_void,
    session: *const GUID,
) -> i32 {
    let least = LEAST.load(Ordering::Relaxed) as i64;
    let given = if share == SHARED { duration.max(least) } else { duration };
    // SAFETY: the table's own function, set before ours.
    let original: Initialize = unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Relaxed)) };
    // SAFETY: the caller's arguments, the buffer's length aside.
    let result = unsafe { original(this, share, flags, given, period, format, session) };
    tracing::info!(
        share,
        flags = format_args!("{flags:#x}"),
        asked_ms = duration / 10_000,
        given_ms = given / 10_000,
        period_ms = period / 10_000,
        result = format_args!("{result:#x}"),
        "audio client: the buffer the title asked for, and the one it got (VICTORY_AUDIO_BUFFER_MS)"
    );
    result
}

/// A COM object's method table.
///
/// # Safety
/// `object` is a live COM interface pointer.
unsafe fn table(object: *mut c_void) -> *mut usize {
    // SAFETY: a COM object begins with its table's address.
    unsafe { *object.cast::<*mut usize>() }
}

/// `IUnknown::Release`.
///
/// # Safety
/// `object` is a live COM interface pointer, released once.
unsafe fn release(object: *mut c_void) {
    // SAFETY: slot 2 of every COM table.
    unsafe {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*table(object).add(2));
        release(object);
    }
}

/// Replaces Wine's `IAudioClient::Initialize`, under Wine, unless the
/// buffer is left as the title asks. Before the title runs; on a thread of
/// its own, which COM is set up on and which ends.
pub fn widen() {
    let ms = least_ms();
    if !crate::wine::under() || ms == 0 {
        return;
    }
    LEAST.store(ms as usize * 10_000, Ordering::Relaxed);
    let _ = std::thread::Builder::new().name("victory audio buffer".into()).spawn(move || replace(ms)).map(|t| t.join());
}

fn replace(ms: u32) {
    // SAFETY: COM calls on this thread with live out-pointers; each object
    // made is released once; the table is written while nothing uses it.
    let done = unsafe {
        let _ = CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32);
        let mut enumerator = std::ptr::null_mut();
        if CoCreateInstance(&CLSID_MM_DEVICE_ENUMERATOR, std::ptr::null_mut(), CLSCTX_ALL, &IID_IMM_DEVICE_ENUMERATOR, &mut enumerator) < 0 {
            return tracing::warn!("audio client: no device enumerator; the title's buffer stays as it asks");
        }
        // IMMDeviceEnumerator::GetDefaultAudioEndpoint (slot 4): render, console.
        let endpoint: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 = std::mem::transmute(*table(enumerator).add(4));
        let mut device = std::ptr::null_mut();
        let found = endpoint(enumerator, 0, 0, &mut device);
        release(enumerator);
        if found < 0 {
            return tracing::warn!("audio client: no audio output; the title's buffer stays as it asks");
        }
        // IMMDevice::Activate (slot 3).
        let activate: unsafe extern "system" fn(*mut c_void, *const GUID, u32, *const c_void, *mut *mut c_void) -> i32 = std::mem::transmute(*table(device).add(3));
        let mut client = std::ptr::null_mut();
        let activated = activate(device, &IID_IAUDIO_CLIENT, CLSCTX_ALL, std::ptr::null(), &mut client);
        release(device);
        if activated < 0 {
            return tracing::warn!("audio client: none made; the title's buffer stays as it asks");
        }
        let slot = table(client).add(INITIALIZE);
        let mut old: PAGE_PROTECTION_FLAGS = 0;
        let written = VirtualProtect(slot.cast(), size_of::<usize>(), PAGE_READWRITE, &mut old) != 0;
        if written {
            ORIGINAL.store(*slot, Ordering::Relaxed);
            *slot = initialize as Initialize as usize;
            VirtualProtect(slot.cast(), size_of::<usize>(), old, &mut old);
        }
        release(client);
        written
    };
    if done {
        tracing::info!(ms, "audio client: the title's shared buffer is at least this long (VICTORY_AUDIO_BUFFER_MS=0: as it asks)");
    } else {
        tracing::warn!("audio client: its method table would not be written; the title's buffer stays as it asks");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Under Wine, with an audio output: a client asking for 20 ms gets
    /// at least the least buffer.
    #[test]
    fn a_shared_client_gets_the_longer_buffer() {
        if !crate::wine::under() {
            return;
        }
        LEAST.store(200 * 10_000, Ordering::Relaxed);
        replace(200);
        if ORIGINAL.load(Ordering::Relaxed) == 0 {
            eprintln!("no audio output here: not tested");
            return;
        }
        // SAFETY: as in `replace`; the format is the mix format COM gave.
        unsafe {
            let _ = CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32);
            let mut enumerator = std::ptr::null_mut();
            assert!(CoCreateInstance(&CLSID_MM_DEVICE_ENUMERATOR, std::ptr::null_mut(), CLSCTX_ALL, &IID_IMM_DEVICE_ENUMERATOR, &mut enumerator) >= 0);
            let endpoint: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 = std::mem::transmute(*table(enumerator).add(4));
            let mut device = std::ptr::null_mut();
            assert!(endpoint(enumerator, 0, 0, &mut device) >= 0);
            let activate: unsafe extern "system" fn(*mut c_void, *const GUID, u32, *const c_void, *mut *mut c_void) -> i32 = std::mem::transmute(*table(device).add(3));
            let mut client = std::ptr::null_mut();
            assert!(activate(device, &IID_IAUDIO_CLIENT, CLSCTX_ALL, std::ptr::null(), &mut client) >= 0);
            // GetMixFormat (8), Initialize (3), GetBufferSize (4).
            let mix: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = std::mem::transmute(*table(client).add(8));
            let mut format = std::ptr::null_mut();
            assert!(mix(client, &mut format) >= 0);
            let rate = *format.cast::<u8>().add(4).cast::<u32>();
            let init: Initialize = std::mem::transmute(*table(client).add(3));
            assert!(init(client, SHARED, 0, 20 * 10_000, 0, format, std::ptr::null()) >= 0);
            let size: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 = std::mem::transmute(*table(client).add(4));
            let mut frames = 0;
            assert!(size(client, &mut frames) >= 0);
            eprintln!("asked 20 ms, got {frames} frames at {rate} Hz");
            assert!(frames >= rate / 5 * 9 / 10, "{frames} frames at {rate} Hz");
            release(client);
            release(device);
            release(enumerator);
        }
    }
}
