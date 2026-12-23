//! Read-only diagnostic for the Windows WPD driver's documented deletion API.
//! This module cannot delete, enumerate media objects, or edit Apple's database.
//! It deliberately refuses to infer a phone identity from a friendly name.
use serde::Serialize;
#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct DeleteCapability {
    pub state: &'static str,
    pub driver_delete: Option<bool>,
    pub message: &'static str,
}
static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
fn cap(
    state: &'static str,
    driver_delete: Option<bool>,
    message: &'static str,
) -> DeleteCapability {
    DeleteCapability {
        state,
        driver_delete,
        message,
    }
}
fn normalize_udid(s: &str) -> Option<String> {
    if !(s.len() >= 24 && s.len() <= 45) || !s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return None;
    }
    let n = s.replace('-', "").to_ascii_lowercase();
    if n.len() != 24 && n.len() != 40 {
        return None;
    }
    Some(n)
}
fn pnp_matches(id: &str, device: &str) -> bool {
    let Some(udid) = normalize_udid(device) else {
        return false;
    };
    let id = id.to_ascii_lowercase();
    // Exact Apple USB vendor and a whole serial component only. Paths that
    // expose a generated interface instance rather than the UDID fail closed.
    let parts: Vec<_> = id.split(['#', '\\']).collect();
    parts.iter().any(|p| p.split('&').any(|c| c == "vid_05ac"))
        && parts
            .iter()
            .any(|p| normalize_udid(p).as_ref() == Some(&udid))
}
#[cfg(windows)]
fn inspect_driver(device: &str) -> DeleteCapability {
    use windows::{
        Win32::{
            Devices::PortableDevices::{
                IPortableDevice, IPortableDeviceManager, IPortableDeviceValues, PortableDeviceFTM,
                PortableDeviceManager, PortableDeviceValues, WPD_CLIENT_DESIRED_ACCESS,
                WPD_CLIENT_MAJOR_VERSION, WPD_CLIENT_MINOR_VERSION, WPD_CLIENT_NAME,
                WPD_CLIENT_REVISION, WPD_COMMAND_OBJECT_MANAGEMENT_DELETE_OBJECTS,
            },
            Foundation::PROPERTYKEY,
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize,
            },
        },
        core::{PCWSTR, PWSTR, w},
    };
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    struct Ids(Vec<PWSTR>);
    impl Drop for Ids {
        fn drop(&mut self) {
            for p in &self.0 {
                if !p.is_null() {
                    unsafe { CoTaskMemFree(Some(p.0.cast())) };
                }
            }
        }
    }
    struct ReadDevice(IPortableDevice);
    impl Drop for ReadDevice {
        fn drop(&mut self) {
            unsafe {
                let _ = self.0.Close();
            }
        }
    }
    let failed = || {
        cap(
            "unavailable",
            None,
            "Драйвер Windows не предоставил возможности безопасного удаления. Ничего не удалено.",
        )
    };
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return failed();
        }
        let _com = Com;
        let manager: IPortableDeviceManager =
            match CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER) {
                Ok(x) => x,
                Err(_) => return failed(),
            };
        if manager.RefreshDeviceList().is_err() {
            return failed();
        }
        let mut count = 0;
        if manager
            .GetDevices(std::ptr::null_mut(), &mut count)
            .is_err()
        {
            return failed();
        }
        if count == 0 {
            return cap(
                "not_found",
                None,
                "Windows не обнаружила совместимое переносное устройство. Разблокируйте iPhone и проверьте USB.",
            );
        }
        if count > 64 {
            return failed();
        }
        let mut ids = Ids(vec![PWSTR::null(); count as usize]);
        let mut actual = count;
        if manager.GetDevices(ids.0.as_mut_ptr(), &mut actual).is_err() || actual > count {
            return failed();
        }
        let mut matches = Vec::new();
        for p in ids.0.iter().take(actual as usize) {
            if p.is_null() {
                continue;
            }
            if let Ok(id) = p.to_string() {
                if pnp_matches(&id, device) {
                    matches.push(*p);
                }
            }
        }
        if matches.len() != 1 {
            return cap(
                "unmatched",
                None,
                "Не удалось однозначно сопоставить выбранный iPhone с Windows Portable Devices. Удаление заблокировано; ничего не удалено.",
            );
        }
        let client: IPortableDeviceValues =
            match CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER) {
                Ok(x) => x,
                Err(_) => return failed(),
            };
        if client
            .SetStringValue(&WPD_CLIENT_NAME, w!("iPixly read-only capability check"))
            .is_err()
            || client
                .SetUnsignedIntegerValue(&WPD_CLIENT_MAJOR_VERSION, 1)
                .is_err()
            || client
                .SetUnsignedIntegerValue(&WPD_CLIENT_MINOR_VERSION, 0)
                .is_err()
            || client
                .SetUnsignedIntegerValue(&WPD_CLIENT_REVISION, 0)
                .is_err()
            || client
                .SetUnsignedIntegerValue(&WPD_CLIENT_DESIRED_ACCESS, 0x80000000)
                .is_err()
        {
            return failed();
        }
        let dev: IPortableDevice =
            match CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_INPROC_SERVER) {
                Ok(x) => x,
                Err(_) => return failed(),
            };
        if dev.Open(PCWSTR(matches[0].0), &client).is_err() {
            return failed();
        }
        let dev = ReadDevice(dev);
        let caps = match dev.0.Capabilities() {
            Ok(x) => x,
            Err(_) => return failed(),
        };
        let keys = match caps.GetSupportedCommands() {
            Ok(x) => x,
            Err(_) => return failed(),
        };
        let mut n = 0u32;
        if keys.GetCount(&mut n).is_err() || n > 10000 {
            return failed();
        }
        for i in 0..n {
            let mut key = PROPERTYKEY::default();
            if keys.GetAt(i, &mut key).is_err() {
                return failed();
            }
            if key.fmtid == WPD_COMMAND_OBJECT_MANAGEMENT_DELETE_OBJECTS.fmtid
                && key.pid == WPD_COMMAND_OBJECT_MANAGEMENT_DELETE_OBJECTS.pid
            {
                return cap(
                    "driver_advertises",
                    Some(true),
                    "Драйвер сообщает о команде удаления. Это ещё не подтверждает безопасное удаление конкретного снимка. Нужна проверка точного идентификатора и тест на отдельном снимке. Ничего не удалено.",
                );
            }
        }
        cap(
            "not_advertised",
            Some(false),
            "В сеансе только для чтения драйвер не сообщил о команде удаления. Ничего не удалено; безопасное удаление ещё не подтверждено.",
        )
    }
}
#[cfg(not(windows))]
fn inspect_driver(_device: &str) -> DeleteCapability {
    cap(
        "unavailable",
        None,
        "Проверка доступна только в Windows. Ничего не удалено.",
    )
}

