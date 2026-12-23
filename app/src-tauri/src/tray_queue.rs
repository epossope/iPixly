//! Native tray controls for the current archive. Never create queue work or
//! infer progress from timers; the same durable queue and USB grants apply.
use std::{sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use tauri::{AppHandle,Manager,menu::{Menu,MenuItem},window::{ProgressBarState,ProgressBarStatus}};
use tauri_plugin_dialog::DialogExt;
use crate::state::AppState;
use ifoto_core::jobs::QueueSummary;
const OPEN:&str="ipixly.tray.open";
const TOGGLE:&str="ipixly.tray.toggle";
const CLOSE:&str="ipixly.tray.close";
static ACTION:AtomicBool=AtomicBool::new(false);
struct Action;
impl Action {fn enter()->Option<Self>{ACTION.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).ok().map(|_|Self)}}
impl Drop for Action {fn drop(&mut self){ACTION.store(false,Ordering::Release)}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Bar {None,Normal,Paused,Error,Indeterminate}
#[derive(Clone,Debug,PartialEq,Eq)]
struct Display {tooltip:String,label:&'static str,enabled:bool,bar:Bar,percent:u64}
fn display(s:Option<&QueueSummary>,paused:bool,resetting:bool,wifi:bool)->Display{
    let idle=Display{tooltip:"iPixly — нет активной очереди".into(),label:"Пауза",enabled:false,bar:Bar::None,percent:0};
    if wifi{return Display{tooltip:"iPixly — приём по Wi-Fi".into(),bar:Bar::Indeterminate,..idle}}
    let Some(s)=s else{return idle};
    let pending=s.discovered.saturating_add(s.queued).saturating_add(s.copying).saturating_add(s.verifying).saturating_add(s.paused);
    let errors=s.error.saturating_add(s.source_unavailable);
    if pending==0&&errors==0{return idle}
    // The progress percentage counts successfully settled + failed records,
    // not invented bytes; label separately identifies completed and errors.
    let total=s.total.max(s.done.saturating_add(errors).saturating_add(pending));
    let settled=s.done.saturating_add(errors).min(total);
    let percent=if total==0{0}else{((settled as u128*100)/(total as u128)) as u64};
    let title=if resetting{"Сброс очереди"}else if paused&&pending>0{"Пауза"}else if pending>0{"Импорт"}else{"Есть ошибки"};
    let tooltip=format!("iPixly — {title}: {settled}/{total} ({percent}%), успешно: {}, ошибок: {errors}",s.done);
    let bar=if resetting{Bar::Indeterminate}else if pending>0&&paused{Bar::Paused}else if pending>0{Bar::Normal}else{Bar::Error};
    Display{tooltip,label:if paused{"Возобновить"}else{"Пауза"},enabled:pending>0&&!resetting,bar,percent}
}
fn snapshot(app:&AppHandle)->Option<Display>{
    let st=app.try_state::<Mutex<AppState>>()?;
    let g=st.try_lock().ok()?;
    let wifi=crate::localsend_ui::archive_switch_blocked(app);
    if let (Some(a),Some(w))=(&g.archive,&g.importer){
        let summary=a.jobs.queue_summary().ok()?;
        let paused=w.paused.load(Ordering::Acquire);
        Some(display(Some(&summary),paused,w.resetting.load(Ordering::Acquire),wifi))
    }else{Some(display(None,false,false,wifi))}
}
fn open(app:&AppHandle){if let Some(w)=app.get_webview_window("main"){let _=w.unminimize();let _=w.show();let _=w.set_focus();}}
fn inform(app:&AppHandle,message:impl Into<String>){open(app);app.dialog().message(message.into()).title("iPixly").show(|_|{});}
fn toggle(app:&AppHandle)->Result<(),String>{
    // Re-read the current worker on the actual menu action, never trust text.
    let state=app.state::<Mutex<AppState>>();
    let paused={
        let g=state.lock().map_err(|_|"Архив недоступен")?;
        if crate::localsend_ui::archive_switch_blocked(app){return Err("Сначала остановите приём по Wi-Fi.".into())}
        let w=g.importer.as_ref().ok_or("Выберите архив")?;
        if w.stop.load(Ordering::Acquire)||w.resetting.load(Ordering::Acquire){return Err("Дождитесь завершения текущей операции.".into())}
        w.paused.load(Ordering::Acquire)
    };
    if paused{
        // Exact same fresh USB validation as the open window. If the scan is
        // absent/expired, open the window rather than bypassing source grants.
        let result=crate::commands::resume_queue(state,app.state::<crate::usb_session::UsbSessionState>())?;
        let result=serde_json::to_value(result).map_err(|_|"Статус очереди недоступен")?;
        if let Some(n)=result.get("unavailable").and_then(|n|n.as_u64()).filter(|n|*n>0){
            inform(app,format!("Недоступно файлов: {n}. Готовые файлы не затронуты. Проверьте подключение iPhone и очередь."));
        }
    }else{crate::commands::pause_queue(state)?;}
    Ok(())
}
fn close_safely(app:&AppHandle)->Result<(),String>{
    let state=app.state::<Mutex<AppState>>();
    let owner={
        let g=state.lock().map_err(|_|"Архив недоступен")?;
        if crate::localsend_ui::archive_switch_blocked(app){return Err("Остановите приём по Wi-Fi, затем закройте приложение.".into())}
        if let (Some(a),Some(w))=(&g.archive,&g.importer){
            if w.resetting.load(Ordering::Acquire){return Err("Дождитесь завершения сброса очереди.".into())}
            let s=a.jobs.queue_summary().map_err(|_|"Очередь недоступна")?;
            if s.discovered+s.queued+s.copying+s.verifying+s.paused>0{w.pause();a.jobs.park_folder().map_err(|_|"Не удалось приостановить очередь")?;}
            Some(w.clone())
        }else{None}
    };
    // Wait off the UI thread for the one current verified import; do not
    // terminate the process or force-close the window if the lease is busy.
    let deadline=Instant::now()+Duration::from_secs(30);
    loop{
        if let Ok(g)=state.try_lock(){
            if crate::localsend_ui::archive_switch_blocked(app){return Err("Остановите приём по Wi-Fi, затем закройте приложение.".into())}
            let same=match (&owner,&g.importer){(None,None)=>true,(Some(a),Some(b))=>Arc::ptr_eq(a,b),_=>false};
            if !same{return Err("Архив сменился. Повторите закрытие.".into())}
            if let Some(w)=&owner{
                if w.resetting.load(Ordering::Acquire){return Err("Дождитесь завершения сброса очереди.".into())}
                if let Ok(_gate)=w.gate.try_lock(){
                    let a=g.archive.as_ref().ok_or("Архив недоступен")?;
                    let s=a.jobs.queue_summary().map_err(|_|"Очередь недоступна")?;
                    if s.copying==0&&s.verifying==0{
                        // A concurrent resume from the visible UI cannot start
                        // a new lease after this final archive/gate check.
                        w.pause();if a.jobs.folder_pending().map_err(|_|"Очередь недоступна")?>0{a.jobs.park_folder().map_err(|_|"Очередь недоступна")?;}
                        app.get_webview_window("main").ok_or("Окно недоступно")?.close().map_err(|_|"Не удалось закрыть окно")?;
                        w.stop.store(true,Ordering::Release);w.wake();
                        return Ok(())
                    }
                }
            }else{
                app.get_webview_window("main").ok_or("Окно недоступно")?.close().map_err(|_|"Не удалось закрыть окно")?;
                return Ok(())
            }
        }
        if Instant::now()>=deadline{return Err("Очередь поставлена на паузу. Дождитесь завершения текущего файла и закройте приложение ещё раз.".into())}
        std::thread::sleep(Duration::from_millis(150));
    }
}
pub fn setup(app:&AppHandle)->tauri::Result<()>{
    let Some(tray)=app.tray_by_id("ipixly-tray") else{return Ok(())};
    let item_open=MenuItem::with_id(app,OPEN,"Развернуть",true,None::<&str>)?;
    let item_toggle=MenuItem::with_id(app,TOGGLE,"Пауза",false,None::<&str>)?;
    let item_close=MenuItem::with_id(app,CLOSE,"Закрыть",true,None::<&str>)?;
    let menu=Menu::with_items(app,&[&item_open,&item_toggle,&item_close])?;
    tray.set_menu(Some(menu))?;
    tray.set_show_menu_on_left_click(false)?;
    tray.on_menu_event(|app,event|{
        let id=event.id().as_ref();
        if id==OPEN{open(app);return}
        if id!=TOGGLE&&id!=CLOSE{return}
        let Some(action)=Action::enter() else{return};
        let close=id==CLOSE;let app=app.clone();
        tauri::async_runtime::spawn_blocking(move||{
            let _action=action;
            let result=if close{close_safely(&app)}else{toggle(&app)};
            if let Err(e)=result{inform(&app,e);}
        });
    });
    let app=app.clone();
    std::thread::spawn(move||{
        let mut last:Option<Display>=None;
        while app.get_webview_window("main").is_some(){
            if let Some(d)=snapshot(&app){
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
        let p=display(Some(&s),true,false,false);assert_eq!(p.bar,Bar::Paused);assert_eq!(p.label,"Возобновить");
        assert!(!display(Some(&s),false,true,false).enabled);
    }
    #[test]fn idle_wifi_no_fake_progress(){
        let s=QueueSummary{total:2,done:2,..Default::default()};
        assert_eq!(display(Some(&s),false,false,false).bar,Bar::None);
        let d=display(Some(&s),false,false,true);assert_eq!(d.bar,Bar::Indeterminate);assert_eq!(d.percent,0);assert!(!d.enabled);
        let e=QueueSummary{total:2,done:1,source_unavailable:1,..Default::default()};
        assert_eq!(display(Some(&e),false,false,false).bar,Bar::Error);
    }
}
