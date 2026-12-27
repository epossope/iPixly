//! Windows login startup and activation for the same installation.
use std::{os::windows::ffi::OsStrExt, path::Path, sync::{Arc, atomic::{AtomicBool, Ordering}}, time::Duration};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager, WebviewWindow, WebviewWindowBuilder};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GetLastError, HANDLE, WAIT_OBJECT_0},
    System::{
        Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW},
        Threading::{CreateEventW, SetEvent, WaitForSingleObject},
    },
};

const SWITCH: &str = "--mini";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "iPixly";
const RUN_LIMIT: usize = 260;
static PAUSED: AtomicBool = AtomicBool::new(false);

pub(crate) fn automatic_paused() -> bool { PAUSED.load(Ordering::Acquire) }

pub(crate) fn toggle_automatic_pause(app: &AppHandle) {
    let now_paused = !PAUSED.fetch_xor(true, Ordering::AcqRel);
    if !now_paused { sync_now(app); }
}

pub(crate) fn sync_now(app: &AppHandle) {
    if automatic_paused() { return; }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::apple_auto::check_enabled_now(&app);
        #[cfg(all(target_pointer_width="64", feature="experimental-cloud-sync-app"))]
        crate::cloud_sync_commands::check_enabled_now(&app);
    });
}

fn wide(value: &str) -> Vec<u16> { value.encode_utf16().chain([0]).collect() }

fn command_for(executable: &Path) -> Result<String, String> {
    let path = executable.to_str().ok_or("Путь iPixly недоступен")?;
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    if path.as_bytes().get(1..3) != Some(b":\\") ||
        !path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) ||
        path.contains(['"', '\0'])
    {
        return Err("Для автозапуска нужна локальная папка iPixly".into());
    }
    let command = format!("\"{path}\" {SWITCH}");
    if command.encode_utf16().count() > RUN_LIMIT {
        return Err("Путь iPixly слишком длинный для автозапуска Windows".into());
    }
    Ok(command)
}

fn startup_command() -> Result<String, String> {
    let executable = std::env::current_exe().and_then(|p| p.canonicalize())
        .map_err(|_| "Путь iPixly недоступен")?;
    command_for(&executable)
}

enum Registration { Absent, Ours, Other }

fn registration(value: Option<&[u16]>, expected: &str) -> Registration {
    match value {
        None => Registration::Absent,
        Some(value) if String::from_utf16(value).is_ok_and(|v| v.eq_ignore_ascii_case(expected)) => Registration::Ours,
        Some(_) => Registration::Other,
    }
}

fn read_registration(expected: &str) -> Result<Registration, String> {
    let mut data = [0u16; RUN_LIMIT + 1];
    let mut size = std::mem::size_of_val(&data) as u32;
    let code = unsafe { RegGetValueW(
        HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide(VALUE).as_ptr(), RRF_RT_REG_SZ,
        std::ptr::null_mut(), data.as_mut_ptr().cast(), &mut size,
    ) };
    match code {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(Registration::Absent),
        0 if size >= 2 && size % 2 == 0 && size as usize <= std::mem::size_of_val(&data) => {
            let end = size as usize / 2 - 1;
            if data[end] != 0 || data[..end].contains(&0) { return Ok(Registration::Other) }
            Ok(registration(Some(&data[..end]), expected))
        }
        0 => Ok(Registration::Other),
        _ => Err("Не удалось проверить автозапуск Windows".into()),
    }
}

#[derive(serde::Serialize)]
pub(crate) struct Startup {
    enabled: bool,
    available: bool,
}

#[tauri::command]
pub(crate) fn mini_startup(window: WebviewWindow) -> Result<Startup, String> {
    if window.label() != "main" { return Err("Откройте настройки iPixly".into()) }
    let command = startup_command()?;
    let value = read_registration(&command)?;
    Ok(Startup {enabled: matches!(value, Registration::Ours), available: !matches!(value, Registration::Other)})
}

#[tauri::command]
pub(crate) fn mini_set_startup(window: WebviewWindow, enabled: bool) -> Result<Startup, String> {
    if window.label() != "main" { return Err("Откройте настройки iPixly".into()) }
    let command = startup_command()?;
    let value = read_registration(&command)?;
    let code = match (value, enabled) {
        (Registration::Other, _) => return Err("Автозапуск настроен для другой копии iPixly".into()),
        (Registration::Ours, true) | (Registration::Absent, false) => 0,
        (Registration::Absent, true) => {
            let data = wide(&command);
            unsafe { RegSetKeyValueW(
                HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide(VALUE).as_ptr(), REG_SZ,
                data.as_ptr().cast(), (data.len() * 2) as u32,
            ) }
        }
        (Registration::Ours, false) => unsafe {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide(VALUE).as_ptr())
        },
    };
    if code != 0 { return Err("Не удалось изменить автозапуск Windows".into()) }
    mini_startup(window)
}

