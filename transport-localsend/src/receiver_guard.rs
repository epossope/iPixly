//! A Windows session-wide receiver reservation. It is not a network probe and
//! is not acquired by gallery/USB/read-only startup. The OS releases it when the
//! last handle closes, including on process exit. The name is independent of
//! build path and archive location, preventing multiple app/CLI Wi-Fi receivers.
#[cfg(windows)]
pub struct ReceiverReservation { handle:usize }
#[cfg(windows)]
impl ReceiverReservation {
    fn acquire_named(name:&str)->Result<Self,String>{
        use windows_sys::Win32::{Foundation::{CloseHandle,GetLastError,SetLastError,ERROR_ALREADY_EXISTS},System::Threading::CreateMutexW};
        let name:Vec<u16>=name.encode_utf16().chain(std::iter::once(0)).collect();
        // No owner/thread affinity: existence of the kernel object is the lock.
        // SAFETY: null SECURITY_ATTRIBUTES means the normal inherited default DACL;
        // NUL-terminated name is valid for this call. A HANDLE is process-wide.
        let handle=unsafe { SetLastError(0); CreateMutexW(std::ptr::null(),0,name.as_ptr()) };
        let error=unsafe{GetLastError()};
        if handle.is_null(){return Err("Не удалось зарезервировать приём Wi-Fi; закройте другие окна iPixly и повторите один раз.".into());}
        if error==ERROR_ALREADY_EXISTS{unsafe{CloseHandle(handle)};return Err("Приём Wi-Fi уже открыт или настраивается в другом окне iPixly. Сначала остановите его.".into());}
        Ok(Self{handle:handle as usize})
    }
    pub fn acquire()->Result<Self,String>{Self::acquire_named("Local\\iFoto.LocalSend.Receiver.v1")}
}
#[cfg(windows)]
impl Drop for ReceiverReservation {
    fn drop(&mut self){use windows_sys::Win32::Foundation::CloseHandle;unsafe{CloseHandle(self.handle as _)};}
}
// This application supports Windows LAN adapters only; fail closed elsewhere.
#[cfg(not(windows))]pub struct ReceiverReservation;
#[cfg(not(windows))]impl ReceiverReservation{pub fn acquire()->Result<Self,String>{Err("Приём Wi-Fi поддерживается на Windows".into())}}

/// Classify the real single bind error, never bind a probe socket or retry.
pub fn listener_error(err:&(dyn std::error::Error+'static))->String{
    let mut e=Some(err);
    while let Some(current)=e{
        if let Some(io)=current.downcast_ref::<std::io::Error>(){
            if io.kind()==std::io::ErrorKind::AddrInUse||io.raw_os_error()==Some(10048){return "Порт 53317 уже занят. Закройте другой LocalSend или приём iPixly и повторите один раз; приложение не будет менять порт автоматически.".into();}
            if io.kind()==std::io::ErrorKind::PermissionDenied||io.raw_os_error()==Some(10013){return "Windows не разрешила открыть порт 53317. Проверьте, что другое приложение не заняло порт. Не отключайте брандмауэр; используйте USB, если приём недоступен.".into();}
            if io.kind()==std::io::ErrorKind::AddrNotAvailable{return "Выбранный адрес сети больше недоступен. Обновите список адаптеров.".into();}
        }
        e=current.source();
    }
    format!("Не удалось открыть приём Wi-Fi: {err}")
}
#[cfg(test)]mod tests{
 use super::*;
 #[cfg(windows)]#[test]fn duplicate_receiver_reservation_fails_then_releases(){let name=format!("Local\\iFoto.Receiver.Fixture.{}.{:016x}",std::process::id(),rand::random::<u64>());let first=ReceiverReservation::acquire_named(&name).unwrap();assert!(ReceiverReservation::acquire_named(&name).is_err());drop(first);assert!(ReceiverReservation::acquire_named(&name).is_ok());}
 #[test]fn bind_errors_are_classified_without_probing_or_retries(){assert!(listener_error(&std::io::Error::from_raw_os_error(10048)).contains("уже занят"));assert!(listener_error(&std::io::Error::from_raw_os_error(10013)).contains("Не отключайте брандмауэр"));assert!(listener_error(&std::io::Error::from(std::io::ErrorKind::AddrNotAvailable)).contains("адрес сети"));}
}
