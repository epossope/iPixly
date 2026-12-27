//! User-initiated setup. Windows Store owns download, licensing and signing.
use std::{ffi::OsString, os::windows::{ffi::OsStringExt, process::CommandExt}, path::PathBuf,
    process::Command, time::Duration};

const READY: i32 = 0;
const UNAVAILABLE: i32 = 20;
const WAITING: i32 = 21;

fn ready() -> bool {
    let Ok(identity) = crate::wifi_apple_daemon_guard::current() else { return false };
    let Ok(runtime) = crate::usb::runtime() else { return false };
    runtime.block_on(crate::usb::devices()).is_ok()
        && crate::wifi_apple_daemon_guard::recheck(&identity, None).is_ok()
}

fn powershell() -> Option<PathBuf> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }
    let mut path = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    if n == 0 || n >= path.len() {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&path[..n]))
        .join(r"WindowsPowerShell\v1.0\powershell.exe"))
}

pub(crate) fn run(install: bool) -> i32 {
    if ready() { return READY; }
    if !install { return WAITING; }
    let Some(executable) = powershell() else { return UNAVAILABLE };
    let result = Command::new(executable)
        .args(["-NoLogo", "-NoProfile", "-Command", include_str!("apple_components_store.ps1")])
        // WinGet can show consent, progress and failure in a separate console.
        .creation_flags(0x10)
        .status();
    match result.ok().and_then(|status| status.code()) {
        Some(READY) => {
            for _ in 0..4 {
                if ready() { return READY; }
                std::thread::sleep(Duration::from_secs(1));
            }
            WAITING
        }
        Some(WAITING) => WAITING,
        _ => UNAVAILABLE,
    }
}
