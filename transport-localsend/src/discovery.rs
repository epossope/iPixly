//! LocalSend v2.2 announce-only discovery: exact source address, no UDP listener,
//! no multicast group join, no discovery scan or outbound HTTP. The phone verifies
//! the announcement via the already-bound HTTPS /register endpoint.
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

const GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 167), 53317);
const PERIOD: Duration = Duration::from_secs(5);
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
fn still_selected(selected: &LanInterface) -> bool {
    select_interface(selected.ip).is_ok_and(|v| {
        v.index == selected.index
            && v.adapter_id == selected.adapter_id
            && v.network_id == selected.network_id
            && v.prefix == selected.prefix
    })
}

/// Payload intentionally includes announce:true for protocol 2.0/2.2 clients.
fn announcement(fingerprint: &str, port: u16) -> Result<Vec<u8>, String> {
    if fingerprint.len() != 64 || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) || port == 0 {
        return Err("Недействительный отпечаток получателя".into());
    }
    let device = localsend::model::discovery::MulticastMessageV2 {
        alias: "iPixly".into(),
        version: "2.2".into(),
        device_model: Some("Windows".into()),
        device_type: Some(localsend::model::discovery::DeviceType::Desktop),
        fingerprint: fingerprint.into(),
        port,
        protocol: localsend::model::discovery::ProtocolType::Https,
        download: false,
    };
    let mut wire = serde_json::to_value(device).map_err(|e| e.to_string())?;
    wire["announce"] = serde_json::Value::Bool(true);
    serde_json::to_vec(&wire).map_err(|e| e.to_string())
}
fn sender_socket(ip: Ipv4Addr) -> std::io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    // Ephemeral source port on exactly this address, not 0.0.0.0:53317.
    socket.bind(&SocketAddrV4::new(ip, 0).into())?;
    socket.set_multicast_if_v4(&ip)?;
    socket.set_multicast_ttl_v4(1)?;
    socket.set_multicast_loop_v4(false)?;
    socket.set_write_timeout(Some(Duration::from_secs(1)))?;
    Ok(socket.into())
}
#[derive(Clone)]
pub struct DiscoveryStatus(Arc<AtomicU8>);
impl DiscoveryStatus {
    pub fn label(&self) -> &'static str {
        match self.0.load(Ordering::Acquire) {
            0 => "disabled",
            1 => "starting",
            2 => "announced",
            3 => "unavailable",
            _ => "stopped",
        }
    }
    fn set(&self, v: u8) {
        self.0.store(v, Ordering::Release);
    }
}
pub(crate) type ServerStop = Arc<Mutex<Option<oneshot::Sender<()>>>>;
pub(crate) fn close_server(stop: &ServerStop) {
    if let Ok(mut g) = stop.lock() {
        if let Some(tx) = g.take() {
            let _ = tx.send(());
        }
    }
}

