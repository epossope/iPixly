use ifoto_localsend::start_receiver;
use std::{
    io::{self, Write},
    path::PathBuf,
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;

#[tokio::main]
async fn main() {
    if let Err(e) = real_main().await {
        eprintln!("{e}");
        std::process::exit(1)
    }
}
async fn real_main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() == 1 && args[0] == "--help" {
        println!(
            "ifoto-localsend --receive <selected archive folder> --bind <private IPv4> [--announce]\nOpt-in TLS LocalSend receiver. Console approval for each offered batch. No auto-start."
        );
        return Ok(());
    }
    if !(args.len() == 4 || args.len() == 5)
        || args[0] != "--receive"
        || args[2] != "--bind"
        || (args.len() == 5 && args[4] != "--announce")
    {
        return Err("Use --help. No listener started.".into());
    }
    let ip = args[3]
        .parse::<std::net::Ipv4Addr>()
        .map_err(|e| e.to_string())?;
    if !ip.is_private() {
        return Err("Only explicit private IPv4 allowed".into());
    }
    let announce = args.len() == 5;
    println!(
        "Only the selected private IPv4 interface will be bound. Use a trusted LAN and firewall scope. Close iPixly before standalone receiving. Enter ENABLE-TRUSTED-LAN to confirm."
    );
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    if lines
        .next_line()
        .await
        .map_err(|e| e.to_string())?
        .as_deref()
        != Some("ENABLE-TRUSTED-LAN")
    {
        return Err("Not enabled".into());
    }
    let (tx, mut offers) = mpsc::channel(1);
    let receiver = start_receiver(PathBuf::from(&args[1]), ip, 53317, true, announce, tx).await?;
    println!(
        "LocalSend TLS receiver accepts new offers for 10 minutes; approved transfers finish; port {}, PIN {} (local display only), addresses {:?}. Ctrl+C closes.",
        receiver.port, receiver.pin, receiver.addresses
    );
    loop {
        if receiver.is_closed() {
            break;
        }
        tokio::select! {
         _=tokio::time::sleep(Duration::from_millis(250))=>{},
         _=tokio::signal::ctrl_c()=>break,
         offer=offers.recv()=>{
          let Some(offer)=offer else{break};
          println!("Offer from {:?}, fingerprint {:?}:",offer.alias,offer.sender_fingerprint);
          for f in &offer.files{println!("  {:?}: {} bytes{}",f.name,f.size,if f.sender_hash_present{" (sender SHA-256)"}else{" (local SHA-256 only)"});}
          print!("Type YES to approve this exact offer, any other input declines: ");let _=io::stdout().flush();
          let approve=tokio::select!{
            _=tokio::signal::ctrl_c()=>{drop(offer.approve);break;},
            r=tokio::time::timeout(Duration::from_secs(50),lines.next_line())=>matches!(r,Ok(Ok(Some(s))) if s=="YES"),
          };
          let _=offer.approve.send(if approve&&receiver.accepting_offers(){offer.files.into_iter().map(|f|f.id).collect()}else{Default::default()});
         }
        }
    }
    receiver.stop().await;
    println!("Receiver stopped.");
    Ok(())
}
