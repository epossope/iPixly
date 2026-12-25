//! Opt-in, paired Apple LAN transport candidate. Register as child of
//! wifi_apple_probe, not a command. No Pair, fallback, media reads or logs.
//! DNS-SD one-shot SRV/A resolution: RFC 6762 §5.1/6.7, RFC 6763 §5.
//! The advertisement is NOT identity; only exact existing pair DER/signature
//! plus authenticated Lockdown UniqueDeviceID can authorize a connection.
use super::DaemonIdentity;
use super::{
    ApprovedDevice, Credentials, Result, daemon_identity, dict, exact_usb_row, mux_request, numval,
    plist_exchange, read_pair_record, roster, session_id, stat_dcim, strval, text, tls_config,
    u32_field,
};
use plist::{Dictionary, Value};
use rustls::{ClientConfig, pki_types::ServerName};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashSet},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU16, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpSocket, TcpStream, UdpSocket},
    sync::watch,
    task::JoinHandle,
    time::{Instant, timeout},
};
use tokio_rustls::{TlsConnector, client::TlsStream};

const STAGE_LIMIT: Duration = Duration::from_secs(10);
const START_LIMIT: Duration = Duration::from_secs(70);
const MAX_DNS: usize = 4096;
const MAX_RECORDS: usize = 128;
const MAX_HEARTBEAT: usize = 64 * 1024;
const LOCKDOWN_PORT: u16 = 62078;
const MDNS: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
type Wire = TlsStream<TcpStream>;

/// Native caller must supply a freshly verified physical LAN interface/address
/// and prefix, not a frontend-supplied address. No routing or adapter edits.
/// Conservative private IPv4 only; do not claim whole-network discovery.
#[derive(Clone, Copy)]
pub(crate) struct TrustedLan {
    local: Ipv4Addr,
    prefix: u8,
}
impl TrustedLan {
    pub(crate) fn from_verified_adapter(
        local: Ipv4Addr,
        prefix: u8,
        owner_confirmed: bool,
    ) -> Result<Self> {
        if !owner_confirmed || !local.is_private() || !(16..=30).contains(&prefix) {
            return Err("Trusted physical private IPv4 LAN required");
        }
        let l = Self { local, prefix };
        if !l.host(local) {
            return Err("Invalid trusted LAN address");
        }
        Ok(l)
    }
    fn mask(self) -> u32 {
        u32::MAX << (32 - self.prefix)
    }
    fn host(self, ip: Ipv4Addr) -> bool {
        let n = u32::from(ip);
        let m = self.mask();
        ip.is_private() && (n & !m) != 0 && (n & !m) != !m
    }
    fn peer(self, ip: Ipv4Addr) -> bool {
        ip != self.local
            && self.host(ip)
            && (u32::from(ip) & self.mask()) == (u32::from(self.local) & self.mask())
    }
}
#[derive(Clone)]
pub(crate) struct Cancel(watch::Receiver<bool>);
impl Cancel {
    pub(crate) fn channel() -> (watch::Sender<bool>, Self) {
        let (tx, rx) = watch::channel(false);
        (tx, Self(rx))
    }
    fn cancelled(&self) -> bool {
        *self.0.borrow() || self.0.has_changed().is_err()
    }
    async fn wait(mut self) {
        if self.cancelled() {
            return;
        }
        loop {
            if self.0.changed().await.is_err() || self.cancelled() {
                return;
            }
        }
    }
    async fn run<T>(
        &self,
        limit: Duration,
        f: impl std::future::Future<Output = Result<T>>,
    ) -> Result<T> {
        if self.cancelled() {
            return Err("Apple LAN cancelled");
        }
        tokio::select! {biased;_=self.clone().wait()=>Err("Apple LAN cancelled"),r=timeout(limit,f)=>r.map_err(|_|"Apple LAN timed out")?}
    }
}
struct DeviceLease(String);
static ACTIVE: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
impl DeviceLease {
    fn take(udid: &str) -> Result<Self> {
        let mut a = ACTIVE
            .get_or_init(|| Mutex::new(HashSet::new()))
            .lock()
            .map_err(|_| "Apple LAN state unavailable")?;
        if a.len() >= 16 || !a.insert(udid.to_owned()) {
            return Err("Apple LAN device already connected");
        };
        Ok(Self(udid.to_owned()))
    }
}
impl Drop for DeviceLease {
    fn drop(&mut self) {
        if let Some(a) = ACTIVE.get() {
            if let Ok(mut a) = a.lock() {
                a.remove(&self.0);
            }
        }
    }
}

