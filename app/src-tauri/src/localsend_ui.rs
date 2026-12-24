//! Explicitly armed, PIN-authenticated LocalSend receive; existing archive gate.
use crate::{importer::ImporterHandle, state::AppState};
use ifoto_localsend::{
    ArchiveWriteGate, PendingOffer, Received,
    discovery::{self, DiscoveryStatus},
    receiver_guard::ReceiverReservation,
    start_reserved_receiver_on_interface,
};
use serde::Serialize;
use sha2::{Digest,Sha256};
use ifoto_core::catalog::{Catalog,RecoveredOriginal};
use std::{
    collections::HashSet,
    net::Ipv4Addr,
    io::Read,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::mpsc;

struct SharedWriter {
    owner: Arc<ImporterHandle>,
    app: AppHandle,
    shared: Arc<Mutex<Active>>,
}
impl ArchiveWriteGate for SharedWriter {
    fn recover_exclusive(
        &self,
        job: Box<dyn FnOnce() -> Result<(), String> + Send>,
    ) -> Result<(), String> {
        if self.owner.stop.load(Ordering::Acquire) || self.owner.paused.load(Ordering::Acquire) {
            return Err("Очередь приостановлена. Сначала явно продолжите или завершите импорт.".into());
        }
        let _gate = self
            .owner
            .gate
            .try_lock()
            .map_err(|_| "Архив занят импортом. Дождитесь его завершения и повторите подключение.")?;
        if self.owner.stop.load(Ordering::Acquire) {
            return Err("Importer stopped".into());
        }
        job()
    }
    fn write_exclusive(
        &self,
        job: Box<dyn FnOnce() -> Result<Received, String> + Send>,
    ) -> Result<Received, String> {
        let result = (|| {
            if self.owner.stop.load(Ordering::Acquire) || self.owner.paused.load(Ordering::Acquire) {
                return Err("Импорт остановлен или приостановлен".into());
            }
            let _gate = self.owner.gate.try_lock().map_err(|_| "Архив занят импортом; повторите отправку")?;
            if self.owner.stop.load(Ordering::Acquire) || self.owner.paused.load(Ordering::Acquire) {
                return Err("Импорт остановлен или приостановлен".into());
            }
            job()
        })();
        if let Ok(mut g) = self.shared.lock() {
            match &result {
                Ok(received) => {
                    g.status.received_files = g.status.received_files.saturating_add(1);
                    g.status.received_bytes = g.status.received_bytes.saturating_add(received.size);
                    let _ = self.app.emit("import:localsend", received.size);
                }
                Err(why) => {
                    g.status.failed_files = g.status.failed_files.saturating_add(1);
                    g.status.error = Some(transfer_error(why).into());
                }
            }
        }
        result
    }
}
#[derive(Clone, Serialize, Default)]
pub struct LocalSendStatus {
    active: bool,
    starting: bool,
    accepting_offers: bool,
    transferring: bool,
    address: Option<String>,
    pin: Option<String>,
    expires_seconds: u64,
    accepted_files: u64,
    received_files: u64,
    received_bytes: u64,
    failed_files: u64,
    error: Option<String>,
    discovery: String,
}
struct Active {
    status: LocalSendStatus,
    deadline: Option<Instant>,
    stop: Arc<AtomicBool>,
    discovery: Option<DiscoveryStatus>,
}
impl Default for Active {
    fn default() -> Self {
        Self {
            status: LocalSendStatus::default(),
            deadline: None,
            stop: Arc::new(AtomicBool::new(false)),
            discovery: None,
        }
    }
}
#[derive(Default)]
pub struct LocalSendState(Arc<Mutex<Active>>);
/// Call under the AppState archive mutex before replacing its archive/importer.
/// The start path claims `starting` while holding that same archive mutex.
pub(crate) fn archive_switch_blocked(app: &AppHandle) -> bool {
    app.try_state::<LocalSendState>().map_or(true, |state| {
        state.0.lock().map_or(true, |g| g.status.active || g.status.starting)
    })
}
fn transfer_error(why: &str) -> &'static str {
    if why.contains("room") || why.contains("space") { "Недостаточно места для файла. Освободите место и отправьте повторно." }
    else if why.contains("media container") { "Формат файла не подтверждён. Отправьте оригинал фото или видео." }
    else if why.contains("checksum") || why.contains("Incomplete") || why.contains("Too many bytes") { "Файл получен не полностью или не прошёл проверку. Повторите отправку." }
    else if why.contains("приостановлен") || why.contains("занят") { "Очередь приостановлена или архив занят. Повторите отправку после освобождения архива." }
    else { "Файл не сохранён. Проверьте соединение, очередь и место в архиве, затем повторите отправку." }
}
fn automatic_selection(offer: &PendingOffer, armed: bool) -> HashSet<String> {
    // The transport has already validated every bounded ID/name/size/format
    // offer, and the event proves the actual configured PIN was accepted.
    if !armed || !offer.pin_verified || offer.approve.is_closed() { return HashSet::new(); }
    offer.files.iter().map(|f| f.id.clone()).collect()
}
#[tauri::command]
pub fn localsend_status(state: State<'_, LocalSendState>) -> Result<LocalSendStatus, String> {
    let g = state.0.lock().map_err(|_| "Status unavailable")?;
    let mut out = g.status.clone();
    out.discovery = g
        .discovery
        .as_ref()
        .map(|d| d.label())
        .unwrap_or("disabled")
        .into();
    out.expires_seconds = g
        .deadline
        .map(|d| d.saturating_duration_since(Instant::now()).as_secs())
        .unwrap_or(0);
    out.accepting_offers = out.active
        && g.deadline.is_some_and(|d| Instant::now() < d)
        && !g.stop.load(Ordering::Acquire);
    if !out.accepting_offers {
        out.pin = None;
    }
    Ok(out)
}
#[derive(Serialize)]
pub struct LanInterfaceDto {
    ip: String,
    label: String,
    kind: String,
}
#[tauri::command]
pub async fn localsend_interfaces() -> Result<Vec<LanInterfaceDto>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        discovery::local_interfaces().map(|rows| {
            rows.into_iter()
                .map(|v| LanInterfaceDto {
                    ip: v.ip.to_string(),
                    label: v.label,
                    kind: v.kind.into(),
                })
                .collect()
        })
    })
    .await
    .map_err(|_| "Сетевые адаптеры недоступны".to_string())?
}
#[tauri::command]
pub async fn localsend_start(
    app: AppHandle,
    archive: State<'_, Mutex<AppState>>,
    wifi: State<'_, LocalSendState>,
    ip: String,
    announce: bool,
) -> Result<(), String> {
    let ip = ip
        .parse::<Ipv4Addr>()
        .map_err(|_| "Укажите IPv4 адрес компьютера, например 192.168.1.20")?;
    if !ip.is_private() {
        return Err("Допустим только частный IPv4 адрес".into());
    }
    let selected = tauri::async_runtime::spawn_blocking(move || discovery::select_interface(ip))
        .await
        .map_err(|_| "Сетевой адаптер недоступен".to_string())??;
    let shared = wifi.0.clone();
    // Atomic with archive switching: hold archive mutex then receiver state
    // while capturing the exact archive/grant and marking startup.
    let (root, metadata, owner, stop) = {
        let a = archive.lock().map_err(|_| "Архив недоступен")?;
        let archive = a.archive.as_ref().ok_or("Выберите архив")?;
        let owner = a.importer.as_ref().ok_or("Архив не открыт")?.clone();
        if owner.resetting.load(Ordering::Acquire)||archive.jobs.cancellation_requested().map_err(|e|e.to_string())?{return Err("Очередь завершается. Дождитесь остановки и включите приём снова.".into())}
        let mut g = shared.lock().map_err(|_| "Status unavailable")?;
        if g.status.active || g.status.starting {
            return Err("Приём уже запущен".into());
        }
        *g = Active::default();
        g.status.starting = true;
        (archive.root.clone(), archive.meta.clone(), owner, g.stop.clone())
    };
    let result:Result<(),String>=async{
        let reservation=ReceiverReservation::acquire()?;
        if stop.load(Ordering::Acquire)||owner.stop.load(Ordering::Acquire){return Err("Архив закрыт или запуск отменён".into())}
        let (tx,mut rx)=mpsc::channel(1);
        let shared_writer=Arc::new(SharedWriter{owner:owner.clone(),app:app.clone(),shared:shared.clone()});
        let receiver=start_reserved_receiver_on_interface(root,metadata,selected,53317,true,announce,tx,shared_writer,reservation).await?;
        if stop.load(Ordering::Acquire)||owner.stop.load(Ordering::Acquire){receiver.stop().await;return Err("Receiver start cancelled".into())}
        let deadline=receiver.offer_deadline();
        {
            let mut g=shared.lock().map_err(|_|"Status unavailable")?;
            g.status=LocalSendStatus{active:true,accepting_offers:true,address:Some(format!("{ip}:{}",receiver.port)),pin:Some(receiver.pin.clone()),..Default::default()};
            g.deadline=Some(deadline);g.discovery=Some(receiver.discovery_status.clone());
        }
        let lifecycle=shared.clone();
        tauri::async_runtime::spawn(async move{
            loop{
                if stop.load(Ordering::Acquire)||owner.stop.load(Ordering::Acquire)||receiver.is_closed(){break}
                if let Ok(mut g)=lifecycle.lock(){
                    g.status.accepting_offers=receiver.accepting_offers(); g.status.transferring=receiver.transfer_active();
                    if !g.status.accepting_offers{g.status.pin=None;}
                }
                tokio::select! {
                    offer=rx.recv()=>{
                        let Some(offer)=offer else{break};
                        if let Ok(mut g)=lifecycle.lock(){
                            let armed=receiver.accepting_offers() && g.status.active
                                && !stop.load(Ordering::Acquire) && !owner.stop.load(Ordering::Acquire)
                                && !owner.paused.load(Ordering::Acquire) && owner.gate.try_lock().is_ok();
                            let ids=automatic_selection(&offer,armed);
                            let count=ids.len() as u64;
                            if count == 0 {
                                g.status.error=Some("Отправление не принято. Проверьте PIN, состояние очереди и окно приёма.".into());
                            }
                            if offer.approve.send(ids).is_ok() && count>0 {
                                g.status.accepted_files=count;
                                g.status.received_files=0;
                                g.status.received_bytes=0;
                                g.status.failed_files=0;
                                g.status.error=None;
                            }
                        }
                    },
                    _=tokio::time::sleep(Duration::from_millis(250))=>{}
                }
            }
            if let Ok(mut g)=lifecycle.lock(){
                g.status.pin=None;
            }
            receiver.stop().await;
            if let Ok(mut g)=lifecycle.lock(){g.status.active=false;g.status.starting=false;g.status.accepting_offers=false;g.status.transferring=false;g.status.pin=None;g.status.address=None;g.deadline=None;g.discovery=None;}
        });
        Ok(())
    }.await;
    if let Err(ref e) = result {
        if let Ok(mut g) = shared.lock() {
            *g = Active::default();
            g.status.error = Some(e.clone());
        }
    }
    result
}
#[tauri::command]
pub fn localsend_stop(state: State<'_, LocalSendState>) -> Result<(), String> {
    let g = state.0.lock().map_err(|_| "Status unavailable")?;
    g.stop.store(true, Ordering::Release);
    Ok(())
}
/// Hash exactly one explicitly selected old deterministic LocalSend path, while
/// holding the checked ordinary file and all ancestors. The digest in a filename
/// is not authority by itself. No other file or legacy profile is read.
fn verify_legacy_item(root:&Path,row:&crate::folder_browse::BrowseRow,stop:&AtomicBool,browse_cancel:&AtomicBool)->Result<(RecoveredOriginal,Vec<std::fs::File>),String>{
    let (expected,ext,video)=ifoto_localsend::legacy_candidate(&row.rel).ok_or("Этот файл не относится к проверяемой структуре импорта Wi-Fi")?;
    if row.size==0 || row.size>16*1024*1024*1024 {return Err("Недопустимый размер файла".into())}
    let (_path,mut holds)=crate::folder_browse::checked_browse_path(root,&row.rel).ok_or("Файл изменился или недоступен")?;
    let mut file=holds.pop().ok_or("Не удалось открыть файл")?;
    let before=file.metadata().map_err(|_|"Файл недоступен")?;
    let modified=before.modified().ok();
    if before.len()!=row.size || modified.is_none() || modified!=row.modified {return Err("Файл изменился. Обновите медиатеку.".into())}
    let started=Instant::now();
    let mut sha=Sha256::new();let mut bytes=0u64;let mut buf=[0u8;128*1024];let mut header=Vec::with_capacity(64);
    loop{
        if stop.load(Ordering::Acquire)||browse_cancel.load(Ordering::Acquire){return Err("Архив изменён".into())}
        if started.elapsed()>Duration::from_secs(120){return Err("Проверка файла заняла слишком много времени".into())}
        let n=file.read(&mut buf).map_err(|_|"Не удалось прочитать файл")?;
        if n==0{break}
        bytes=bytes.checked_add(n as u64).ok_or("Неверный размер")?;
        if bytes>row.size{return Err("Файл изменился".into())}
        if header.len()<64{header.extend_from_slice(&buf[..n.min(64-header.len())]);}
        sha.update(&buf[..n]);
    }
    let after=file.metadata().map_err(|_|"Файл недоступен")?;
    let actual=sha.finalize().iter().map(|b|format!("{b:02x}")).collect::<String>();
    if bytes!=row.size || after.len()!=row.size || after.modified().ok()!=modified || actual!=expected || !ifoto_localsend::media_header_matches(ext,&header,bytes){
        return Err("Файл не соответствует проверенному имени/формату. Он остаётся обычным файлом папки.".into())
    }
    holds.push(file);
    Ok((RecoveredOriginal{rel_path:row.rel.clone(),size:bytes,sha256:actual,is_video:video},holds))
}
fn register_verified_legacy(catalog:&mut Catalog,verified:&RecoveredOriginal)->Result<i64,String>{
    // Existing recovery transaction is metadata-only: exact path/hash conflicts
    // fail closed, duplicate elsewhere never transfers or overwrites tags/flags.
    let counts=catalog.recover_originals(std::slice::from_ref(verified)).map_err(|e|e.to_string())?;
    if counts.conflicts>0{return Err("Путь уже связан с другим оригиналом. Ничего не изменено.".into())}
    if counts.duplicates>0{return Err("Эти байты уже есть в медиатеке по другому пути. Дубликат не зарегистрирован.".into())}
    catalog.find_resource_by_hash(&verified.sha256).map_err(|e|e.to_string())?
        .filter(|r|r.rel_path.replace('\\',"/")==verified.rel_path && r.size==verified.size && r.asset_id>0)
        .map(|r|r.asset_id).ok_or("Не удалось подтвердить запись в каталоге".into())
}
#[tauri::command]
pub async fn localsend_register_browse_item(app:AppHandle,archive_path:String,browse_session:u64,asset_id:i64,rel_path:String)->Result<i64,String>{
    if asset_id>=0 || ifoto_localsend::legacy_candidate(&rel_path).is_none(){return Err("Недоступное действие".into())}
    let (root,row,owner,browse_cancel)={
        let state=app.try_state::<Mutex<AppState>>().ok_or("Архив недоступен")?;
        let g=state.lock().map_err(|_|"Архив недоступен")?;
        let a=g.archive.as_ref().filter(|a|a.root.to_string_lossy()==archive_path&&a.browse.session==browse_session).ok_or("Архив или список изменён")?;
        let row=a.browse.lookup(asset_id,&rel_path).ok_or("Файл не принадлежит текущему списку")?;
        (a.root.clone(),row,g.importer.as_ref().ok_or("Архив недоступен")?.clone(),a.browse.cancel_flag())
    };
    tauri::async_runtime::spawn_blocking(move||{
        let _gate=owner.gate.try_lock().map_err(|_|"Архив занят импортом. Повторите после окончания файла.")?;
        let (verified,_holds)=verify_legacy_item(&root,&row,&owner.stop,&browse_cancel)?;
        let state=app.try_state::<Mutex<AppState>>().ok_or("Архив недоступен")?;
        let mut g=state.lock().map_err(|_|"Архив недоступен")?;
        if owner.stop.load(Ordering::Acquire)||browse_cancel.load(Ordering::Acquire)||!g.importer.as_ref().is_some_and(|w|Arc::ptr_eq(w,&owner)){return Err("Архив изменён".into())}
        let a=g.archive.as_mut().filter(|a|a.root==root&&a.browse.session==browse_session&&a.browse.lookup(asset_id,&rel_path).is_some()).ok_or("Архив или список изменён")?;
        register_verified_legacy(&mut a.catalog,&verified)
    }).await.map_err(|_|"Проверка файла прервана".to_string())?
}
// Retain the former IPC registration for older frontend callers, but no
// manual acceptance path exists in an explicitly armed PIN-only session.
#[tauri::command]
pub fn localsend_decide() -> Result<(), String> {
    Err("Приём управляется кнопкой подключения и PIN текущего сеанса".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn automatic_selection_needs_armed_session_and_verified_pin() {
        let (approve, answer) = tokio::sync::oneshot::channel();
        let mut offer = PendingOffer {
            session_id: "fixture".into(),
            alias: "Fixture".into(),
            sender_fingerprint: None,
            pin_verified: false,
            files: vec![ifoto_localsend::OfferFile {
                id: "1".into(), name: "test.jpg".into(), size: 5, sender_hash_present: false,
            }], approve,
        };
        assert!(automatic_selection(&offer, true).is_empty());
        offer.pin_verified = true;
        assert!(automatic_selection(&offer, false).is_empty());
        assert_eq!(automatic_selection(&offer, true), HashSet::from(["1".into()]));
        drop(answer);
        assert!(automatic_selection(&offer, true).is_empty());
    }
    #[test]
    fn one_old_localsend_file_recovers_without_touching_other_files_or_flags(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("imported/localsend")).unwrap();
        let bytes=b"\xff\xd8\xffsynthetic";
        let digest=Sha256::digest(bytes).iter().map(|b|format!("{b:02x}")).collect::<String>();
        let rel=format!("imported/localsend/{digest}.jpg");let path=root.join(&rel);
        std::fs::write(&path,bytes).unwrap();
        let other=root.join("ordinary.jpg");std::fs::write(&other,b"other").unwrap();
        let row=crate::folder_browse::BrowseRow{id:-1,rel:rel.clone(),size:bytes.len() as u64,modified:std::fs::metadata(&path).unwrap().modified().ok(),file_identity:None,is_video:false};
        let no=AtomicBool::new(false);
        let (verified,holds)=verify_legacy_item(&root,&row,&no,&no).unwrap();
        let meta=tempfile::tempdir().unwrap();let mut cat=Catalog::open(&meta.path().join("catalog.db")).unwrap();
        let id=register_verified_legacy(&mut cat,&verified).unwrap();assert!(id>0);cat.set_favorite(id,true).unwrap();cat.set_hidden(id,true).unwrap();
        assert_eq!(register_verified_legacy(&mut cat,&verified).unwrap(),id);
        let row2=cat.library().unwrap().remove(0);assert!(row2.favorite&&row2.hidden);assert_eq!(row2.rel_path,rel);
        assert_eq!(std::fs::read(&other).unwrap(),b"other");drop(holds);
        // Same-length modified bytes at an honest-looking hash filename are rejected.
        std::fs::write(&path,b"\xff\xd8\xffsynthetiX").unwrap();
        let bad=crate::folder_browse::BrowseRow{modified:std::fs::metadata(&path).unwrap().modified().ok(),..row};
        assert!(verify_legacy_item(&root,&bad,&no,&no).is_err());assert_eq!(cat.library().unwrap().len(),1);
    }
}
