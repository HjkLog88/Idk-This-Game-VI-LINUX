//! Whether this runs under Wine (on Linux), and which Wine: what Windows has
//! and Wine has not, or has another way, is done otherwise there (the F1
//! menu's restart, `host/menu.rs`), and `victory host-bench` says what it
//! measured on.

use std::ffi::{CStr, c_char};
use std::sync::OnceLock;

/// Whether this process runs under Wine: its ntdll exports
/// `wine_get_version`. Asked once.
pub fn under() -> bool {
    static UNDER: OnceLock<bool> = OnceLock::new();
    *UNDER.get_or_init(|| version_fn().is_some())
}

/// `wine_get_version`, if ntdll has it.
fn version_fn() -> Option<extern "C" fn() -> *const c_char> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    // SAFETY: ntdll is always loaded and the name is NUL-terminated; Wine's
    // export takes nothing and gives a C string.
    unsafe {
        let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
        if ntdll.is_null() {
            return None;
        }
        let f = GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast())?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, extern "C" fn() -> *const c_char>(f))
    }
}

/// Wine's version and the host's system (`11.0 on Linux 7.3.4-zen2-1-zen`),
/// if this runs under Wine.
pub fn version() -> Option<String> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    let version = version_fn()?;
    // SAFETY: Wine's exports give C strings that live as long as the process;
    // `wine_get_host_version` fills in two pointers to such.
    unsafe {
        let mut text = CStr::from_ptr(version()).to_string_lossy().into_owned();
        let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
        if let Some(host) = GetProcAddress(ntdll, c"wine_get_host_version".as_ptr().cast()) {
            let host = std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                extern "C" fn(*mut *const c_char, *mut *const c_char),
            >(host);
            let (mut system, mut release) = (std::ptr::null(), std::ptr::null());
            host(&mut system, &mut release);
            if !system.is_null() && !release.is_null() {
                text += &format!(
                    " on {} {}",
                    CStr::from_ptr(system).to_string_lossy(),
                    CStr::from_ptr(release).to_string_lossy()
                );
            }
        }
        Some(text)
    }
}