/// A private memory-only enrollment from authenticated USB. Neither UDID nor
/// service name is serialized/logged. Pair record is reloaded for every session
/// and must still match the enrolled certificate and signed local daemon.
pub(crate) struct Enrollment {
    udid: String,
    label: String,
    service: DnsName,
    pin: [u8; 32],
    daemon: DaemonIdentity,
    lan: TrustedLan,
}
fn pin(c: &Credentials) -> [u8; 32] {
    let mut out = [0; 32];
    out.copy_from_slice(&Sha256::digest(c.device.as_ref()));
    out
}
impl Enrollment {
    pub(crate) fn label(&self) -> &str {
        &self.label
    }
    pub(crate) fn udid(&self) -> &str {
        &self.udid
    }
    pub(crate) fn bonjour_full_service_name(&self) -> String {
        self.service
            .0
            .iter()
            .map(|l| std::str::from_utf8(l).expect("validated ASCII DNS label"))
            .collect::<Vec<_>>()
            .join(".")
    }
    pub(crate) fn certificate_sha256(&self) -> [u8; 32] {
        self.pin
    }
    /// Only the backend's explicitly authorized stored device/archive binding
    /// may call this. Never expose a constructor to frontend/remote RPC.
    pub(crate) async fn from_authorized_binding(
        udid: &str,
        bonjour: &str,
        fingerprint: [u8; 32],
        lan: TrustedLan,
        backend_authorized: bool,
        cancel: &Cancel,
    ) -> Result<Self> {
        if !backend_authorized || !super::valid_udid(udid) || fingerprint == [0; 32] {
            return Err("Apple LAN binding not authorized");
        }
        let service = service_name(bonjour).ok_or("Apple Bonjour identity invalid")?;
        cancel
            .run(STAGE_LIMIT, async {
                let daemon = daemon_identity().await?;
                let creds = read_pair_record(&daemon, udid).await?;
                if pin(&creds) != fingerprint {
                    return Err("Apple pair identity changed");
                }
                drop(creds);
                Ok(Self {
                    udid: udid.into(),
                    label: "iPhone".into(),
                    service,
                    pin: fingerprint,
                    daemon,
                    lan,
                })
            })
            .await
    }
}
fn req(fields: &[(&str, &str)]) -> Dictionary {
    let mut d = dict(&[("Label", strval("iPixly"))]);
    for (k, v) in fields {
        d.insert((*k).into(), strval(v));
    }
    d
}
fn key_req(key: &str, domain: Option<&str>) -> Dictionary {
    let mut d = req(&[("Request", "GetValue"), ("Key", key)]);
    if let Some(domain) = domain {
        d.insert("Domain".into(), strval(domain));
    }
    d
}
async fn start_lockdown(
    io: TcpStream,
    creds: &Credentials,
    cancel: &Cancel,
) -> Result<(Wire, String, Arc<ClientConfig>)> {
    let mut io = io;
    let reply = cancel
        .run(
            STAGE_LIMIT,
            plist_exchange(
                &mut io,
                req(&[
                    ("Request", "StartSession"),
                    ("HostID", &creds.host_id),
                    ("SystemBUID", &creds.buid),
                ]),
            ),
        )
        .await?;
    let sid = session_id(&reply)?;
    let mut cfg = tls_config(creds)?;
    Arc::get_mut(&mut cfg)
        .ok_or("Apple TLS ownership unavailable")?
        .enable_sni = false;
    let wire = pinned_tls(io, cfg.clone(), cancel).await?;
    Ok((wire, sid, cfg))
}
async fn pinned_tls<S: AsyncRead + AsyncWrite + Unpin>(
    io: S,
    cfg: Arc<ClientConfig>,
    cancel: &Cancel,
) -> Result<TlsStream<S>> {
    let name =
        ServerName::try_from("ipixly-paired-device.local").map_err(|_| "Apple TLS name invalid")?;
    cancel
        .run(STAGE_LIMIT, async {
            TlsConnector::from(cfg)
                .connect(name, io)
                .await
                .map_err(|_| "Apple paired TLS failed")
        })
        .await
}
async fn identity<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    udid: &str,
    cancel: &Cancel,
) -> Result<()> {
    let d = cancel
        .run(
            STAGE_LIMIT,
            plist_exchange(io, key_req("UniqueDeviceID", None)),
        )
        .await?;
    if text(&d, "Value")? != udid {
        return Err("Apple authenticated identity mismatch");
    }
    Ok(())
}
async fn stop_session(io: &mut Wire, sid: &str) {
    let _ = timeout(
        Duration::from_secs(2),
        plist_exchange(io, req(&[("Request", "StopSession"), ("SessionID", sid)])),
    )
    .await;
}
async fn open_usb(daemon: &DaemonIdentity, udid: &str, cancel: &Cancel) -> Result<TcpStream> {
    let rows = cancel.run(STAGE_LIMIT, roster(daemon)).await?;
    exact_usb_row(&rows, udid)?;
    let id = rows
        .iter()
        .find(|r| r.udid == udid && !r.network)
        .ok_or("Apple USB selection changed")?
        .id;
    let (io, d) = cancel
        .run(
            STAGE_LIMIT,
            mux_request(
                daemon,
                dict(&[
                    ("MessageType", strval("Connect")),
                    ("DeviceID", numval(id)),
                    ("PortNumber", numval(LOCKDOWN_PORT.to_be() as u32)),
                ]),
            ),
        )
        .await?;
    if u32_field(&d, "Number") != Some(0) {
        return Err("Apple USB connection refused");
    }
    Ok(io)
}
pub(crate) async fn enroll(
    approved: &ApprovedDevice,
    lan: TrustedLan,
    cancel: &Cancel,
) -> Result<Enrollment> {
    enroll_inner(approved, lan, cancel, false).await
}
/// The setup wizard, unlike read-only diagnostics, explicitly asks permission
/// to enable Apple's Wi-Fi flag during the trusted USB enrollment.
pub(crate) async fn enroll_for_auto(
    approved: &ApprovedDevice,
    lan: TrustedLan,
    cancel: &Cancel,
) -> Result<Enrollment> {
    enroll_inner(approved, lan, cancel, true).await
}
async fn enroll_inner(
    approved: &ApprovedDevice,
    lan: TrustedLan,
    cancel: &Cancel,
    enable_wifi: bool,
) -> Result<Enrollment> {
    cancel
        .run(START_LIMIT, async {
            let daemon = daemon_identity().await?;
            let rows = roster(&daemon).await?;
            exact_usb_row(&rows, &approved.udid)?;
            let creds = read_pair_record(&daemon, &approved.udid).await?;
            let fingerprint = pin(&creds);
            let usb = open_usb(&daemon, &approved.udid, cancel).await?;
            let (mut usb, sid, _) = start_lockdown(usb, &creds, cancel).await?;
            drop(creds);
            let outcome = async {
                identity(&mut usb, &approved.udid, cancel).await?;
                let product = cancel
                    .run(
                        STAGE_LIMIT,
                        plist_exchange(&mut usb, key_req("ProductType", None)),
                    )
                    .await?;
                if !text(&product, "Value")?.starts_with("iPhone")
                    && !text(&product, "Value")?.starts_with("iPad")
                {
                    return Err("Unsupported Apple device");
                }
                let default_label = if text(&product, "Value")?.starts_with("iPad") {
                    "iPad"
                } else {
                    "iPhone"
                };
                let label = cancel
                    .run(
                        STAGE_LIMIT,
                        plist_exchange(&mut usb, key_req("DeviceName", None)),
                    )
                    .await
                    .ok()
                    .and_then(|d| {
                        d.get("Value")
                            .and_then(Value::as_string)
                            .map(str::trim)
                            .filter(|s| {
                                !s.is_empty()
                                    && s.chars().count() <= 80
                                    && !s.chars().any(char::is_control)
                            })
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| default_label.into());
                let dom = Some("com.apple.mobile.wireless_lockdown");
                let enabled = cancel
                    .run(
                        STAGE_LIMIT,
                        plist_exchange(&mut usb, key_req("EnableWifiConnections", dom)),
                    )
                    .await?;
                let value = enabled
                    .get("Value")
                    .ok_or("Apple Wi-Fi setting unavailable")?;
                if value.as_boolean() != Some(true) && value.as_unsigned_integer() != Some(1) {
                    if enable_wifi {
                        let supported = cancel
                            .run(
                                STAGE_LIMIT,
                                plist_exchange(&mut usb, key_req("SupportsWifi", dom)),
                            )
                            .await?;
                        if !supported.get("Value").is_some_and(|v| {
                            v.as_boolean() == Some(true) || v.as_unsigned_integer() == Some(1)
                        }) {
                            return Err("Apple Wi-Fi unsupported");
                        }
                        let mut set = req(&[
                            ("Request", "SetValue"),
                            ("Domain", dom.unwrap()),
                            ("Key", "EnableWifiConnections"),
                        ]);
                        set.insert("Value".into(), Value::Boolean(true));
                        cancel
                            .run(STAGE_LIMIT, plist_exchange(&mut usb, set))
                            .await?;
                        let checked = cancel
                            .run(
                                STAGE_LIMIT,
                                plist_exchange(&mut usb, key_req("EnableWifiConnections", dom)),
                            )
                            .await?;
                        if !checked.get("Value").is_some_and(|v| {
                            v.as_boolean() == Some(true) || v.as_unsigned_integer() == Some(1)
                        }) {
                            return Err("Apple Wi-Fi disabled");
                        }
                    } else {
                        return Err("Apple Wi-Fi disabled");
                    }
                }
                let name = cancel
                    .run(
                        STAGE_LIMIT,
                        plist_exchange(&mut usb, key_req("BonjourFullServiceName", dom)),
                    )
                    .await?;
                let service =
                    service_name(text(&name, "Value")?).ok_or("Apple Bonjour identity invalid")?;
                Ok(Enrollment {
                    udid: approved.udid.clone(),
                    label,
                    service,
                    pin: fingerprint,
                    daemon,
                    lan,
                })
            }
            .await;
            stop_session(&mut usb, &sid).await;
            outcome
        })
        .await
}

// Restrict DNS names to exactly bounded ASCII labels. An unsupported escaped or
// internationalized service instance fails closed rather than guessed decoding.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DnsName(Vec<Vec<u8>>);
fn dns_name(s: &str) -> Option<DnsName> {
    let s = s.strip_suffix('.').unwrap_or(s);
    if s.is_empty() || s.len() > 253 || !s.is_ascii() {
        return None;
    }
    let mut labels = Vec::new();
    for label in s.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.bytes().any(|b| b <= 32 || b >= 127 || b == b'\\')
        {
            return None;
        }
        labels.push(label.to_ascii_lowercase().into_bytes());
    }
    Some(DnsName(labels))
}
fn service_name(s: &str) -> Option<DnsName> {
    let n = dns_name(s)?;
    let tail = dns_name("_apple-mobdev2._tcp.local")?;
    if n.0.len() != tail.0.len() + 1 || !n.0.ends_with(&tail.0) {
        return None;
    }
    Some(n)
}
fn local_name(n: &DnsName) -> bool {
    n.0.len() >= 2 && n.0.last().is_some_and(|l| l == b"local")
}
fn get16(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn get32(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn read_name(b: &[u8], offset: &mut usize) -> Option<DnsName> {
    let mut cur = *offset;
    let mut end = None;
    let mut labels = Vec::new();
    let mut len = 1usize;
    let mut jumps = 0;
    loop {
        let code = *b.get(cur)?;
        if code & 0xc0 == 0xc0 {
            if jumps >= 16 {
                return None;
            }
            let next = (((code & 0x3f) as usize) << 8) | *b.get(cur + 1)? as usize;
            if next >= cur {
                return None;
            }
            if end.is_none() {
                end = Some(cur + 2)
            }
            cur = next;
            jumps += 1;
            continue;
        }
        if code & 0xc0 != 0 {
            return None;
        }
        cur += 1;
        if code == 0 {
            *offset = end.unwrap_or(cur);
            return Some(DnsName(labels));
        }
        let n = code as usize;
        let label = b.get(cur..cur + n)?;
        if label
            .iter()
            .any(|x| *x <= 32 || *x >= 127 || *x == b'\\' || *x == b'.')
        {
            return None;
        }
        len += n + 1;
        if len > 255 {
            return None;
        }
        labels.push(label.iter().map(u8::to_ascii_lowercase).collect());
        cur += n;
    }
}
#[derive(Clone)]
enum DnsRecord {
    Srv(DnsName, DnsName, u16),
    A(DnsName, Ipv4Addr),
}
fn query(id: u16, name: &DnsName, kind: u16) -> Vec<u8> {
    let mut b = Vec::with_capacity(300);
    b.extend_from_slice(&id.to_be_bytes());
    b.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    for l in &name.0 {
        b.push(l.len() as u8);
        b.extend_from_slice(l)
    }
    b.push(0);
    b.extend_from_slice(&kind.to_be_bytes());
    b.extend_from_slice(&1u16.to_be_bytes());
    b
}
fn response(b: &[u8], id: u16, question: &DnsName, kind: u16) -> Option<Vec<DnsRecord>> {
    if b.len() < 12 || b.len() > MAX_DNS || get16(b, 0)? != id {
        return None;
    }
    let flags = get16(b, 2)?;
    if flags & 0x8000 == 0 || flags & 0x7a0f != 0 || get16(b, 4)? != 1 {
        return None;
    }
    let count = get16(b, 6)? as usize + get16(b, 8)? as usize + get16(b, 10)? as usize;
    if count > MAX_RECORDS {
        return None;
    }
    let mut pos = 12;
    let name = read_name(b, &mut pos)?;
    if &name != question || get16(b, pos)? != kind || get16(b, pos + 2)? != 1 {
        return None;
    }
    pos += 4;
    let mut records = Vec::new();
    for _ in 0..count {
        let owner = read_name(b, &mut pos)?;
        let t = get16(b, pos)?;
        let class = get16(b, pos + 2)? & 0x7fff;
        let ttl = get32(b, pos + 4)?;
        let len = get16(b, pos + 8)? as usize;
        pos += 10;
        let end = pos.checked_add(len)?;
        if end > b.len() {
            return None;
        }
        if ttl > 0 && class == 1 && t == 33 {
            if len < 7 {
                return None;
            }
            let port = get16(b, pos + 4)?;
            let mut q = pos + 6;
            let target = read_name(b, &mut q)?;
            if q != end {
                return None;
            }
            records.push(DnsRecord::Srv(owner, target, port));
        } else if ttl > 0 && class == 1 && t == 1 && len == 4 {
            records.push(DnsRecord::A(
                owner,
                Ipv4Addr::new(b[pos], b[pos + 1], b[pos + 2], b[pos + 3]),
            ))
        }
        pos = end;
    }
    if pos != b.len() {
        return None;
    }
    Some(records)
}
static QUERY_ID: AtomicU16 = AtomicU16::new(1);
async fn mdns_records(
    lan: TrustedLan,
    name: &DnsName,
    kind: u16,
    cancel: &Cancel,
) -> Result<Vec<(Ipv4Addr, DnsRecord)>> {
    // Source-bound one-shot legacy multicast query, one hop, no listener on
    // 5353, no scanning or arbitrary service/port. Socket2 pins the interface.
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )
    .map_err(|_| "Apple Bonjour socket unavailable")?;
    socket
        .bind(&SocketAddrV4::new(lan.local, 0).into())
        .map_err(|_| "Apple Bonjour bind failed")?;
    socket
        .set_multicast_if_v4(&lan.local)
        .map_err(|_| "Apple Bonjour interface unavailable")?;
    socket
        .set_multicast_ttl_v4(1)
        .map_err(|_| "Apple Bonjour scope unavailable")?;
    socket
        .set_nonblocking(true)
        .map_err(|_| "Apple Bonjour socket unavailable")?;
    let socket =
        UdpSocket::from_std(socket.into()).map_err(|_| "Apple Bonjour socket unavailable")?;
    let id = QUERY_ID.fetch_add(1, Ordering::Relaxed);
    let q = query(id, name, kind);
    cancel
        .run(Duration::from_secs(2), async {
            socket
                .send_to(&q, MDNS)
                .await
                .map_err(|_| "Apple Bonjour query failed")?;
            Ok(())
        })
        .await?;
    let deadline = Instant::now() + Duration::from_millis(1600);
    let mut out = Vec::new();
    let mut buf = [0u8; MAX_DNS + 1];
    for _ in 0..64 {
        if Instant::now() >= deadline {
            break;
        }
        let received = tokio::select! {biased;_=cancel.clone().wait()=>return Err("Apple LAN cancelled"),r=timeout(deadline.saturating_duration_since(Instant::now()),socket.recv_from(&mut buf))=>r};
        let (n, source) = match received {
            Ok(Ok(v)) => v,
            Ok(Err(_)) => return Err("Apple Bonjour response failed"),
            Err(_) => break,
        };
        let SocketAddr::V4(source) = source else {
            continue;
        };
        if source.port() != 5353 || !lan.peer(*source.ip()) || n > MAX_DNS {
            continue;
        }
        if let Some(records) = response(&buf[..n], id, name, kind) {
            for r in records {
                if out.len() >= MAX_RECORDS {
                    return Err("Apple Bonjour response limit");
                }
                out.push((*source.ip(), r))
            }
        }
    }
    if Instant::now() < deadline {
        return Err("Apple Bonjour datagram limit");
    }
    Ok(out)
}
fn srv_target(rows: &[(Ipv4Addr, DnsRecord)], service: &DnsName) -> Result<DnsName> {
    let mut targets = BTreeSet::new();
    for (_, r) in rows {
        if let DnsRecord::Srv(owner, target, port) = r {
            if owner == service {
                if *port != LOCKDOWN_PORT || !local_name(target) {
                    return Err("Apple Bonjour service invalid");
                }
                targets.insert(target.clone());
            }
        }
    }
    if targets.len() != 1 {
        return Err("Apple Bonjour service absent or ambiguous");
    }
    Ok(targets.into_iter().next().unwrap())
}
fn choose_peer(
    lan: TrustedLan,
    target: &DnsName,
    rows: &[(Ipv4Addr, DnsRecord)],
) -> Result<Ipv4Addr> {
    let mut ips = BTreeSet::new();
    for (source, r) in rows {
        if let DnsRecord::A(owner, ip) = r {
            if owner == target {
                if source != ip || !lan.peer(*ip) {
                    return Err("Apple Bonjour endpoint invalid");
                }
                ips.insert(*ip);
            }
        }
    }
    if ips.len() != 1 {
        return Err("Apple Bonjour endpoint absent or ambiguous");
    }
    Ok(ips.into_iter().next().unwrap())
}
/// Apple iOS can advertise the exact paired service in a QU PTR response even
/// when it does not answer legacy SRV queries. Candidate only: the fixed port
/// and certificate/UDID validation are unchanged. Ambiguous responders fail.
fn exact_ptr(b: &[u8], service: &DnsName) -> Option<bool> {
    if b.len() < 12 || b.len() > MAX_DNS || get16(b, 0)? != 0 {
        return None;
    }
    let flags = get16(b, 2)?;
    if flags & 0x8000 == 0 || flags & 0x7a0f != 0 {
        return None;
    }
    let qd = get16(b, 4)? as usize;
    let rr = get16(b, 6)? as usize + get16(b, 8)? as usize + get16(b, 10)? as usize;
    if qd + rr > MAX_RECORDS {
        return None;
    }
    let owner = dns_name("_apple-mobdev2._tcp.local")?;
    let mut p = 12;
    let mut matched = false;
    for _ in 0..qd {
        read_name(b, &mut p)?;
        get16(b, p)?;
        get16(b, p + 2)?;
        p += 4;
    }
    for _ in 0..rr {
        let n = read_name(b, &mut p)?;
        let typ = get16(b, p)?;
        let class = get16(b, p + 2)? & 0x7fff;
        let ttl = get32(b, p + 4)?;
        let length = get16(b, p + 8)? as usize;
        p += 10;
        let end = p.checked_add(length)?;
        if end > b.len() {
            return None;
        }
        if typ == 12 && class == 1 && ttl > 0 && n == owner {
            let mut o = p;
            let target = read_name(b, &mut o)?;
            if o != end {
                return None;
            }
            if &target == service {
                matched = true
            }
        }
        p = end;
    }
    if p != b.len() {
        return None;
    }
    Some(matched)
}
async fn ptr_peer(lan: TrustedLan, service: &DnsName, cancel: &Cancel) -> Result<Option<Ipv4Addr>> {
    let owner = dns_name("_apple-mobdev2._tcp.local").ok_or("Apple Bonjour identity invalid")?;
    let mut packet = query(0, &owner, 12);
    let n = packet.len();
    packet[n - 2..].copy_from_slice(&0x8001u16.to_be_bytes());
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )
    .map_err(|_| "Apple Bonjour socket unavailable")?;
    socket
        .bind(&SocketAddrV4::new(lan.local, 0).into())
        .map_err(|_| "Apple Bonjour bind failed")?;
    socket
        .set_multicast_if_v4(&lan.local)
        .map_err(|_| "Apple Bonjour interface unavailable")?;
    socket
        .set_multicast_ttl_v4(1)
        .map_err(|_| "Apple Bonjour scope unavailable")?;
    socket
        .set_nonblocking(true)
        .map_err(|_| "Apple Bonjour socket unavailable")?;
    let socket =
        UdpSocket::from_std(socket.into()).map_err(|_| "Apple Bonjour socket unavailable")?;
    cancel
        .run(STAGE_LIMIT, async {
            socket
                .send_to(&packet, MDNS)
                .await
                .map_err(|_| "Apple Bonjour send failed")?;
            let deadline = Instant::now() + Duration::from_secs(4);
            let mut peers = BTreeSet::new();
            let mut buf = [0u8; MAX_DNS + 1];
            for _ in 0..128 {
                let response = tokio::time::timeout_at(deadline, socket.recv_from(&mut buf)).await;
                let Ok(response) = response else {
                    return if peers.len() > 1 {
                        Err("Apple Bonjour source ambiguous")
                    } else {
                        Ok(peers.into_iter().next())
                    };
                };
                let (n, from) = response.map_err(|_| "Apple Bonjour receive failed")?;
                let SocketAddr::V4(from) = from else { continue };
                if from.port() == 5353
                    && lan.peer(*from.ip())
                    && exact_ptr(&buf[..n], service) == Some(true)
                {
                    peers.insert(*from.ip());
                    if peers.len() > 1 {
                        return Err("Apple Bonjour source ambiguous");
                    }
                }
            }
            Err("Apple Bonjour reply budget exceeded")
        })
        .await
}
async fn discover(enrollment: &Enrollment, cancel: &Cancel) -> Result<Ipv4Addr> {
    if let Some(peer) = ptr_peer(enrollment.lan, &enrollment.service, cancel).await? {
        return Ok(peer);
    }
    let mut records = mdns_records(enrollment.lan, &enrollment.service, 33, cancel).await?;
    let target = srv_target(&records, &enrollment.service)?;
    // Query A even if additional records exist, to reject conflicting answers.
    records.extend(mdns_records(enrollment.lan, &target, 1, cancel).await?);
    let peer = choose_peer(enrollment.lan, &target, &records)?;
    if records.iter().any(|(source, r)| {
        matches!(r,DnsRecord::Srv(owner,_,_) if owner==&enrollment.service) && *source != peer
    }) {
        return Err("Apple Bonjour source ambiguous");
    }
    Ok(peer)
}
async fn connect_socket(
    lan: TrustedLan,
    peer: Ipv4Addr,
    port: u16,
    cancel: &Cancel,
) -> Result<TcpStream> {
    if !lan.peer(peer) || port < 1024 {
        return Err("Apple LAN endpoint invalid");
    }
    cancel
        .run(Duration::from_secs(5), async {
            let s = TcpSocket::new_v4().map_err(|_| "Apple LAN socket unavailable")?;
            s.bind(SocketAddrV4::new(lan.local, 0).into())
                .map_err(|_| "Apple LAN bind failed")?;
            let s = s
                .connect(SocketAddrV4::new(peer, port).into())
                .await
                .map_err(|_| "Apple LAN connect failed")?;
            if s.local_addr().ok().map(|a| a.ip()) != Some(lan.local.into())
                || s.peer_addr().ok() != Some(SocketAddrV4::new(peer, port).into())
            {
                return Err("Apple LAN socket identity mismatch");
            }
            Ok(s)
        })
        .await
}
fn protected_port(d: &Dictionary) -> Result<u16> {
    if d.get("EnableServiceSSL").and_then(Value::as_boolean) != Some(true) {
        return Err("Encrypted Apple service required");
    }
    u32_field(d, "Port")
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p >= 1024 && *p != LOCKDOWN_PORT)
        .ok_or("Apple service port invalid")
}
async fn start_service(io: &mut Wire, service: &'static str, cancel: &Cancel) -> Result<u16> {
    if !matches!(service, "com.apple.mobile.heartbeat" | "com.apple.afc") {
        return Err("Apple service not allowed");
    }
    let d = cancel
        .run(
            STAGE_LIMIT,
            plist_exchange(
                io,
                req(&[("Request", "StartService"), ("Service", service)]),
            ),
        )
        .await?;
    protected_port(&d)
}
async fn heartbeat_once<S: AsyncRead + AsyncWrite + Unpin>(io: &mut S) -> Result<u64> {
    let n = io.read_u32().await.map_err(|_| "Apple heartbeat missing")? as usize;
    if n == 0 || n > MAX_HEARTBEAT {
        return Err("Apple heartbeat frame invalid");
    }
    let mut b = vec![0; n];
    io.read_exact(&mut b)
        .await
        .map_err(|_| "Apple heartbeat incomplete")?;
    let d: Dictionary = plist::from_bytes(&b).map_err(|_| "Apple heartbeat invalid")?;
    // Pinned idevice 0.1.68 heartbeat accepts Interval, responds with Polo.
    // If a Command exists it must be Marco; SleepyTime stops the session.
    if d.get("Command")
        .is_some_and(|v| v.as_string() != Some("Marco"))
    {
        return Err("Apple heartbeat stopped");
    }
    let interval = d
        .get("Interval")
        .and_then(Value::as_unsigned_integer)
        .filter(|n| (1..=60).contains(n))
        .ok_or("Apple heartbeat interval invalid")?;
    let mut reply = Vec::new();
    plist::to_writer_xml(
        &mut reply,
        &Value::Dictionary(dict(&[("Command", strval("Polo"))])),
    )
    .map_err(|_| "Apple heartbeat encode failed")?;
    io.write_u32(reply.len() as u32)
        .await
        .map_err(|_| "Apple heartbeat reply failed")?;
    io.write_all(&reply)
        .await
        .map_err(|_| "Apple heartbeat reply failed")?;
    io.flush()
        .await
        .map_err(|_| "Apple heartbeat reply failed")?;
    Ok(interval)
}
struct Heartbeat {
    task: JoinHandle<()>,
    alive: watch::Receiver<bool>,
}
impl Drop for Heartbeat {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Heartbeat {
    fn spawn(mut io: Wire, cancel: Cancel, first_interval: u64) -> Self {
        let (tx, alive) = watch::channel(true);
        let task = tokio::spawn(async move {
            let mut interval = first_interval.saturating_add(5).min(65);
            loop {
                match cancel
                    .run(Duration::from_secs(interval), heartbeat_once(&mut io))
                    .await
                {
                    Ok(n) => interval = n.saturating_add(5).min(65),
                    Err(_) => break,
                }
            }
            let _ = tx.send(false);
        });
        Self { task, alive }
    }
    fn healthy(&self) -> bool {
        !self.task.is_finished() && *self.alive.borrow()
    }
    async fn failed(&self) {
        let mut a = self.alive.clone();
        if !self.healthy() {
            return;
        }
        while a.changed().await.is_ok() {
            if !*a.borrow() {
                return;
            }
        }
    }
}
/// Bounded, sequential AFC framing. Never delegates authenticated LAN payload
/// to idevice packet logger/allocator. Only operations used by the shared
/// read-only media and fixed PhotoDB acquisition adapters are implemented.
struct ReadAfc<S> {
    io: S,
    seq: u64,
}
enum AfcReply {
    Data(Vec<u8>),
    Status(u64),
    Handle(u64),
}
impl<S: AsyncRead + AsyncWrite + Unpin + Send> ReadAfc<S> {
    fn new(io: S) -> Self {
        Self { io, seq: 0 }
    }
    async fn request(&mut self, op: u64, args: Vec<u8>, cap: usize) -> Result<AfcReply> {
        let seq = self.seq;
        self.seq = self
            .seq
            .checked_add(1)
            .ok_or("Apple AFC sequence exhausted")?;
        let n = 40u64 + args.len() as u64;
        let mut packet = Vec::with_capacity(n as usize);
        for v in [0x4141504c36414643u64, n, n, seq, op] {
            packet.extend(v.to_le_bytes())
        }
        packet.extend(args);
        timeout(Duration::from_secs(20), async {
            self.io
                .write_all(&packet)
                .await
                .map_err(|_| "Apple AFC write failed")?;
            self.io
                .flush()
                .await
                .map_err(|_| "Apple AFC flush failed")?;
            let mut h = [0u8; 40];
            self.io
                .read_exact(&mut h)
                .await
                .map_err(|_| "Apple AFC response missing")?;
            let word = |i: usize| u64::from_le_bytes(h[i..i + 8].try_into().unwrap());
            let total = word(8);
            let first = word(16);
            let code = word(32);
            if word(0) != 0x4141504c36414643
                || word(24) != seq
                || first < 40
                || first > total
                || total < 40
            {
                return Err("Invalid Apple AFC reply");
            }
            let len = total - 40;
            match code {
                1 | 14 if len == 8 && first == total => {
                    let mut b = [0; 8];
                    self.io
                        .read_exact(&mut b)
                        .await
                        .map_err(|_| "Incomplete Apple AFC reply")?;
                    let v = u64::from_le_bytes(b);
                    Ok(if code == 1 {
                        AfcReply::Status(v)
                    } else {
                        AfcReply::Handle(v)
                    })
                }
                2 if len <= cap as u64 => {
                    let mut b = vec![0; len as usize];
                    self.io
                        .read_exact(&mut b)
                        .await
                        .map_err(|_| "Incomplete Apple AFC data")?;
                    Ok(AfcReply::Data(b))
                }
                _ => Err("Unexpected or oversized Apple AFC reply"),
            }
        })
        .await
        .map_err(|_| "Apple AFC request timed out")?
    }
    fn path(path: &str) -> Result<Vec<u8>> {
        if !path.starts_with('/') || path.len() > 1024 || path.contains('\0') {
            return Err("Invalid Apple read path");
        }
        let mut b = path.as_bytes().to_vec();
        b.push(0);
        Ok(b)
    }
    fn fields(b: &[u8]) -> Result<Vec<&str>> {
        if b.is_empty() {
            return Ok(vec![]);
        }
        if b.last() != Some(&0) {
            return Err("Invalid Apple AFC string list");
        }
        Ok(std::str::from_utf8(&b[..b.len() - 1])
            .map_err(|_| "Invalid Apple AFC text")?
            .split('\0')
            .collect())
    }
    async fn stat_raw(&mut self, path: &str) -> Result<Option<crate::usb::Meta>> {
        match self.request(0x0a, Self::path(path)?, 8192).await? {
            AfcReply::Status(8) => Ok(None),
            AfcReply::Data(b) => {
                let f = Self::fields(&b)?;
                if f.len() % 2 != 0 || f.len() > 128 {
                    return Err("Invalid Apple AFC properties");
                }
                let mut m = crate::usb::Meta::new();
                for kv in f.chunks_exact(2) {
                    if kv[0].is_empty() || m.insert(kv[0].to_owned(), kv[1].to_owned()).is_some() {
                        return Err("Duplicate Apple AFC property");
                    }
                }
                Ok(Some(m))
            }
            _ => Err("Apple AFC stat unavailable"),
        }
    }
    async fn list_raw(&mut self, path: &str) -> Result<Vec<String>> {
        // Up to 100k short directory entries; bounded packet and individual text.
        match self.request(3, Self::path(path)?, 4 * 1024 * 1024).await? {
            AfcReply::Data(b) => {
                let f = Self::fields(&b)?;
                if f.len() > 100000 || f.iter().any(|x| x.len() > 1024) {
                    return Err("Apple directory exceeds safety limit");
                }
                Ok(f.into_iter().map(str::to_owned).collect())
            }
            _ => Err("Apple AFC listing unavailable"),
        }
    }
    async fn open_raw(&mut self, path: &str) -> Result<u64> {
        let mut args = 1u64.to_le_bytes().to_vec();
        args.extend(Self::path(path)?);
        match self.request(0x0d, args, 0).await? {
            AfcReply::Handle(h) => Ok(h),
            _ => Err("Apple AFC read-only open failed"),
        }
    }
    async fn read_raw(&mut self, h: u64, n: usize) -> Result<Vec<u8>> {
        if !(1..=1024 * 1024).contains(&n) {
            return Err("Apple AFC read limit");
        }
        match self
            .request(
                0x0f,
                [h.to_le_bytes(), (n as u64).to_le_bytes()].concat(),
                n,
            )
            .await?
        {
            AfcReply::Data(b) => Ok(b),
            AfcReply::Status(14) => Ok(vec![]),
            _ => Err("Apple AFC read failed"),
        }
    }
    async fn close_raw(&mut self, h: u64) -> Result<()> {
        match self.request(0x14, h.to_le_bytes().to_vec(), 0).await? {
            AfcReply::Status(0) => Ok(()),
            _ => Err("Apple AFC close failed"),
        }
    }
}
impl<S: AsyncRead + AsyncWrite + Unpin + Send> crate::usb::MediaSource for ReadAfc<S> {
    async fn stat(&mut self, path: &str) -> std::result::Result<crate::usb::Meta, String> {
        self.stat_raw(path)
            .await
            .map_err(str::to_owned)?
            .ok_or_else(|| "Apple source unavailable".to_owned())
    }
    async fn names(&mut self, path: &str) -> std::result::Result<Vec<String>, String> {
        self.list_raw(path).await.map_err(str::to_owned)
    }
    async fn copy_original(
        &mut self,
        path: &str,
        size: u64,
        stage: &mut tempfile::NamedTempFile,
    ) -> std::result::Result<String, String> {
        use std::io::Write;
        let handle = self.open_raw(path).await.map_err(str::to_owned)?;
        let mut remaining = size;
        let mut hash = Sha256::new();
        while remaining > 0 {
            let n = remaining.min(1024 * 1024) as usize;
            let b = self.read_raw(handle, n).await.map_err(str::to_owned)?;
            if b.is_empty() || b.len() > n {
                return Err("Incomplete Apple original".into());
            }
            stage
                .write_all(&b)
                .map_err(|_| "Apple staging write failed".to_owned())?;
            hash.update(&b);
            remaining -= b.len() as u64;
        }
        if !self
            .read_raw(handle, 1)
            .await
            .map_err(str::to_owned)?
            .is_empty()
        {
            return Err("Apple original grew".into());
        }
        self.close_raw(handle).await.map_err(str::to_owned)?;
        stage
            .as_file()
            .sync_all()
            .map_err(|_| "Apple staging sync failed".to_owned())?;
        Ok(hash.finalize().iter().map(|v| format!("{v:02x}")).collect())
    }
}
use crate::apple_photo_acquisition::{AcquisitionError, Moment, SnapshotSource};
impl<S: AsyncRead + AsyncWrite + Unpin + Send> SnapshotSource for ReadAfc<S> {
    async fn stat(
        &mut self,
        path: &'static str,
        deadline: Instant,
    ) -> std::result::Result<Option<Moment>, AcquisitionError> {
        let m = tokio::time::timeout_at(deadline, self.stat_raw(path))
            .await
            .map_err(|_| AcquisitionError::Timeout)?
            .map_err(|_| AcquisitionError::Unavailable)?;
        m.map(|m| {
            if m.get("st_ifmt").map(String::as_str) != Some("S_IFREG")
                || m.contains_key("st_link_target")
            {
                return Err(AcquisitionError::InvalidRemoteFile);
            }
            Ok(Moment {
                size: m
                    .get("st_size")
                    .and_then(|s| s.parse().ok())
                    .ok_or(AcquisitionError::InvalidRemoteFile)?,
                modified: m
                    .get("st_mtime")
                    .and_then(|s| s.parse().ok())
                    .ok_or(AcquisitionError::InvalidRemoteFile)?,
            })
        })
        .transpose()
    }
    async fn open(
        &mut self,
        path: &'static str,
        deadline: Instant,
    ) -> std::result::Result<u64, AcquisitionError> {
        tokio::time::timeout_at(deadline, self.open_raw(path))
            .await
            .map_err(|_| AcquisitionError::Timeout)?
            .map_err(|_| AcquisitionError::Unavailable)
    }
    async fn read(
        &mut self,
        h: u64,
        n: usize,
        deadline: Instant,
    ) -> std::result::Result<Vec<u8>, AcquisitionError> {
        tokio::time::timeout_at(deadline, self.read_raw(h, n))
            .await
            .map_err(|_| AcquisitionError::Timeout)?
            .map_err(|_| AcquisitionError::Unavailable)
    }
    async fn close(
        &mut self,
        h: u64,
        deadline: Instant,
    ) -> std::result::Result<(), AcquisitionError> {
        tokio::time::timeout_at(deadline, self.close_raw(h))
            .await
            .map_err(|_| AcquisitionError::Timeout)?
            .map_err(|_| AcquisitionError::Unavailable)
    }
}
/// Advisory only: same size/mtime does not prove byte identity or atomicity.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct CatalogRevision {
    pub(crate) db: (u64, i64),
    pub(crate) wal: Option<(u64, i64)>,
}

