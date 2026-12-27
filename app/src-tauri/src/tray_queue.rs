//! Native tray controls for the current archive. Never create queue work or
//! infer progress from timers; the same durable queue and USB grants apply.
use std::{sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use tauri::{AppHandle,Manager,menu::{Menu,MenuItem},window::{ProgressBarState,ProgressBarStatus}};
use tauri_plugin_dialog::DialogExt;
use crate::state::AppState;
use ipixly_core::jobs::QueueSummary;
const OPEN:&str="ipixly.tray.open";
const TOGGLE:&str="ipixly.tray.toggle";
const CLOSE:&str="ipixly.tray.close";
const SYNC:&str="ipixly.tray.sync";
const AUTO_PAUSE:&str="ipixly.tray.auto-pause";
static ACTION:AtomicBool=AtomicBool::new(false);
static READY:AtomicBool=AtomicBool::new(false);
pub(crate) fn can_hide(app:&AppHandle)->bool{
    READY.load(Ordering::Acquire)&&app.tray_by_id("ipixly-tray").is_some()
}
struct Action;
impl Action {fn enter()->Option<Self>{ACTION.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).ok().map(|_|Self)}}
impl Drop for Action {fn drop(&mut self){ACTION.store(false,Ordering::Release)}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Bar {None,Normal,Paused,Error,Indeterminate}
#[derive(Clone,Debug,PartialEq,Eq)]
struct Display {tooltip:String,label:&'static str,enabled:bool,bar:Bar,percent:u64}
fn display(s:Option<&QueueSummary>,paused:bool,resetting:bool,wifi:bool)->Display{
    let idle=Display{tooltip:"iPixly — нет активной очереди".into(),label:"Пауза ручного импорта",enabled:false,bar:Bar::None,percent:0};
    let wifi_idle=if wifi{Display{tooltip:"iPixly — приём по Wi-Fi".into(),bar:Bar::Indeterminate,..idle.clone()}}else{idle.clone()};
    let Some(s)=s else{return wifi_idle};
    let pending=s.discovered.saturating_add(s.queued).saturating_add(s.copying).saturating_add(s.verifying).saturating_add(s.paused);
    let errors=s.error.saturating_add(s.source_unavailable);
    if pending==0&&errors==0{return wifi_idle}
    // The progress percentage counts successfully settled + failed records,
    // not invented bytes; label separately identifies completed and errors.
    let total=s.total.max(s.done.saturating_add(errors).saturating_add(pending));
    let settled=s.done.saturating_add(errors).min(total);
    let percent=if total==0{0}else{((settled as u128*100)/(total as u128)) as u64};
    let title=if resetting{"Сброс очереди"}else if paused&&pending>0{"Пауза"}else if pending>0{"Импорт"}else{"Есть ошибки"};
    let tooltip=format!("iPixly — {title}: {settled}/{total} ({percent}%), успешно: {}, ошибок: {errors}",s.done);
    let bar=if resetting{Bar::Indeterminate}else if pending>0&&paused{Bar::Paused}else if pending>0{Bar::Normal}else{Bar::Error};
    Display{tooltip,label:if paused{"Продолжить ручной импорт"}else{"Пауза ручного импорта"},enabled:pending>0&&!resetting,bar,percent}
}
fn with_cloud_activity(mut display: Display, cloud: bool) -> Display {
    if cloud {
        display.tooltip = if display.bar == Bar::None {
            "iPixly — синхронизация iCloud".into()
        } else {
            format!("{} · iCloud", display.tooltip)
        };
        display.bar = Bar::Indeterminate;
    }
    display
}
fn snapshot(app:&AppHandle)->Option<Display>{
    let st=app.try_state::<Mutex<AppState>>()?;
    let g=st.try_lock().ok()?;
    let wifi=app.try_state::<crate::apple_auto::AutoState>().is_some_and(|a|a.busy());
    #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))]
    let cloud=app.state::<crate::cloud_sync_runtime::CloudSyncRuntime>().tray_active()?;
    #[cfg(not(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app")))]
    let cloud=false;
    let observed = if let (Some(a),Some(w))=(&g.archive,&g.importer){
        let summary=a.jobs.manual_queue_summary().ok()?;
        let paused=w.paused.load(Ordering::Acquire);
        display(Some(&summary),paused,w.resetting.load(Ordering::Acquire),wifi)
    }else{display(None,false,false,wifi)};
    let mut observed = with_cloud_activity(observed, cloud);
    let other_running = g.background.iter().filter(|archive| archive.worker.progress().running).count();
    if other_running > 0 {
        observed.tooltip.push_str(&format!(" · фоновые архивы: {other_running}"));
        if observed.bar == Bar::None { observed.bar = Bar::Indeterminate; }
    }
    Some(observed)
}
pub(crate) fn open(app: &AppHandle) {
    let app = app.clone();
    let owner = app.clone();
    let _ = app.run_on_main_thread(move || { let _ = crate::mini::show_main(&owner); });
}
fn inform(app:&AppHandle,message:impl Into<String>){open(app);app.dialog().message(message.into()).title("iPixly").show(|_|{});}
fn toggle(app:&AppHandle)->Result<(),String>{
    // Re-read the current worker on the actual menu action, never trust text.
    let state=app.state::<Mutex<AppState>>();
    let paused={
        let g=state.lock().map_err(|_|"Архив недоступен")?;
        let w=g.importer.as_ref().ok_or("Выберите архив")?;
        if w.stop.load(Ordering::Acquire)||w.resetting.load(Ordering::Acquire){return Err("Дождитесь завершения текущей операции.".into())}
        w.paused.load(Ordering::Acquire)
    };
    if paused{
        // Exact same fresh USB validation as the open window. If the scan is
        // absent/expired, open the window rather than bypassing source grants.
        let result=crate::commands::resume_queue_blocking(app)?;
        let result=serde_json::to_value(result).map_err(|_|"Статус очереди недоступен")?;
        if let Some(n)=result.get("unavailable").and_then(|n|n.as_u64()).filter(|n|*n>0){
            inform(app,format!("Недоступно файлов: {n}. Готовые файлы не затронуты. Проверьте подключение iPhone и очередь."));
        }
    }else{crate::commands::pause_queue(state)?;}
    Ok(())
}
// Explicit exit bypasses CloseRequested (which is deliberately hide-to-tray).
// Only call after the existing durable queue and Apple autoimport gates settle.
// Stop the native child HWND on the UI thread, not the blocking queue worker.
fn request_exit(app:&AppHandle)->Result<(),String>{
    app.state::<crate::apple_auto::AutoState>().stop();
    let exit_app=app.clone();
    app.run_on_main_thread(move||{
        crate::native_player_commands::stop_all_on_main();
        READY.store(false, Ordering::Release);
        exit_app.exit(0);
    }).map_err(|_|"Не удалось завершить iPixly; очередь сохранена.".into())
}
pub(crate) fn request_close(app:&AppHandle){
    let Some(action)=Action::enter() else{return};
    let app=app.clone();
    tauri::async_runtime::spawn_blocking(move||{
        let _action=action;
        if let Err(e)=close_safely(&app){inform(&app,e);}
    });
}
fn close_safely(app:&AppHandle)->Result<(),String>{
    #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))]
    let cloud=app.state::<crate::cloud_sync_runtime::CloudSyncRuntime>();
    #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))]
    let _cloud_inhibit=cloud.inhibit(true)?;
    let auto=app.state::<crate::apple_auto::AutoState>();let _auto=auto.inhibit_close()?;
    let state=app.state::<Mutex<AppState>>();
    let owners = state.lock().map_err(|_| "Архив недоступен")?.manual_archives();
    let mut queues = Vec::new();
    for owner in &owners {
        if owner.worker.resetting.load(Ordering::Acquire) { return Err("Дождитесь сброса очереди".into()) }
        queues.push(owner.jobs(false)?);
    }
    for (owner, jobs) in owners.iter().zip(&queues) {
        owner.worker.pause();
        jobs.park_folder().map_err(|_| "Не удалось приостановить очередь")?;
    }
    let deadline=Instant::now()+Duration::from_secs(30);
    loop {
        #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))]
        let cloud_busy = cloud.busy();
        #[cfg(not(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app")))]
        let cloud_busy = false;
        if !cloud_busy && !auto.busy() {
            if let Ok(current) = state.try_lock() {
                let active = current.manual_archives();
                if active.len() != owners.len() || !active.iter().all(|a| owners.iter().any(|b| Arc::ptr_eq(&a.worker, &b.worker))) {
                    return Err("Открытые архивы изменились. Повторите выход.".into());
                }
                let gates = owners.iter().map(|owner| owner.worker.gate.try_lock()).collect::<Result<Vec<_>,_>>();
                if let Ok(_gates) = gates {
                    for (owner, jobs) in owners.iter().zip(&queues) {
                        if owner.worker.resetting.load(Ordering::Acquire) { return Err("Дождитесь сброса очереди".into()) }
                        owner.worker.pause();
                        jobs.park_folder().map_err(|_| "Не удалось сохранить очередь")?;
                    }
                    for owner in &owners {
                        owner.worker.stop.store(true,Ordering::Release);
                        owner.worker.wake();
                    }
                    return request_exit(app);
                }
            }
        }
        if Instant::now()>=deadline{return Err("Очереди поставлены на паузу. Дождитесь завершения текущего файла и повторите выход.".into())}
        std::thread::sleep(Duration::from_millis(150));
    }
}

pub fn setup(app:&AppHandle)->tauri::Result<()>{
    READY.store(false,Ordering::Release);
    let Some(tray)=app.tray_by_id("ipixly-tray") else{return Ok(())};
    let item_open=MenuItem::with_id(app,OPEN,"Открыть iPixly",true,None::<&str>)?;
    let item_toggle=MenuItem::with_id(app,TOGGLE,"Пауза",false,None::<&str>)?;
    let item_sync=MenuItem::with_id(app,SYNC,"Синхронизировать сейчас",true,None::<&str>)?;
    let item_auto=MenuItem::with_id(app,AUTO_PAUSE,"Пауза автоимпорта",true,None::<&str>)?;
    let item_close=MenuItem::with_id(app,CLOSE,"Выйти",true,None::<&str>)?;
    let menu=Menu::with_items(app,&[&item_open,&item_sync,&item_auto,&item_toggle,&item_close])?;
    tray.set_menu(Some(menu))?;
    tray.set_show_menu_on_left_click(false)?;
    tray.on_menu_event(|app,event|{
        let id=event.id().as_ref();
        if id==OPEN{open(app);return}
        if id==CLOSE{request_close(app);return}
        if id==SYNC{crate::mini::sync_now(app);return}
        if id==AUTO_PAUSE{crate::mini::toggle_automatic_pause(app);return}
        if id!=TOGGLE{return}
        let Some(action)=Action::enter() else{return};
        let app=app.clone();
        tauri::async_runtime::spawn_blocking(move||{
            let _action=action;
            let result=toggle(&app);
            if let Err(e)=result{inform(&app,e);}
        });
    });
    READY.store(true,Ordering::Release);
    let app=app.clone();
    std::thread::spawn(move||{
        let mut last:Option<Display>=None;
        let mut last_auto_pause = false;
        while READY.load(Ordering::Acquire){
            let paused = crate::mini::automatic_paused();
            if paused != last_auto_pause {
                let _ = item_auto.set_text(if paused { "Продолжить автоимпорт" } else { "Пауза автоимпорта" });
                let _ = item_sync.set_enabled(!paused);
                last_auto_pause = paused;
            }
            if let Some(mut d)=snapshot(&app){
                if paused { d.tooltip.push_str(" · автоимпорт на паузе"); }
                if last.as_ref()!=Some(&d){
                    let _=tray.set_tooltip(Some(&d.tooltip));
                    let _=item_toggle.set_text(d.label);
                    let _=item_toggle.set_enabled(d.enabled);
                    if let Some(w)=app.get_webview_window("main"){
                        let status=match d.bar{Bar::None=>ProgressBarStatus::None,Bar::Normal=>ProgressBarStatus::Normal,Bar::Paused=>ProgressBarStatus::Paused,Bar::Error=>ProgressBarStatus::Error,Bar::Indeterminate=>ProgressBarStatus::Indeterminate};
                        let _=w.set_progress_bar(ProgressBarState{status:Some(status),progress:Some(d.percent)});
                    }
                    last=Some(d);
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn real_done_errors_and_pause_status(){
        let s=QueueSummary{total:10,done:4,error:1,queued:5,..Default::default()};
        let d=display(Some(&s),false,false,false);
        assert_eq!(d.percent,50);assert_eq!(d.bar,Bar::Normal);assert!(d.enabled);assert!(d.tooltip.contains("5/10"));assert!(d.tooltip.contains("успешно: 4"));assert!(d.tooltip.contains("ошибок: 1"));
        let p=display(Some(&s),true,false,false);assert_eq!(p.bar,Bar::Paused);assert_eq!(p.label,"Продолжить ручной импорт");
        assert!(!display(Some(&s),false,true,false).enabled);
    }
    #[test]
    fn active_cloud_does_not_add_a_manual_queue_action() {
        let cloud = with_cloud_activity(display(None,false,false,false),true);
        assert_eq!(cloud.bar,Bar::Indeterminate);
        assert!(cloud.tooltip.contains("iCloud"));
        assert!(!cloud.enabled);
        let combined = with_cloud_activity(display(None,false,false,true),true);
        assert!(combined.tooltip.contains("Wi-Fi")&&combined.tooltip.contains("iCloud"));
    }

    #[test]fn idle_wifi_no_fake_progress(){
        let s=QueueSummary{total:2,done:2,..Default::default()};
        assert_eq!(display(Some(&s),false,false,false).bar,Bar::None);
        let d=display(Some(&s),false,false,true);assert_eq!(d.bar,Bar::Indeterminate);assert_eq!(d.percent,0);assert!(!d.enabled);
        let e=QueueSummary{total:2,done:1,source_unavailable:1,..Default::default()};
        assert_eq!(display(Some(&e),false,false,false).bar,Bar::Error);
    }
}
