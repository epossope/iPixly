//! Opt-in native Apple autoimport. One background device at a time; each
//! candidate is bound to its own physical archive and existing queue/storage.
//! No new pairing, no plaintext, no phone deletion, no cloud, no UI-thread I/O.
use crate::{
    commands,
    importer::{self, ImporterHandle, Outcome},
    state::AppState,
    usb::{UsbCursor, UsbFile},
    usb_session::UsbSessionState,
    wifi_apple_probe::{self, ApprovedDevice, lan},
};
use ifoto_core::{
    apple_archive_bindings::{ArchiveGuard, BindingRecord, Enrollment, Registry},
    apple_metadata::PhotoIndex,
    catalog::Catalog,
    jobs::JobManager,
    store::Store,
};
use crate::lan_interfaces::{self as discovery, LanInterface};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::sync::watch;

const NORMAL: Duration = Duration::from_secs(30 * 60);
const WAIT: Duration = Duration::from_secs(5 * 60);
const ARRIVAL: Duration = Duration::from_secs(120);
const FULL: Duration = Duration::from_secs(6 * 60 * 60);
const BATCH_FILES: usize = 32;
const BATCH_TIME: Duration = Duration::from_secs(180);

#[derive(Clone, Serialize)]
pub(crate) struct CardDto {
    id: String,
    label: String,
    archive: String,
    enabled: bool,
    phase: String,
    detail: Option<String>,
    last_sync: Option<String>,
    queued: usize,
}
#[derive(Serialize)]
pub(crate) struct StatusDto {
    devices: Vec<CardDto>,
    can_enroll: bool,
    available: bool,
    reason: Option<String>,
}
struct Candidate {
    f: UsbFile,
    uuid: Option<String>,
}
struct ScanCache {
    index: PhotoIndex,
    revision: lan::CatalogRevision,
    cursor: Option<UsbCursor>,
    pending: VecDeque<Candidate>,
    page_last: bool,
    complete: bool,
    last_full: Option<Instant>,
    recent_only: bool,
    missing: usize,
}
struct Entry {
    due: Instant,
    phase: &'static str,
    detail: Option<&'static str>,
    queued: usize,
    force: bool,
    cache: Option<ScanCache>,
    cancel: Option<watch::Sender<bool>>,
    active_archive: Option<PathBuf>,
}
impl Entry {
    fn new() -> Self {
        Self {
            due: Instant::now() + ARRIVAL,
            phase: "waiting",
            detail: None,
            queued: 0,
            force: false,
            cache: None,
            cancel: None,
            active_archive: None,
        }
    }
}
#[derive(Default)]
struct RuntimeState {
    entries: HashMap<String, Entry>,
    setup_needed: bool,
}
#[derive(Clone, Default)]
pub(crate) struct AutoState {
    inner: Arc<Mutex<RuntimeState>>,
    stop: Arc<AtomicBool>,
    enrolling: Arc<AtomicBool>,
    suspended: Arc<AtomicBool>,
}
/// Prevent a new background job while a native archive switch/installer is
/// in progress. Dropping the guard resumes scheduling, not device enrollment.
pub(crate) struct Inhibit(Arc<AtomicBool>);
impl Drop for Inhibit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
impl AutoState {
    pub(crate) fn busy(&self) -> bool {
        self.enrolling.load(Ordering::Acquire)
            || self
                .inner
                .lock()
                .map(|g| g.entries.values().any(|e| e.cancel.is_some()))
                .unwrap_or(true)
    }
    pub(crate) fn inhibit_if_idle(&self) -> Result<Inhibit, String> {
        let g = self.inner.lock().map_err(|_| "Автоимпорт недоступен")?;
        if self.enrolling.load(Ordering::Acquire)
            || g.entries.values().any(|e| e.cancel.is_some())
            || self.suspended.swap(true, Ordering::AcqRel)
        {
            return Err("Дождитесь завершения автоимпорта iPhone".into());
        }
        Ok(Inhibit(self.suspended.clone()))
    }
    pub(crate) fn inhibit_switch(
        &self,
        old: Option<&Path>,
        target: &Path,
    ) -> Result<Inhibit, String> {
        let g = self.inner.lock().map_err(|_| "Автоимпорт недоступен")?;
        if self.suspended.swap(true, Ordering::AcqRel) {
            return Err("Дождитесь завершения предыдущего действия".into());
        }
        for e in g.entries.values() {
            if e.active_archive
                .as_deref()
                .is_some_and(|p| p == target || old == Some(p))
            {
                if let Some(s) = &e.cancel {
                    s.send_replace(true);
                }
            }
        }
        Ok(Inhibit(self.suspended.clone()))
    }
    pub(crate) fn active_for_switch(&self, old: Option<&Path>, target: &Path) -> bool {
        self.inner
            .lock()
            .map(|g| {
                g.entries.values().any(|e| {
                    e.cancel.is_some()
                        && e.active_archive
                            .as_deref()
                            .is_some_and(|p| p == target || old == Some(p))
                })
            })
            .unwrap_or(true)
    }
    pub(crate) fn inhibit_close(&self) -> Result<Inhibit, String> {
        let g = self.inner.lock().map_err(|_| "Автоимпорт недоступен")?;
        if self.suspended.swap(true, Ordering::AcqRel) {
            return Err("Дождитесь завершения предыдущего действия".into());
        }
        for e in g.entries.values() {
            if let Some(s) = &e.cancel {
                s.send_replace(true);
            }
        }
        Ok(Inhibit(self.suspended.clone()))
    }
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(g) = self.inner.lock() {
            for e in g.entries.values() {
                if let Some(s) = &e.cancel {
                    s.send_replace(true);
                }
            }
        }
    }
}
struct EnrollGuard(Arc<AtomicBool>);
impl Drop for EnrollGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
fn main_only(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("Настройка доступна только в главном окне".into())
    }
}
fn registry_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(commands::installation_data(app)?.join("apple-archive-bindings.db"))
}
fn read_records(app: &AppHandle) -> Result<Vec<BindingRecord>, String> {
    let p = registry_path(app)?;
    if !p.exists() {
        return Ok(Vec::new());
    }
    Registry::open(&p)
        .map_err(|_| "Настройки синхронизации недоступны".to_string())?
        .records()
        .map_err(|_| "Настройки синхронизации недоступны".into())
}
fn network_key(lan: &LanInterface) -> Option<[u8; 32]> {
    let (adapter, profile) = lan.network_identity();
    if adapter.is_empty() || profile.is_empty() {
        return None;
    }
    let mut h = Sha256::new();
    h.update(b"iPixly private network v1\0");
    h.update((adapter.len() as u64).to_le_bytes());
    h.update(adapter.as_bytes());
    h.update(profile.as_bytes());
    Some(h.finalize().into())
}
fn select_lan(ip: Option<&str>) -> Result<LanInterface, String> {
    let mut rows = discovery::local_interfaces()?
        .into_iter()
        .filter(|r| ip.is_none_or(|s| r.ip.to_string() == s) && network_key(r).is_some());
    let one = rows.next().ok_or("Подключите ПК к домашней сети")?;
    if rows.next().is_some() {
        return Err("Выберите домашнюю сеть".into());
    }
    Ok(one)
}
fn bound_lan(key: [u8; 32]) -> Result<LanInterface, String> {
    let mut rows = discovery::local_interfaces()?
        .into_iter()
        .filter(|r| network_key(r) == Some(key));
    let one = rows.next().ok_or("Ожидаем домашнюю сеть")?;
    if rows.next().is_some() {
        return Err("Домашняя сеть изменилась".into());
    }
    Ok(one)
}
fn status(app: &AppHandle, auto: &AutoState) -> StatusDto {
    let records = match read_records(app) {
        Ok(r) => r,
        Err(e) => {
            return StatusDto {
                devices: vec![],
                can_enroll: false,
                available: false,
                reason: Some(e),
            };
        }
    };
    let can_enroll = app
        .state::<Mutex<AppState>>()
        .lock()
        .ok()
        .is_some_and(|s| s.archive.is_some() && s.importer.is_some())
        && !auto.enrolling.load(Ordering::Acquire);
    let rt = auto.inner.lock().ok();
    let setup = rt.as_ref().is_some_and(|g| g.setup_needed);
    let devices = records
        .into_iter()
        .map(|r| {
            let e = rt.as_ref().and_then(|g| g.entries.get(&r.token));
            let phase = if !r.enabled {
                "paused"
            } else {
                e.map(|v| v.phase).unwrap_or("waiting")
            };
            CardDto {
                id: r.token,
                label: r.label,
                archive: r.archive.to_string_lossy().into_owned(),
                enabled: r.enabled,
                phase: phase.into(),
                detail: if !r.enabled {
                    None
                } else {
                    e.and_then(|v| v.detail).map(str::to_owned)
                },
                last_sync: r.last_sync,
                queued: e.map(|v| v.queued).unwrap_or(0),
            }
        })
        .collect();
    StatusDto {
        devices,
        can_enroll,
        available: !setup,
        reason: setup.then(|| "Установите Apple Devices и подключите iPhone кабелем".into()),
    }
}
#[tauri::command]
pub(crate) fn apple_auto_status(
    app: AppHandle,
    window: WebviewWindow,
    auto: State<'_, AutoState>,
) -> Result<StatusDto, String> {
    main_only(&window)?;
    Ok(status(&app, &auto))
}
#[tauri::command]
pub(crate) fn apple_auto_open_setup(
    window: WebviewWindow,
    auto: State<'_, AutoState>,
) -> Result<(), String> {
    main_only(&window)?;
    let base = std::env::var_os("SystemRoot").ok_or("Windows не найден")?;
    std::process::Command::new(PathBuf::from(base).join("explorer.exe"))
        .arg("https://support.apple.com/en-ca/118290")
        .spawn()
        .map_err(|_| "Не удалось открыть инструкцию Apple")?;
    if let Ok(mut g) = auto.inner.lock() {
        g.setup_needed = false;
    }
    Ok(())
}
#[tauri::command]
pub(crate) async fn apple_auto_enroll(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Mutex<AppState>>,
    sessions: State<'_, UsbSessionState>,
    auto: State<'_, AutoState>,
    lan_ip: Option<String>,
) -> Result<StatusDto, String> {
    main_only(&window)?;
    if auto.suspended.load(Ordering::Acquire) || auto.enrolling.swap(true, Ordering::AcqRel) {
        return Err("Подключение уже настраивается".into());
    }
    let _enrolling = EnrollGuard(auto.enrolling.clone());
    let (root, meta, worker, selection) = {
        let s = state.lock().map_err(|_| "Медиатека недоступна")?;
        let a = s.archive.as_ref().ok_or("Сначала выберите архив")?;
        let w = s.importer.as_ref().ok_or("Архив недоступен")?.clone();
        (
            a.root.clone(),
            a.meta.clone(),
            w.clone(),
            sessions.wifi_selection(&w).ok(),
        )
    };
    let actual = select_lan(lan_ip.as_deref().filter(|s| !s.is_empty()))?;
    let key = network_key(&actual).ok_or("Домашняя сеть недоступна")?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let msg = format!(
        "Разрешить iPixly автоматически сохранять новые фото и видео этого iPhone в выбранную папку?\n\n{}\n\nПодключите и разблокируйте телефон по USB; при необходимости подтвердите доверие на iPhone. iPixly включит штатное подключение Apple по Wi-Fi. Оригиналы никогда не удаляются. Автоимпорт можно отключить в любой момент.",
        root.display()
    );
    app.dialog()
        .message(msg)
        .title("iPixly — подключить iPhone")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::YesNo)
        .parent(&window)
        .show(move |ok| {
            let _ = tx.send(ok);
        });
    if !tokio::time::timeout(Duration::from_secs(90), rx)
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or(false)
    {
        return Err("Подключение отменено".into());
    }
    {
        let s = state.lock().map_err(|_| "Медиатека недоступна")?;
        if !s.importer.as_ref().is_some_and(|w| Arc::ptr_eq(w, &worker))
            || s.archive
                .as_ref()
                .is_none_or(|a| a.root != root || a.meta != meta)
        {
            return Err("Архив изменился. Повторите настройку".into());
        }
    }
    let data = commands::installation_data(&app)?;
    let reg_path = registry_path(&app)?;
    let io_gate = sessions.io_gate();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _gate = worker
            .gate
            .try_lock()
            .map_err(|_| "Дождитесь завершения текущего файла")?;
        let _io = io_gate
            .try_lock()
            .map_err(|_| "Дождитесь завершения просмотра USB")?;
        if worker.stop.load(Ordering::Acquire)
            || selection
                .as_ref()
                .is_some_and(|s| s.replaced.load(Ordering::Acquire))
        {
            return Err("Архив или iPhone изменился".to_string());
        }
        let guard = ArchiveGuard::open(&root).map_err(binding_error)?;
        let checked = ifoto_core::metadata::existing_install_metadata(guard.root(), &data)
            .map_err(|_| "Каталог архива недоступен")?;
        if checked != meta {
            return Err("Архив изменился".into());
        }
        let catalog =
            Catalog::open(&meta.join("catalog.db")).map_err(|_| "Каталог архива недоступен")?;
        let jobs = JobManager::open(&meta.join("queue.db")).map_err(|_| "Очередь недоступна")?;
        let fresh =
            discovery::select_interface(actual.ip).map_err(|_| "Домашняя сеть изменилась")?;
        if fresh != actual {
            return Err("Домашняя сеть изменилась".into());
        }
        let trusted = lan::TrustedLan::from_verified_adapter(actual.ip, actual.prefix, true)
            .map_err(|_| "Домашняя сеть недоступна")?;
        let rt = crate::usb::runtime()?;
        let enrollment = rt.block_on(async {
            let (_sender, cancel) = lan::Cancel::channel();
            let approved = if let Some(s) = &selection {
                ApprovedDevice::from_existing_trusted_usb_selection(&s.device, true)
            } else {
                wifi_apple_probe::unique_approved_usb().await
            }
            .map_err(|e| enroll_error(e))?;
            lan::enroll_for_auto(&approved, trusted, &cancel)
                .await
                .map_err(|e| enroll_error(e))
        })?;
        if worker.stop.load(Ordering::Acquire)
            || selection
                .as_ref()
                .is_some_and(|s| s.replaced.load(Ordering::Acquire))
        {
            return Err("Архив или iPhone изменился".into());
        }
        let device = Enrollment::from_verified_usb(
            enrollment.udid(),
            enrollment.certificate_sha256(),
            &enrollment.bonjour_full_service_name(),
        )
        .map_err(binding_error)?;
        let mut reg = Registry::open(&reg_path).map_err(binding_error)?;
        reg.bind_named(&device, &guard, &catalog, &jobs, enrollment.label(), key)
            .map_err(binding_error)?;
        Ok::<(), String>(())
    })
    .await
    .map_err(|_| "Не удалось настроить подключение")?;
    match result {
        Ok(()) => {
            if let Ok(mut r) = auto.inner.lock() {
                r.setup_needed = false;
            }
            Ok(status(&app, &auto))
        }
        Err(e) => {
            if e.contains("Apple Devices") {
                if let Ok(mut r) = auto.inner.lock() {
                    r.setup_needed = true;
                }
            }
            Err(e)
        }
    }
}
fn binding_error(e: &str) -> String {
    match e {
        "archive_reserved_for_other_device" | "archive_contains_another_apple_device" => {
            "Этот архив относится к другому iPhone. Выберите отдельную папку."
        }
        "device_already_bound_to_other_archive" => "Этот iPhone уже привязан к другой папке.",
        "device_trust_changed_reenrollment_required" => {
            "Доверие к iPhone изменилось. Подключите телефон кабелем."
        }
        "autoimport_disabled" => "Синхронизация выключена",
        _ => "Архив или настройки подключения недоступны",
    }
    .into()
}
fn enroll_error(e: &str) -> String {
    if e.contains("daemon")
        || e.contains("No existing Apple trust record")
        || e.contains("usbmux")
        || e.contains("Apple Devices")
    {
        "Нужен официальный Apple Devices и доверенное USB-подключение".into()
    } else if e.contains("Select one") || e.contains("Ambiguous") {
        "Подключите один iPhone или выберите нужный на вкладке USB".into()
    } else if e.contains("Wi-Fi disabled")
        || e.contains("Wi-Fi unsupported")
        || e.contains("rejected")
    {
        "В Apple Devices включите показ iPhone по Wi-Fi и повторите".into()
    } else {
        "Подключите и разблокируйте iPhone по USB, подтвердите доверие".into()
    }
}
#[tauri::command]
pub(crate) fn apple_auto_set_enabled(
    app: AppHandle,
    window: WebviewWindow,
    auto: State<'_, AutoState>,
    id: String,
    enabled: bool,
) -> Result<StatusDto, String> {
    main_only(&window)?;
    let p = registry_path(&app)?;
    if !p.exists() {
        return Err("iPhone не найден".into());
    }
    let reg = Registry::open(&p).map_err(binding_error)?;
    reg.set_enabled_token(&id, enabled).map_err(binding_error)?;
    if let Ok(mut g) = auto.inner.lock() {
        let e = g.entries.entry(id).or_insert_with(Entry::new);
        if !enabled {
            if let Some(s) = &e.cancel {
                s.send_replace(true);
            }
            e.phase = "paused";
            e.cache = None;
            e.queued = 0;
        } else {
            e.phase = "waiting";
            e.detail = None;
            e.due = Instant::now() + ARRIVAL;
        }
    }
    Ok(status(&app, &auto))
}
#[tauri::command]
pub(crate) fn apple_auto_sync_now(
    app: AppHandle,
    window: WebviewWindow,
    auto: State<'_, AutoState>,
    id: String,
) -> Result<StatusDto, String> {
    main_only(&window)?;
    if !read_records(&app)?
        .iter()
        .any(|r| r.token == id && r.enabled)
    {
        return Err("Включите синхронизацию для этого iPhone".into());
    }
    if let Ok(mut g) = auto.inner.lock() {
        let e = g.entries.entry(id).or_insert_with(Entry::new);
        if e.cancel.is_none() {
            e.due = Instant::now();
            e.force = true;
            e.phase = "waiting";
            e.detail = Some("Проверка поставлена в очередь");
        }
    }
    Ok(status(&app, &auto))
}