/// One encrypted AFC connection, one heartbeat, retained Lockdown and exact
/// device lease. No generic raw stream or write API exposed. First capability
/// stat only; future importer must supply its existing validated read grants
/// and sequence-aware bounded AFC implementation before any media operation.
pub(crate) struct LanConnection {
    _lease: DeviceLease,
    lockdown: Wire,
    sid: String,
    heartbeat: Heartbeat,
    afc: Option<ReadAfc<Wire>>,
    lan: TrustedLan,
    peer: Ipv4Addr,
    heartbeat_port: u16,
    cfg: Arc<ClientConfig>,
    cancel: Cancel,
}
impl LanConnection {
    pub(crate) async fn verify_dcim_once(&mut self) -> Result<()> {
        let mut afc = self.afc.take().ok_or("Apple AFC capability already used")?;
        if !self.heartbeat.healthy() || afc.seq != 0 {
            return Err("Apple AFC capability requires a fresh healthy stream");
        }
        // Existing stat_dcim is sequence 0 and read-only. Consume the AFC
        // stream; never reuse after cancellation, timeout or protocol error.
        tokio::select! {biased;_=self.heartbeat.failed()=>Err("Apple heartbeat stopped"),r=self.cancel.run(STAGE_LIMIT,stat_dcim(&mut afc.io))=>r}
    }
    /// All operations take the main stream out before awaiting. Even if the
    /// outer task is aborted, the potentially interrupted stream is dropped.
    pub(crate) async fn gallery_page(
        &mut self,
        cursor: Option<crate::usb::UsbCursor>,
        index: Option<&ifoto_core::apple_metadata::PhotoIndex>,
        raw: bool,
    ) -> std::result::Result<crate::usb::UsbGallery, String> {
        let mut afc = self.afc.take().ok_or("Apple AFC unavailable")?;
        let r = tokio::select! {biased;_=self.heartbeat.failed()=>Err("Apple heartbeat stopped".into()),_=self.cancel.clone().wait()=>Err("Apple operation cancelled".into()),r=timeout(Duration::from_secs(50),crate::usb::gallery_connected(&mut afc,cursor,index,raw))=>r.map_err(|_|"Apple gallery timed out".to_owned()).and_then(|x|x)};
        if r.is_ok() && self.heartbeat.healthy() && !self.cancel.cancelled() {
            self.afc = Some(afc);
            r
        } else {
            r.and(Err("Apple connection interrupted".into()))
        }
    }
    pub(crate) async fn download_file(
        &mut self,
        expected: &crate::usb::UsbFile,
        store: &ifoto_core::store::Store,
    ) -> std::result::Result<(tempfile::NamedTempFile, String), String> {
        let mut afc = self.afc.take().ok_or("Apple AFC unavailable")?;
        // Per-packet timeout plus bounded whole-file deadline. Caller owns exact
        // device/current archive selected-file grant, and Store checks SHA again.
        let r = tokio::select! {biased;_=self.heartbeat.failed()=>Err("Apple heartbeat stopped".into()),_=self.cancel.clone().wait()=>Err("Apple operation cancelled".into()),r=timeout(Duration::from_secs(4*3600),crate::usb::download_connected(&mut afc,expected,store))=>r.map_err(|_|"Apple download timed out".to_owned()).and_then(|x|x)};
        if r.is_ok() && self.heartbeat.healthy() && !self.cancel.cancelled() {
            self.afc = Some(afc);
            r
        } else {
            r.and(Err("Apple connection interrupted".into()))
        }
    }
    pub(crate) async fn stat_catalog_revision(
        &mut self,
    ) -> std::result::Result<CatalogRevision, String> {
        let mut afc = self.afc.take().ok_or("Apple AFC unavailable")?;
        let op = async {
            let deadline = Instant::now() + Duration::from_secs(15);
            let db = SnapshotSource::stat(&mut afc, "/PhotoData/Photos.sqlite", deadline)
                .await
                .map_err(|_| "Apple catalog unavailable")?
                .ok_or("Apple catalog unavailable")?;
            let wal = SnapshotSource::stat(&mut afc, "/PhotoData/Photos.sqlite-wal", deadline)
                .await
                .map_err(|_| "Apple catalog WAL unavailable")?;
            Ok(CatalogRevision {
                db: (db.size, db.modified),
                wal: wal.map(|m| (m.size, m.modified)),
            })
        };
        let r = tokio::select! {biased;_=self.heartbeat.failed()=>Err("Apple heartbeat stopped"),_=self.cancel.clone().wait()=>Err("Apple operation cancelled"),r=op=>r};
        if r.is_ok() && self.heartbeat.healthy() && !self.cancel.cancelled() {
            self.afc = Some(afc);
            r.map_err(str::to_owned)
        } else {
            Err(r.err().unwrap_or("Apple connection interrupted").to_owned())
        }
    }
    pub(crate) async fn read_photo_index(
        &mut self,
    ) -> std::result::Result<ifoto_core::apple_metadata::PhotoIndex, String> {
        // Independent fresh AFC, same pinned endpoint/heartbeat. Drop main
        // stream on failure, including cancellation during service creation.
        let main = self.afc.take().ok_or("Apple AFC unavailable")?;
        let op = async {
            let port = start_service(&mut self.lockdown, "com.apple.afc", &self.cancel).await?;
            if port == self.heartbeat_port {
                return Err("Apple service ports ambiguous");
            }
            let io = pinned_tls(
                connect_socket(self.lan, self.peer, port, &self.cancel).await?,
                self.cfg.clone(),
                &self.cancel,
            )
            .await?;
            crate::apple_photo_acquisition::read_index_from_source(ReadAfc::new(io))
                .await
                .map_err(|_| "Apple metadata snapshot unavailable")
        };
        let r = tokio::select! {biased;_=self.heartbeat.failed()=>Err("Apple heartbeat stopped"),_=self.cancel.clone().wait()=>Err("Apple operation cancelled"),r=timeout(Duration::from_secs(120),op)=>r.map_err(|_|"Apple metadata timed out").and_then(|x|x)};
        if r.is_ok() && self.heartbeat.healthy() && !self.cancel.cancelled() {
            self.afc = Some(main);
            r.map_err(str::to_owned)
        } else {
            Err(r.err().unwrap_or("Apple connection interrupted").to_owned())
        }
    }
    pub(crate) async fn close(mut self) {
        self.afc.take();
        stop_session(&mut self.lockdown, &self.sid).await;
    }
}
/// Physical detach is a requirement of the UI's one-shot proof, not merely
/// a checkbox. A failed daemon query is NOT evidence that USB is absent.
pub(crate) async fn confirm_detached(enrollment: &Enrollment, cancel: &Cancel) -> Result<()> {
    let rows = cancel.run(STAGE_LIMIT, roster(&enrollment.daemon)).await?;
    if rows.iter().any(|r| r.udid == enrollment.udid && !r.network) {
        return Err("Disconnect the selected iPhone cable manually first");
    }
    Ok(())
}
pub(crate) async fn connect(enrollment: &Enrollment, cancel: &Cancel) -> Result<LanConnection> {
    let lease = DeviceLease::take(&enrollment.udid)?;
    cancel
        .run(START_LIMIT, async {
            // Recheck the same signed daemon and exact existing pair record each
            // operation; a changed certificate never silently re-enrolls.
            let creds = read_pair_record(&enrollment.daemon, &enrollment.udid).await?;
            if pin(&creds) != enrollment.pin {
                return Err("Apple pair identity changed");
            }
            let peer = discover(enrollment, cancel).await?;
            let io = connect_socket(enrollment.lan, peer, LOCKDOWN_PORT, cancel).await?;
            let (mut lockdown, sid, cfg) = start_lockdown(io, &creds, cancel).await?;
            drop(creds);
            identity(&mut lockdown, &enrollment.udid, cancel).await?;
            let heartbeat_port =
                start_service(&mut lockdown, "com.apple.mobile.heartbeat", cancel).await?;
            let mut heartbeat_io = pinned_tls(
                connect_socket(enrollment.lan, peer, heartbeat_port, cancel).await?,
                cfg.clone(),
                cancel,
            )
            .await?;
            let first_interval = cancel
                .run(Duration::from_secs(20), heartbeat_once(&mut heartbeat_io))
                .await?;
            let heartbeat = Heartbeat::spawn(heartbeat_io, cancel.clone(), first_interval);
            let afc_port = start_service(&mut lockdown, "com.apple.afc", cancel).await?;
            if afc_port == heartbeat_port {
                return Err("Apple service ports ambiguous");
            }
            let afc = pinned_tls(
                connect_socket(enrollment.lan, peer, afc_port, cancel).await?,
                cfg.clone(),
                cancel,
            )
            .await?;
            if !heartbeat.healthy() {
                return Err("Apple heartbeat stopped");
            }
            Ok(LanConnection {
                _lease: lease,
                lockdown,
                sid,
                heartbeat,
                afc: Some(ReadAfc::new(afc)),
                lan: enrollment.lan,
                peer,
                heartbeat_port,
                cfg,
                cancel: cancel.clone(),
            })
        })
        .await
}

