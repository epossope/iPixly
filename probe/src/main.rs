//! Read-only P0-A probe (ТЗ §2.2, спайк 0-A). Never writes to the phone,
//! never pairs on its own, never reads anything outside the media areas.
//!
//! `ifoto-probe list` — what usbmuxd sees right now (USB and Wi-Fi).
//! `ifoto-probe scan <udid>` — a short read-only inventory of the test set.

mod wifi_direct;

use idevice::IdeviceService;
use idevice::usbmuxd::{Connection, UsbmuxdAddr};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("list") | None => list().await,
        Some("wifi-status") => wifi_status(None).await,
        Some("wifi-direct-test") => wifi_direct::run(args.get(2).map(String::as_str).unwrap_or(""), 0).await,
        Some("wifi-direct-service-test") => wifi_direct::run(args.get(2).map(String::as_str).unwrap_or(""), 1).await,
        Some("wifi-direct-detach-test") => wifi_direct::run(args.get(2).map(String::as_str).unwrap_or(""), 2).await,
        Some("wifi-match") => {
            use std::io::Read;
            let mut data=String::new();
            if std::io::stdin().take(16385).read_to_string(&mut data).is_err() || data.len()>16384 {
                println!("status=invalid_bonjour_input"); return;
            }
            wifi_status(Some(data.lines().take(128).map(|x|x.trim_end_matches('.').to_ascii_lowercase()).collect())).await;
        },
        Some("scan") => match args.get(2) {
            Some(udid) => scan(udid).await,
            None => eprintln!("usage: ifoto-probe scan <udid>"),
        },
        Some(other) => eprintln!("unknown command {other:?}: use 'list', 'wifi-status' or 'scan <udid>'"),
    }
}

/// Everything usbmuxd lists right now, with how each phone is attached.
/// A phone paired over Wi-Fi as well as cable is listed twice under one udid.
async fn list() {
    let addr = match UsbmuxdAddr::from_env_var() {
        Ok(addr) => addr,
        Err(e) => {
            eprintln!("bad usbmuxd address: {e}");
            return;
        }
    };
    let mut muxer = match addr.connect(0).await {
        Ok(muxer) => muxer,
        Err(e) => {
            eprintln!("usbmuxd is unreachable: {e}");
            return;
        }
    };
    let devices = match muxer.get_devices().await {
        Ok(devices) => devices,
        Err(e) => {
            eprintln!("usbmuxd lists nothing: {e}");
            return;
        }
    };
    if devices.is_empty() {
        println!("usbmuxd is reachable and lists no device");
        return;
    }
    for device in devices {
        let kind = if device.connection_type == Connection::Usb {
            "USB"
        } else {
            "Network"
        };
        println!("udid={} connection={kind}", device.udid);
    }
}

/// A short read-only look through AFC: what the test set looks like.
/// Only ever opens files for reading; nothing on the phone is changed.
async fn scan(udid: &str) {
    use idevice::afc::{AfcClient, opcode::AfcFopenMode};

    let addr = match UsbmuxdAddr::from_env_var() {
        Ok(addr) => addr,
        Err(e) => {
            eprintln!("bad usbmuxd address: {e}");
            return;
        }
    };
    let mut muxer = match addr.connect(0).await {
        Ok(muxer) => muxer,
        Err(e) => {
            eprintln!("usbmuxd is unreachable: {e}");
            return;
        }
    };
    let listed = match muxer.get_devices().await {
        Ok(listed) => listed,
        Err(e) => {
            eprintln!("cannot list devices: {e}");
            return;
        }
    };
    let Some(device) = listed
        .into_iter()
        .find(|device| device.udid == udid && device.connection_type == Connection::Usb)
    else {
        println!("udid {udid} is not attached over USB right now");
        return;
    };

    let provider = device.to_provider(addr, "ifoto-probe");
    let mut afc = match AfcClient::connect(&provider).await {
        Ok(afc) => afc,
        Err(e) => {
            eprintln!("AFC refused the connection: {e}");
            return;
        }
    };
    println!("AFC is open over USB for udid {udid}");

    // Read-only listing of the camera roll.
    match afc.list_dir("/DCIM".to_string()).await {
        Ok(entries) => {
            for entry in &entries {
                println!("/DCIM/{}", entry);
            }
        }
        Err(e) => println!("cannot list /DCIM: {e}"),
    }

    // The Photos database itself is readable in place; we only stat it here.
    if let Ok(file) = afc.open("/PhotoData/Photos.sqlite".to_string(), AfcFopenMode::RdOnly).await {
        println!("/PhotoData/Photos.sqlite opens for reading");
        let _ = file.close().await;
    } else {
        println!("/PhotoData/Photos.sqlite is not readable without trust");
    }
}

