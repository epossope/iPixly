//! Enumerate physical private LAN interfaces for Apple Wi-Fi. No listener or network scan.
use std::net::Ipv4Addr;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanInterface {
    pub ip: Ipv4Addr,
    pub prefix: u8,
    pub label: String,
    pub kind: &'static str,
    index: u32,
    adapter_id: String,
    network_id: String,
}
impl LanInterface {
    #[cfg(test)]
    pub(crate) fn test_fixture(adapter:&str,network:&str,n:u8)->Self{
        Self{ip:Ipv4Addr::new(192,168,1,n),prefix:24,label:"fixture".into(),kind:"Ethernet",index:n.into(),adapter_id:adapter.into(),network_id:network.into()}
    }
    /// Native-only stable components for a local hash of the approved network.
    /// Do not serialize these identifiers to the webview or logs.
    pub fn network_identity(&self)->(&str,&str){(&self.adapter_id,&self.network_id)}
}
fn qualifies(ip: Ipv4Addr, kind: u32, flags: u8, up: bool, connected: bool, p2p: bool) -> bool {
    // MIB_IF_ROW2.InterfaceAndOperStatusFlags: bit 0 HardwareInterface, bit 1
    // FilterInterface, bit 3 NotAuthenticated, bit 4 NotMediaConnected.
    ip.is_private()
        && matches!(kind, 6 | 71)
        && flags & 1 != 0
        && flags & 0b11010 == 0
        && up
        && connected
        && !p2p
}
#[cfg(windows)]
pub fn local_interfaces() -> Result<Vec<LanInterface>, String> {
    use windows_sys::Win32::NetworkManagement::{
        IpHelper::{GetIfEntry2, MIB_IF_ROW2},
        Ndis::{IfOperStatusUp, MediaConnectStateConnected},
    };
    let mut out = Vec::new();
    for intf in
        if_addrs::get_if_addrs().map_err(|_| "Не удалось получить список сетевых адаптеров")?
    {
        let if_addrs::IfAddr::V4(ref v4) = intf.addr else {
            continue;
        };
        let ip = v4.ip;
        let prefix = v4.prefixlen;
        let Some(index) = intf.index else { continue };
        if !ip.is_private() || intf.is_loopback() || index == 0 || !(8..=30).contains(&prefix) {
            continue;
        }
        let mut row = MIB_IF_ROW2 {
            InterfaceIndex: index,
            ..Default::default()
        };
        // SAFETY: initialized MIB_IF_ROW2, Windows fills only this local structure.
        if unsafe { GetIfEntry2(&mut row) } != 0 {
            continue;
        }
        if !qualifies(
            ip,
            row.Type,
            row.InterfaceAndOperStatusFlags._bitfield,
            row.OperStatus == IfOperStatusUp,
            row.MediaConnectState == MediaConnectStateConnected,
            intf.is_p2p,
        ) {
            continue;
        }
        let g = row.NetworkGuid;
        let network_id = if g.data1 == 0 && g.data2 == 0 && g.data3 == 0 && g.data4 == [0; 8] {
            String::new()
        } else {
            format!(
                "{:08x}{:04x}{:04x}{:02x?}",
                g.data1, g.data2, g.data3, g.data4
            )
        };
        let label = String::from_utf16_lossy(
            &row.Alias[..row
                .Alias
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(row.Alias.len())],
        );
        out.push(LanInterface {
            ip,
            prefix,
            label: if label.is_empty() {
                "Сетевой адаптер".into()
            } else {
                label
            },
            kind: if row.Type == 71 { "Wi-Fi" } else { "Ethernet" },
            index,
            adapter_id: intf.adapter_name,
            network_id,
        });
    }
    out.sort_by_key(|v| (v.kind != "Wi-Fi", v.label.clone(), v.ip));
    out.dedup();
    Ok(out)
}
#[cfg(not(windows))]
pub fn local_interfaces() -> Result<Vec<LanInterface>, String> {
    Err("Выбор физического адаптера поддерживается на Windows".into())
}
fn exact_interface(rows: Vec<LanInterface>, ip: Ipv4Addr) -> Result<LanInterface, String> {
    let mut matches = rows.into_iter().filter(|r| r.ip == ip);
    let one = matches
        .next()
        .ok_or("IPv4 не найден на активном физическом Wi-Fi/Ethernet адаптере")?;
    if matches.next().is_some() {
        return Err("IPv4 принадлежит нескольким адаптерам; выберите другой адрес".into());
    }
    Ok(one)
}
pub fn select_interface(ip: Ipv4Addr) -> Result<LanInterface, String> {
    exact_interface(local_interfaces()?, ip)
}
#[derive(serde::Serialize)]
pub struct LanInterfaceDto { ip:String, label:String, kind:String }
#[tauri::command]
pub async fn apple_auto_interfaces(app:tauri::AppHandle,window:tauri::WebviewWindow,repair_id:Option<String>)->Result<Vec<LanInterfaceDto>,String>{
    if window.label()!="main"{return Err("Недоступно в этом окне".into())}
    tauri::async_runtime::spawn_blocking(move||crate::apple_auto::enrollment_interfaces(&app,repair_id.as_deref()).map(|rows|rows.into_iter().map(|v|LanInterfaceDto{ip:v.ip.to_string(),label:v.label,kind:v.kind.into()}).collect()))
        .await.map_err(|_|"Сетевые адаптеры недоступны".to_string())?
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_private_only_and_duplicate_rejected() {
        let ip = Ipv4Addr::new(192, 168, 1, 42);
        let mk = |index| LanInterface {
            ip,
            prefix: 24,
            label: "fixture".into(),
            kind: "Wi-Fi",
            index,
            adapter_id: index.to_string(),
            network_id: "test".into(),
        };
        assert!(qualifies(ip, 71, 1, true, true, false));
        assert!(qualifies(ip, 6, 1, true, true, false));
        for (kind, flags, up, connected, p2p) in [
            (131, 1, true, true, false),
            (6, 0, true, true, false),
            (6, 3, true, true, false),
            (71, 9, true, true, false),
            (71, 17, true, true, false),
            (6, 1, false, true, false),
            (6, 1, true, false, false),
            (6, 1, true, true, true),
        ] {
            assert!(!qualifies(ip, kind, flags, up, connected, p2p));
        }
        assert!(!qualifies(Ipv4Addr::LOCALHOST, 6, 1, true, true, false));
        assert!(!qualifies(
            Ipv4Addr::new(8, 8, 8, 8),
            6,
            1,
            true,
            true,
            false
        ));
        assert!(exact_interface(vec![mk(1)], ip).is_ok());
        assert!(exact_interface(vec![mk(1), mk(2)], ip).is_err());
        assert!(exact_interface(vec![], ip).is_err());
    }
}
