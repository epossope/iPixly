//! Read-only P0-A probe (ТЗ §2.2, спайк 0-A). Never writes to the phone,
//! never pairs on its own, never reads anything outside the media areas.
//!
//! `ifoto-probe list` — what usbmuxd sees right now (USB and Wi-Fi).
//! `ifoto-probe scan <udid>` — a short read-only inventory of the test set.

use idevice::IdeviceService;
use idevice::usbmuxd::{Connection, UsbmuxdAddr};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("list") | None => list().await,
        Some("scan") => match args.get(2) {
            Some(udid) => scan(udid).await,
            None => eprintln!("usage: ifoto-probe scan <udid>"),
        },
        Some(other) => eprintln!("unknown command {other:?}: use 'list' or 'scan <udid>'"),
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
