//! Candidate only; no caller/IPC is registered. Apple's daemon loopback only.
//! Bounded wire subset, deliberately avoids idevice 0.1.68 unchecked TLS and raw plist debug logs.
#[path = "wifi_apple_lan.rs"]
pub(crate) mod lan;

use crate::wifi_apple_daemon_guard::{self, DaemonIdentity};
use plist::{Dictionary, Value};
use rustls::{
    ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme,
    client::{
        Resumption,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fmt,
    io::Cursor,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{TlsConnector, client::TlsStream};

const MUX: &str = "127.0.0.1:27015";
const TAG: u32 = 23;
const MUX_MAX: usize = 1024 * 1024;
const FRAME_MAX: usize = 64 * 1024;
const DEVICE_MAX: usize = 128;
const STAGE: Duration = Duration::from_secs(10);
const PROBE_DEADLINE: Duration = Duration::from_secs(45);
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub(crate) struct Discovery {
    pub usb_count: usize,
    pub network_count: usize,
    pub both_count: usize,
    pub ambiguous_count: usize,
}
#[derive(Clone)]
struct Row {
    udid: String,
    id: u32,
    network: bool,
    network_ipv4: Option<std::net::Ipv4Addr>,
}
// ListDevices -> NetworkAddress is a binary sockaddr. Only a locator,
// never an identity, port override, service name or arbitrary string.
fn mux_ipv4(value: Option<&Value>) -> Option<std::net::Ipv4Addr> {
    let Value::Data(bytes) = value? else { return None };
    if bytes.len()!=16 || !matches!(bytes[..2], [16,2] | [2,0]) || bytes[8..]!=[0;8] {
        return None;
    }
    Some(std::net::Ipv4Addr::new(bytes[4],bytes[5],bytes[6],bytes[7]))
}
fn valid_udid(v: &str) -> bool {
    !v.is_empty() && v.len() <= 100 && v.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}
fn u32_field(d: &Dictionary, key: &str) -> Option<u32> {
    u32::try_from(d.get(key)?.as_unsigned_integer()?).ok()
}
fn text<'a>(d: &'a Dictionary, key: &str) -> Result<&'a str> {
    d.get(key)
        .and_then(Value::as_string)
        .ok_or("Unexpected response")
}
fn dict(fields: &[(&str, Value)]) -> Dictionary {
    fields
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}
fn strval(s: &str) -> Value {
    Value::String(s.into())
}
fn numval(n: u32) -> Value {
    Value::Integer(n.into())
}
fn xml(d: Dictionary) -> Result<Vec<u8>> {
    let mut b = Vec::new();
    Value::Dictionary(d)
        .to_writer_xml(&mut b)
        .map_err(|_| "Protocol serialization failed")?;
    Ok(b)
}
fn parse(b: &[u8]) -> Result<Dictionary> {
    plist::from_reader(Cursor::new(b)).map_err(|_| "Protocol response invalid")
}
fn no_error(d: &Dictionary) -> Result<()> {
    if d.contains_key("Error") {
        Err("Device rejected capability request")
    } else {
        Ok(())
    }
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes(b.try_into().expect("fixed slice"))
}
fn le64(b: &[u8]) -> u64 {
    u64::from_le_bytes(b.try_into().expect("fixed slice"))
}
async fn mux_exchange<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    req: Dictionary,
) -> Result<Dictionary> {
    let b = xml(req)?;
    if b.len() > FRAME_MAX {
        return Err("Request too large");
    }
    let mut h = [0u8; 16];
    h[..4].copy_from_slice(&((b.len() + 16) as u32).to_le_bytes());
    h[4..8].copy_from_slice(&1u32.to_le_bytes());
    h[8..12].copy_from_slice(&8u32.to_le_bytes());
    h[12..].copy_from_slice(&TAG.to_le_bytes());
    io.write_all(&h)
        .await
        .map_err(|_| "Apple service unavailable")?;
    io.write_all(&b)
        .await
        .map_err(|_| "Apple service unavailable")?;
    io.flush().await.map_err(|_| "Apple service unavailable")?;
    io.read_exact(&mut h)
        .await
        .map_err(|_| "Apple service response missing")?;
    let len = le32(&h[..4]) as usize;
    if !(17..=MUX_MAX).contains(&len)
        || le32(&h[4..8]) != 1
        || le32(&h[8..12]) != 8
        || le32(&h[12..]) != TAG
    {
        return Err("Apple service response invalid");
    }
    let mut payload = vec![0; len - 16];
    io.read_exact(&mut payload)
        .await
        .map_err(|_| "Apple service response incomplete")?;
    parse(&payload)
}
async fn daemon_identity() -> Result<DaemonIdentity> {
    timeout(
        STAGE,
        tokio::task::spawn_blocking(wifi_apple_daemon_guard::current),
    )
    .await
    .map_err(|_| "Apple daemon identity timed out")?
    .map_err(|_| "Apple daemon identity unavailable")?
}
async fn daemon_recheck(expected: &DaemonIdentity, client_port: Option<u16>) -> Result<()> {
    let expected = expected.clone();
    timeout(
        STAGE,
        tokio::task::spawn_blocking(move || {
            wifi_apple_daemon_guard::recheck(&expected, client_port)
        }),
    )
    .await
    .map_err(|_| "Apple daemon identity timed out")?
    .map_err(|_| "Apple daemon identity unavailable")?
}
async fn mux_request(
    expected: &DaemonIdentity,
    req: Dictionary,
) -> Result<(TcpStream, Dictionary)> {
    daemon_recheck(expected, None).await?;
    timeout(STAGE, async {
        let mut io = TcpStream::connect(MUX)
            .await
            .map_err(|_| "Apple Devices service unavailable")?;
        let addr = io
            .local_addr()
            .map_err(|_| "Apple daemon connection unavailable")?;
        if addr.ip() != std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST) {
            return Err("Apple daemon connection is not loopback");
        }
        daemon_recheck(expected, Some(addr.port())).await?;
        let response = mux_exchange(&mut io, req).await?;
        Ok((io, response))
    })
    .await
    .map_err(|_| "Apple Devices service timed out")?
}
fn rows(d: &Dictionary) -> Result<Vec<Row>> {
    let entries = d
        .get("DeviceList")
        .and_then(Value::as_array)
        .ok_or("Apple Devices roster unavailable")?;
    if entries.len() > DEVICE_MAX {
        return Err("Apple Devices roster limit");
    }
    let mut out = Vec::new();
    for e in entries {
        let Some(e) = e.as_dictionary() else { continue };
        let Some(p) = e.get("Properties").and_then(Value::as_dictionary) else {
            continue;
        };
        let Ok(udid) = text(p, "SerialNumber") else {
            continue;
        };
        if !valid_udid(udid) {
            continue;
        }
        let Some(id) = u32_field(e, "DeviceID").filter(|i| *i > 0) else {
            continue;
        };
        let network = match text(p, "ConnectionType") {
            Ok("Network") => true,
            Ok("USB") => false,
            _ => continue,
        };
        out.push(Row {
            udid: udid.to_owned(),
            id,
            network,
            network_ipv4: if network { mux_ipv4(p.get("NetworkAddress")) } else { None },
        });
    }
    Ok(out)
}
fn summarize(rows: &[Row]) -> Discovery {
    let mut usb = HashSet::new();
    let mut net = HashSet::new();
    let mut ambiguous = HashSet::new();
    let mut ids = HashMap::<u32, &str>::new();
    for r in rows {
        let set = if r.network { &mut net } else { &mut usb };
        if !set.insert(r.udid.as_str()) {
            ambiguous.insert(r.udid.as_str());
        }
        if let Some(old) = ids.insert(r.id, r.udid.as_str()) {
            ambiguous.insert(old);
            ambiguous.insert(r.udid.as_str());
        }
    }
    Discovery {
        usb_count: usb.len(),
        network_count: net.len(),
        both_count: usb.intersection(&net).count(),
        ambiguous_count: ambiguous.len(),
    }
}
async fn roster(expected: &DaemonIdentity) -> Result<Vec<Row>> {
    let (_, d) = mux_request(
        expected,
        dict(&[
            ("MessageType", strval("ListDevices")),
            ("ClientVersionString", strval("ipixly-wifi-probe")),
            ("kLibUSBMuxVersion", numval(3)),
        ]),
    )
    .await?;
    rows(&d)
}
/// Discovery-only. Counts only. No pair record request or remote connection.
pub(crate) async fn discover() -> Result<Discovery> {
    let expected = daemon_identity().await?;
    Ok(summarize(&roster(&expected).await?))
}
fn network_row<'a>(rows: &'a [Row], udid: &str) -> Result<&'a Row> {
    if !valid_udid(udid) {
        return Err("Invalid approved iPhone");
    }
    let mut matching = rows.iter().filter(|r| r.udid == udid && r.network);
    let hit = matching
        .next()
        .ok_or("Approved iPhone not visible over Wi-Fi")?;
    if matching.next().is_some() || rows.iter().filter(|r| r.id == hit.id).count() != 1 {
        return Err("Ambiguous Apple Devices network connection");
    }
    Ok(hit)
}
/// Private capability created by the native UI ONLY after explicit USB/trusted device selection.
/// No Deserialize; never construct from arbitrary user IP, frontend UDID, or generic RPC.
pub(crate) struct ApprovedDevice {
    udid: String,
}
/// USB-only enrollment, after native user consent. No choice based on name or
/// IP, and no selection when several physical USB Apple devices are present.
pub(crate) async fn unique_approved_usb()->Result<ApprovedDevice>{
    let daemon=daemon_identity().await?;let current=roster(&daemon).await?;
    let mut rows=current.iter().filter(|r|!r.network);
    let one=rows.next().ok_or("Connect iPhone using USB")?;
    if rows.next().is_some(){return Err("Select one USB iPhone")}
    ApprovedDevice::from_existing_trusted_usb_selection(&one.udid,true)
}
impl ApprovedDevice {
    pub(crate) fn udid(&self)->&str{&self.udid}
    pub(crate) fn from_existing_trusted_usb_selection(
        udid: &str,
        trusted_lan_confirmed: bool,
    ) -> Result<Self> {
        if !trusted_lan_confirmed {
            return Err("User must explicitly approve trusted LAN");
        }
        if !valid_udid(udid) {
            return Err("Invalid approved iPhone");
        }
        Ok(Self { udid: udid.into() })
    }
}
struct Credentials {
    device: CertificateDer<'static>,
    host: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
    host_id: String,
    buid: String,
}
fn certificate(b: &[u8]) -> Result<CertificateDer<'static>> {
    if b.starts_with(b"-----BEGIN") {
        CertificateDer::from_pem_slice(b).map_err(|_| "Invalid paired certificate")
    } else if b.first() == Some(&0x30) {
        Ok(CertificateDer::from(b.to_vec()))
    } else {
        Err("Invalid paired certificate")
    }
}
fn credentials(bytes: &[u8]) -> Result<Credentials> {
    if bytes.is_empty() || bytes.len() > MUX_MAX {
        return Err("Pair record limit");
    }
    let d = parse(bytes)?;
    let data = |k| {
        d.get(k)
            .and_then(Value::as_data)
            .filter(|v| !v.is_empty() && v.len() <= FRAME_MAX)
            .ok_or("Pair record incomplete")
    };
    let device = certificate(data("DeviceCertificate")?)?;
    let host = certificate(data("HostCertificate")?)?;
    let kb = data("HostPrivateKey")?;
    let key = if kb.starts_with(b"-----BEGIN") {
        PrivateKeyDer::from_pem_slice(kb).map_err(|_| "Invalid host key")?
    } else {
        PrivateKeyDer::try_from(kb.to_vec()).map_err(|_| "Invalid host key")?
    };
    let checked_text = |k| {
        text(&d, k).and_then(|s| {
            if !s.is_empty()
                && s.len() <= 128
                && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
            {
                Ok(s.to_owned())
            } else {
                Err("Invalid pair record identifier")
            }
        })
    };
    Ok(Credentials {
        device,
        host,
        key,
        host_id: checked_text("HostID")?,
        buid: checked_text("SystemBUID")?,
    })
}
fn exact_usb_row(rows: &[Row], udid: &str) -> Result<()> {
    if !valid_udid(udid) {
        return Err("Invalid approved iPhone");
    }
    let mut hits = rows.iter().filter(|r| r.udid == udid && !r.network);
    let h = hits
        .next()
        .ok_or("Selected iPhone is not connected by cable")?;
    if hits.next().is_some() || rows.iter().filter(|r| r.id == h.id).count() != 1 {
        return Err("Ambiguous selected USB iPhone");
    }
    Ok(())
}
fn network_without_usb<'a>(rows: &'a [Row], udid: &str) -> Result<&'a Row> {
    if rows.iter().any(|r| r.udid == udid && !r.network) {
        return Err("Disconnect the selected iPhone cable manually first");
    }
    network_row(rows, udid)
}
/// Guarded daemon roster only; does not open a service or read credentials.
pub(crate) async fn confirm_selected_usb(approved: &ApprovedDevice) -> Result<()> {
    let expected = daemon_identity().await?;
    exact_usb_row(&roster(&expected).await?, &approved.udid)
}
async fn read_pair_record(expected: &DaemonIdentity, udid: &str) -> Result<Credentials> {
    let (_, mut d) = mux_request(
        expected,
        dict(&[
            ("MessageType", strval("ReadPairRecord")),
            ("PairRecordID", strval(udid)),
        ]),
    )
    .await?;
    let Some(Value::Data(mut b)) = d.remove("PairRecordData") else {
        return Err("No existing Apple trust record");
    };
    let result = credentials(&b);
    b.fill(0);
    result
}
async fn open_exact_network(
    expected: &DaemonIdentity,
    approved: &ApprovedDevice,
    port: u16,
) -> Result<TcpStream> {
    if port == 0 {
        return Err("Invalid Apple service port");
    }
    // Re-resolve transport on every service open. No cached IP or USB fallback.
    let current = roster(expected).await?;
    let row = network_without_usb(&current, &approved.udid)?;
    let (io, d) = mux_request(
        expected,
        dict(&[
            ("MessageType", strval("Connect")),
            ("DeviceID", numval(row.id)),
            ("PortNumber", numval(port.to_be() as u32)),
        ]),
    )
    .await?;
    if u32_field(&d, "Number") != Some(0) {
        return Err("Apple Wi-Fi proxy connection refused");
    }
    Ok(io)
}
struct PinnedVerifier {
    cert: CertificateDer<'static>,
    alg: WebPkiSupportedAlgorithms,
}
impl fmt::Debug for PinnedVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PinnedApplePairVerifier")
    }
}
impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        ee: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, TlsError> {
        if ee.as_ref() != self.cert.as_ref() {
            return Err(TlsError::General(
                "Paired iPhone certificate mismatch".into(),
            ));
        }
        // Private pairing PKI, not DNS/web PKI; exact pre-existing DER identity.
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(msg, cert, dss, &self.alg)
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(msg, cert, dss, &self.alg)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.alg.supported_schemes()
    }
}
fn tls_config(c: &Credentials) -> Result<Arc<ClientConfig>> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = Arc::new(PinnedVerifier {
        cert: c.device.clone(),
        alg: provider.signature_verification_algorithms,
    });
    let mut cfg = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|_| "TLS configuration unavailable")?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(vec![c.host.clone()], c.key.clone_key())
        .map_err(|_| "Apple trust credentials incompatible")?;
    cfg.resumption = Resumption::disabled();
    cfg.enable_early_data = false;
    Ok(Arc::new(cfg))
}
async fn tls_open(io: TcpStream, cfg: Arc<ClientConfig>) -> Result<TlsStream<TcpStream>> {
    let dns = ServerName::try_from("Device").map_err(|_| "TLS configuration invalid")?;
    timeout(STAGE, TlsConnector::from(cfg).connect(dns, io))
        .await
        .map_err(|_| "Paired TLS timed out")?
        .map_err(|_| "Paired TLS verification failed")
}
async fn plist_exchange<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    req: Dictionary,
) -> Result<Dictionary> {
    let reply = plist_exchange_reply(io, req).await?;
    no_error(&reply)?;
    Ok(reply)
}
async fn plist_exchange_reply<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    req: Dictionary,
) -> Result<Dictionary> {
    timeout(STAGE, async {
        let b = xml(req)?;
        if b.len() > FRAME_MAX {
            return Err("Request limit");
        }
        io.write_all(&(b.len() as u32).to_be_bytes())
            .await
            .map_err(|_| "Apple protocol send failed")?;
        io.write_all(&b)
            .await
            .map_err(|_| "Apple protocol send failed")?;
        io.flush().await.map_err(|_| "Apple protocol send failed")?;
        let n = io
            .read_u32()
            .await
            .map_err(|_| "Apple protocol reply missing")? as usize;
        if n == 0 || n > FRAME_MAX {
            return Err("Apple protocol reply limit");
        }
        let mut b = vec![0; n];
        io.read_exact(&mut b)
            .await
            .map_err(|_| "Apple protocol reply incomplete")?;
        parse(&b)
    })
    .await
    .map_err(|_| "Apple protocol timed out")?
}
fn session_id(d: &Dictionary) -> Result<String> {
    if d.get("EnableSessionSSL").and_then(Value::as_boolean) != Some(true) {
        return Err("Encrypted Apple lockdown session required");
    }
    let s = text(d, "SessionID")?;
    if s.is_empty() || s.len() > 128 {
        return Err("Apple session invalid");
    }
    Ok(s.into())
}
fn service_port(d: &Dictionary) -> Result<u16> {
    if d.get("EnableServiceSSL").and_then(Value::as_boolean) != Some(true) {
        return Err("Apple AFC over Wi-Fi is not encrypted");
    }
    u32_field(d, "Port")
        .and_then(|n| u16::try_from(n).ok())
        .filter(|p| *p > 0)
        .ok_or("Invalid AFC service port")
}
fn afc_directory_reply(header: &[u8; 40], data: &[u8]) -> Result<()> {
    let total = le64(&header[8..16]);
    let part = le64(&header[16..24]);
    if le64(&header[..8]) != 0x4141504c36414643
        || total < 40
        || total > FRAME_MAX as u64
        || part < 40
        || part > total
        || total - 40 != data.len() as u64
        || le64(&header[24..32]) != 0
        || le64(&header[32..40]) != 2
    {
        return Err("Invalid AFC stat response");
    }
    let body = std::str::from_utf8(data).map_err(|_| "AFC stat invalid")?;
    let body = body.strip_suffix('\0').ok_or("AFC stat malformed")?;
    let entries: Vec<_> = body.split('\0').collect();
    if entries.len() % 2 != 0 || entries.len() > 128 {
        return Err("AFC stat malformed");
    }
    let mut fields = HashMap::new();
    for pair in entries.chunks_exact(2) {
        if pair[0].is_empty() || fields.insert(pair[0], pair[1]).is_some() {
            return Err("AFC stat malformed");
        }
    }
    if fields.get("st_ifmt") != Some(&"S_IFDIR") || fields.contains_key("st_link_target") {
        return Err("DCIM is not an ordinary directory");
    }
    Ok(())
}
async fn stat_dcim<S: AsyncRead + AsyncWrite + Unpin>(io: &mut S) -> Result<()> {
    timeout(STAGE, async {
        // Single read-only GetFileInfo opcode 0x0A, constant path only; no list/open/write.
        let path = b"/DCIM\0";
        let n = 40 + path.len() as u64;
        let mut req = Vec::with_capacity(n as usize);
        for v in [0x4141504c36414643u64, n, n, 0, 0x0a] {
            req.extend_from_slice(&v.to_le_bytes())
        }
        req.extend_from_slice(path);
        io.write_all(&req).await.map_err(|_| "AFC stat failed")?;
        io.flush().await.map_err(|_| "AFC stat failed")?;
        let mut h = [0; 40];
        io.read_exact(&mut h)
            .await
            .map_err(|_| "AFC stat response missing")?;
        let n = le64(&h[8..16]);
        if !(40..=FRAME_MAX as u64).contains(&n) {
            return Err("AFC stat response limit");
        }
        let mut body = vec![0; n as usize - 40];
        io.read_exact(&mut body)
            .await
            .map_err(|_| "AFC stat response incomplete")?;
        afc_directory_reply(&h, &body)
    })
    .await
    .map_err(|_| "AFC stat timed out")?
}
#[derive(Debug, Serialize)]
pub(crate) struct Capability {
    pub paired_tls: bool,
    pub encrypted_afc: bool,
    pub dcim_directory: bool,
}
// Apple Devices can advertise the selected device seconds after cable removal.
// Wait only on its guarded loopback roster, never scan addresses or retry TLS.
const DETACH_WAIT: Duration = Duration::from_secs(30);
async fn wait_detached<F, Fut>(
    udid: &str,
    mut next: F,
    limit: Duration,
    interval: Duration,
    mut stage: impl FnMut(&'static str),
) -> Result<()>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Vec<Row>>>,
{
    let deadline = tokio::time::Instant::now() + limit;
    let mut last = "Approved iPhone not visible over Wi-Fi";
    loop {
        let current = match tokio::time::timeout_at(deadline, next()).await {
            Ok(r) => r?,
            Err(_) => return Err(last),
        };
        match network_without_usb(&current, udid) {
            Ok(_) => return Ok(()),
            Err(
                e @ ("Disconnect the selected iPhone cable manually first"
                | "Approved iPhone not visible over Wi-Fi"),
            ) => {
                last = e;
                stage(
                    if e == "Disconnect the selected iPhone cable manually first" {
                        "waiting_usb"
                    } else {
                        "waiting_network"
                    },
                );
            }
            Err(e) => return Err(e),
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(last);
        }
        tokio::time::sleep_until((now + interval).min(deadline)).await;
        if tokio::time::Instant::now() >= deadline {
            return Err(last);
        }
    }
}

/// Explicit selected, previously approved device capability only; no media accesses.
pub(crate) async fn probe(
    approved: &ApprovedDevice,
    mut stage: impl FnMut(&'static str),
) -> Result<Capability> {
    stage("waiting_network");
    let expected = daemon_identity().await?;
    wait_detached(
        &approved.udid,
        || roster(&expected),
        DETACH_WAIT,
        Duration::from_millis(1500),
        &mut stage,
    )
    .await?;
    stage("verifying");
    timeout(PROBE_DEADLINE, async {
        let creds = read_pair_record(&expected, &approved.udid).await?;
        let cfg = tls_config(&creds)?;
        let mut lockdown = open_exact_network(&expected, approved, 62078).await?;
        // StartSession host identifiers are protocol-required before TLS; private key never sent.
        let d = plist_exchange(
            &mut lockdown,
            dict(&[
                ("Label", strval("ipixly-wifi-probe")),
                ("Request", strval("StartSession")),
                ("HostID", strval(&creds.host_id)),
                ("SystemBUID", strval(&creds.buid)),
            ]),
        )
        .await?;
        let sid = session_id(&d)?;
        let mut lockdown = tls_open(lockdown, cfg.clone()).await?;
        let d = plist_exchange(
            &mut lockdown,
            dict(&[
                ("Request", strval("GetValue")),
                ("Key", strval("UniqueDeviceID")),
            ]),
        )
        .await?;
        if text(&d, "Value")? != approved.udid {
            return Err("Authenticated iPhone identity mismatch");
        }
        stage("checking_afc");
        let d = plist_exchange(
            &mut lockdown,
            dict(&[
                ("Request", strval("StartService")),
                ("Service", strval("com.apple.afc")),
            ]),
        )
        .await?;
        let port = service_port(&d)?;
        let afc = open_exact_network(&expected, approved, port).await?;
        let mut afc = tls_open(afc, cfg).await?;
        stat_dcim(&mut afc).await?;
        drop(afc);
        // Best effort close on already-pinned connection; dropping is also safe.
        let _ = plist_exchange(
            &mut lockdown,
            dict(&[
                ("Request", strval("StopSession")),
                ("SessionID", strval(&sid)),
            ]),
        )
        .await;
        Ok(Capability {
            paired_tls: true,
            encrypted_afc: true,
            dcim_directory: true,
        })
    })
    .await
    .map_err(|_| "Apple Wi-Fi capability probe timed out")?
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(udid: &str, id: u32, net: bool) -> Row {
        Row {
            udid: udid.into(),
            id,
            network: net,network_ipv4:None,
        }
    }
    #[test]
    fn mux_ipv4_is_binary_address_only(){
        let mut data=vec![16,2,0,0,192,168,1,77,0,0,0,0,0,0,0,0];
        assert_eq!(mux_ipv4(Some(&Value::Data(data.clone()))),Some(std::net::Ipv4Addr::new(192,168,1,77)));
        data[0]=2;data[1]=0;assert!(mux_ipv4(Some(&Value::Data(data.clone()))).is_some());
        data[1]=30;assert!(mux_ipv4(Some(&Value::Data(data.clone()))).is_none());
        data.truncate(7);assert!(mux_ipv4(Some(&Value::Data(data))).is_none());
        assert!(mux_ipv4(Some(&Value::String("192.168.1.77".into()))).is_none());
        assert!(mux_ipv4(None).is_none());
    }
    #[tokio::test]
    async fn wait_detached_accepts_delayed_selected_only() {
        use std::collections::VecDeque;
        let mut lists = VecDeque::from([
            vec![row("ABC-123", 1, false)],
            vec![row("DEF-456", 2, true)],
            vec![row("ABC-123", 3, true)],
        ]);
        let mut stages = Vec::new();
        let result = wait_detached(
            "ABC-123",
            || std::future::ready(Ok(lists.pop_front().unwrap())),
            Duration::from_secs(1),
            Duration::from_millis(1),
            |s| stages.push(s),
        )
        .await;
        assert!(result.is_ok());
        assert_eq!(stages, vec!["waiting_usb", "waiting_network"]);
    }
    #[tokio::test]
    async fn wait_detached_fails_closed_ambiguity_and_deadline() {
        let mut calls = 0;
        let result = wait_detached(
            "ABC-123",
            || {
                calls += 1;
                std::future::ready(Ok(vec![row("ABC-123", 1, true), row("ABC-123", 2, true)]))
            },
            Duration::from_secs(1),
            Duration::from_millis(1),
            |_| {},
        )
        .await;
        assert_eq!(result, Err("Ambiguous Apple Devices network connection"));
        assert_eq!(calls, 1);
        let result = wait_detached(
            "ABC-123",
            || std::future::ready(Ok(vec![row("DEF-456", 2, true)])),
            Duration::from_millis(5),
            Duration::from_millis(1),
            |_| {},
        )
        .await;
        assert_eq!(result, Err("Approved iPhone not visible over Wi-Fi"));
    }
    #[test]
    fn transport_selection_no_usb_fallback_or_ambiguity() {
        let rs = [
            row("ABC-123", 1, false),
            row("ABC-123", 2, true),
            row("DEF-456", 3, true),
        ];
        assert_eq!(
            summarize(&rs),
            Discovery {
                usb_count: 1,
                network_count: 2,
                both_count: 1,
                ambiguous_count: 0
            }
        );
        assert_eq!(network_row(&rs, "ABC-123").unwrap().id, 2);
        assert!(exact_usb_row(&rs, "ABC-123").is_ok());
        assert!(network_without_usb(&rs, "ABC-123").is_err());
        assert_eq!(network_without_usb(&rs[1..], "ABC-123").unwrap().id, 2);
        assert!(network_row(&rs[..1], "ABC-123").is_err());
        assert!(network_row(&[rs[1].clone(), rs[1].clone()], "ABC-123").is_err());
        assert!(
            network_row(
                &[row("ABC-123", 2, true), row("DEF-456", 2, false)],
                "ABC-123"
            )
            .is_err()
        );
    }
    #[test]
    fn reject_plaintext_and_invalid_ports() {
        assert!(session_id(&dict(&[("SessionID", strval("test"))])).is_err());
        assert!(service_port(&dict(&[("Port", numval(62080))])).is_err());
        assert!(
            service_port(&dict(&[
                ("Port", numval(62080)),
                ("EnableServiceSSL", Value::Boolean(false))
            ]))
            .is_err()
        );
        assert!(
            service_port(&dict(&[
                ("Port", numval(65536)),
                ("EnableServiceSSL", Value::Boolean(true))
            ]))
            .is_err()
        );
        assert_eq!(
            service_port(&dict(&[
                ("Port", numval(62080)),
                ("EnableServiceSSL", Value::Boolean(true))
            ]))
            .unwrap(),
            62080
        );
    }
    #[test]
    fn dcim_stat_only_ordinary() {
        fn header(body: &[u8]) -> [u8; 40] {
            let mut h = [0; 40];
            for (i, v) in [0x4141504c36414643u64, 40 + body.len() as u64, 40, 0, 2]
                .iter()
                .enumerate()
            {
                h[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes())
            }
            h
        }
        let good = b"st_ifmt\0S_IFDIR\0st_size\00\0";
        assert!(afc_directory_reply(&header(good), good).is_ok());
        let link = b"st_ifmt\0S_IFDIR\0st_link_target\0/Other\0";
        assert!(afc_directory_reply(&header(link), link).is_err());
        let duplicate = b"st_ifmt\0S_IFDIR\0st_ifmt\0S_IFDIR\0";
        assert!(afc_directory_reply(&header(duplicate), duplicate).is_err());
        let mut bad = header(good);
        bad[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(afc_directory_reply(&bad, good).is_err());
    }
    #[tokio::test]
    async fn malformed_mux_length_rejected_without_allocation() {
        let (mut a, mut b) = tokio::io::duplex(4096);
        let fake = tokio::spawn(async move {
            let mut h = [0u8; 16];
            b.read_exact(&mut h).await.unwrap();
            let mut req = vec![0; le32(&h[..4]) as usize - 16];
            b.read_exact(&mut req).await.unwrap();
            h[..4].copy_from_slice(&u32::MAX.to_le_bytes());
            b.write_all(&h).await.unwrap();
        });
        assert!(
            mux_exchange(&mut a, dict(&[("MessageType", strval("ListDevices"))]))
                .await
                .is_err()
        );
        fake.await.unwrap();
    }
    #[tokio::test]
    async fn paired_certificate_and_real_handshake_proof() {
        use tokio_rustls::TlsAcceptor;
        let cert_a = CertificateDer::from(include_bytes!("fixtures/device-a.der").to_vec());
        let cert_b = CertificateDer::from(include_bytes!("fixtures/device-b.der").to_vec());
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        for (pin, ok) in [(cert_a.clone(), true), (cert_b, false)] {
            let verifier = Arc::new(PinnedVerifier {
                cert: pin,
                alg: provider.signature_verification_algorithms,
            });
            let client = ClientConfig::builder_with_provider(provider.clone())
                .with_safe_default_protocol_versions()
                .unwrap()
                .dangerous()
                .with_custom_certificate_verifier(verifier)
                .with_no_client_auth();
            let cert = cert_a.clone();
            let pk = PrivateKeyDer::try_from(include_bytes!("fixtures/device-a-key.der").to_vec())
                .unwrap();
            let server = rustls::ServerConfig::builder_with_provider(provider.clone())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert], pk)
                .unwrap();
            let (a, b) = tokio::io::duplex(65536);
            let c = tokio_rustls::TlsConnector::from(Arc::new(client));
            let s = TlsAcceptor::from(Arc::new(server));
            let (ret, _) = tokio::join!(
                c.connect(ServerName::try_from("Device").unwrap(), a),
                s.accept(b)
            );
            assert_eq!(ret.is_ok(), ok);
        }
    }
}