/// Read only the two wireless-sync capability flags via one already trusted
/// USB connection. No automatic pairing, no network session, no media reads,
/// no emission of UDID, device name, pairing material, MAC or service name.
async fn wifi_status(bonjour_candidates: Option<Vec<String>>) {
    use idevice::{lockdown::LockdownClient, provider::IdeviceProvider};
    use std::{net::{Ipv4Addr, SocketAddrV4}, time::Duration};
    use tokio::time::timeout;
    let outcome = timeout(Duration::from_secs(15), async {
        let addr = UsbmuxdAddr::TcpSocket(SocketAddrV4::new(
            Ipv4Addr::LOCALHOST, UsbmuxdAddr::DEFAULT_PORT).into());
        let mut mux = addr.connect(0).await.map_err(|_| "apple_service_unavailable")?;
        let devices = mux.get_devices().await.map_err(|_| "device_list_unavailable")?;
        let mut usb = devices.into_iter().filter(|d| d.connection_type == Connection::Usb);
        let device = usb.next().ok_or("no_usb_device")?;
        if usb.next().is_some() { return Err("multiple_usb_devices") }
        let provider = device.to_provider(addr, "iPixly-wifi-status");
        let mut lockdown = LockdownClient::connect(&provider).await.map_err(|_| "lockdown_unavailable")?;
        let record = provider.get_pairing_file().await.map_err(|_| "existing_pair_record_unavailable")?;
        lockdown.start_session(&record).await.map_err(|_| "trust_session_unavailable")?;
        let product = lockdown.get_value(Some("ProductType"), None).await
            .ok().and_then(|v| v.as_string().map(str::to_owned));
        let kind = match product.as_deref() {
            Some(s) if s.starts_with("iPhone") => "iPhone",
            Some(s) if s.starts_with("iPad") => "iPad",
            _ => "unsupported_or_unknown",
        };
        if kind == "unsupported_or_unknown" {
            let _ = lockdown.stop_session().await;
            return Err("unsupported_device");
        }
        let version = lockdown.get_value(Some("ProductVersion"), None).await.ok()
            .and_then(|v| v.as_string().filter(|s| s.len() <= 20 && !s.is_empty() &&
                s.bytes().all(|b| b.is_ascii_digit() || b == b'.')).map(str::to_owned));
        let domain = Some("com.apple.mobile.wireless_lockdown");
        let wifi = lockdown.get_value(Some("EnableWifiConnections"), domain).await.ok()
            .and_then(|v| v.as_boolean().or_else(|| v.as_unsigned_integer().and_then(|i| match i {0=>Some(false),1=>Some(true),_=>None})));
        let support = lockdown.get_value(Some("SupportsWifi"), domain).await.ok()
            .and_then(|v| v.as_boolean().or_else(|| v.as_unsigned_integer().and_then(|i| match i {0=>Some(false),1=>Some(true),_=>None})));
        let advertised_name = lockdown.get_value(Some("BonjourFullServiceName"), domain).await.ok()
            .and_then(|v| v.as_string().filter(|s|!s.is_empty()&&s.len()<=512).map(|s| s.trim_end_matches('.').to_ascii_lowercase()));
        let matched = bonjour_candidates.as_ref().and_then(|items| advertised_name.as_ref().map(|name|items.contains(name)));
        let _ = lockdown.stop_session().await;
        println!("trusted_usb=true device_kind={} ios={} wifi_enabled={} wifi_supported={} bonjour_name_present={}",
            kind, version.as_deref().unwrap_or("unknown"),
            wifi.map(|v|if v {"true"} else {"false"}).unwrap_or("unknown"),
            support.map(|v|if v {"true"} else {"false"}).unwrap_or("unknown"), advertised_name.is_some());
        if bonjour_candidates.is_some(){println!("usb_bonjour_match={}",matched.map(|v|if v {"true"} else {"false"}).unwrap_or("unknown"));}
        Ok::<(), &str>(())
    }).await;
    match outcome { Ok(Ok(())) => {}, Ok(Err(code)) => println!("status={code}"), Err(_) => println!("status=timeout") }
}
