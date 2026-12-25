//! Experimental read-only native Apple LAN authentication. Never pair, export
//! a pairing record, start AFC, read media or accept an unpinned peer.
use idevice::{
    IdeviceService,
    lockdown::LockdownClient,
    provider::IdeviceProvider,
    usbmuxd::{Connection, UsbmuxdAddr},
};
use plist::{Dictionary, Value};
use rustls::{
    ClientConfig, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
};
use std::{
    io::Read,
    net::{Ipv4Addr, SocketAddrV4},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpSocket,
    time::timeout,
};

const MAX_PLIST: usize = 256 * 1024;
const SERVICE_SUFFIX: &str = "._apple-mobdev2._tcp.local";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug)]
struct PinnedPeer {
    cert: CertificateDer<'static>,
    algorithms: WebPkiSupportedAlgorithms,
}
impl ServerCertVerifier for PinnedPeer {
    fn verify_server_cert(
        &self,
        end: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if end.as_ref() != self.cert.as_ref() {
            return Err(rustls::Error::General(
                "paired device certificate mismatch".into(),
            ));
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        if cert.as_ref() != self.cert.as_ref() {
            return Err(rustls::Error::General(
                "paired device certificate mismatch".into(),
            ));
        }
        verify_tls12_signature(message, cert, signature, &self.algorithms)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        if cert.as_ref() != self.cert.as_ref() {
            return Err(rustls::Error::General(
                "paired device certificate mismatch".into(),
            ));
        }
        verify_tls13_signature(message, cert, signature, &self.algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}
fn local_peer(local: Ipv4Addr, peer: Ipv4Addr) -> bool {
    let l = local.octets();
    let p = peer.octets();
    local.is_private()
        && peer.is_private()
        && local != peer
        && l[..3] == p[..3]
        && p[3] != 0
        && p[3] != 255
}
fn normalized_service(name: &str) -> Option<String> {
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    (name.len() <= 512
        && name.is_ascii()
        && name.ends_with(SERVICE_SUFFIX)
        && !name.contains(char::is_whitespace))
    .then_some(name)
}
fn candidate(local: Ipv4Addr, name: &str, input: &str) -> Result<Ipv4Addr> {
    let name = normalized_service(name).ok_or("invalid_usb_service")?;
    let mut addresses = std::collections::BTreeSet::new();
    for row in input.lines().take(128) {
        let Some((service, ip)) = row.split_once('\t') else {
            continue;
        };
        if normalized_service(service).as_deref() != Some(&name) {
            continue;
        }
        if let Ok(ip) = ip.parse::<Ipv4Addr>() {
            if local_peer(local, ip) {
                addresses.insert(ip);
            }
        }
    }
    if addresses.len() != 1 {
        return Err("no_unique_matching_lan_endpoint");
    }
    addresses
        .into_iter()
        .next()
        .ok_or("no_unique_matching_lan_endpoint")
}
fn request(fields: &[(&str, &str)]) -> Dictionary {
    let mut d = Dictionary::new();
    d.insert("Label".into(), Value::String("iPixly-wifi-proof".into()));
    for (key, val) in fields {
        d.insert((*key).into(), Value::String((*val).into()));
    }
    d
}
async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    req: Dictionary,
) -> Result<Dictionary> {
    let mut b = Vec::new();
    plist::to_writer_xml(&mut b, &Value::Dictionary(req)).map_err(|_| "request_encoding")?;
    if b.len() > MAX_PLIST {
        return Err("request_too_large");
    }
    s.write_u32(b.len() as u32)
        .await
        .map_err(|_| "write_header")?;
    s.write_all(&b).await.map_err(|_| "write_request")?;
    s.flush().await.map_err(|_| "flush_request")?;
    let n = s.read_u32().await.map_err(|_| "read_header")? as usize;
    if n == 0 || n > MAX_PLIST {
        return Err("invalid_response_size");
    }
    b.resize(n, 0);
    s.read_exact(&mut b).await.map_err(|_| "read_response")?;
    let v: Value = plist::from_bytes(&b).map_err(|_| "invalid_response")?;
    let d = v.into_dictionary().ok_or("not_dictionary")?;
    if d.contains_key("Error") {
        return Err("device_rejected_request");
    }
    Ok(d)
}
async fn protected_service<S: AsyncRead + AsyncWrite + Unpin>(
    lockdown: &mut S,
    name: &str,
) -> Result<u16> {
    let d = exchange(
        lockdown,
        request(&[("Request", "StartService"), ("Service", name)]),
    )
    .await?;
    if d.get("EnableServiceSSL").and_then(Value::as_boolean) != Some(true) {
        return Err("service_tls_required");
    }
    let port = d
        .get("Port")
        .and_then(Value::as_unsigned_integer)
        .filter(|p| (1024..=65535).contains(p) && *p != 62078)
        .ok_or("invalid_service_port")?;
    Ok(port as u16)
}
async fn open_service(
    local: Ipv4Addr,
    peer: Ipv4Addr,
    port: u16,
    config: Arc<ClientConfig>,
) -> Result<idevice::Idevice> {
    if !local_peer(local, peer) || port < 1024 || port == 62078 {
        return Err("invalid_service_endpoint");
    }
    let s = TcpSocket::new_v4().map_err(|_| "service_socket")?;
    s.bind(SocketAddrV4::new(local, 0).into())
        .map_err(|_| "service_bind")?;
    let stream = timeout(
        Duration::from_secs(5),
        s.connect(SocketAddrV4::new(peer, port).into()),
    )
    .await
    .map_err(|_| "service_connect_timeout")?
    .map_err(|_| "service_connect_failed")?;
    let name = ServerName::try_from("ipixly-paired-device.local").map_err(|_| "tls_name")?;
    let tls = timeout(
        Duration::from_secs(8),
        tokio_rustls::TlsConnector::from(config).connect(name, stream),
    )
    .await
    .map_err(|_| "service_tls_timeout")?
    .map_err(|_| "service_pinned_tls_failed")?;
    Ok(idevice::Idevice::new(Box::new(tls), "iPixly-wifi-proof"))
}
async fn detach_afc_test<S: AsyncRead + AsyncWrite + Unpin>(
    lockdown: &mut S,
    device_id: &str,
    local: Ipv4Addr,
    peer: Ipv4Addr,
    config: Arc<ClientConfig>,
) -> Result<()> {
    let heartbeat_port = protected_service(lockdown, "com.apple.mobile.heartbeat").await?;
    let mut heartbeat = idevice::services::heartbeat::HeartbeatClient::new(
        open_service(local, peer, heartbeat_port, config.clone()).await?,
    );
    let worker = tokio::spawn(async move {
        let mut interval = 15;
        loop {
            let seconds = heartbeat
                .get_marco(interval)
                .await
                .map_err(|_| "heartbeat_receive_failed")?;
            if seconds == 0 || seconds > 60 {
                return Err::<(), _>("heartbeat_interval_invalid");
            }
            heartbeat
                .send_polo()
                .await
                .map_err(|_| "heartbeat_send_failed")?;
            interval = seconds.saturating_add(5).min(65);
        }
    });
    let outcome = async {
        println!("ready_for_usb_detach=true");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        loop {
            if worker.is_finished() {
                return Err("heartbeat_stopped");
            }
            if tokio::time::Instant::now() >= deadline {
                return Err("usb_detach_timeout");
            }
            let addr = UsbmuxdAddr::TcpSocket(
                SocketAddrV4::new(Ipv4Addr::LOCALHOST, UsbmuxdAddr::DEFAULT_PORT).into(),
            );
            let mut mux = timeout(Duration::from_secs(3), addr.connect(0))
                .await
                .map_err(|_| "mux_timeout")?
                .map_err(|_| "mux_unavailable")?;
            let devices = timeout(Duration::from_secs(3), mux.get_devices())
                .await
                .map_err(|_| "mux_timeout")?
                .map_err(|_| "mux_unavailable")?;
            if !devices
                .iter()
                .any(|d| d.udid == device_id && d.connection_type == Connection::Usb)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
        }
        let actual = exchange(
            lockdown,
            request(&[("Request", "GetValue"), ("Key", "UniqueDeviceID")]),
        )
        .await?;
        if actual.get("Value").and_then(Value::as_string) != Some(device_id) {
            return Err("secure_device_id_mismatch");
        }
        println!("usb_detached=true same_device_over_pinned_tls=true");
        let afc_port = protected_service(lockdown, "com.apple.afc").await?;
        if afc_port == heartbeat_port {
            return Err("duplicate_service_port");
        }
        let mut afc =
            idevice::afc::AfcClient::new(open_service(local, peer, afc_port, config).await?);
        let info = timeout(Duration::from_secs(8), afc.get_file_info_raw("/DCIM"))
            .await
            .map_err(|_| "afc_dcim_timeout")?
            .map_err(|_| "afc_dcim_stat_failed")?;
        if info.get("st_ifmt").map(String::as_str) != Some("S_IFDIR") {
            return Err("afc_dcim_not_directory");
        }
        println!("afc_pinned_tls=true dcim_directory_stat=true");
        // No directory listing, file names, image contents, or database reads.
        if worker.is_finished() {
            return Err("heartbeat_stopped");
        }
        Ok(())
    }
    .await;
    worker.abort();
    let _ = worker.await;
    outcome
}
async fn prove(local: Ipv4Addr, input: &str, mode: u8) -> Result<()> {
    let addr = UsbmuxdAddr::TcpSocket(
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, UsbmuxdAddr::DEFAULT_PORT).into(),
    );
    let mut mux = addr
        .connect(0)
        .await
        .map_err(|_| "apple_service_unavailable")?;
    let mut devices = mux
        .get_devices()
        .await
        .map_err(|_| "device_list_unavailable")?
        .into_iter()
        .filter(|d| d.connection_type == Connection::Usb);
    let device = devices.next().ok_or("no_usb_device")?;
    if devices.next().is_some() {
        return Err("multiple_usb_devices");
    }
    let provider = device.to_provider(addr, "iPixly-wifi-proof");
    let record = provider
        .get_pairing_file()
        .await
        .map_err(|_| "existing_pair_record_unavailable")?;
    let mut usb = LockdownClient::connect(&provider)
        .await
        .map_err(|_| "usb_lockdown_unavailable")?;
    usb.start_session(&record)
        .await
        .map_err(|_| "usb_trust_unavailable")?;
    let kind = usb
        .get_value(Some("ProductType"), None)
        .await
        .map_err(|_| "usb_device_kind_unknown")?;
    if !kind
        .as_string()
        .is_some_and(|s| s.starts_with("iPhone") || s.starts_with("iPad"))
    {
        return Err("unsupported_device");
    }
    let domain = Some("com.apple.mobile.wireless_lockdown");
    let enabled = usb
        .get_value(Some("EnableWifiConnections"), domain)
        .await
        .map_err(|_| "wifi_setting_unknown")?;
    if !(enabled.as_boolean() == Some(true) || enabled.as_unsigned_integer() == Some(1)) {
        return Err("wifi_disabled");
    }
    let name = usb
        .get_value(Some("BonjourFullServiceName"), domain)
        .await
        .map_err(|_| "usb_bonjour_unknown")?;
    let peer = candidate(local, name.as_string().ok_or("usb_bonjour_unknown")?, input)?;
    usb.stop_session().await.map_err(|_| "usb_session_stop")?;
    drop(usb);
    println!("matched_trusted_usb_advertisement=true");
    // No scan or arbitrary port: the exact paired Bonjour advertisement only.
    // StartSession necessarily sends HostID/BUID before activating TLS; no key,
    // certificate export, media or other request before authenticating the peer.
    let sock = TcpSocket::new_v4().map_err(|_| "lan_socket")?;
    sock.bind(SocketAddrV4::new(local, 0).into())
        .map_err(|_| "lan_bind")?;
    let mut socket = timeout(
        Duration::from_secs(5),
        sock.connect(SocketAddrV4::new(peer, 62078).into()),
    )
    .await
    .map_err(|_| "lan_connect_timeout")?
    .map_err(|_| "lan_connect_failed")?;
    println!("lan_tcp_connected=true");
    let start = exchange(
        &mut socket,
        request(&[
            ("Request", "StartSession"),
            ("HostID", &record.host_id),
            ("SystemBUID", &record.system_buid),
        ]),
    )
    .await?;
    if start.get("EnableSessionSSL").and_then(Value::as_boolean) != Some(true) {
        return Err("device_did_not_require_tls");
    }
    let session = start
        .get("SessionID")
        .and_then(Value::as_string)
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or("missing_session_id")?
        .to_owned();
    let crypto = rustls::crypto::aws_lc_rs::default_provider();
    let verifier = PinnedPeer {
        cert: record.device_certificate.clone(),
        algorithms: crypto.signature_verification_algorithms,
    };
    let key =
        PrivateKeyDer::from_pem_slice(&record.host_private_key).map_err(|_| "client_key_format")?;
    let mut config = ClientConfig::builder_with_provider(Arc::new(crypto))
        .with_safe_default_protocol_versions()
        .map_err(|_| "tls_versions")?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_client_auth_cert(vec![record.host_certificate.clone()], key)
        .map_err(|_| "tls_client_config")?;
    config.enable_sni = false;
    config.resumption = rustls::client::Resumption::disabled();
    config.enable_early_data = false;
    let server = ServerName::try_from("ipixly-paired-device.local").map_err(|_| "tls_name")?;
    let config = Arc::new(config);
    let mut tls = tokio_rustls::TlsConnector::from(config.clone())
        .connect(server, socket)
        .await
        .map_err(|_| "pinned_tls_failed")?;
    let actual = exchange(
        &mut tls,
        request(&[("Request", "GetValue"), ("Key", "UniqueDeviceID")]),
    )
    .await?;
    if actual.get("Value").and_then(Value::as_string) != Some(device.udid.as_str()) {
        return Err("secure_device_id_mismatch");
    }
    println!("pinned_tls=true authenticated_same_device=true");
    if mode == 1 {
        // Ask only for service descriptors over the authenticated Lockdown TLS.
        // Do not connect to their ports unless a later independent test proves
        // protected service transport. These descriptors contain no media.
        for (service, label) in [
            ("com.apple.mobile.heartbeat", "heartbeat"),
            ("com.apple.afc", "afc"),
        ] {
            let desc = exchange(
                &mut tls,
                request(&[("Request", "StartService"), ("Service", service)]),
            )
            .await;
            match desc {
                Ok(d) => {
                    let ssl = d
                        .get("EnableServiceSSL")
                        .and_then(Value::as_boolean)
                        .map(|v| if v { "true" } else { "false" })
                        .unwrap_or("absent");
                    let port_valid = d
                        .get("Port")
                        .and_then(Value::as_unsigned_integer)
                        .is_some_and(|p| (1024..=65535).contains(&p));
                    println!("service={label} port_valid={port_valid} service_tls={ssl}");
                }
                Err(error) => println!("service={label} status={error}"),
            }
        }
    }
    if mode == 2 {
        detach_afc_test(&mut tls, &device.udid, local, peer, config).await?;
    }
    exchange(
        &mut tls,
        request(&[("Request", "StopSession"), ("SessionID", &session)]),
    )
    .await?;
    Ok(())
}
pub async fn run(ip: &str, mode: u8) {
    let Ok(local) = ip.parse::<Ipv4Addr>() else {
        println!("status=invalid_lan_ip");
        return;
    };
    if !local.is_private() {
        println!("status=invalid_lan_ip");
        return;
    }
    let mut input = String::new();
    if std::io::stdin()
        .take(16385)
        .read_to_string(&mut input)
        .is_err()
        || input.len() > 16384
    {
        println!("status=invalid_bonjour_input");
        return;
    }
    match timeout(
        Duration::from_secs(if mode == 2 { 220 } else { 25 }),
        prove(local, &input, mode),
    )
    .await
    {
        Ok(Ok(())) => println!(
            "status={}",
            if mode == 2 {
                "authenticated_afc_without_usb"
            } else {
                "authenticated_lan_lockdown"
            }
        ),
        Ok(Err(e)) => println!("status={e}"),
        Err(_) => println!("status=timeout"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricts_endpoint() {
        let local = Ipv4Addr::new(192, 168, 0, 161);
        let n = "test._apple-mobdev2._tcp.local";
        assert_eq!(
            candidate(local, n, &format!("{n}\t192.168.0.2")).unwrap(),
            Ipv4Addr::new(192, 168, 0, 2)
        );
        for ip in ["8.8.8.8", "192.168.1.2", "192.168.0.161", "192.168.0.255"] {
            assert!(candidate(local, n, &format!("{n}\t{ip}")).is_err())
        }
        assert!(candidate(local, n, &format!("{n}\t192.168.0.2\n{n}\t192.168.0.3")).is_err());
        assert!(candidate(local, n, "other._apple-mobdev2._tcp.local\t192.168.0.2").is_err());
    }
    #[test]
    fn rejects_nonmatching_cert() {
        let verifier = PinnedPeer {
            cert: CertificateDer::from(vec![1, 2, 3]),
            algorithms: rustls::crypto::aws_lc_rs::default_provider()
                .signature_verification_algorithms,
        };
        let name = ServerName::try_from("paired.local").unwrap();
        assert!(
            verifier
                .verify_server_cert(
                    &CertificateDer::from(vec![4, 5, 6]),
                    &[],
                    &name,
                    &[],
                    UnixTime::now()
                )
                .is_err()
        );
    }
    async fn handshake(version: &'static rustls::SupportedProtocolVersion, wrong: bool) -> bool {
        let cert = rcgen::generate_simple_self_signed(vec!["paired.local".to_string()]).unwrap();
        let other = rcgen::generate_simple_self_signed(vec!["paired.local".to_string()]).unwrap();
        let expected = cert.cert.der().clone();
        let presented = if wrong { other } else { cert };
        let provider = rustls::crypto::aws_lc_rs::default_provider();
        let verifier = PinnedPeer {
            cert: expected,
            algorithms: provider.signature_verification_algorithms,
        };
        let mut cc = ClientConfig::builder_with_provider(Arc::new(provider.clone()))
            .with_protocol_versions(&[version])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        cc.resumption = rustls::client::Resumption::disabled();
        let sc = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[version])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![presented.cert.der().clone()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(presented.signing_key.serialize_der())
                    .into(),
            )
            .unwrap();
        let (a, b) = tokio::io::duplex(65536);
        let connector = tokio_rustls::TlsConnector::from(Arc::new(cc));
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(sc));
        let (client, server) = tokio::join!(
            connector.connect(ServerName::try_from("paired.local").unwrap(), a),
            acceptor.accept(b)
        );
        client.is_ok() && server.is_ok()
    }
    #[tokio::test]
    async fn actual_tls12_pin_and_signature() {
        assert!(handshake(&rustls::version::TLS12, false).await);
        assert!(!handshake(&rustls::version::TLS12, true).await);
    }
    #[tokio::test]
    async fn actual_tls13_pin_and_signature() {
        assert!(handshake(&rustls::version::TLS13, false).await);
        assert!(!handshake(&rustls::version::TLS13, true).await);
    }
    #[tokio::test]
    async fn rejects_oversize_response() {
        let (mut c, mut s) = tokio::io::duplex(4096);
        let child = tokio::spawn(async move {
            let n = s.read_u32().await.unwrap();
            let mut b = vec![0; n as usize];
            s.read_exact(&mut b).await.unwrap();
            s.write_u32((MAX_PLIST + 1) as u32).await.unwrap();
        });
        assert_eq!(
            exchange(&mut c, request(&[("Request", "GetValue")]))
                .await
                .unwrap_err(),
            "invalid_response_size"
        );
        child.await.unwrap();
    }
}
