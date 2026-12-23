//! Native player commands for explicitly opened, exact current archive assets.
//! No arbitrary paths, URLs, executable names, decoder flags, or raw Win32 handles.
#![cfg(windows)]
use crate::{
    archive_preview,
    native_player::{
        self, Action, Format, PhysicalRect, PlayerControl, PlayerHost, Revocation, Status,
        VerifiedVideo,
    },
    state::AppState,
    usb_session::{NativeUsbGrant, UsbSessionState},
};
use serde::Deserialize;
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::PCWSTR};
type Result<T> = std::result::Result<T, String>;
struct Reservation {
    request: String,
    cancel: Arc<AtomicBool>,
}
static PENDING: Mutex<Option<Reservation>> = Mutex::new(None);
// A stop can arrive before its asynchronous open. Keep bounded closed generations.
static CLOSED: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
fn remember_closed(request: &str) {
    if let Ok(mut closed) = CLOSED.lock() {
        if closed.iter().any(|x| x == request) {
            return;
        }
        if closed.len() >= 256 {
            closed.pop_front();
        }
        closed.push_back(request.to_owned());
    }
}
struct Viewer {
    request: String,
    host: PlayerHost,
    revoked: Revocation,
}
thread_local! {static HOST:RefCell<Option<Viewer>>=const{RefCell::new(None)};}
struct ControlEntry {
    request: String,
    control: PlayerControl,
    revoked: Revocation,
}
static CONTROL: Mutex<Option<ControlEntry>> = Mutex::new(None);
#[derive(Deserialize)]
pub(crate) struct Rect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}
impl From<Rect> for PhysicalRect {
    fn from(r: Rect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        }
    }
}
fn valid_request(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn main_window(window: &WebviewWindow) -> Result<()> {
    if window.label() != "main" {
        Err("Not the main viewer".into())
    } else {
        Ok(())
    }
}
fn decoder_dir(app: &AppHandle) -> Result<PathBuf> {
    Ok(app
        .path()
        .resource_dir()
        .map_err(|_| "Decoder resource unavailable")?
        .join("native-decoder"))
}
#[tauri::command]
pub(crate) fn native_video_available(app: AppHandle, window: WebviewWindow) -> bool {
    main_window(&window).is_ok()
        && decoder_dir(&app).is_ok_and(|p| native_player::decoder_present(&p))
}
fn reserve(request: &str) -> Result<Arc<AtomicBool>> {
    if !valid_request(request) {
        return Err("Invalid viewer request".into());
    }
    let mut slot = PENDING.lock().map_err(|_| "Viewer unavailable")?;
    if CLOSED
        .lock()
        .map_err(|_| "Viewer unavailable")?
        .iter()
        .any(|x| x == request)
    {
        return Err("Viewer cancelled".into());
    }
    if slot.is_some() {
        return Err("Another native viewer is active or closing".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    *slot = Some(Reservation {
        request: request.into(),
        cancel: cancel.clone(),
    });
    Ok(cancel)
}
fn release(request: &str, cancel: &Arc<AtomicBool>) {
    if let Ok(mut slot) = PENDING.lock() {
        if slot
            .as_ref()
            .is_some_and(|s| s.request == request && Arc::ptr_eq(&s.cancel, cancel))
        {
            cancel.store(true, Ordering::Release);
            slot.take();
            remember_closed(request);
        }
    }
}
fn local_drive(root: &Path) -> bool {
    let Some(Component::Prefix(p)) = root.components().next() else {
        return false;
    };
    let letter = match p.kind() {
        Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
        _ => return false,
    };
    let wide: [u16; 4] = [letter as u16, b':' as u16, b'\\' as u16, 0];
    matches!(unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) }, 2 | 3) // removable / fixed, never remote
}
fn format(file: &mut File, rel: &str, size: u64) -> Result<Format> {
    let ext = Path::new(rel)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "webm" {
        let mut b = [0u8; 4];
        file.seek(SeekFrom::Start(0))
            .map_err(|_| "Media unavailable")?;
        file.read_exact(&mut b).map_err(|_| "Media unavailable")?;
        return if b == [0x1a, 0x45, 0xdf, 0xa3] {
            Ok(Format::WebM)
        } else {
            Err("Unsupported video container".into())
        };
    }
    if !matches!(ext.as_str(), "mov" | "mp4" | "m4v") {
        return Err("Unsupported video container".into());
    }
    let mut at = 0u64;
    let mut n_atoms = 0;
    let (mut moov, mut media) = (false, false);
    while at < size {
        n_atoms += 1;
        if n_atoms > 4096 {
            return Err("Unsupported video container".into());
        }
        file.seek(SeekFrom::Start(at))
            .map_err(|_| "Media unavailable")?;
        let mut h = [0u8; 8];
        file.read_exact(&mut h)
            .map_err(|_| "Invalid QuickTime atom")?;
        let sz =
            u32::from_be_bytes(h[..4].try_into().map_err(|_| "Invalid QuickTime atom")?) as u64;
        let (n, head) = match sz {
            0 => (size - at, 8),
            1 => {
                let mut b = [0u8; 8];
                file.read_exact(&mut b)
                    .map_err(|_| "Invalid QuickTime atom")?;
                (u64::from_be_bytes(b), 16)
            }
            _ => (sz, 8),
        };
        if n < head || at.checked_add(n).is_none_or(|end| end > size) {
            return Err("Invalid QuickTime atom".into());
        }
        match &h[4..8] {
            b"moov" => moov = true,
            b"mdat" | b"moof" => media = true,
            _ => {}
        }
        at += n;
    }
    if moov && media {
        Ok(Format::QuickTime)
    } else {
        Err("Unsupported video container".into())
    }
}
fn verify(
    root: &Path,
    grant: archive_preview::MediaGrant,
    cancel: &AtomicBool,
    revoked: &Revocation,
) -> Result<VerifiedVideo> {
    let size=grant.size;
    if !local_drive(root) || size == 0 || size > i64::MAX as u64 {
        return Err("Media is not a local supported resource".into());
    }
    let (_, mut holds) = grant.open(root).ok_or("Media path unavailable")?;
    let mut file = holds.pop().ok_or("Media unavailable")?;
    if file.metadata().map_err(|_| "Media unavailable")?.len() != size {
        return Err("Media changed".into());
    }
    let fmt = format(&mut file, &grant.rel, size)?;
    file.seek(SeekFrom::Start(0))
        .map_err(|_| "Media unavailable")?;
    // Playback authorization is exact catalog path + held ordinary read-only handle,
    // checked size and bounded container probe, not a whole-file integrity audit.
    // Full SHA verification is a separate explicit operation.
    if cancel.load(Ordering::Acquire) || revoked.revoked() || grant.cancelled() {
        return Err("Viewer cancelled".into());
    }
    let meta=file.metadata().map_err(|_| "Media unavailable")?;
    if meta.len()!=size||grant.modified.is_some_and(|m|meta.modified().ok()!=Some(m))||grant.cancelled(){
        return Err("Media changed".into());
    }
    VerifiedVideo::from_verified_file(file, fmt, holds).map_err(str::to_owned)
}
async fn on_main<T: Send + 'static>(
    app: &AppHandle,
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(f());
    })
    .map_err(|_| "Viewer unavailable")?;
    tokio::time::timeout(std::time::Duration::from_secs(3), rx)
        .await
        .map_err(|_| "Native viewer UI timed out".to_string())?
        .map_err(|_| "Viewer unavailable".to_string())?
}
#[tauri::command]
pub(crate) async fn native_video_open(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Mutex<AppState>>,
    archive_path: String,
    asset_id: i64,
    rel_path: String,
    browse_session: Option<u64>,
    request: String,
    rect: Rect,
) -> Result<Status> {
    main_window(&window)?;
    let bundle = decoder_dir(&app)?;
    if !native_player::decoder_present(&bundle) {
        return Err("Verified native decoder unavailable".into());
    }
    let (root, grant, revoked) = {
        let g = state.lock().map_err(|_| "Archive unavailable")?;
        let a = g.archive.as_ref().filter(|a|a.root.to_string_lossy()==archive_path).ok_or("Archive changed")?;
        let grant=archive_preview::authorize_media(a,asset_id,&rel_path,browse_session).ok_or("Media not in current folder")?;
        if !crate::state::is_video(Path::new(&rel_path)){return Err("Not a video".into())}
        let mut revocations=vec![g.importer.as_ref().ok_or("Archive unavailable")?.stop.clone()];
        if let Some(cancel)=grant.browse_cancel.as_ref(){revocations.push(cancel.clone())}
        (a.root.clone(),grant,Revocation::new(revocations))
    };
    let cancel = reserve(&request)?;
    let wc = cancel.clone();
    let wr = revoked.clone();
    let media =
        tauri::async_runtime::spawn_blocking(move || verify(&root, grant, &wc, &wr))
            .await
            .map_err(|_| "Viewer unavailable".to_string())
            .and_then(|r| r);
    finish_open(app, window, request, rect, bundle, revoked, cancel, media).await
}

