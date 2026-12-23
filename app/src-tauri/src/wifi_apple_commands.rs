//! Explicit, one-shot Apple Wi-Fi capability commands. No gallery/import or device IDs in IPC.
use crate::{
    importer::ImporterHandle,
    state::AppState,
    usb_session::{UsbSessionState, WifiSelection},
    wifi_apple_probe::{self, ApprovedDevice, Capability, Discovery},
};
use serde::Serialize;
use std::{
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
const TTL: Duration = Duration::from_secs(300);
const ARM_TIMEOUT: Duration = Duration::from_secs(90);
type Result<T> = std::result::Result<T, String>;
type Ticket = Arc<AtomicBool>;
enum Phase<T> {
    Arming,
    Armed(T),
    Running,
}
struct Entry<T> {
    ticket: Ticket,
    expires: Instant,
    phase: Phase<T>,
}
struct Slot<T> {
    entry: Option<Entry<T>>,
}
impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self { entry: None }
    }
}
impl<T> Slot<T> {
    fn cancel(&mut self) {
        if let Some(e) = self.entry.take() {
            e.ticket.store(true, Ordering::Release)
        }
    }
    fn prune(&mut self, now: Instant) {
        if self
            .entry
            .as_ref()
            .is_some_and(|e| e.expires <= now || e.ticket.load(Ordering::Acquire))
        {
            self.cancel()
        }
    }
    fn begin(&mut self, now: Instant) -> Result<Ticket> {
        self.prune(now);
        if self.entry.is_some() {
            return Err("Проверка уже подготовлена или выполняется. Отмените её сначала.".into());
        }
        let ticket = Arc::new(AtomicBool::new(false));
        self.entry = Some(Entry {
            ticket: ticket.clone(),
            expires: now + ARM_TIMEOUT,
            phase: Phase::Arming,
        });
        Ok(ticket)
    }
    fn arm(&mut self, ticket: &Ticket, value: T, now: Instant) -> Result<()> {
        self.prune(now);
        let e = self
            .entry
            .as_mut()
            .filter(|e| Arc::ptr_eq(&e.ticket, ticket) && matches!(e.phase, Phase::Arming))
            .ok_or("Проверка отменена")?;
        e.phase = Phase::Armed(value);
        e.expires = now + TTL;
        Ok(())
    }
    fn consume(&mut self, now: Instant) -> Result<(Ticket, T, Instant)> {
        self.prune(now);
        let e = self
            .entry
            .as_mut()
            .ok_or("Срок разрешения истёк. Подтвердите заново.")?;
        if !matches!(e.phase, Phase::Armed(_)) {
            return Err("Нет готового одноразового разрешения".into());
        }
        let Phase::Armed(value) = std::mem::replace(&mut e.phase, Phase::Running) else {
            unreachable!()
        };
        Ok((e.ticket.clone(), value, e.expires))
    }
    fn finish(&mut self, ticket: &Ticket) {
        if self
            .entry
            .as_ref()
            .is_some_and(|e| Arc::ptr_eq(&e.ticket, ticket))
        {
            self.cancel()
        }
    }
}
struct Grant {
    worker: Weak<ImporterHandle>,
    selection: WifiSelection,
    device: ApprovedDevice,
}
#[derive(Default)]
pub(crate) struct WifiProofState(Arc<Mutex<Slot<Grant>>>);
impl WifiProofState {
    pub(crate) fn cancel(&self) {
        if let Ok(mut s) = self.0.lock() {
            s.cancel()
        }
    }
}
struct Operation {
    store: Arc<Mutex<Slot<Grant>>>,
    ticket: Ticket,
    preserve: bool,
}
impl Drop for Operation {
    fn drop(&mut self) {
        if !self.preserve {
            if let Ok(mut s) = self.store.lock() {
                s.finish(&self.ticket)
            } else {
                self.ticket.store(true, Ordering::Release)
            }
        }
    }
}
#[derive(Serialize)]
pub(crate) struct ArmDto {
    armed: bool,
    expires_in_seconds: u32,
}
fn main_only(window: &WebviewWindow) -> Result<()> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("Проверка доступна только в главном окне".into())
    }
}
fn queue_idle(archive: &crate::state::Archive, worker: &ImporterHandle) -> Result<()> {
    if worker.stop.load(Ordering::Acquire) {
        return Err("Медиатека закрыта".into());
    }
    let q = archive
        .jobs
        .queue_summary()
        .map_err(|_| "Очередь недоступна")?;
    if q.copying > 0
        || q.verifying > 0
        || (!worker.paused.load(Ordering::Acquire) && (q.queued > 0 || q.discovered > 0))
    {
        return Err("Сначала приостановите импорт и дождитесь завершения текущего файла".into());
    }
    Ok(())
}
fn selection_snapshot(
    state: &Mutex<AppState>,
    sessions: &UsbSessionState,
) -> Result<(Arc<ImporterHandle>, WifiSelection)> {
    let g = state.lock().map_err(|_| "Медиатека недоступна")?;
    let a = g.archive.as_ref().ok_or("Откройте медиатеку")?;
    let worker = g.importer.as_ref().ok_or("Импорт недоступен")?;
    let _gate = worker
        .gate
        .try_lock()
        .map_err(|_| "Дождитесь завершения текущего файла")?;
    queue_idle(a, worker)?;
    let _io = sessions.io_gate();
    let _io = _io
        .try_lock()
        .map_err(|_| "Дождитесь завершения просмотра USB")?;
    let selected = sessions.wifi_selection(worker)?;
    Ok((worker.clone(), selected))
}
fn same_snapshot(a: &WifiSelection, b: &WifiSelection) -> bool {
    a.token == b.token
        && a.device == b.device
        && Arc::ptr_eq(&a.replaced, &b.replaced)
        && !a.replaced.load(Ordering::Acquire)
}
async fn cancelled(
    ticket: &Ticket,
    worker: &ImporterHandle,
    selection: &WifiSelection,
    deadline: Instant,
) {
    while !ticket.load(Ordering::Acquire)
        && !worker.stop.load(Ordering::Acquire)
        && !selection.replaced.load(Ordering::Acquire)
        && Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
#[tauri::command]
pub(crate) async fn wifi_apple_discover(window: WebviewWindow) -> Result<Discovery> {
    main_only(&window)?;
    // Discovery-only Apple daemon roster, no credential read or service connection.
    tokio::time::timeout(Duration::from_secs(30), wifi_apple_probe::discover())
        .await
        .map_err(|_| "Проверка Apple Devices не ответила".to_string())?
        .map_err(str::to_owned)
}
#[tauri::command]
pub(crate) async fn wifi_apple_arm(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Mutex<AppState>>,
    sessions: State<'_, UsbSessionState>,
    proof: State<'_, WifiProofState>,
) -> Result<ArmDto> {
    main_only(&window)?;
    let (worker, selection) = selection_snapshot(&state, &sessions)?;
    let ticket = proof
        .0
        .lock()
        .map_err(|_| "Проверка недоступна")?
        .begin(Instant::now())?;
    let mut op = Operation {
        store: proof.0.clone(),
        ticket: ticket.clone(),
        preserve: false,
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().message("Разрешить одноразовую проверку выбранного доверенного iPhone в вашей доверенной домашней сети Wi-Fi? Проверяется только доступность папки DCIM без чтения фото или видео; USB-импорт не изменяется. После подтверждения дождитесь сообщения о готовности в iPixly, отсоедините кабель самостоятельно, затем нажмите «Проверить Wi-Fi».")
        .title("iPixly — диагностика Apple Wi-Fi").kind(MessageDialogKind::Warning).buttons(MessageDialogButtons::YesNo).parent(&window).show(move|ok|{let _=tx.send(ok);});
    let consent = tokio::select! {
        _=cancelled(&ticket,&worker,&selection,Instant::now()+ARM_TIMEOUT)=>false,
        r=rx=>r.unwrap_or(false),
    };
    if !consent {
        return Err("Проверка не разрешена".into());
    }
    let (w, selected) = selection_snapshot(&state, &sessions)?;
    if !Arc::ptr_eq(&w, &worker) || !same_snapshot(&selected, &selection) {
        return Err("Выбранный iPhone изменился".into());
    }
    let device = ApprovedDevice::from_existing_trusted_usb_selection(&selection.device, true)
        .map_err(str::to_owned)?;
    // Requires exact USB transport in guarded Apple daemon roster after consent.
    tokio::select! {
        _=cancelled(&ticket,&worker,&selection,Instant::now()+ARM_TIMEOUT)=>return Err("Проверка отменена".into()),
        r=wifi_apple_probe::confirm_selected_usb(&device)=>r.map_err(str::to_owned)?,
    }
    let (w, selected) = selection_snapshot(&state, &sessions)?;
    if !Arc::ptr_eq(&w, &worker) || !same_snapshot(&selected, &selection) {
        return Err("Выбранный iPhone изменился".into());
    }
    let expiry = Instant::now() + TTL;
    let weak = Arc::downgrade(&worker);
    let replaced = selection.replaced.clone();
    let watcher_store = proof.0.clone();
    let watcher_ticket = ticket.clone();
    proof.0.lock().map_err(|_| "Проверка недоступна")?.arm(
        &ticket,
        Grant {
            worker: Arc::downgrade(&worker),
            selection,
            device,
        },
        Instant::now(),
    )?;
    // Expiry/replacement/archive closure actually releases private grant memory,
    // even if the frontend never sends a second command.
    tauri::async_runtime::spawn(async move {
        while Instant::now() < expiry
            && !watcher_ticket.load(Ordering::Acquire)
            && !replaced.load(Ordering::Acquire)
            && weak
                .upgrade()
                .is_some_and(|w| !w.stop.load(Ordering::Acquire))
        {
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        if let Ok(mut slot) = watcher_store.lock() {
            slot.finish(&watcher_ticket)
        }
    });
    op.preserve = true;
    Ok(ArmDto {
        armed: true,
        expires_in_seconds: TTL.as_secs() as u32,
    })
}
#[tauri::command]
pub(crate) async fn wifi_apple_probe_selected(
    window: WebviewWindow,
    state: State<'_, Mutex<AppState>>,
    sessions: State<'_, UsbSessionState>,
    proof: State<'_, WifiProofState>,
) -> Result<Capability> {
    main_only(&window)?;
    let (ticket, grant, deadline) = proof
        .0
        .lock()
        .map_err(|_| "Проверка недоступна")?
        .consume(Instant::now())?;
    let _op = Operation {
        store: proof.0.clone(),
        ticket: ticket.clone(),
        preserve: false,
    };
    let worker = grant.worker.upgrade().ok_or("Медиатека закрыта")?;
    {
        let g = state.lock().map_err(|_| "Медиатека недоступна")?;
        let a = g.archive.as_ref().ok_or("Откройте медиатеку")?;
        if !g.importer.as_ref().is_some_and(|w| Arc::ptr_eq(w, &worker))
            || !sessions.wifi_selection_current(&worker, &grant.selection)
        {
            return Err("Выбранный iPhone или медиатека изменились".into());
        }
        let _gate = worker
            .gate
            .try_lock()
            .map_err(|_| "Дождитесь завершения текущего файла")?;
        queue_idle(a, &worker)?;
    }
    let io_gate = sessions.io_gate();
    let result=tauri::async_runtime::spawn_blocking(move||{
        // Hold both worker and USB IO gates until diagnostic ends, preventing copy or scan race.
        let _gate=worker.gate.try_lock().map_err(|_|"Дождитесь завершения текущего файла")?;
        let _io=io_gate.try_lock().map_err(|_|"Дождитесь завершения просмотра USB")?;
        if worker.stop.load(Ordering::Acquire)||grant.selection.replaced.load(Ordering::Acquire)||ticket.load(Ordering::Acquire)||Instant::now()>=deadline{return Err("Проверка отменена".to_string())}
        let progress=worker.progress();
        if progress.running&&!progress.paused{return Err("Сначала приостановите импорт".into())}
        let rt=crate::usb::runtime()?;
        let result=rt.block_on(async{
            tokio::select!{
                biased;
                _=cancelled(&ticket,&worker,&grant.selection,deadline)=>Err("Проверка отменена".into()),
                r=wifi_apple_probe::probe(&grant.device,|stage|{let _=window.emit("wifi-apple:stage",stage);})=>r.map_err(str::to_owned),
            }
        });
        if ticket.load(Ordering::Acquire)||worker.stop.load(Ordering::Acquire)||grant.selection.replaced.load(Ordering::Acquire)||Instant::now()>=deadline{return Err("Проверка отменена".into())}
        result
    }).await.map_err(|_|"Проверка Wi-Fi недоступна".to_string())?;
    result
}
#[tauri::command]
pub(crate) fn wifi_apple_cancel(
    window: WebviewWindow,
    proof: State<'_, WifiProofState>,
) -> Result<()> {
    main_only(&window)?;
    proof.cancel();
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_shot_and_cancel_races() {
        let t = Instant::now();
        let mut slot = Slot::<u32>::default();
        let a = slot.begin(t).unwrap();
        assert!(slot.begin(t).is_err());
        assert!(slot.consume(t).is_err());
        slot.cancel();
        assert!(a.load(Ordering::Acquire));
        assert!(slot.arm(&a, 1, t).is_err());
        let b = slot.begin(t).unwrap();
        assert!(slot.arm(&a, 1, t).is_err());
        slot.arm(&b, 42, t).unwrap();
        let (ticket, v, _) = slot.consume(t).unwrap();
        assert_eq!(v, 42);
        assert!(Arc::ptr_eq(&ticket, &b));
        assert!(slot.consume(t).is_err());
        slot.finish(&a);
        assert!(!ticket.load(Ordering::Acquire));
        slot.finish(&ticket);
        assert!(ticket.load(Ordering::Acquire));
        assert!(slot.consume(t).is_err());
    }
    #[test]
    fn expired_grants_and_late_consent_rejected() {
        let t = Instant::now();
        let mut slot = Slot::<()>::default();
        let a = slot.begin(t).unwrap();
        assert!(slot.arm(&a, (), t + ARM_TIMEOUT).is_err());
        assert!(a.load(Ordering::Acquire));
        let b = slot.begin(t + ARM_TIMEOUT).unwrap();
        slot.arm(&b, (), t + ARM_TIMEOUT).unwrap();
        assert!(slot.consume(t + ARM_TIMEOUT + TTL).is_err());
        assert!(b.load(Ordering::Acquire));
    }
    #[test]
    fn selection_generation_not_just_same_udid() {
        let a = WifiSelection {
            token: "1".into(),
            device: "AA".into(),
            replaced: Arc::new(AtomicBool::new(false)),
        };
        let b = a.clone();
        assert!(same_snapshot(&a, &b));
        let c = WifiSelection {
            token: "2".into(),
            ..b.clone()
        };
        assert!(!same_snapshot(&a, &c));
        a.replaced.store(true, Ordering::Release);
        assert!(!same_snapshot(&a, &b));
    }
}