fn report(
    auto: &AutoState,
    id: &str,
    phase: &'static str,
    detail: Option<&'static str>,
    queued: usize,
) {
    if let Ok(mut g) = auto.inner.lock() {
        if let Some(e) = g.entries.get_mut(id) {
            e.phase = phase;
            e.detail = detail;
            e.queued = queued;
        }
    }
}
fn idle(worker: Option<&ImporterHandle>, jobs: &JobManager) -> bool {
    if worker.is_some_and(|w| {
        w.paused.load(Ordering::Acquire)
            || w.stop.load(Ordering::Acquire)
            || w.resetting.load(Ordering::Acquire)
    }) {
        return false;
    }
    if jobs.is_paused() || jobs.cancellation_requested().unwrap_or(true) {
        return false;
    }
    jobs.queue_summary().is_ok_and(|q| {
        q.copying == 0 && q.verifying == 0 && q.queued == 0 && q.discovered == 0 && q.paused == 0
    })
}
fn inactive_lease(meta: &Path) -> Result<File, String> {
    let p = meta.join("import-worker.lock");
    let info = std::fs::symlink_metadata(&p).map_err(|_| "Архив закрыт")?;
    if !info.is_file()
        || info.file_type().is_symlink()
        || p.canonicalize().ok().as_ref() != Some(&p)
    {
        return Err("Архив недоступен".into());
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&p)
        .map_err(|_| "Архив недоступен")?;
    file.try_lock().map_err(|_| "Архив занят")?;
    Ok(file)
}
#[derive(PartialEq, Eq, Debug)]
enum Previous {
    New,
    Present,
    Missing,
}
fn verified_old(
    catalog: &Catalog,
    store: &Store,
    jobs: &JobManager,
    device: &str,
    c: &Candidate,
    update_meta: bool,
) -> Result<Previous, String> {
    let f = &c.f;
    let known = jobs
        .apple_observed_hash(
            device,
            &f.path,
            &f.rel,
            f.size,
            f.modified,
            c.uuid.as_deref(),
        )
        .map_err(|_| "Очередь недоступна")?;
    let (sha, legacy) = if let Some(sha) = known {
        (sha, false)
    } else {
        let Some(sha) = jobs
            .legacy_apple_hash(device, &f.path, &f.rel, f.size, f.modified)
            .map_err(|_| "Очередь недоступна")?
        else {
            return Ok(Previous::New);
        };
        (sha, true)
    };
    // Autoimport is new originals only. A deliberately deleted / purged old
    // photo must not silently reappear; a missing archive copy can be restored
    // explicitly through the existing recovery/manual import flow instead.
    let Some(r) = catalog
        .find_resource_by_hash(&sha)
        .map_err(|_| "Каталог недоступен")?
    else {
        return Ok(Previous::Missing);
    };
    if r.size != f.size
        || !store
            .present_with_size(&r.rel_path, r.size)
            .map_err(|_| "Архивная копия недоступна")?
    {
        return Ok(Previous::Missing);
    }
    if legacy {
        let Some(captured) = f
            .verified_metadata
            .as_ref()
            .and_then(|m| m.captured_iso.as_deref())
        else {
            return Ok(Previous::New);
        };
        if !catalog
            .matches_verified_apple_capture(device, &sha, f.size, captured)
            .map_err(|_| "Каталог недоступен")?
        {
            return Ok(Previous::New);
        }
        if !jobs
            .adopt_legacy_apple(
                device,
                &f.path,
                &f.rel,
                f.size,
                f.modified,
                &sha,
                c.uuid.as_deref(),
            )
            .map_err(|_| "Очередь недоступна")?
        {
            return Ok(Previous::New);
        }
    }
    if update_meta {
        importer::update_apple_metadata(catalog, device, &sha, f);
    }
    Ok(Previous::Present)
}
fn worker_paused(worker: Option<&ImporterHandle>, jobs: &JobManager) -> bool {
    worker.is_some_and(|w| {
        w.paused.load(Ordering::Acquire)
            || w.stop.load(Ordering::Acquire)
            || w.resetting.load(Ordering::Acquire)
    }) || jobs.cancellation_requested().unwrap_or(true)
}

