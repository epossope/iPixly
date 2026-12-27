//! Windows identity checks for the exact Apple usbmuxd loopback listener.
use std::{
    fs::{File, OpenOptions},
    mem::size_of,
    net::{IpAddr, Ipv4Addr},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    ptr,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE, HWND},
        NetworkManagement::IpHelper::{
            GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_CLASS,
            TCP_TABLE_OWNER_PID_ALL, TCP_TABLE_OWNER_PID_LISTENER,
        },
        Security::{
            Cryptography::{
                CERT_NAME_ATTR_TYPE, CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW,
                szOID_ORGANIZATION_NAME,
            },
            WinTrust::*,
        },
        System::Threading::{
            GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
    core::{PCWSTR, PWSTR},
};
type Result<T> = std::result::Result<T, &'static str>;
const PORT: u16 = 27015;
const LISTEN: u32 = 2;
const ESTAB: u32 = 5;
const TABLE_MAX: usize = 4 * 1024 * 1024;
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    local: IpAddr,
    port: u16,
    remote: IpAddr,
    remote_port: u16,
    state: u32,
    pid: u32,
}
fn port(v: u32) -> u16 {
    u16::from_be(v as u16)
}
fn rows4(bytes: &[u8]) -> Result<Vec<Row>> {
    table_rows::<MIB_TCPROW_OWNER_PID>(bytes).map(|rs| {
        rs.into_iter()
            .map(|r| Row {
                local: IpAddr::V4(Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes())),
                port: port(r.dwLocalPort),
                remote: IpAddr::V4(Ipv4Addr::from(r.dwRemoteAddr.to_ne_bytes())),
                remote_port: port(r.dwRemotePort),
                state: r.dwState,
                pid: r.dwOwningPid,
            })
            .collect()
    })
}
fn rows6(bytes: &[u8]) -> Result<Vec<Row>> {
    table_rows::<MIB_TCP6ROW_OWNER_PID>(bytes).map(|rs| {
        rs.into_iter()
            .map(|r| Row {
                local: IpAddr::V6(r.ucLocalAddr.into()),
                port: port(r.dwLocalPort),
                remote: IpAddr::V6(r.ucRemoteAddr.into()),
                remote_port: port(r.dwRemotePort),
                state: r.dwState,
                pid: r.dwOwningPid,
            })
            .collect()
    })
}
fn table_rows<T: Copy>(bytes: &[u8]) -> Result<Vec<T>> {
    if bytes.len() < 4 || bytes.len() > TABLE_MAX {
        return Err("TCP owner table invalid");
    }
    let n = u32::from_ne_bytes(bytes[..4].try_into().unwrap()) as usize;
    let len = n
        .checked_mul(size_of::<T>())
        .and_then(|n| n.checked_add(4))
        .ok_or("TCP owner table invalid")?;
    if len > bytes.len() {
        return Err("TCP owner table incomplete");
    }
    Ok((0..n)
        .map(|i| unsafe {
            ptr::read_unaligned(bytes.as_ptr().add(4 + i * size_of::<T>()).cast::<T>())
        })
        .collect())
}
fn table(af: u32, kind: TCP_TABLE_CLASS) -> Result<Vec<u8>> {
    let mut len = 0u32;
    let code = unsafe { GetExtendedTcpTable(None, &mut len, false, af, kind, 0) };
    if code != 122 || len < 4 || len as usize > TABLE_MAX {
        return Err("TCP owner table unavailable");
    }
    for _ in 0..3 {
        let mut aligned = vec![0u32; (len as usize).div_ceil(4)];
        let code = unsafe {
            GetExtendedTcpTable(
                Some(aligned.as_mut_ptr().cast()),
                &mut len,
                false,
                af,
                kind,
                0,
            )
        };
        if code == 0 {
            if len < 4 || len as usize > aligned.len() * 4 {
                return Err("TCP owner table invalid");
            }
            let slice =
                unsafe { std::slice::from_raw_parts(aligned.as_ptr().cast::<u8>(), len as usize) };
            return Ok(slice.to_vec());
        }
        if code != 122 || len < 4 || len as usize > TABLE_MAX {
            return Err("TCP owner table unavailable");
        }
    }
    Err("TCP owner table changed")
}
fn listeners() -> Result<Vec<Row>> {
    let mut a = rows4(&table(2, TCP_TABLE_OWNER_PID_LISTENER)?)?;
    a.extend(rows6(&table(23, TCP_TABLE_OWNER_PID_LISTENER)?)?);
    Ok(a)
}
fn exact_owner(rows: &[Row]) -> Result<u32> {
    let rs: Vec<_> = rows
        .iter()
        .filter(|r| r.port == PORT && r.state == LISTEN)
        .collect();
    if rs.len() != 1 || rs[0].local != IpAddr::V4(Ipv4Addr::LOCALHOST) || rs[0].pid == 0 {
        return Err("Apple daemon loopback listener missing or ambiguous");
    }
    Ok(rs[0].pid)
}
fn exact_connection(rows: &[Row], pid: u32, client_port: u16) -> bool {
    if client_port == 0 {
        return false;
    }
    let mut rs = rows.iter().filter(|r| {
        r.local == IpAddr::V4(Ipv4Addr::LOCALHOST)
            && r.port == PORT
            && r.remote == IpAddr::V4(Ipv4Addr::LOCALHOST)
            && r.remote_port == client_port
            && r.state == ESTAB
    });
    rs.next().is_some_and(|r| r.pid == pid) && rs.next().is_none()
}
struct Process(HANDLE);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}
fn process(pid: u32) -> Result<Process> {
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .map(Process)
        .map_err(|_| "Apple daemon process unavailable")
}
fn image(process: &Process) -> Result<(PathBuf, u64)> {
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .map_err(|_| "Apple daemon image unavailable")?;
    if len == 0 || len as usize >= buf.len() {
        return Err("Apple daemon image invalid");
    }
    let name =
        String::from_utf16(&buf[..len as usize]).map_err(|_| "Apple daemon image invalid")?;
    let (mut creation, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe { GetProcessTimes(process.0, &mut creation, &mut exit, &mut kernel, &mut user) }
        .map_err(|_| "Apple daemon process changed")?;
    Ok((
        PathBuf::from(name),
        (creation.dwHighDateTime as u64) << 32 | creation.dwLowDateTime as u64,
    ))
}
fn apple_path(path: &Path) -> bool {
    let Some(s) = path.to_str() else { return false };
    let lower = s.to_ascii_lowercase();
    let x = lower.strip_prefix(r"\\?\").unwrap_or(&lower);
    // Current Windows install is on C:, under protected Program Files. Unrecognized
    // roots are rejected rather than treating an arbitrary directory name as protected.
    let Some(tail) = x.strip_prefix(r"c:\") else {
        return false;
    };
    let parts: Vec<_> = tail.split('\\').collect();
    if parts.len() == 4
        && parts[0] == "program files"
        && parts[1] == "windowsapps"
        && parts[3] == "applemobiledeviceprocess.exe"
    {
        let Some(package) = parts[2]
            .strip_prefix("appleinc.appledevices_")
            .and_then(|s| s.strip_suffix("__nzyj5cx40ttqa"))
        else {
            return false;
        };
        let Some((version, arch)) = package.rsplit_once('_') else {
            return false;
        };
        let nums: Vec<_> = version.split('.').collect();
        return matches!(arch, "x64" | "x86" | "arm64")
            && nums.len() == 4
            && nums
                .iter()
                .all(|n| !n.is_empty() && n.len() <= 10 && n.bytes().all(|b| b.is_ascii_digit()));
    }
    false
}

fn signer_accepted(trusted: bool, org: &str, display: &str) -> bool {
    trusted && org == "Apple Inc." && display == "Apple Inc."
}
fn cert_name(
    cert: *const windows::Win32::Security::Cryptography::CERT_CONTEXT,
    kind: u32,
    arg: Option<*const std::ffi::c_void>,
) -> Result<String> {
    let n = unsafe { CertGetNameStringW(cert, kind, 0, arg, None) };
    if !(2..=512).contains(&n) {
        return Err("Apple signer unavailable");
    }
    let mut b = vec![0u16; n as usize];
    let got = unsafe { CertGetNameStringW(cert, kind, 0, arg, Some(&mut b)) };
    if got != n || b.last() != Some(&0) {
        return Err("Apple signer invalid");
    }
    String::from_utf16(&b[..b.len() - 1]).map_err(|_| "Apple signer invalid")
}
fn trusted_signer(path: &Path, file: &File) -> Result<()> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut fi = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide.as_ptr()),
        hFile: HANDLE(file.as_raw_handle()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut fi },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL
            | WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT
            | WTD_DISABLE_MD2_MD4,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe {
        WinVerifyTrust(
            HWND(ptr::null_mut()),
            &mut action,
            (&mut data as *mut WINTRUST_DATA).cast(),
        )
    };
    let result = (|| {
        if status != 0 {
            return Err("Apple daemon signature or cached revocation verification failed");
        }
        let prov = unsafe { WTHelperProvDataFromStateData(data.hWVTStateData) };
        if prov.is_null() {
            return Err("Apple signer unavailable");
        }
        let signer = unsafe { WTHelperGetProvSignerFromChain(prov, 0, false, 0).as_ref() }
            .ok_or("Apple signer unavailable")?;
        if signer.dwError != 0 || signer.csCertChain == 0 || signer.pasCertChain.is_null() {
            return Err("Apple signer invalid");
        }
        let leaf = unsafe { &*signer.pasCertChain };
        if leaf.pCert.is_null()
            || leaf.dwError != 0
            || leaf.fTestCert.as_bool()
            || leaf.fSelfSigned.as_bool()
        {
            return Err("Apple signer invalid");
        }
        let org = cert_name(
            leaf.pCert,
            CERT_NAME_ATTR_TYPE,
            Some(szOID_ORGANIZATION_NAME.0.cast()),
        )?;
        let display = cert_name(leaf.pCert, CERT_NAME_SIMPLE_DISPLAY_TYPE, None)?;
        if !signer_accepted(true, &org, &display) {
            return Err("Apple daemon signer mismatch");
        }
        Ok(())
    })();
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    let _ = unsafe {
        WinVerifyTrust(
            HWND(ptr::null_mut()),
            &mut action,
            (&mut data as *mut WINTRUST_DATA).cast(),
        )
    };
    result
}
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct DaemonIdentity {
    pid: u32,
    created: u64,
    path: PathBuf,
}
pub(crate) fn current() -> Result<DaemonIdentity> {
    let pid = exact_owner(&listeners()?)?;
    let proc = process(pid)?;
    let (path, created) = image(&proc)?;
    if created == 0 || !apple_path(&path) {
        return Err("Apple daemon installed path not verified");
    }
    let canonical = path
        .canonicalize()
        .map_err(|_| "Apple daemon path unavailable")?;
    if !apple_path(&canonical) {
        return Err("Apple daemon path not verified");
    }
    let meta =
        std::fs::symlink_metadata(&canonical).map_err(|_| "Apple daemon image unavailable")?;
    if !meta.is_file()
        || meta.file_attributes() & 0x400 != 0
        || meta.len() == 0
        || meta.len() > 256 * 1024 * 1024
    {
        return Err("Apple daemon image invalid");
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&canonical)
        .map_err(|_| "Apple daemon image unavailable")?;
    trusted_signer(&canonical, &file)?;
    if image(&proc)? != (path.clone(), created) || exact_owner(&listeners()?)? != pid {
        return Err("Apple daemon identity changed");
    }
    Ok(DaemonIdentity {
        pid,
        created,
        path: canonical,
    })
}
pub(crate) fn recheck(expected: &DaemonIdentity, client_port: Option<u16>) -> Result<()> {
    if current()? != *expected {
        return Err("Apple daemon identity changed");
    }
    if let Some(port) = client_port {
        let rs = rows4(&table(2, TCP_TABLE_OWNER_PID_ALL)?)?;
        if !exact_connection(&rs, expected.pid, port) {
            return Err("Apple daemon connection owner mismatch");
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn row(local: Ipv4Addr, pid: u32) -> Row {
        Row {
            local: local.into(),
            port: PORT,
            remote: Ipv4Addr::UNSPECIFIED.into(),
            remote_port: 0,
            state: LISTEN,
            pid,
        }
    }
    #[test]
    fn only_exact_loopback_listener() {
        let good = row(Ipv4Addr::LOCALHOST, 123);
        assert_eq!(exact_owner(&[good.clone()]).unwrap(), 123);
        assert!(exact_owner(&[]).is_err());
        assert!(exact_owner(&[good.clone(), good.clone()]).is_err());
        assert!(exact_owner(&[row(Ipv4Addr::UNSPECIFIED, 123)]).is_err());
        assert!(exact_owner(&[good, row(Ipv4Addr::new(192, 168, 0, 2), 123)]).is_err());
    }
    #[test]
    fn exact_signed_apple_name_and_path() {
        assert!(signer_accepted(true, "Apple Inc.", "Apple Inc."));
        assert!(!signer_accepted(false, "Apple Inc.", "Apple Inc."));
        assert!(!signer_accepted(true, "Apple Inc. Malware", "Apple Inc."));
        assert!(!signer_accepted(true, "Other", "Apple Inc."));
        assert!(apple_path(Path::new(
            r"C:\Program Files\WindowsApps\AppleInc.AppleDevices_1.1795.14599.0_x64__nzyj5cx40ttqa\AppleMobileDeviceProcess.exe"
        )));
        assert!(!apple_path(Path::new(
            r"C:\Synthetic\Untrusted\AppleMobileDeviceProcess.exe"
        )));
        assert!(!apple_path(Path::new(
            r"C:\Program Files\Other\AppleMobileDeviceProcess.exe"
        )));
    }
    #[test]
    fn established_peer_requires_same_pid_and_tuple() {
        let mut r = row(Ipv4Addr::LOCALHOST, 42);
        r.state = ESTAB;
        r.remote = Ipv4Addr::LOCALHOST.into();
        r.remote_port = 50001;
        assert!(exact_connection(&[r.clone()], 42, 50001));
        assert!(!exact_connection(&[r.clone()], 45, 50001));
        assert!(!exact_connection(&[r.clone()], 42, 50002));
        assert!(!exact_connection(&[r.clone(), r], 42, 50001));
    }
    #[test]
    #[ignore = "explicit read-only local OS daemon identity check; no socket or device access"]
    fn actual_daemon_identity_only() {
        match current() {
            Ok(_) => println!("Apple loopback daemon identity verified: true"),
            Err(reason) => panic!("Apple loopback daemon identity verified: false ({reason})"),
        }
    }
    #[test]
    fn truncated_table_rejected() {
        assert!(rows4(&[1, 0, 0, 0]).is_err());
        assert!(rows6(&[255, 255, 255, 255]).is_err());
    }
}