pub(crate) fn requested() -> bool {
    std::env::args_os().skip(1).collect::<Vec<_>>() == [std::ffi::OsString::from(SWITCH)]
}

pub(crate) fn enabled() -> bool {
    startup_command().and_then(|command| read_registration(&command))
        .is_ok_and(|value| matches!(value, Registration::Ours))
}

/// A session-local event carries a single signal: show the existing window.
/// It cannot transmit arguments and is separate from the authoritative OS
/// installation lock. We never use the event handle as an archive lease.
pub(crate) struct Activation(HANDLE);
// Win32 event handles can be waited on or set from any process thread.
unsafe impl Send for Activation {}
unsafe impl Sync for Activation {}
impl Drop for Activation {
    fn drop(&mut self) { unsafe { CloseHandle(self.0); } }
}
impl Activation {
    pub(crate) fn register(background: bool) -> Result<Option<Arc<Self>>, String> {
        let executable = std::env::current_exe().and_then(|p| p.canonicalize())
            .map_err(|_| "Путь iPixly недоступен")?;
        // Hash the Windows filesystem identity spelling of this executable.
        let mut hash = Sha256::new();
        for unit in executable.as_os_str().encode_wide() { hash.update(unit.to_le_bytes()); }
        let instance: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        let name = format!("Local\\iPixly.Show.{instance}");
        let (activation, existing) = Self::named(&name)?;
        if existing {
            if !background { activation.signal(); }
            Ok(None)
        } else {
            Ok(Some(Arc::new(activation)))
        }
    }

    fn named(name: &str) -> Result<(Self, bool), String> {
        let name = wide(name);
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
        let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if event.is_null() { return Err("Активация окна недоступна".into()) }
        Ok((Self(event), existing))
    }

    fn signal(&self) { unsafe { SetEvent(self.0); } }

    fn wait(&self, millis: u32) -> bool {
        unsafe { WaitForSingleObject(self.0, millis) == WAIT_OBJECT_0 }
    }

    pub(crate) fn listen(self: &Arc<Self>, app: &AppHandle) {
        let activation = self.clone();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                if activation.wait(0) { crate::tray_queue::open(&app); }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });
    }
}

pub(crate) fn show_main(app: &AppHandle) -> tauri::Result<()> {
    let window = if let Some(window) = app.get_webview_window("main") {
        window
    } else {
        let Some(config) = app.config().app.windows.iter().find(|w| w.label == "main") else { return Ok(()) };
        if let Ok(mut state) = app.state::<std::sync::Mutex<crate::state::AppState>>().lock() {
            if let Some(archive) = state.archive.as_mut().filter(|a| a.browse.session == 0) {
                archive.browse = crate::folder_browse::FolderBrowse::start_prioritized(
                    archive.root.clone(), archive.catalog.latest_browse_paths(256).unwrap_or_default(),
                );
            }
        }
        let window = WebviewWindowBuilder::from_config(app, config)?.build()?;
        if app.try_state::<crate::commands::InstallationData>().is_some() {
            crate::decoder_provision::start_bootstrap(app.clone());
        }
        window
    };
    window.unminimize()?;
    window.show()?;
    window.set_focus()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_command_is_quoted_bounded_and_only_the_own_value_matches() {
        let cmd = command_for(Path::new(r"\\?\C:\Мои программы\iPixly\ipixly.exe")).unwrap();
        assert_eq!(cmd, "\"C:\\Мои программы\\iPixly\\ipixly.exe\" --mini");
        assert!(matches!(registration(Some(&wide(&cmd)[..cmd.encode_utf16().count()]), &cmd), Registration::Ours));
        assert!(matches!(registration(Some(&wide("different application")), &cmd), Registration::Other));
        assert!(command_for(Path::new(r"\\server\share\iPixly\ipixly.exe")).is_err());
        assert!(command_for(Path::new(&format!("C:\\{}\\ipixly.exe", "a".repeat(260)))).is_err());
    }

    #[test]
    fn second_instance_signals_first_without_carrying_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let name = format!("Local\\iPixly.Test.{}", dir.path().file_name().unwrap().to_string_lossy());
        let (first, already) = Activation::named(&name).unwrap();
        assert!(!already);
        let (second, already) = Activation::named(&name).unwrap();
        assert!(already);
        assert!(!first.wait(0));
        second.signal();
        assert!(first.wait(250));
        assert!(!first.wait(0));
    }
}