struct BatchResult {
    cache: ScanCache,
    finished: bool,
    paused: bool,
}
async fn with_lan_connection(
    app: &AppHandle,
    auto: &AutoState,
    record: &BindingRecord,
    guard: &ArchiveGuard,
    catalog: &Catalog,
    jobs: &JobManager,
    store: &Store,
    worker: Option<&ImporterHandle>,
    registry: &Registry,
    mut cache: Option<ScanCache>,
    force: bool,
    sender: &watch::Sender<bool>,
    cancel: &lan::Cancel,
) -> Result<BatchResult, String> {
    let device = &record.device;
    registry
        .authorize(device, guard, catalog, jobs)
        .map_err(binding_error)?;
    let net = bound_lan(
        record
            .network_key
            .ok_or("Требуется настройка домашней сети")?,
    )?;
    let trusted = lan::TrustedLan::from_verified_adapter(net.ip, net.prefix, true)
        .map_err(|_| "Ожидаем домашнюю сеть")?;
    let enrolled = lan::Enrollment::from_authorized_binding(
        device.device_id(),
        device.bonjour_service(),
        device.certificate_pin(),
        trusted,
        true,
        cancel,
    )
    .await
    .map_err(|_| "Ожидаем доверенный iPhone")?;
    // Do not race USB on the same iPhone; no full scans while physically attached.
    lan::confirm_detached(&enrolled, cancel)
        .await
        .map_err(|_| "Ожидаем iPhone без USB")?;
    let mut connection = lan::connect(&enrolled, cancel)
        .await
        .map_err(|_| "Ожидаем iPhone в домашней сети")?;
    let outcome = async {
        report(
            auto,
            &record.token,
            "checking",
            Some("Проверяем новые фотографии"),
            0,
        );
        let revision = connection
            .stat_catalog_revision()
            .await
            .map_err(|_| "Медиатека телефона пока недоступна")?;
        let reuse = cache.as_ref().is_some_and(|c| c.revision == revision);
        if !reuse || force {
            let index = connection
                .read_photo_index()
                .await
                .map_err(|_| "Не удалось прочитать медиатеку iPhone")?;
            cache = Some(ScanCache {
                index,
                revision,
                cursor: None,
                pending: VecDeque::new(),
                page_last: false,
                complete: false,
                last_full: None,
                recent_only: false,
                missing: 0,
            });
        }
        let mut cache = cache.take().ok_or("Индекс медиатеки недоступен")?;
        if cache.complete {
            let recent = cache.last_full.is_some_and(|t| t.elapsed() < FULL);
            cache.complete = false;
            cache.cursor = None;
            cache.pending.clear();
            cache.page_last = false;
            cache.recent_only = recent;
            cache.missing = 0;
        }
        if cache.pending.is_empty() && !cache.page_last {
            let result = connection
                .gallery_page(cache.cursor.clone(), Some(&cache.index), false)
                .await
                .map_err(|_| "Список фотографий недоступен")?;
            let ids: HashMap<i64, String> = cache
                .index
                .assets()
                .filter_map(|a| a.source_uuid.clone().map(|id| (a.row_id, id)))
                .collect();
            for f in result.files {
                let uuid = cache
                    .index
                    .classify(&f.path)
                    .and_then(|a| a.source_uuid.clone())
                    .or_else(|| {
                        result
                            .media
                            .get(&f.path)
                            .and_then(|m| ids.get(&m.db_row_id))
                            .cloned()
                    });
                cache.pending.push_back(Candidate { f, uuid });
            }
            cache.page_last = result.next.is_none() || cache.recent_only;
            if result.next.as_ref().is_some_and(|next| {
                cache
                    .cursor
                    .as_ref()
                    .is_some_and(|old| old.folder == next.folder && old.name == next.name)
            }) {
                return Err("Индекс фотографий не продвинулся".into());
            }
            cache.cursor = result.next;
        }
        let start = Instant::now();
        let mut transferred = 0;
        let mut paused = false;
        while let Some(c) = cache.pending.pop_front() {
            if *sender.borrow() || worker_paused(worker, jobs) {
                cache.pending.push_front(c);
                paused = true;
                break;
            }
            if transferred >= BATCH_FILES || start.elapsed() >= BATCH_TIME {
                cache.pending.push_front(c);
                break;
            }
            registry
                .authorize(device, guard, catalog, jobs)
                .map_err(binding_error)?;
            match verified_old(
                catalog,
                store,
                jobs,
                device.device_id(),
                &c,
                !cache.recent_only,
            )? {
                Previous::Present => continue,
                Previous::Missing => {
                    cache.missing += 1;
                    continue;
                }
                Previous::New => {}
            }
            let Some(job) = jobs
                .claim_auto_apple(device.device_id(), &c.f.path, &c.f.rel, c.f.size)
                .map_err(|_| "Очередь недоступна")?
            else {
                continue;
            };
            report(
                auto,
                &record.token,
                "syncing",
                Some("Сохраняем оригиналы"),
                cache.pending.len() + 1,
            );
            let download = connection.download_file(&c.f, store).await;
            let (stage, sha) = match download {
                Ok(v) => v,
                Err(_) => {
                    let _ = jobs.fail(
                        job.id,
                        false,
                        "Wi-Fi: связь прервана, потребуется повторная проверка",
                    );
                    return Err("Соединение прервано. Продолжим позже".into());
                }
            };
            if *sender.borrow()
                || jobs.cancellation_requested().unwrap_or(true)
                || registry.authorize(device, guard, catalog, jobs).is_err()
            {
                drop(stage);
                let _ = jobs.fail(job.id, false, "Wi-Fi: синхронизация остановлена");
                cache.pending.push_front(c);
                paused = true;
                break;
            }
            match importer::publish_apple_stage(&job, catalog, store, &c.f, stage, &sha, None) {
                Outcome::Done { size, sha, .. } => {
                    jobs.done_apple(
                        job.id,
                        "apple_wifi",
                        size,
                        &sha,
                        c.f.modified,
                        c.uuid.as_deref(),
                    )
                    .map_err(|_| "Не удалось завершить запись очереди")?;
                }
                Outcome::Fail { retryable, .. } => {
                    let _ = jobs.fail(job.id, retryable, "Wi-Fi: не удалось сохранить оригинал");
                    return Err("Не удалось сохранить оригинал. Проверьте архив".into());
                }
            }
            transferred += 1;
        }
        let finished = cache.page_last && cache.pending.is_empty() && !paused;
        if finished {
            cache.complete = true;
            if !cache.recent_only {
                cache.last_full = Some(Instant::now());
            }
            cache.cursor = None;
            cache.page_last = false;
        }
        let _ = app;
        Ok(BatchResult {
            cache,
            finished,
            paused,
        })
    }
    .await;
    connection.close().await;
    outcome
}
fn run_one(
    app: AppHandle,
    auto: AutoState,
    record: BindingRecord,
    cache: Option<ScanCache>,
    force: bool,
    sender: watch::Sender<bool>,
    cancel: lan::Cancel,
) -> Result<BatchResult, String> {
    if auto.stop.load(Ordering::Acquire) || *sender.borrow() {
        return Err("Синхронизация остановлена".into());
    }
    let data = commands::installation_data(&app)?;
    let guard = ArchiveGuard::open(&record.archive).map_err(binding_error)?;
    let meta = ifoto_core::metadata::existing_install_metadata(guard.root(), &data)
        .map_err(|_| "Каталог архива недоступен")?;
    let worker = {
        let state = app.state::<Mutex<AppState>>();
        let s = state.lock().map_err(|_| "Медиатека недоступна")?;
        s.archive
            .as_ref()
            .filter(|a| a.root == guard.root())
            .and_then(|a| {
                if a.meta == meta {
                    s.importer.clone()
                } else {
                    None
                }
            })
    };
    if *sender.borrow() {
        return Err("Синхронизация остановлена".into());
    }
    // An active archive already holds the OS writer lease; acquire its gate.
    // For every other archive, acquire the exact same exclusive OS lock.
    let _active = worker
        .as_ref()
        .map(|w| w.gate.try_lock().map_err(|_| "Очередь занята"))
        .transpose()?;
    let _inactive = if worker.is_none() {
        Some(inactive_lease(&meta)?)
    } else {
        None
    };
    let catalog = Catalog::open(&meta.join("catalog.db")).map_err(|_| "Каталог недоступен")?;
    let jobs = JobManager::open(&meta.join("queue.db")).map_err(|_| "Очередь недоступна")?;
    let registry = Registry::open(&registry_path(&app)?).map_err(binding_error)?;
    if worker.is_none() {
        jobs.recover_stuck().map_err(|_| "Очередь недоступна")?;
    }
    registry
        .authorize(&record.device, &guard, &catalog, &jobs)
        .map_err(binding_error)?;
    if !idle(worker.as_deref(), &jobs) {
        return Err("Очередь приостановлена или занята".into());
    }
    let store = Store::new(guard.root()).map_err(|_| "Архив недоступен")?;
    crate::usb::runtime()?.block_on(with_lan_connection(
        &app,
        &auto,
        &record,
        &guard,
        &catalog,
        &jobs,
        &store,
        worker.as_deref(),
        &registry,
        cache,
        force,
        &sender,
        &cancel,
    ))
}
fn finish_cycle(app: &AppHandle, auto: &AutoState, id: &str, result: Result<BatchResult, String>) {
    let mut completed = false;
    if let Ok(mut rt) = auto.inner.lock() {
        if let Some(e) = rt.entries.get_mut(id) {
            let stopped = e.cancel.take().is_some_and(|s| *s.borrow());
            e.active_archive = None;
            if stopped {
                e.cache = None;
                e.phase = "paused";
                e.detail = None;
                e.queued = 0;
                e.due = Instant::now() + WAIT;
                return;
            }
            match result {
                Ok(r) => {
                    e.queued = r.cache.pending.len();
                    let missing = r.cache.missing;
                    e.cache = Some(r.cache);
                    e.phase = if r.paused {
                        "waiting"
                    } else if r.finished {
                        "ready"
                    } else {
                        "waiting"
                    };
                    e.detail = if r.paused {
                        Some("Очередь приостановлена")
                    } else if r.finished {
                        Some(if missing > 0 {
                            "Есть ранее удалённые или отсутствующие фото. Не восстанавливаем автоматически."
                        } else {
                            "Синхронизация завершена"
                        })
                    } else {
                        Some("Продолжим следующую часть")
                    };
                    e.due = Instant::now()
                        + if r.paused {
                            WAIT
                        } else if r.finished {
                            NORMAL
                        } else {
                            Duration::from_secs(3)
                        };
                    completed = r.finished;
                }
                Err(e0) => {
                    e.cache = None;
                    e.queued = 0;
                    let (phase, detail) = if e0.contains("Ожидаем")
                        || e0.contains("занята")
                        || e0.contains("приостановлена")
                    {
                        ("waiting", "Ожидаем iPhone и свободную очередь")
                    } else if e0.contains("архив") || e0.contains("Архив") || e0.contains("Каталог")
                    {
                        ("error", "Проверьте папку архива")
                    } else {
                        ("error", "Связь прервана. Повторим позже")
                    };
                    e.phase = phase;
                    e.detail = Some(detail);
                    e.due = Instant::now() + WAIT;
                }
            }
        }
    }
    if completed {
        if let Ok(p) = registry_path(app) {
            if let Ok(reg) = Registry::open(&p) {
                let _ = reg.mark_synced(id);
            }
        }
    }
}
pub(crate) fn start(app: AppHandle) {
    let auto = app.state::<AutoState>().inner().clone();
    tauri::async_runtime::spawn(async move {
        loop {
            if auto.stop.load(Ordering::Acquire) {
                break;
            }
            let records = match read_records(&app) {
                Ok(r) => r,
                Err(_) => {
                    tokio::time::sleep(WAIT).await;
                    continue;
                }
            };
            let next = {
                let Ok(mut g) = auto.inner.lock() else { break };
                for r in &records {
                    g.entries.entry(r.token.clone()).or_insert_with(Entry::new);
                }
                records
                    .into_iter()
                    .filter(|r| {
                        !auto.suspended.load(Ordering::Acquire)
                            && r.enabled
                            && r.network_key.is_some()
                            && g.entries
                                .get(&r.token)
                                .is_some_and(|e| e.cancel.is_none() && e.due <= Instant::now())
                    })
                    .min_by_key(|r| g.entries.get(&r.token).map(|e| e.due))
                    .and_then(|r| {
                        let e = g.entries.get_mut(&r.token)?;
                        let (sender, cancel) = lan::Cancel::channel();
                        e.cancel = Some(sender.clone());
                        e.active_archive = Some(r.archive.clone());
                        e.phase = "checking";
                        e.detail = Some("Ищем iPhone в домашней сети");
                        let cache = e.cache.take();
                        let force = std::mem::take(&mut e.force);
                        Some((r, cache, force, sender, cancel))
                    })
            };
            if let Some((rec, cache, force, sender, cancel)) = next {
                let id = rec.token.clone();
                let a = app.clone();
                let s = auto.clone();
                let result = tauri::async_runtime::spawn_blocking(move || {
                    run_one(a, s, rec, cache, force, sender, cancel)
                })
                .await
                .unwrap_or_else(|_| Err("Синхронизация прервана".into()));
                finish_cycle(&app, &auto, &id, result);
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn candidate() -> Candidate {
        Candidate {
            f: UsbFile {
                path: "/DCIM/100APPLE/IMG_1.JPG".into(),
                name: "IMG_1.JPG".into(),
                size: 5,
                modified: 1_700_000_000,
                rel: "imported/2023-11/IMG_1.JPG".into(),
                iso: "2023-11-14T00:00:00Z".into(),
                verified_metadata: Some(crate::usb::VerifiedUsbMetadata {
                    captured_iso: Some("2023-11-14T00:00:00Z".into()),
                    tz_offset_minutes: Some(0),
                    favorite: None,
                    albums: vec![],
                    collections: vec![],
                    location: None,
                    subtypes: vec![],
                }),
            },
            uuid: Some("12345678-1234-1234-1234-123456789012".into()),
        }
    }
    #[test]
    fn legacy_usb_baseline_then_skip_missing_old_original() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path()).unwrap();
        let cat = Catalog::open(&t.path().join("catalog.db")).unwrap();
        let jobs = JobManager::open(&t.path().join("queue.db")).unwrap();
        let c = candidate();
        let sha: String = Sha256::digest(b"photo")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        store
            .publish_checked(&b"photo"[..], &c.f.rel, 5, &sha)
            .unwrap();
        cat.register_verified_original(
            "apple_usb",
            "aa",
            None,
            "photo",
            &c.f.rel,
            5,
            &sha,
            ifoto_core::catalog::ImportMetadata {
                taken_at_utc: Some(&c.f.iso),
                date_source: Some(ifoto_core::catalog::DateSource::AppleCapture),
                tz_offset_minutes: Some(0),
                favorite: None,
            },
        )
        .unwrap();
        let id = jobs.enqueue_usb("aa", &c.f.path, &c.f.rel, 5).unwrap();
        assert_eq!(jobs.claim_folder().unwrap().unwrap().id, id);
        jobs.done(id, "apple_usb", 5, &sha).unwrap();
        assert_eq!(
            verified_old(&cat, &store, &jobs, "aa", &c, false).unwrap(),
            Previous::Present
        );
        assert_eq!(
            jobs.apple_observed_hash(
                "aa",
                &c.f.path,
                &c.f.rel,
                5,
                c.f.modified,
                c.uuid.as_deref()
            )
            .unwrap(),
            Some(sha)
        );
        std::fs::remove_file(t.path().join(&c.f.rel)).unwrap();
        assert_eq!(
            verified_old(&cat, &store, &jobs, "aa", &c, false).unwrap(),
            Previous::Missing
        );
        let mut changed = candidate();
        changed.f.modified += 1;
        assert_eq!(
            verified_old(&cat, &store, &jobs, "aa", &changed, false).unwrap(),
            Previous::New
        );
        assert_eq!(
            verified_old(&cat, &store, &jobs, "bb", &c, false).unwrap(),
            Previous::New
        );
    }
    #[test]
    fn synthetic_two_phone_wifi_publication_isolated_and_usb_history_shared() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        for (name, device, bytes) in [("phone-a", "aa", b"first"), ("phone-b", "bb", b"other")] {
            let root = tmp.path().join(name);
            std::fs::create_dir_all(&root).unwrap();
            let store = Store::new(&root).unwrap();
            let cat = Catalog::open(&root.join("catalog.db")).unwrap();
            let jobs = JobManager::open(&root.join("queue.db")).unwrap();
            let c = candidate();
            let sha: String = Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let job = jobs
                .claim_auto_apple(device, &c.f.path, &c.f.rel, c.f.size)
                .unwrap()
                .unwrap();
            let mut stage =
                tempfile::Builder::new().prefix("usb-").suffix(".part").tempfile_in(store.ensure_staging_dir().unwrap()).unwrap();
            stage.write_all(bytes).unwrap();
            stage.as_file().sync_all().unwrap();
            match importer::publish_apple_stage(&job, &cat, &store, &c.f, stage, &sha, None) {
                Outcome::Done {
                    size,
                    sha,
                    duplicate,
                } => {
                    assert!(!duplicate);
                    jobs.done_apple(
                        job.id,
                        "apple_wifi",
                        size,
                        &sha,
                        c.f.modified,
                        c.uuid.as_deref(),
                    )
                    .unwrap()
                }
                Outcome::Fail { why, .. } => panic!("synthetic verified publication failed: {why}"),
            }
            assert_eq!(
                verified_old(&cat, &store, &jobs, device, &c, true).unwrap(),
                Previous::Present
            );
            let resource = cat.find_resource_by_hash(&sha).unwrap().unwrap();
            assert_eq!(std::fs::read(root.join(resource.rel_path)).unwrap(), bytes);
            // Deliberate explicit USB re-selection would use the same job ID;
            // automatic recheck does NOT enqueue it or duplicate bytes.
            assert_eq!(
                jobs.enqueue_usb(device, &c.f.path, &c.f.rel, c.f.size)
                    .unwrap(),
                job.id
            );
        }
    }
    #[test]
    fn cancellation_and_inhibit_block_new_batch_without_disabling_bindings() {
        let a = AutoState::default();
        let (s, _receiver) = watch::channel(false);
        let root = PathBuf::from("archive-test");
        let mut e = Entry::new();
        e.cancel = Some(s.clone());
        e.active_archive = Some(root.clone());
        a.inner.lock().unwrap().entries.insert("device".into(), e);
        assert!(a.busy());
        assert!(a.inhibit_if_idle().is_err());
        let guard = a.inhibit_switch(None, &root).unwrap();
        assert!(*s.borrow());
        assert!(a.suspended.load(Ordering::Acquire));
        drop(guard);
        assert!(!a.suspended.load(Ordering::Acquire));
    }
}