#[tauri::command]
pub async fn usb_delete_capability(device: String) -> DeleteCapability {
    if normalize_udid(&device).is_none() {
        return cap(
            "invalid",
            None,
            "Выбранное устройство недоступно. Ничего не удалено.",
        );
    }
    let permit = match SLOT.try_acquire() {
        Ok(v) => v,
        Err(_) => return cap("busy", None, "Проверка уже выполняется. Ничего не удалено."),
    };
    // Check the current USB device through the existing read-only discovery
    // path before asking WPD for capabilities. No media object enumeration.
    let listed =
        tokio::time::timeout(std::time::Duration::from_secs(12), crate::usb::devices()).await;
    if !matches!(listed,Ok(Ok(ref ids)) if ids.iter().any(|id|id==&device)) {
        return cap(
            "not_found",
            None,
            "Выбранный iPhone не подключён по USB. Ничего не удалено.",
        );
    }
    let task = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        inspect_driver(&device)
    });
    match tokio::time::timeout(std::time::Duration::from_secs(15), task).await {
        Ok(Ok(result)) => result,
        _ => cap(
            "unavailable",
            None,
            "Проверка драйвера не завершилась. Ничего не удалено.",
        ),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_exact_apple_usb_instance_serial() {
        let d = "00000000-0000000000000001";
        assert!(pnp_matches(
            r"\\?\usb#vid_05ac&pid_12a8#000000000000000000000001#{abc}",
            d
        ));
        assert!(!pnp_matches(
            r"\\?\usb#vid_1234&pid_12a8#000000000000000000000001#{abc}",
            d
        ));
        assert!(!pnp_matches(
            r"\\?\usb#vid_05ac&pid_12a8#xx000000000000000000000001#{abc}",
            d
        ));
        assert!(!pnp_matches(
            r"\\?\usb#vid_05ac&pid_12a8#000000000000000000000002#{abc}",
            d
        ));
        assert!(!pnp_matches(
            r"\\?\usb#vid_05ac&pid_12a8#iPhone#{abc}",
            "iPhone"
        ));
    }
    #[test]
    fn no_driver_is_not_permission() {
        let s = cap("unavailable", None, "nothing");
        assert_eq!(s.driver_delete, None);
    }
}