fn verify_usb(grant: NativeUsbGrant, cancel: &AtomicBool) -> Result<VerifiedVideo> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows::Win32::{
        Foundation::{GENERIC_READ, HANDLE},
        Storage::FileSystem::{
            FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            ReOpenFile,
        },
    };
    if cancel.load(Ordering::Acquire)
        || grant.revoked.revoked()
        || grant.size == 0
        || grant.size > i64::MAX as u64
        || !local_drive(grant.owner.path())
    {
        return Err("USB preview cancelled".into());
    }
    // Reopen the existing handle (not its pathname) with strictly read-only rights.
    // The temp owner has a write handle; Windows sharing must permit that existing handle.
    let handle = unsafe {
        ReOpenFile(
            HANDLE(grant.owner.as_file().as_raw_handle()),
            GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_FLAGS_AND_ATTRIBUTES(0),
        )
    }
    .map_err(|_| "USB preview unavailable")?;
    let mut file = unsafe { File::from_raw_handle(handle.0) };
    if file
        .metadata()
        .map_err(|_| "USB preview unavailable")?
        .len()
        != grant.size
    {
        return Err("USB preview changed".into());
    }
    let fmt = format(&mut file, &grant.source_path, grant.size)?;
    file.seek(SeekFrom::Start(0))
        .map_err(|_| "USB preview unavailable")?;
    if cancel.load(Ordering::Acquire)
        || grant.revoked.revoked()
        || file
            .metadata()
            .map_err(|_| "USB preview unavailable")?
            .len()
            != grant.size
    {
        return Err("USB preview cancelled or changed".into());
    }
    let media = VerifiedVideo::from_verified_file(file, fmt, vec![]).map_err(str::to_owned)?;
    Ok(media.retain_usb(grant.owner))
}