#[cfg(test)]
mod ptr_tests {
    use super::*;
    #[test]
    fn exact_compressed_ptr_only() {
        let owner = dns_name("_apple-mobdev2._tcp.local").unwrap();
        let name = dns_name("paired._apple-mobdev2._tcp.local").unwrap();
        let mut packet = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        for l in &owner.0 {
            packet.push(l.len() as u8);
            packet.extend_from_slice(l)
        }
        packet.push(0);
        let target = b"\x06paired\xc0\x0c";
        packet.extend_from_slice(&12u16.to_be_bytes());
        packet.extend_from_slice(&1u16.to_be_bytes());
        packet.extend_from_slice(&120u32.to_be_bytes());
        packet.extend_from_slice(&(target.len() as u16).to_be_bytes());
        packet.extend_from_slice(target);
        assert_eq!(exact_ptr(&packet, &name), Some(true));
        assert_eq!(
            exact_ptr(
                &packet,
                &dns_name("other._apple-mobdev2._tcp.local").unwrap()
            ),
            Some(false)
        );
        packet.pop();
        assert_eq!(exact_ptr(&packet, &name), None);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    async fn fixture_reply(
        io: &mut tokio::io::DuplexStream,
        seq: u64,
        op: u64,
        code: u64,
        body: &[u8],
    ) {
        let mut h = [0u8; 40];
        io.read_exact(&mut h).await.unwrap();
        let word = |i: usize| u64::from_le_bytes(h[i..i + 8].try_into().unwrap());
        assert_eq!((word(0), word(24), word(32)), (0x4141504c36414643, seq, op));
        let mut arg = vec![0; word(8) as usize - 40];
        io.read_exact(&mut arg).await.unwrap();
        if op == 0x0d {
            assert_eq!(&arg[..8], &1u64.to_le_bytes());
            assert_eq!(&arg[8..], b"/DCIM/100APPLE/IMG.JPG\0")
        }
        let total = 40 + body.len() as u64;
        let first = if code == 1 || code == 14 { total } else { 40 };
        for v in [0x4141504c36414643u64, total, first, seq, code] {
            io.write_all(&v.to_le_bytes()).await.unwrap()
        }
        io.write_all(body).await.unwrap();
    }
    #[tokio::test]
    async fn bounded_afc_copy_uses_readonly_open_and_exact_hash() {
        use crate::usb::MediaSource;
        let (host, mut phone) = tokio::io::duplex(4096);
        let script = tokio::spawn(async move {
            fixture_reply(&mut phone, 0, 0x0d, 14, &42u64.to_le_bytes()).await;
            fixture_reply(&mut phone, 1, 0x0f, 2, b"abc").await;
            fixture_reply(&mut phone, 2, 0x0f, 1, &14u64.to_le_bytes()).await;
            fixture_reply(&mut phone, 3, 0x14, 1, &0u64.to_le_bytes()).await;
        });
        let mut afc = ReadAfc::new(host);
        let mut stage = tempfile::NamedTempFile::new().unwrap();
        let hash = afc
            .copy_original("/DCIM/100APPLE/IMG.JPG", 3, &mut stage)
            .await
            .unwrap();
        assert_eq!(
            hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(std::fs::read(stage.path()).unwrap(), b"abc");
        assert_eq!(afc.seq, 4);
        script.await.unwrap();
    }
    #[tokio::test]
    async fn bounded_afc_rejects_oversize_and_duplicate_properties() {
        let (host, mut phone) = tokio::io::duplex(4096);
        let script = tokio::spawn(async move {
            let mut h = [0u8; 40];
            phone.read_exact(&mut h).await.unwrap();
            let n = u64::from_le_bytes(h[8..16].try_into().unwrap());
            let mut arg = vec![0; n as usize - 40];
            phone.read_exact(&mut arg).await.unwrap();
            for v in [0x4141504c36414643u64, u64::MAX, 40, 0, 2] {
                phone.write_all(&v.to_le_bytes()).await.unwrap()
            }
        });
        assert!(ReadAfc::new(host).stat_raw("/DCIM").await.is_err());
        script.await.unwrap();
        let (host, mut phone) = tokio::io::duplex(4096);
        let script = tokio::spawn(async move {
            fixture_reply(
                &mut phone,
                0,
                0x0a,
                2,
                b"st_ifmt\0S_IFDIR\0st_ifmt\0S_IFREG\0",
            )
            .await;
        });
        assert!(ReadAfc::new(host).stat_raw("/DCIM").await.is_err());
        script.await.unwrap();
    }
    fn network() -> TrustedLan {
        TrustedLan::from_verified_adapter(Ipv4Addr::new(192, 168, 5, 11), 24, true).unwrap()
    }
    fn name(s: &str) -> DnsName {
        dns_name(s).unwrap()
    }
    #[test]
    fn private_physical_lan_and_exact_service() {
        let lan = network();
        for ip in [
            "192.168.5.0",
            "192.168.5.255",
            "192.168.5.11",
            "192.168.6.2",
            "8.8.8.8",
        ] {
            assert!(!lan.peer(ip.parse().unwrap()))
        }
        assert!(lan.peer("192.168.5.8".parse().unwrap()));
        assert!(TrustedLan::from_verified_adapter(lan.local, 24, false).is_err());
        assert!(service_name("Example._apple-mobdev2._tcp.local.").is_some());
        assert!(service_name("bad._ssh._tcp.local").is_none());
        assert!(service_name("a.b._apple-mobdev2._tcp.local").is_none());
    }
    #[test]
    fn duplicate_and_wrong_dns_endpoints_rejected() {
        let lan = network();
        let s = name("x._apple-mobdev2._tcp.local");
        let t = name("host.local");
        let a: Ipv4Addr = "192.168.5.8".parse().unwrap();
        let b: Ipv4Addr = "192.168.5.9".parse().unwrap();
        let rows = vec![
            (a, DnsRecord::Srv(s.clone(), t.clone(), 62078)),
            (a, DnsRecord::A(t.clone(), a)),
        ];
        assert!(srv_target(&rows, &s).is_ok());
        assert_eq!(choose_peer(lan, &t, &rows).unwrap(), a);
        let mut extra = rows.clone();
        extra.push((b, DnsRecord::A(t.clone(), b)));
        assert!(choose_peer(lan, &t, &extra).is_err());
        let mut wrong = rows.clone();
        wrong.push((a, DnsRecord::Srv(s.clone(), name("other.local"), 62078)));
        assert!(srv_target(&wrong, &s).is_err());
        assert!(choose_peer(lan, &t, &[(b, DnsRecord::A(t.clone(), a))]).is_err());
    }
    #[test]
    fn bounded_dns_parser_accepts_real_wire_shape_and_rejects_compression_errors() {
        let n = name("host.local");
        let mut p = query(7, &n, 1);
        p[2] = 0x84;
        p[7] = 1;
        p.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 120, 0, 4, 192, 168, 5, 8]);
        assert_eq!(response(&p, 7, &n, 1).unwrap().len(), 1);
        assert!(response(&p, 8, &n, 1).is_none());
        let idx = query(7, &n, 1).len();
        p[idx + 1] = idx as u8;
        assert!(response(&p, 7, &n, 1).is_none());
        assert!(response(&p[..p.len() - 1], 7, &n, 1).is_none());
        assert!(response(&vec![0; MAX_DNS + 1], 7, &n, 1).is_none());
    }
    #[test]
    fn exact_tls_service_ports_and_exclusive_lease() {
        assert!(
            protected_port(&dict(&[
                ("Port", numval(2000)),
                ("EnableServiceSSL", Value::Boolean(true))
            ]))
            .is_ok()
        );
        for port in [0, 22, 62078, 70000] {
            assert!(
                protected_port(&dict(&[
                    ("Port", numval(port)),
                    ("EnableServiceSSL", Value::Boolean(true))
                ]))
                .is_err()
            )
        }
        assert!(protected_port(&dict(&[("Port", numval(2000))])).is_err());
        assert!(
            protected_port(&dict(&[
                ("Port", numval(2000)),
                ("EnableServiceSSL", Value::Boolean(false))
            ]))
            .is_err()
        );
        let l = DeviceLease::take("SYNTHETIC-DEVICE").unwrap();
        assert!(DeviceLease::take("SYNTHETIC-DEVICE").is_err());
        let other = DeviceLease::take("OTHER-DEVICE").unwrap();
        drop(l);
        assert!(DeviceLease::take("SYNTHETIC-DEVICE").is_ok());
        drop(other);
    }
    #[tokio::test]
    async fn bounded_heartbeat_polo_and_sleep() {
        let (mut client, mut server) = tokio::io::duplex(4096);
        let child = tokio::spawn(async move {
            let mut b = Vec::new();
            plist::to_writer_xml(
                &mut b,
                &Value::Dictionary(dict(&[
                    ("Command", strval("Marco")),
                    ("Interval", numval(10)),
                ])),
            )
            .unwrap();
            server.write_u32(b.len() as u32).await.unwrap();
            server.write_all(&b).await.unwrap();
            let n = server.read_u32().await.unwrap();
            b.resize(n as usize, 0);
            server.read_exact(&mut b).await.unwrap();
            let d: Dictionary = plist::from_bytes(&b).unwrap();
            assert_eq!(text(&d, "Command").unwrap(), "Polo");
            server.write_u32((MAX_HEARTBEAT + 1) as u32).await.unwrap();
        });
        assert_eq!(heartbeat_once(&mut client).await.unwrap(), 10);
        assert!(heartbeat_once(&mut client).await.is_err());
        child.await.unwrap();
    }
    #[tokio::test]
    async fn actual_pinned_tls_authenticates_exact_udid_before_services() {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer};
        let a = CertificateDer::from(include_bytes!("fixtures/device-a.der").to_vec());
        let b = CertificateDer::from(include_bytes!("fixtures/device-b.der").to_vec());
        for (expected_pin, reported, success) in [
            (a.clone(), "ABC-123", true),
            (a.clone(), "DEF-456", false),
            (b, "ABC-123", false),
        ] {
            let key = PrivateKeyDer::try_from(include_bytes!("fixtures/device-a-key.der").to_vec())
                .unwrap();
            let creds = Credentials {
                device: expected_pin,
                host: a.clone(),
                key: key.clone_key(),
                host_id: "ABC".into(),
                buid: "DEF".into(),
            };
            let cfg = tls_config(&creds).unwrap();
            let server = rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![a.clone()], key)
            .unwrap();
            let (client, server_io) = tokio::io::duplex(65536);
            let (_tx, cancel) = Cancel::channel();
            let child = tokio::spawn(async move {
                if let Ok(mut s) = tokio_rustls::TlsAcceptor::from(Arc::new(server))
                    .accept(server_io)
                    .await
                {
                    let n = s.read_u32().await.unwrap() as usize;
                    let mut data = vec![0; n];
                    s.read_exact(&mut data).await.unwrap();
                    let req: Dictionary = plist::from_bytes(&data).unwrap();
                    assert_eq!(text(&req, "Request").unwrap(), "GetValue");
                    assert_eq!(text(&req, "Key").unwrap(), "UniqueDeviceID");
                    data.clear();
                    plist::to_writer_xml(
                        &mut data,
                        &Value::Dictionary(dict(&[("Value", strval(reported))])),
                    )
                    .unwrap();
                    s.write_u32(data.len() as u32).await.unwrap();
                    s.write_all(&data).await.unwrap();
                    s.flush().await.unwrap();
                }
            });
            let result = match pinned_tls(client, cfg, &cancel).await {
                Ok(mut tls) => identity(&mut tls, "ABC-123", &cancel).await,
                Err(e) => Err(e),
            };
            assert_eq!(result.is_ok(), success);
            child.await.unwrap();
        }
    }
    #[tokio::test]
    async fn heartbeat_sleep_does_not_reply_polo() {
        let (mut c, mut s) = tokio::io::duplex(4096);
        let mut b = Vec::new();
        plist::to_writer_xml(
            &mut b,
            &Value::Dictionary(dict(&[
                ("Command", strval("SleepyTime")),
                ("Interval", numval(10)),
            ])),
        )
        .unwrap();
        s.write_u32(b.len() as u32).await.unwrap();
        s.write_all(&b).await.unwrap();
        assert!(heartbeat_once(&mut c).await.is_err());
        assert!(
            timeout(Duration::from_millis(10), s.read_u32())
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn cancellation_and_deadline_drop_inflight_future() {
        let (tx, c) = Cancel::channel();
        let child = tokio::spawn(async move {
            c.run(
                Duration::from_secs(10),
                std::future::pending::<Result<()>>(),
            )
            .await
        });
        tx.send(true).unwrap();
        assert_eq!(child.await.unwrap(), Err("Apple LAN cancelled"));
        let (_tx, c) = Cancel::channel();
        assert_eq!(
            c.run(
                Duration::from_millis(1),
                std::future::pending::<Result<()>>()
            )
            .await,
            Err("Apple LAN timed out")
        );
    }
}