/// Discovery is announced only during the offer window. HTTPS may remain
/// available solely for already-approved transfer tokens after the deadline.
/// Continue exact interface/network revalidation until the worker closes.
pub(crate) fn supervise(
    selected: LanInterface,
    announce: bool,
    fingerprint: String,
    port: u16,
    server_stop: ServerStop,
    shutdown: Arc<AtomicBool>,
    deadline: Instant,
) -> (
    DiscoveryStatus,
    tokio::task::JoinHandle<()>,
    oneshot::Sender<()>,
) {
    let status = DiscoveryStatus(Arc::new(AtomicU8::new(if announce { 1 } else { 0 })));
    let state = status.clone();
    let (cancel, mut cancel_rx) = oneshot::channel();
    let task = tokio::spawn(async move {
        let wire = announce
            .then(|| announcement(&fingerprint, port))
            .transpose();
        let mut sender = if announce && !selected.network_id.is_empty() {
            sender_socket(selected.ip).ok()
        } else {
            None
        };
        if announce && (sender.is_none() || wire.is_err()) {
            state.set(3);
        }
        let wire = wire.ok().flatten();
        let mut next = Duration::from_millis(250);
        let mut first = true;
        loop {
            if shutdown.load(Ordering::Acquire) {
                break;
            }
            let wait = if Instant::now() < deadline {
                next.min(deadline.saturating_duration_since(Instant::now()))
            } else {
                PERIOD
            };
            tokio::select! {_=&mut cancel_rx=>break,_=tokio::time::sleep(wait)=>{}}
            if shutdown.load(Ordering::Acquire) {
                break;
            }
            if Instant::now() >= deadline {
                sender = None;
                state.set(4);
            }
            let current = selected.clone();
            let probe = tokio::task::spawn_blocking(move || still_selected(&current));
            let ok = tokio::select! {_=&mut cancel_rx=>false,result=tokio::time::timeout(Duration::from_secs(2),probe)=>matches!(result,Ok(Ok(true)))};
            if !ok || shutdown.load(Ordering::Acquire) {
                break;
            }
            // Recheck immediately after adapter probe so nothing goes out after deadline.
            if Instant::now() >= deadline {
                sender = None;
                state.set(4);
            } else if let (Some(socket), Some(payload)) = (sender.as_ref(), wire.as_ref()) {
                match socket.send_to(payload, GROUP) {
                    Ok(n) if n == payload.len() => state.set(2),
                    _ => {
                        state.set(3);
                        sender = None;
                    }
                }
            }
            next = if first {
                first = false;
                Duration::from_secs(1)
            } else {
                PERIOD
            };
        }
        state.set(4);
        shutdown.store(true, Ordering::Release);
        close_server(&server_stop);
    });
    (status, task, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_v2_announcement_wire_and_destination() {
        let fp = "a".repeat(64);
        let wire = announcement(&fp, 53317).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&wire).unwrap();
        assert_eq!(v["alias"], "iPixly");
        assert_eq!(v["version"], "2.2");
        assert_eq!(v["deviceType"], "desktop");
        assert_eq!(v["fingerprint"], fp);
        assert_eq!(v["protocol"], "https");
        assert_eq!(v["port"], 53317);
        assert_eq!(v["download"], false);
        assert_eq!(v["announce"], true);
        assert!(v.get("pin").is_none());
        assert_eq!(GROUP.to_string(), "224.0.0.167:53317");
        assert!(announcement("invalid", 53317).is_err());
    }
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
    #[test]
    fn tcp_peer_subnet_guard() {
        use localsend::http::server::private_peer_matches;
        let local = Ipv4Addr::new(192, 168, 1, 42);
        let peer = |a, b, c, d| std::net::IpAddr::V4(Ipv4Addr::new(a, b, c, d));
        assert!(private_peer_matches(local, 24, peer(192, 168, 1, 60)));
        assert!(!private_peer_matches(local, 24, peer(192, 168, 2, 60)));
        assert!(!private_peer_matches(local, 24, peer(8, 8, 8, 8)));
        assert!(!private_peer_matches(local, 0, peer(192, 168, 1, 60)));
        assert!(!private_peer_matches(local, 24, peer(192, 168, 1, 255)));
        assert!(!private_peer_matches(
            local,
            24,
            std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
        ));
    }
    #[test]
    fn socket_fixture_loopback_only_no_multicast_traffic() {
        let socket = sender_socket(Ipv4Addr::LOCALHOST).unwrap();
        assert_eq!(
            socket.local_addr().unwrap().ip(),
            std::net::IpAddr::V4(Ipv4Addr::LOCALHOST)
        );
        assert_eq!(socket.multicast_ttl_v4().unwrap(), 1);
        assert!(!socket.multicast_loop_v4().unwrap());
        let rx = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let wire = announcement(&"b".repeat(64), 53317).unwrap();
        socket.send_to(&wire, rx.local_addr().unwrap()).unwrap();
        let mut data = [0; 1024];
        let (n, peer) = rx.recv_from(&mut data).unwrap();
        assert_eq!(peer.ip(), std::net::IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(&data[..n], wire.as_slice());
    }
}