#[tauri::command]
pub(crate) async fn native_usb_video_open(
    app: AppHandle,
    window: WebviewWindow,
    sessions: State<'_, UsbSessionState>,
    preview_request: String,
    request: String,
    rect: Rect,
) -> Result<Status> {
    main_window(&window)?;
    let bundle = decoder_dir(&app)?;
    if !native_player::decoder_present(&bundle) {
        return Err("Verified native decoder unavailable".into());
    }
    let grant = sessions.native_video_grant(&preview_request)?;
    let revoked = grant.revoked.clone();
    let cancel = reserve(&request)?;
    let wc = cancel.clone();
    let media = tauri::async_runtime::spawn_blocking(move || verify_usb(grant, &wc))
        .await
        .map_err(|_| "Viewer unavailable".to_string())
        .and_then(|r| r);
    finish_open(app, window, request, rect, bundle, revoked, cancel, media).await
}

async fn finish_open(
    app: AppHandle,
    window: WebviewWindow,
    request: String,
    rect: Rect,
    bundle: PathBuf,
    revoked: Revocation,
    cancel: Arc<AtomicBool>,
    media: Result<VerifiedVideo>,
) -> Result<Status> {
    let revoked = revoked.with_flag(cancel.clone());
    let res = match media {
        Err(e) => Err(e),
        Ok(media) => {
            let rq = request.clone();
            let wc = cancel.clone();
            on_main(&app, move || {
                // Never hold global registry mutex or TLS RefCell during Win32 creation,
                // which can synchronously trigger Tauri window events.
                {
                    let slot = PENDING.lock().map_err(|_| "Viewer unavailable")?;
                    if revoked.revoked()
                        || !slot
                            .as_ref()
                            .is_some_and(|s| s.request == rq && Arc::ptr_eq(&s.cancel, &wc))
                    {
                        return Err("Viewer cancelled".into());
                    }
                }
                let occupied = HOST.with(|h| h.try_borrow().map(|v| v.is_some()).unwrap_or(true));
                if occupied {
                    return Err("Another native viewer active".into());
                }
                let player =
                    PlayerHost::open_on_main(&window, bundle, media, rect.into(), revoked.clone())
                        .map_err(str::to_owned)?;
                let control = player.control();
                let st = control.status().map_err(str::to_owned)?;
                let mut player = Some(player);
                // Recheck cancellation after native creation. No Win32 work below
                // registry locks; late stop has a separate atomic stop path.
                let slot = PENDING.lock().map_err(|_| "Viewer unavailable")?;
                if revoked.revoked()
                    || !slot
                        .as_ref()
                        .is_some_and(|s| s.request == rq && Arc::ptr_eq(&s.cancel, &wc))
                {
                    return Err("Viewer cancelled".into());
                }
                let mut control_slot = CONTROL.lock().map_err(|_| "Viewer unavailable")?;
                if control_slot.is_some() {
                    return Err("Another native viewer active".into());
                }
                HOST.with(|h| {
                    let mut host = h.try_borrow_mut().map_err(|_| "Viewer unavailable")?;
                    if host.is_some() {
                        return Err("Another native viewer active".into());
                    }
                    // No destructors under a borrow: only insert into an empty slot.
                    *host = Some(Viewer {
                        request: rq.clone(),
                        host: player.take().ok_or("Viewer unavailable")?,
                        revoked: revoked.clone(),
                    });
                    Ok::<(), String>(())
                })?;
                *control_slot = Some(ControlEntry {
                    request: rq,
                    control,
                    revoked,
                });
                Ok(st)
            })
            .await
        }
    };
    if res.is_err() {
        release(&request, &cancel);
        stop_matching_control(Some(&request));
        let rq = request.clone();
        let _ = app.run_on_main_thread(move || drop_matching_host_on_main(Some(&rq)));
    }
    res
}
fn control_for(request: &str) -> Result<PlayerControl> {
    if !valid_request(request) {
        return Err("Invalid viewer request".into());
    }
    let slot = CONTROL.lock().map_err(|_| "Viewer unavailable")?;
    let entry = slot
        .as_ref()
        .filter(|v| v.request == request && !v.revoked.revoked())
        .ok_or("Viewer cancelled")?;
    Ok(entry.control.clone())
}
fn surface_for(request: &str) -> Result<native_player::PlayerSurface> {
    if !valid_request(request) {
        return Err("Invalid viewer request".into());
    }
    HOST.with(|h| {
        let slot = h.try_borrow().map_err(|_| "Viewer unavailable")?;
        let v = slot
            .as_ref()
            .filter(|v| v.request == request && !v.revoked.revoked())
            .ok_or("Viewer cancelled")?;
        Ok(v.host.surface())
    })
}
fn stop_matching_control(request: Option<&str>) {
    let old = CONTROL.lock().ok().and_then(|mut slot| {
        if slot
            .as_ref()
            .is_some_and(|v| request.is_none_or(|r| v.request == r))
        {
            slot.take()
        } else {
            None
        }
    });
    if let Some(old) = old {
        old.control.stop();
    }
}
fn drop_matching_host_on_main(request: Option<&str>) {
    let old = HOST.with(|h| {
        h.try_borrow_mut().ok().and_then(|mut slot| {
            if slot
                .as_ref()
                .is_some_and(|v| request.is_none_or(|r| v.request == r))
            {
                slot.take()
            } else {
                None
            }
        })
    });
    drop(old); // HWND teardown/hide outside RefCell borrow.
}

#[tauri::command]
pub(crate) async fn native_video_resize(
    app: AppHandle,
    window: WebviewWindow,
    request: String,
    rect: Rect,
) -> Result<()> {
    main_window(&window)?;
    on_main(&app, move || {
        let surface = surface_for(&request)?;
        surface.resize_on_main(rect.into()).map_err(str::to_owned)
    })
    .await
}
#[tauri::command]
pub(crate) async fn native_video_action(
    window: WebviewWindow,
    request: String,
    action: String,
    number: Option<f64>,
) -> Result<()> {
    main_window(&window)?;
    let a = match (action.as_str(), number) {
        ("play", None) => Action::Play,
        ("pause", None) => Action::Pause,
        ("seek", Some(x)) if x.is_finite() && x >= 0. => Action::Seek(x),
        ("volume", Some(x)) if x.is_finite() && (0.0..=100.0).contains(&x) => Action::Volume(x),
        _ => return Err("Invalid player action".into()),
    };
    control_for(&request)?.action(a).map_err(str::to_owned)
}
#[tauri::command]
pub(crate) async fn native_video_status(window: WebviewWindow, request: String) -> Result<Status> {
    main_window(&window)?;
    control_for(&request)?.status().map_err(str::to_owned)
}
fn cancel_request(request: &str) -> Result<()> {
    let mut slot = PENDING.lock().map_err(|_| "Viewer unavailable")?;
    remember_closed(request);
    if slot.as_ref().is_some_and(|s| s.request == request) {
        if let Some(s) = slot.take() {
            s.cancel.store(true, Ordering::Release);
        }
    }
    Ok(())
}
#[tauri::command]
pub(crate) async fn native_video_stop(
    app: AppHandle,
    window: WebviewWindow,
    request: String,
) -> Result<()> {
    main_window(&window)?;
    if !valid_request(&request) {
        return Err("Invalid viewer request".into());
    }
    cancel_request(&request)?;
    stop_matching_control(Some(&request));
    // Return immediately; cancellation has already been signaled. Never wait
    // on a slow GPU/native child while the WebView is navigating away.
    let _ = app.run_on_main_thread(move || drop_matching_host_on_main(Some(&request)));
    Ok(())
}
// Must be invoked on the actual Tauri UI thread by main window close/minimize/navigation hooks.
pub(crate) fn stop_all_on_main() {
    if let Ok(mut slot) = PENDING.lock() {
        if let Some(s) = slot.take() {
            s.cancel.store(true, Ordering::Release);
            remember_closed(&s.request);
        }
    }
    stop_matching_control(None);
    drop_matching_host_on_main(None);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_request_tokens() {
        assert!(valid_request("video_129-2"));
        for s in ["", "../foo", "я", "foo/bar", "a:b"] {
            assert!(!valid_request(s));
        }
    }
    #[test]
    fn usb_grant_read_only_and_owner_retained() {
        use std::io::Write;
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        tmp.write_all(b"\0\0\0\x08moov\0\0\0\x08mdat").unwrap();
        let path = tmp.path().to_owned();
        let owner = Arc::new(tmp);
        let canceled = Arc::new(AtomicBool::new(false));
        let grant = NativeUsbGrant {
            owner: owner.clone(),
            source_path: "/DCIM/100APPLE/fixture.mov".into(),
            size: 16,
            revoked: Revocation::new(vec![canceled.clone()]),
        };
        let media = verify_usb(grant, &AtomicBool::new(false)).unwrap();
        drop(owner);
        assert!(path.exists());
        drop(media);
        assert!(!path.exists());
        assert!(!Revocation::new(vec![canceled.clone()]).revoked());
        canceled.store(true, Ordering::Release);
        assert!(Revocation::new(vec![canceled]).revoked());
    }

    #[test]
    fn container_fixture_and_reject_truncation() {
        let mut f = tempfile::tempfile().unwrap();
        use std::io::Write;
        f.write_all(b"\0\0\0\x08moov\0\0\0\x08mdat").unwrap();
        assert!(matches!(format(&mut f, "a.mov", 16), Ok(Format::QuickTime)));
        assert!(format(&mut f, "a.mov", 15).is_err());
        assert!(format(&mut f, "a.m3u", 16).is_err());
    }
}
