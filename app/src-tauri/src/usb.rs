use idevice::{
    IdeviceService,
    afc::{AfcClient, opcode::AfcFopenMode},
    usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdDevice},
};
use ipixly_core::store::Store;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    io::Write,
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const SOURCE: &str = "apple_usb";
const MAX_FILES: usize = 5000;
const CHUNK: usize = 128 * 1024; // bounded interactive preview
// idevice 0.1.68's AFC MAX_TRANSFER is 1 MiB per request. Import can
// amortize USB round trips without changing validation or preview budgets.
const IMPORT_CHUNK: usize = 1024 * 1024;
fn import_read_size(remaining:u64)->usize{remaining.min(IMPORT_CHUNK as u64) as usize}
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, Serialize)]
pub struct UsbFile {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub modified: i64,
    pub rel: String,
    pub iso: String,
    /// Native-only provenance from the exact matched primary PhotoDB row.
    #[serde(skip)] pub verified_metadata: Option<VerifiedUsbMetadata>,
}
#[derive(Clone)]
pub struct VerifiedUsbMetadata {pub captured_iso:Option<String>,pub tz_offset_minutes:Option<i64>,pub favorite:Option<bool>,pub albums:Vec<ipixly_core::apple_metadata::AppleAlbumTag>,pub collections:Vec<ipixly_core::apple_metadata::AppleCollectionTag>,pub location:Option<ipixly_core::apple_metadata::AppleLocation>,pub subtypes:Vec<ipixly_core::apple_metadata::AppleMediaSubtype>}
impl std::fmt::Debug for VerifiedUsbMetadata {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result { f.debug_struct("VerifiedUsbMetadata").field("capture_available",&self.captured_iso.is_some()).field("album_count",&self.albums.len()).field("collection_count",&self.collections.len()).field("location_available",&self.location.is_some()).field("subtype_count",&self.subtypes.len()).finish_non_exhaustive() }
}

#[derive(Serialize)]
pub struct UsbScan {
    pub files: Vec<UsbFile>,
    pub truncated: bool,
}

fn local_addr() -> UsbmuxdAddr {
    // Never obey a network endpoint from environment. Apple Devices exposes
    // the Windows usbmuxd service on loopback; this app opens no listener.
    UsbmuxdAddr::TcpSocket(SocketAddrV4::new(Ipv4Addr::LOCALHOST, UsbmuxdAddr::DEFAULT_PORT).into())
}

async fn timed<T, E: std::fmt::Display>(
    f: impl Future<Output = Result<T, E>>,
    label: &str,
) -> Result<T, String> {
    match tokio::time::timeout(TIMEOUT, f).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(_)) => Err(format!(
            "{label}: проверьте кабель, Apple Devices, разблокировку и доверие"
        )),
        Err(_) => Err(format!("{label}: время ожидания истекло")),
    }
}

fn valid_device(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
}

fn safe_component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 180
        && !s.starts_with('.')
        && !s.ends_with('.')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

fn valid_folder(s: &str) -> bool {
    s.strip_prefix("/DCIM/").is_some_and(safe_component)
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum DirectPathPolicy{Supported,Nested,Unsafe,UnsupportedType}
/// Diagnostic-only classification of the exact existing policy. Never grants
/// another path or relaxes the import's own independent validation.
pub(crate) fn direct_path_policy(s:&str)->(DirectPathPolicy,Option<&str>){
    let Some(rel)=s.strip_prefix("/DCIM/")else{return (DirectPathPolicy::Unsafe,None)};
    let Some((folder,name))=rel.split_once('/')else{return (DirectPathPolicy::Unsafe,None)};
    if name.contains('/'){return (DirectPathPolicy::Nested,None)}
    if !safe_component(folder)||!safe_component(name){return (DirectPathPolicy::Unsafe,None)}
    if !crate::state::is_media(Path::new(name)){return (DirectPathPolicy::UnsupportedType,Some(folder))}
    (DirectPathPolicy::Supported,Some(folder))
}
pub(crate) fn valid_file(s: &str) -> bool {
    s.rsplit_once('/').is_some_and(|(parent, name)| {
        valid_folder(parent) && safe_component(name) && crate::state::is_media(Path::new(name))
    })
}

async fn listed() -> Result<Vec<UsbmuxdDevice>, String> {
    let addr = local_addr();
    let mut mux = timed(addr.connect(0), "Apple Mobile Device Service недоступен").await.map_err(|_|"Apple Mobile Device Service недоступен".to_string())?;
    let devices = timed(mux.get_devices(), "Не удалось получить список USB").await?;
    Ok(devices
        .into_iter()
        .filter(|d| d.connection_type == Connection::Usb && valid_device(&d.udid))
        .collect())
}

pub async fn devices() -> Result<Vec<String>, String> {
    let mut ids: Vec<_> = listed().await?.into_iter().map(|d| d.udid).collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

pub async fn connect(udid: &str) -> Result<AfcClient, String> {
    if !valid_device(udid) {
        return Err("Недопустимый идентификатор устройства".into());
    }
    let mut hits = listed().await?.into_iter().filter(|d| d.udid == udid);
    let device = hits.next().ok_or("Выбранный iPhone не подключён по USB")?;
    if hits.next().is_some() {
        return Err("Неоднозначное USB-подключение".into());
    }
    let provider = device.to_provider(local_addr(), "ipixly-usb");
    // IdeviceService::connect reads the OS pairing record; no Pair call.
    timed(AfcClient::connect(&provider), "Не удалось открыть файлы Apple: разблокируйте устройство и подтвердите доверие в Apple Devices").await
}

pub(crate) type Meta = std::collections::HashMap<String, String>;
/// Private native read-only interface. LAN supplies a bounded authenticated
/// implementation; both transports use the same gallery and staging checks.
pub(crate) trait MediaSource {
    fn stat(&mut self,path:&str)->impl Future<Output=Result<Meta,String>>+Send;
    fn names(&mut self,path:&str)->impl Future<Output=Result<Vec<String>,String>>+Send;
    fn copy_original(&mut self,path:&str,size:u64,stage:&mut tempfile::NamedTempFile)->impl Future<Output=Result<String,String>>+Send;
}
impl MediaSource for AfcClient {
    async fn stat(&mut self,path:&str)->Result<Meta,String>{
        timed(self.get_file_info_raw(path),"Cannot inspect Apple file").await
    }
    async fn names(&mut self,path:&str)->Result<Vec<String>,String>{
        timed(self.list_dir(path),"Cannot list Apple directory").await
    }
    async fn copy_original(&mut self,path:&str,size:u64,stage:&mut tempfile::NamedTempFile)->Result<String,String>{
        let mut file=timed(self.open(path,AfcFopenMode::RdOnly),"Cannot open Apple file").await?;
        let mut hash=Sha256::new();let mut remaining=size;
        while remaining>0{
            let n=import_read_size(remaining);
            let bytes=timed(file.read_n(n),"Apple file read failed").await?;
            if bytes.is_empty()||bytes.len()>n{return Err("Incomplete Apple source".into())}
            hash.update(&bytes);stage.write_all(&bytes).map_err(|e|e.to_string())?;remaining-=bytes.len() as u64;
        }
        if !timed(file.read_n(1),"Cannot verify Apple EOF").await?.is_empty(){return Err("Apple source grew".into())}
        timed(file.close(),"Cannot close Apple file").await?;
        stage.as_file().sync_all().map_err(|e|e.to_string())?;
        Ok(hash.finalize().iter().map(|b|format!("{b:02x}")).collect())
    }
}
fn regular(info: &Meta) -> bool {
    info.get("st_ifmt").map(String::as_str) == Some("S_IFREG")
        && !info.contains_key("st_link_target")
}
fn directory(info: &Meta) -> bool {
    info.get("st_ifmt").map(String::as_str) == Some("S_IFDIR")
        && !info.contains_key("st_link_target")
}
fn size(info: &Meta) -> Option<u64> {
    info.get("st_size")?.parse().ok()
}
fn mtime(info: &Meta) -> Option<i64> {
    info.get("st_mtime")?.parse().ok()
}

async fn check_folder(afc: &mut AfcClient, folder: &str) -> Result<(), String> {
    if !valid_folder(folder) {
        return Err("Доступна только обычная папка /DCIM".into());
    }
    let dcim = timed(afc.get_file_info_raw("/DCIM"), "Не удалось проверить DCIM").await?;
    let sub = timed(afc.get_file_info_raw(folder), "Не удалось проверить папку").await?;
    if !directory(&dcim) || !directory(&sub) {
        return Err("Отклонена ссылка или необычная папка".into());
    }
    Ok(())
}

pub async fn folders(udid: &str) -> Result<Vec<String>, String> {
    let mut afc = connect(udid).await?;
    let info = timed(afc.get_file_info_raw("/DCIM"), "DCIM недоступен").await?;
    if !directory(&info) {
        return Err("DCIM не обычная папка".into());
    }
    let mut results = Vec::new();
    let names = timed(afc.list_dir("/DCIM"), "Не удалось открыть DCIM").await?;
    for name in names.into_iter().filter(|n| safe_component(n)).take(1000) {
        let path = format!("/DCIM/{name}");
        let info = timed(
            afc.get_file_info_raw(path.clone()),
            "Не удалось прочитать папку",
        )
        .await?;
        if directory(&info) {
            results.push(path)
        }
    }
    results.sort();
    results.dedup();
    Ok(results)
}

fn entry(path: String, info: Meta) -> Option<UsbFile> {
    if !valid_file(&path) || !regular(&info) {
        return None;
    }
    let size = size(&info)?;
    if size == 0 || size > i64::MAX as u64 {
        return None;
    }
    let name = path.rsplit('/').next()?.to_owned();
    // AFC raw mtime is UTC nanoseconds. Do not convert idevice's local
    // naive timestamp back to UTC or discard subsecond changes.
    let modified = mtime(&info)?;
    let stamp = UNIX_EPOCH
        .checked_add(Duration::from_nanos(modified.max(0) as u64))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let (ym, iso) = crate::state::date_of(stamp);
    let rel = format!("imported/{ym}/iphone-{name}");
    Some(UsbFile {
        path,
        name,
        size,
        modified,
        rel,
        iso,
        verified_metadata:None,
    })
}

pub async fn scan(udid: &str, folder: &str) -> Result<UsbScan, String> {
    let mut afc = connect(udid).await?;
    check_folder(&mut afc, folder).await?;
    let mut names = timed(afc.list_dir(folder), "Не удалось открыть папку DCIM").await?;
    names.sort();
    names.dedup();
    let mut files = Vec::new();
    let mut seen = 0;
    for name in names {
        let path = format!("{folder}/{name}");
        if !valid_file(&path) {
            continue;
        }
        if seen >= MAX_FILES {
            return Ok(UsbScan {
                files,
                truncated: true,
            });
        }
        seen += 1;
        let info = timed(
            afc.get_file_info_raw(path.clone()),
            "Не удалось прочитать сведения о файле",
        )
        .await?;
        if let Some(f) = entry(path, info) {
            files.push(f)
        }
    }
    Ok(UsbScan {
        files,
        truncated: false,
    })
}

/// Read only camera-roll metadata across DCIM directories, never originals.
/// A single AFC connection avoids repeated trust handshakes. The UI pages this
/// bounded snapshot and explicitly selects files for the existing job queue.
#[derive(Clone,Serialize,serde::Deserialize)]
pub struct UsbCursor { pub folder:String, pub name:String }
#[derive(Serialize)]
pub struct UsbGallery {pub files:Vec<UsbFile>,pub next:Option<UsbCursor>,pub metadata_available:bool,pub media:std::collections::HashMap<String,GalleryMeta>,pub scanned_candidates:usize,pub excluded_or_unknown:usize,#[serde(skip)] pub observed_primary_rows:Vec<i64>,#[serde(skip)] pub listed_root_entries:Vec<String>}
#[derive(Clone,Serialize)]
pub struct GalleryMeta {pub primary:bool,#[serde(skip)] pub db_row_id:i64,pub favorite:Option<bool>,pub live_photo:bool,pub companion:Option<String>,pub captured:Option<i64>,pub timezone:Option<i32>,pub local_iso:Option<String>}
fn after_cursor(folder:&str,name:&str,cursor:Option<&UsbCursor>)->bool{
    cursor.is_none_or(|c|folder<c.folder.as_str()||(folder==c.folder&&name<c.name.as_str()))
}
fn metadata_for(index:&ipixly_core::apple_metadata::PhotoIndex,path:&str,listed:&[String])->Option<GalleryMeta>{
    if index.excluded(path){return None}
    let mut companion=None;
    let asset=if let Some(asset)=index.classify(path){
        if asset.live_photo{companion=index.paired_clip(path,listed)}
        asset
    }else{
        if !path.to_ascii_lowercase().ends_with(".mov"){return None}
        let stem=path.rsplit_once('.')?.0;
        let mut still=None;
        for p in listed {
            if p.rsplit_once('.').is_some_and(|(s,_)|s.eq_ignore_ascii_case(stem))
                && index.paired_clip(p,listed).as_deref().is_some_and(|c|c.eq_ignore_ascii_case(path)){
                if still.is_some(){return None}still=Some(p);
            }
        }
        let still=still?;companion=Some(still.clone());index.classify(still)?
    };
    let local_iso=asset.captured_unix_seconds.and_then(|secs|{
        let local=secs.checked_add(asset.timezone_offset_seconds.unwrap_or(0) as i64)?;
        let stamp=UNIX_EPOCH.checked_add(Duration::from_secs(u64::try_from(local).ok()?))?;
        Some(crate::state::date_of(stamp).1)
    });
    Some(GalleryMeta{primary:index.classify(path).is_some(),db_row_id:asset.row_id,favorite:asset.favorite,live_photo:asset.live_photo,companion,captured:asset.captured_unix_seconds,timezone:asset.timezone_offset_seconds,local_iso})
}

fn apply_capture(file:&mut UsbFile,meta:&GalleryMeta){
    // An unindexed candidate Live companion is not itself a verified PhotoDB row.
    // Keep its own file date for archival import until structured identity verifies it.
    if !meta.primary{return;}
    let mut captured_iso=None;
    if let Some(stamp)=meta.captured.and_then(|v|u64::try_from(v).ok()).and_then(|v|UNIX_EPOCH.checked_add(Duration::from_secs(v))){
        let (ym,iso)=crate::state::date_of(stamp);captured_iso=Some(iso.clone());file.iso=iso;file.rel=format!("imported/{ym}/iphone-{}",file.name);
    }
    let tz_offset_minutes=if captured_iso.is_some(){meta.timezone.filter(|v|v%60==0).map(|v|i64::from(v/60))}else{None};
    file.verified_metadata=Some(VerifiedUsbMetadata{captured_iso,tz_offset_minutes,favorite:meta.favorite,albums:Vec::new(),collections:Vec::new(),location:None,subtypes:Vec::new()});
}
fn apply_gallery_metadata(file:&mut UsbFile,m:&GalleryMeta,index:&ipixly_core::apple_metadata::PhotoIndex){
    apply_capture(file,m);
    if m.primary{if let Some(meta)=file.verified_metadata.as_mut(){
        if let Some(tags)=index.user_albums(m.db_row_id){meta.albums=tags.to_vec();}
        if let Some(tags)=index.collections(m.db_row_id){meta.collections=tags.to_vec();}
        meta.location=index.location(m.db_row_id);
        if let Some(subtypes)=index.media_subtypes(m.db_row_id){meta.subtypes=subtypes.to_vec();}
    }}
}
/// Metadata-only inspection of a native selected primary from the current
/// coherent PhotoIndex. DB path is a hint, never authority over the remote FS:
/// verify exact ordinary DCIM directory and current directory listing first.
/// At most the primary and its existing conservative Live companion.
pub(crate) async fn priority_primary_connected(afc:&mut impl MediaSource,index:&ipixly_core::apple_metadata::PhotoIndex,primary:&str)->Result<Vec<UsbFile>,String>{
    if !valid_file(primary)||index.excluded(primary)||!index.classify(primary).is_some_and(|a|a.path==primary&&!a.excluded){return Ok(vec![])}
    let Some((folder,name))=primary.rsplit_once('/')else{return Ok(vec![])};
    if !directory(&afc.stat("/DCIM").await?){return Err("DCIM is not a regular directory".into())}
    let folder_name=folder.strip_prefix("/DCIM/").ok_or("Invalid DCIM path")?;
    if !afc.names("/DCIM").await?.iter().any(|n|n==folder_name){return Ok(vec![])}
    if !directory(&afc.stat(folder).await?){return Ok(vec![])}
    let names=afc.names(folder).await?;
    if !names.iter().any(|n|n==name){return Ok(vec![])}
    let mut listed:Vec<String>=names.into_iter().filter(|n|safe_component(n)).map(|n|format!("{folder}/{n}")).filter(|p|valid_file(p)).collect();
    listed.sort();listed.dedup();
    let Some(meta)=metadata_for(index,primary,&listed).filter(|m|m.primary)else{return Ok(vec![])};
    let info=afc.stat(primary).await?;
    let Some(mut still)=entry(primary.to_owned(),info)else{return Ok(vec![])};
    apply_gallery_metadata(&mut still,&meta,index);
    let mut files=vec![still];
    if let Some(clip)=meta.companion.as_deref().filter(|clip|listed.iter().any(|p|p==clip)){
        if let Some(cm)=metadata_for(index,clip,&listed).filter(|m|!m.primary&&m.companion.as_deref()==Some(primary)){
            let info=afc.stat(clip).await?;
            if let Some(mut f)=entry(clip.to_owned(),info){apply_gallery_metadata(&mut f,&cm,index);files.push(f);}
        }
    }
    Ok(files)
}
pub async fn gallery(udid:&str,cursor:Option<UsbCursor>,index:Option<&ipixly_core::apple_metadata::PhotoIndex>,raw:bool)->Result<UsbGallery,String>{
    if index.is_none()&&!raw{return Ok(empty_gallery())}
    let mut afc=connect(udid).await?;
    gallery_connected(&mut afc,cursor,index,raw).await
}
fn empty_gallery()->UsbGallery{UsbGallery{files:vec![],next:None,metadata_available:false,media:Default::default(),scanned_candidates:0,excluded_or_unknown:0,observed_primary_rows:vec![],listed_root_entries:vec![]}}
pub(crate) async fn gallery_connected(afc:&mut impl MediaSource,cursor:Option<UsbCursor>,index:Option<&ipixly_core::apple_metadata::PhotoIndex>,raw:bool)->Result<UsbGallery,String>{
    let metadata_available=index.is_some();
    let mut media=std::collections::HashMap::new();let mut excluded_or_unknown=0;let mut observed_primary_rows=Vec::new();
    if !metadata_available&&!raw{return Ok(UsbGallery{files:vec![],next:None,metadata_available,media,scanned_candidates:0,excluded_or_unknown:0,observed_primary_rows,listed_root_entries:vec![]})}
    if cursor.as_ref().is_some_and(|c|!safe_component(&c.folder)||!safe_component(&c.name)){return Err("Invalid gallery cursor".into())}
    if !directory(&afc.stat("/DCIM").await?){return Err("DCIM is not a regular directory".into())}
    let mut dirs=afc.names("/DCIM").await?;
    dirs.retain(|n|safe_component(n)); dirs.sort(); dirs.dedup(); dirs.reverse();
    if dirs.len()>10000{return Err("Too many camera directories".into())}
    let listed_root_entries=dirs.clone();
    let mut files=Vec::new(); let mut last=cursor.clone();
    let deadline=std::time::Instant::now()+Duration::from_secs(25);
    let mut seen=0;
    for name in dirs {
        if cursor.as_ref().is_some_and(|c|name>c.folder){continue}
        let dir=format!("/DCIM/{name}");
        if !directory(&afc.stat(&dir).await?){continue}
        let mut names=afc.names(&dir).await?;
        names.sort(); names.dedup(); names.reverse();
        let listed:Vec<String>=names.iter().map(|n|format!("{dir}/{n}")).filter(|p|valid_file(p)).collect();
        for filename in names {
            if !after_cursor(&name,&filename,cursor.as_ref()){continue}
            let path=format!("{dir}/{filename}");
            // The directory listing is already in hand. Count exact visible DB
            // rows without reading additional originals, even if the file type
            // is unsupported or later fails the regular/nonzero check.
            if let Some(asset)=index.and_then(|i|i.classify(&path)).filter(|a|!a.excluded){observed_primary_rows.push(asset.row_id);}
            if !valid_file(&path){continue}
            if seen>0&&(seen>=500 || std::time::Instant::now()>=deadline){return Ok(UsbGallery {files,next:last,metadata_available,media,scanned_candidates:seen,excluded_or_unknown,observed_primary_rows,listed_root_entries})}
            seen+=1;last=Some(UsbCursor{folder:name.clone(),name:filename});
            let m=index.and_then(|i|metadata_for(i,&path,&listed));
            if metadata_available&&m.is_none(){excluded_or_unknown+=1;continue}
            let info=afc.stat(&path).await?;
            if let Some(mut f)=entry(path,info){if let Some(m)=m{if let Some(i)=index{apply_gallery_metadata(&mut f,&m,i);}media.insert(f.path.clone(),m);}files.push(f)}
        }
    }
    Ok(UsbGallery {files,next:None,metadata_available,media,scanned_candidates:seen,excluded_or_unknown,observed_primary_rows,listed_root_entries})
}
const THUMB_MAX:u64=512*1024;
fn thumbnail_path(path:&str)->Option<String>{
    valid_file(path).then(||format!("/PhotoData/Thumbnails/V2{path}/5005.JPG"))
}
fn valid_jpeg(bytes:&[u8])->bool{bytes.len()>=4 && bytes.starts_with(&[0xff,0xd8]) && bytes.ends_with(&[0xff,0xd9])}

// A missing cache entry is ordinary; permission, timeout and transport
// failures are terminal for this connection. Do not treat loss of trust as a
// missing thumbnail and carry on reading other files.
async fn thumbnail_stat(afc:&mut AfcClient,path:&str)->Result<Option<Meta>,String>{
    use idevice::{IdeviceError,afc::errors::AfcError};
    match tokio::time::timeout(TIMEOUT,afc.get_file_info_raw(path)).await{
        Ok(Ok(info))=>Ok(Some(info)),
        Ok(Err(IdeviceError::Afc(AfcError::ObjectNotFound)))=>Ok(None),
        _=>Err("Миниатюры iPhone недоступны: проверьте подключение и доверие".into()),
    }
}
// iOS-provided JPEG cache path documented in Rollport v0.5.0 phone.rs
// (MIT). No original fallback reads: missing thumbnails remain placeholders.
async fn thumbnail(afc:&mut AfcClient, expected:&UsbFile)->Result<Option<String>,String>{
    use base64::Engine;
    let Some(path)=thumbnail_path(&expected.path) else{return Ok(None)};
    let folder=expected.path.rsplit_once('/').unwrap().0;
    check_folder(afc,folder).await?;
    let Some(source)=thumbnail_stat(afc,&expected.path).await? else{return Ok(None)};
    if !same_file(&source,expected){return Ok(None)}
    // Refuse a symbolic link in any component of the cache path.
    let mut prefix=String::new();
    for component in path.trim_start_matches('/').split('/').take(6){
        prefix.push('/');prefix.push_str(component);
        let Some(info)=thumbnail_stat(afc,&prefix).await? else{return Ok(None)};
        if !directory(&info){return Ok(None)}
    }
    let Some(info)=thumbnail_stat(afc,&path).await? else{return Ok(None)};
    let Some(n)=size(&info).filter(|n|*n>0 && *n<=THUMB_MAX) else{return Ok(None)};
    if !regular(&info){return Ok(None)}
    let mut file=timed(afc.open(path.clone(),AfcFopenMode::RdOnly),"Thumbnail unavailable").await?;
    let read:Result<Option<Vec<u8>>,String>=async{
        let mut bytes=Vec::with_capacity(n as usize);
        while bytes.len()<n as usize{
            let remaining=(n as usize-bytes.len()).min(CHUNK);
            let part=timed(file.read_n(remaining),"Thumbnail read failed").await?;
            if part.is_empty()||part.len()>remaining{return Ok(None)}
            bytes.extend_from_slice(&part);
        }
        if !timed(file.read_n(1),"Thumbnail size check failed").await?.is_empty(){return Ok(None)}
        Ok(Some(bytes))
    }.await;
    // If a transport error occurred, do not send more AFC commands.
    let bytes=read?;
    timed(file.close(),"Thumbnail close failed").await?;
    let Some(bytes)=bytes else{return Ok(None)};
    let Some(after)=thumbnail_stat(afc,&path).await? else{return Ok(None)};
    let Some(source)=thumbnail_stat(afc,&expected.path).await? else{return Ok(None)};
    if !same_file(&source,expected)||!regular(&after)||size(&after)!=Some(n)||mtime(&after)!=mtime(&info)||!valid_jpeg(&bytes){return Ok(None)}
    Ok(Some(format!("data:image/jpeg;base64,{}",base64::engine::general_purpose::STANDARD.encode(bytes))))
}
// Optional import-only cover retrieval. The caller owns the exact AFC connection
// and bounds the entire operation; a transport error invalidates that connection.
async fn cover_stat(afc:&mut AfcClient,path:String)->Result<Option<Meta>,()>{
    use idevice::{IdeviceError,afc::errors::AfcError};
    match afc.get_file_info_raw(path).await{
        Ok(m)=>Ok(Some(m)),
        Err(IdeviceError::Afc(AfcError::ObjectNotFound|AfcError::PermDenied))=>Ok(None),
        Err(_)=>Err(()),
    }
}
async fn selected_cover_bytes(afc:&mut AfcClient,expected:&UsbFile)->Result<Option<Vec<u8>>,()>{
    let Some(path)=thumbnail_path(&expected.path)else{return Ok(None)};
    let Some((folder,_))=expected.path.rsplit_once('/')else{return Ok(None)};
    for dir in ["/DCIM",folder]{
        let Some(m)=cover_stat(afc,dir.to_owned()).await? else{return Ok(None)};
        if !directory(&m){return Ok(None)}
    }
    let Some(source_before)=cover_stat(afc,expected.path.clone()).await? else{return Ok(None)};
    if !same_file(&source_before,expected){return Ok(None)}
    let mut prefix=String::new();
    for component in path.trim_start_matches('/').split('/').take(6){
        prefix.push('/');prefix.push_str(component);
        let Some(m)=cover_stat(afc,prefix.clone()).await? else{return Ok(None)};
        if !directory(&m){return Ok(None)}
    }
    let Some(before)=cover_stat(afc,path.clone()).await? else{return Ok(None)};
    if !regular(&before){return Ok(None)}
    let Some(n)=size(&before).filter(|n|*n>0&&*n<=THUMB_MAX)else{return Ok(None)};
    let Some(modified)=mtime(&before)else{return Ok(None)};
    let mut file=match afc.open(path.clone(),AfcFopenMode::RdOnly).await{
        Ok(f)=>f,
        Err(idevice::IdeviceError::Afc(idevice::afc::errors::AfcError::ObjectNotFound|idevice::afc::errors::AfcError::PermDenied))=>return Ok(None),
        Err(_)=>return Err(()),
    };
    let data:Result<Option<Vec<u8>>,()>=async{
        let bytes=file.read_n(n as usize).await.map_err(|_|())?;
        if bytes.len()!=n as usize{return Ok(None)}
        let extra=file.read_n(1).await.map_err(|_|())?;
        if !extra.is_empty(){return Ok(None)}
        Ok(Some(bytes))
    }.await;
    let closed=file.close().await.map_err(|_|());
    let data=data?;closed?;
    let Some(bytes)=data else{return Ok(None)};
    let Some(after)=cover_stat(afc,path).await? else{return Ok(None)};
    if !regular(&after)||size(&after)!=Some(n)||mtime(&after)!=Some(modified){return Ok(None)}
    let Some(source_after)=cover_stat(afc,expected.path.clone()).await? else{return Ok(None)};
    if !same_file(&source_after,expected)||!crate::apple_cover_cache::bounded_jpeg(&bytes){return Ok(None)}
    Ok(Some(bytes))
}

/// Injectable only for deterministic tests; production uses a single AFC.
trait ThumbnailReader{
    fn read_thumb(&mut self,file:&UsbFile)->impl Future<Output=Result<Option<String>,String>>;
}
impl ThumbnailReader for AfcClient{
    async fn read_thumb(&mut self,file:&UsbFile)->Result<Option<String>,String>{thumbnail(self,file).await}
}
async fn revoked(current:&impl Fn()->bool){
    while current(){tokio::time::sleep(Duration::from_millis(100)).await}
}
async fn thumbnail_batch(source:&mut impl ThumbnailReader,files:&[UsbFile],current:&impl Fn()->bool,limit:Duration)->Result<Vec<Option<String>>,String>{
    if files.is_empty()||files.len()>8{return Err("Preview batch limit".into())}
    let deadline=tokio::time::Instant::now()+limit;
    let mut out=Vec::with_capacity(files.len());
    for f in files{
        if !current(){return Err("USB gallery replaced".into())}
        let value=tokio::select!{
            biased;
            _=revoked(current)=>return Err("USB gallery replaced".into()),
            value=tokio::time::timeout_at(deadline,source.read_thumb(f))=>value.unwrap_or_else(|_|Err("Thumbnail batch timed out".into())),
        };
        if !current(){return Err("USB gallery replaced".into())}
        match value{
            Ok(data)=>out.push(data),
            Err(err)=>{
                // Never reconnect or send another command within this batch.
                // Keep already verified images in their exact input positions.
                if !out.iter().any(Option::is_some){return Err(err)}
                out.resize(files.len(),None);
                return Ok(out)
            }
        }
    }
    Ok(out)
}
pub(crate) async fn thumbnails_checked(udid:&str,files:&[UsbFile],current:impl Fn()->bool)->Result<Vec<Option<String>>,String>{
    if files.is_empty()||files.len()>8||!current(){return Err("Preview unavailable".into())}
    let mut afc=tokio::select!{
        biased;
        _=revoked(&current)=>return Err("USB gallery replaced".into()),
        result=connect(udid)=>result?,
    };
    thumbnail_batch(&mut afc,files,&current,Duration::from_secs(45)).await
}
pub async fn thumbnails(udid:&str,files:&[UsbFile])->Result<Vec<Option<String>>,String>{
    thumbnails_checked(udid,files,||true).await
}

/// Explicit viewer-only read. This never imports an asset or opens the phone for write.
pub fn preview_format(file:&UsbFile)->Option<(&'static str,&'static str,u64)>{
    let ext=file.name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str(){
        "jpg"|"jpeg"=>("image",".jpg",32*1024*1024),
        "png"=>("image",".png",32*1024*1024),
        "gif"=>("image",".gif",32*1024*1024),
        "webp"=>("image",".webp",32*1024*1024),
        "bmp"=>("image",".bmp",32*1024*1024),
        "avif"=>("image",".avif",32*1024*1024),
        "heic"|"heif"=>("image",".heic",32*1024*1024),
        "mov"=>("video",".mov",256*1024*1024),
        "mp4"|"m4v"=>("video",".mp4",256*1024*1024),
        "webm"=>("video",".webm",256*1024*1024),
        _=>return None
    })
}
fn preview_magic(ext:&str,b:&[u8])->bool{
    match ext{
        ".jpg"=>b.starts_with(&[0xff,0xd8,0xff]),
        ".png"=>b.starts_with(b"\x89PNG\r\n\x1a\n"),
        ".gif"=>b.starts_with(b"GIF87a")||b.starts_with(b"GIF89a"),
        ".webp"=>b.starts_with(b"RIFF")&&b.get(8..12)==Some(b"WEBP"),
        ".bmp"=>b.starts_with(b"BM"),
        ".heic"|".avif"|".mov"|".mp4"=>b.get(4..8)==Some(b"ftyp"),
        ".webm"=>b.starts_with(&[0x1a,0x45,0xdf,0xa3]),
        _=>false
    }
}
pub async fn preview_original(udid:&str,expected:&UsbFile,cancel:&std::sync::atomic::AtomicBool)->Result<tempfile::NamedTempFile,String>{
    use std::sync::atomic::Ordering;
    let (_,ext,max)=preview_format(expected).ok_or("Unsupported preview format")?;
    if !valid_file(&expected.path)||expected.size==0||expected.size>max{return Err("Preview size limit exceeded".into())}
    let mut stage=tempfile::Builder::new().prefix("ipixly-view-").suffix(ext).tempfile().map_err(|_|"Local preview unavailable")?;
    if fs4::available_space(stage.path().parent().ok_or("Local preview unavailable")?).map_err(|_|"Local disk unavailable")?.saturating_sub(512*1024*1024)<expected.size{return Err("Insufficient local preview space".into())}
    let mut afc=connect(udid).await?;
    check_folder(&mut afc,expected.path.rsplit_once('/').unwrap().0).await?;
    if !same_file(&timed(afc.get_file_info_raw(expected.path.clone()),"Media unavailable").await?,expected){return Err("Media changed; refresh gallery".into())}
    if cancel.load(Ordering::Acquire){return Err("Preview cancelled".into())}
    let mut file=timed(afc.open(expected.path.clone(),AfcFopenMode::RdOnly),"Media unavailable").await?;
    let deadline=std::time::Instant::now()+Duration::from_secs(90);
    let read:Result<(),String>=async{
        let mut remaining=expected.size;let mut first=true;
        while remaining>0 {
            if cancel.load(Ordering::Acquire)||std::time::Instant::now()>=deadline{return Err("Preview cancelled or timed out".into())}
            let n=remaining.min(CHUNK as u64) as usize;
            let bytes=timed(file.read_n(n),"Preview read failed").await?;
            if bytes.is_empty()||bytes.len()>n{return Err("Incomplete media".into())}
            if first{if !preview_magic(ext,&bytes){return Err("Unsupported media content".into())}first=false}
            stage.write_all(&bytes).map_err(|_|"Local preview unavailable")?;
            remaining-=bytes.len() as u64;
        }
        if !timed(file.read_n(1),"Preview size check failed").await?.is_empty(){return Err("Media changed".into())}
        stage.as_file().sync_all().map_err(|_|"Local preview unavailable")?;
        Ok(())
    }.await;
    let close=timed(file.close(),"Preview close failed").await;
    read?;close?;
    if cancel.load(Ordering::Acquire)||!same_file(&timed(afc.get_file_info_raw(expected.path.clone()),"Media unavailable").await?,expected){return Err("Media changed or preview cancelled".into())}
    Ok(stage)
}
fn same_file(info: &Meta, expected: &UsbFile) -> bool {
    regular(info) && size(info) == Some(expected.size) && mtime(info) == Some(expected.modified)
}

pub(crate) async fn validate_download_source(afc:&mut impl MediaSource,expected:&UsbFile)->Result<(),String>{
    if !valid_file(&expected.path)||expected.size==0{return Err("Invalid Apple candidate".into())}
    let folder = expected.path.rsplit_once('/').unwrap().0;
    if !directory(&afc.stat("/DCIM").await?) || !directory(&afc.stat(folder).await?) {
        return Err("Apple source directory changed".into());
    }
    let info=afc.stat(&expected.path).await?;
    if !same_file(&info, expected) {
        return Err("Оригинал изменился, выберите его снова".into());
    }
    Ok(())
}
/// Download only the user-selected original. A bounded local staging file is
/// intentionally not a visible archive original; Store will independently
/// hash/verify it before the catalog and queue are updated.
pub(crate) async fn download_connected(
    afc: &mut impl MediaSource,
    expected: &UsbFile,
    store: &Store,
) -> Result<(tempfile::NamedTempFile, String), String> {
    if !valid_file(&expected.path) || expected.size == 0 {
        return Err("Небезопасный путь USB".into());
    }
    let stage = store.ensure_staging_dir().map_err(|e|e.to_string())?;
    if stage.canonicalize().ok().as_ref() != Some(&stage) {
        return Err("Небезопасная временная папка".into());
    }
    // Both the AFC staging and Store's atomic publish staging need space.
    if fs4::available_space(store.root())
        .map_err(|e| e.to_string())?
        .saturating_sub(ipixly_core::store::KEEP_FREE)
        < expected.size.saturating_mul(2)
    {
        return Err("Недостаточно места для безопасной проверки USB-копии".into());
    }

    validate_download_source(afc,expected).await?;
    let mut stage = tempfile::Builder::new()
        .prefix("usb-")
        .suffix(".part")
        .tempfile_in(stage)
        .map_err(|e| e.to_string())?;
    let sha=afc.copy_original(&expected.path,expected.size,&mut stage).await?;
    let after=afc.stat(&expected.path).await?;
    if !same_file(&after, expected) {
        return Err("Источник изменился во время чтения".into());
    }
    Ok((stage, sha))
}

/// Legacy one-shot entrypoint; the import worker uses TransferSession instead.
pub async fn download(udid:&str,expected:&UsbFile,store:&Store)->Result<(tempfile::NamedTempFile,String),String>{
    if !valid_device(udid)||!valid_file(&expected.path)||expected.size==0{return Err("Недопустимый USB-файл".into())}
    let mut afc=connect(udid).await?;download_connected(&mut afc,expected,store).await
}

/// A single exact device connection slot. Never substitute a different UDID.
/// Dropping a slot also drops the underlying transport.
struct SessionCache<T>{current:Option<(String,T)>}
impl<T> Default for SessionCache<T>{fn default()->Self{Self{current:None}}}
impl<T> SessionCache<T>{
    fn matches(&self,udid:&str)->bool{self.current.as_ref().is_some_and(|(id,_)|id==udid)}
    fn clear(&mut self){self.current=None;}
    fn set(&mut self,udid:&str,value:T){self.current=Some((udid.to_owned(),value));}
    fn get_mut(&mut self,udid:&str)->Option<&mut T>{self.current.as_mut().filter(|(id,_)|id==udid).map(|(_,v)|v)}
}
/// Worker-local synchronous import session. One current-thread runtime and
/// one exclusive AFC connection for successful consecutive files on the same
/// device. Pause/stop ends the batch and drops this object. Every individual
/// file still performs folder, size and mtime checks before/after streaming,
/// staging, sync and read hash independently. Any failure invalidates AFC;
/// never reuse a potentially desynchronized socket after a timeout or panic.
#[derive(Default)]
pub struct TransferSession{
    connection:SessionCache<AfcClient>,
    runtime:Option<tokio::runtime::Runtime>,
    cover_writer:Option<crate::apple_cover_cache::CoverWriter>,
    cover_retry_after:Option<(String,std::time::Instant)>,
}
impl TransferSession{
    pub fn with_cover_cache(meta:std::path::PathBuf,root:&Path)->Self{
        Self{cover_writer:crate::apple_cover_cache::CoverWriter::for_archive(meta,root),..Self::default()}
    }
    /// Called only after successful verified archive publication/dedup of the
    /// selected USB original. No reconnect and no original bytes re-read.
    pub fn capture_cover(&mut self,udid:&str,expected:&UsbFile,sha:&str){
        if self.cover_retry_after.as_ref().is_some_and(|(id,until)|id==udid&&std::time::Instant::now()<*until){return}
        if !self.connection.matches(udid)||!valid_file(&expected.path){return}
        let Some(writer)=self.cover_writer.as_ref()else{return};
        if !writer.can_accept()||writer.already_has(sha){return}
        let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
            let rt=self.runtime.as_ref()?;
            let afc=self.connection.get_mut(udid)?;
            Some(rt.block_on(async{tokio::time::timeout(Duration::from_millis(800),selected_cover_bytes(afc,expected)).await}))
        }));
        match result{
            Ok(Some(Ok(Ok(Some(bytes)))))=>{if let Some(writer)=self.cover_writer.as_mut(){let _=writer.save(sha,&bytes);}},
            Ok(Some(Ok(Ok(None))))|Ok(None)=>{},
            // A cancelled or failed AFC operation may have an unread packet.
            // Preserve completed original; drop connection and cool down optional covers.
            Err(_)=>{self.connection.clear();self.runtime=None;self.cover_retry_after=Some((udid.to_owned(),std::time::Instant::now()+Duration::from_secs(30)));}
            _=>{self.connection.clear();self.cover_retry_after=Some((udid.to_owned(),std::time::Instant::now()+Duration::from_secs(30)));}
        }
    }
    /// Release AFC on pause, stop or idle. The local runtime can stay warm.
    pub fn disconnect(&mut self){self.connection.clear();}

    pub fn download(&mut self,udid:&str,expected:&UsbFile,store:&Store)->Result<(tempfile::NamedTempFile,String),String>{
        if !valid_device(udid)||!valid_file(&expected.path)||expected.size==0{self.disconnect();return Err("Недопустимый USB-файл".into())}
        let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
            if self.runtime.is_none(){self.runtime=Some(runtime()?)}
            let rt=self.runtime.as_ref().ok_or("USB runtime unavailable")?;
            let cache=&mut self.connection;
            rt.block_on(async{
                if !cache.matches(udid){cache.clear();let afc=connect(udid).await?;cache.set(udid,afc)}
                let afc=cache.get_mut(udid).ok_or("USB session unavailable")?;
                download_connected(afc,expected,store).await
            })
        }));
        match result{
            Ok(Ok(v))=>Ok(v),
            Ok(Err(why))=>{self.connection.clear();Err(why)},
            Err(_)=>{self.connection.clear();self.runtime=None;Err("USB-соединение прервано, переподключите iPhone".into())},
        }
    }
}
/// Separate runtime because the import worker is a synchronous thread.
pub fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn thumbnail_fixture_files()->Vec<UsbFile>{
        (0..4).map(|i|UsbFile{path:format!("/DCIM/100APPLE/{i}.JPG"),name:format!("{i}.JPG"),size:1,modified:1,rel:"x".into(),iso:"x".into(),verified_metadata:None}).collect()
    }
    struct FakeThumbnails{out:std::collections::VecDeque<Result<Option<String>,String>>,calls:usize}
    impl ThumbnailReader for FakeThumbnails{
        async fn read_thumb(&mut self,_:&UsbFile)->Result<Option<String>,String>{self.calls+=1;self.out.pop_front().expect("unexpected read")}
    }
    #[tokio::test]
    async fn usb_thumbnail_batch_keeps_prior_success_and_never_reads_tail(){
        let files=thumbnail_fixture_files();
        let mut fake=FakeThumbnails{out:[Ok(None),Ok(Some("jpeg".into())),Err("trust lost".into()),Ok(Some("must not read".into()))].into(),calls:0};
        assert_eq!(thumbnail_batch(&mut fake,&files,&||true,Duration::from_secs(1)).await.unwrap(),vec![None,Some("jpeg".into()),None,None]);
        assert_eq!(fake.calls,3);
        let mut fake=FakeThumbnails{out:[Ok(None),Err("trust lost".into())].into(),calls:0};
        assert!(thumbnail_batch(&mut fake,&files,&||true,Duration::from_secs(1)).await.is_err());
        assert_eq!(fake.calls,2);
    }
    #[tokio::test]
    async fn usb_thumbnail_batch_deadline_preserves_only_complete_jpeg(){
        struct Slow{calls:usize}
        impl ThumbnailReader for Slow{
            async fn read_thumb(&mut self,_:&UsbFile)->Result<Option<String>,String>{
                self.calls+=1;
                if self.calls>1{tokio::time::sleep(Duration::from_secs(1)).await}
                Ok(Some("complete".into()))
            }
        }
        let mut slow=Slow{calls:0};
        let files=thumbnail_fixture_files();
        let result=thumbnail_batch(&mut slow,&files,&||true,Duration::from_millis(20)).await.unwrap();
        assert_eq!(result,vec![Some("complete".into()),None,None,None]);assert_eq!(slow.calls,2);
    }
    #[tokio::test]
    async fn usb_thumbnail_batch_drops_results_when_revoked_and_skips_missing(){
        let files=thumbnail_fixture_files();
        let mut fake=FakeThumbnails{out:[Ok(None),Ok(Some("jpeg".into()))].into(),calls:0};
        assert_eq!(thumbnail_batch(&mut fake,&files[..2],&||true,Duration::from_secs(1)).await.unwrap(),vec![None,Some("jpeg".into())]);
        assert_eq!(fake.calls,2);
        let mut fake=FakeThumbnails{out:[Ok(Some("jpeg".into()))].into(),calls:0};
        let checks=std::cell::Cell::new(0);
        let current=||{let n=checks.get();checks.set(n+1);n<2};
        assert!(thumbnail_batch(&mut fake,&files,&current,Duration::from_secs(1)).await.is_err());
        assert_eq!(fake.calls,1);
    }
    #[tokio::test]
    async fn priority_primary_validates_current_dcim_and_live_without_reading_media(){
        struct Fake{seen:Vec<String>,symlink:bool,missing:bool}
        impl MediaSource for Fake{
            async fn stat(&mut self,path:&str)->Result<Meta,String>{
                self.seen.push(path.to_owned());
                let mut m=Meta::new();
                if path=="/DCIM"||path=="/DCIM/100APPLE"{
                    m.insert("st_ifmt".into(),"S_IFDIR".into());
                    if self.symlink&&path!="/DCIM"{m.insert("st_link_target".into(),"/outside".into());}
                }else{
                    m.insert("st_ifmt".into(),"S_IFREG".into());m.insert("st_size".into(),"5".into());
                    m.insert("st_mtime".into(),"1700000000000000000".into());
                }Ok(m)
            }
            async fn names(&mut self,path:&str)->Result<Vec<String>,String>{
                self.seen.push(path.to_owned());
                if path=="/DCIM"{Ok(vec!["100APPLE".into()])}
                else if self.missing{Ok(vec![])}else{Ok(vec!["SYNTH_LIVE.HEIC".into(),"SYNTH_LIVE.MOV".into(),"HIDDEN.JPG".into()])}
            }
            async fn copy_original(&mut self,_:&str,_:u64,_:&mut tempfile::NamedTempFile)->Result<String,String>{panic!("metadata-only priority must never read an original")}
        }
        let dir=tempfile::tempdir().unwrap();
        let db=dir.path().join("Photos.sqlite");
        std::fs::write(&db,include_bytes!("test_fixtures/priority_synthetic.bin")).unwrap();
        let index=ipixly_core::apple_metadata::read_photo_db(&db).unwrap();
        let mut fake=Fake{seen:vec![],symlink:false,missing:false};
        let files=priority_primary_connected(&mut fake,&index,"/DCIM/100APPLE/SYNTH_LIVE.HEIC").await.unwrap();
        assert_eq!(files.iter().map(|f|f.path.as_str()).collect::<Vec<_>>(),vec!["/DCIM/100APPLE/SYNTH_LIVE.HEIC","/DCIM/100APPLE/SYNTH_LIVE.MOV"]);
        assert!(files[0].verified_metadata.is_some());assert!(files[1].verified_metadata.is_none());
        fake.seen.clear();
        assert!(priority_primary_connected(&mut fake,&index,"/DCIM/100APPLE/HIDDEN.JPG").await.unwrap().is_empty());
        assert!(priority_primary_connected(&mut fake,&index,"/PhotoData/secret.jpg").await.unwrap().is_empty());assert!(fake.seen.is_empty());
        fake.symlink=true;
        assert!(priority_primary_connected(&mut fake,&index,"/DCIM/100APPLE/SYNTH_LIVE.HEIC").await.unwrap().is_empty());
        assert!(!fake.seen.iter().any(|p|p.ends_with(".HEIC")));fake.symlink=false;fake.missing=true;
        assert!(priority_primary_connected(&mut fake,&index,"/DCIM/100APPLE/SYNTH_LIVE.HEIC").await.unwrap().is_empty());
        // Same coherent PhotoIndex, earlier directory listing did not contain
        // the file. A later exact listing may expose the still and its paired
        // movie without changing metadata revision.
        fake.missing=false;fake.seen.clear();
        let late=priority_primary_connected(&mut fake,&index,"/DCIM/100APPLE/SYNTH_LIVE.HEIC").await.unwrap();
        assert_eq!(late.iter().map(|v|v.path.as_str()).collect::<Vec<_>>(),vec!["/DCIM/100APPLE/SYNTH_LIVE.HEIC","/DCIM/100APPLE/SYNTH_LIVE.MOV"]);
        assert!(fake.seen.iter().any(|p|p.ends_with("SYNTH_LIVE.HEIC")));
    }
    #[test]
    fn import_chunks_use_afc_limit_without_overreading_or_changing_preview(){
        assert_eq!(CHUNK,128*1024);
        assert_eq!(IMPORT_CHUNK,1024*1024);
        assert_eq!(import_read_size(0),0);
        assert_eq!(import_read_size(1),1);
        assert_eq!(import_read_size(IMPORT_CHUNK as u64-1),IMPORT_CHUNK-1);
        assert_eq!(import_read_size(IMPORT_CHUNK as u64+1),IMPORT_CHUNK);
        assert_eq!(import_read_size(u64::MAX),IMPORT_CHUNK);
        let mut remaining=2*IMPORT_CHUNK as u64+13;
        let mut requests=Vec::new();
        while remaining>0{let n=import_read_size(remaining);requests.push(n);remaining-=n as u64;}
        assert_eq!(requests,vec![IMPORT_CHUNK,IMPORT_CHUNK,13]);
        // A transport may return a short successful read. Next request still
        // accounts only for actual bytes, never past the expected file size.
        let mut remaining=IMPORT_CHUNK as u64+7;
        let first=import_read_size(remaining);assert_eq!(first,IMPORT_CHUNK);
        remaining-=17;
        assert_eq!(import_read_size(remaining),IMPORT_CHUNK-10);
    }
    #[test]
    fn rejects_outside_paths_and_special_names() {
        for p in [
            "/PhotoData/Photos.sqlite",
            "/DCIM/../x.jpg",
            "/DCIM/100APPLE/../x.jpg",
            "/DCIM/100APPLE/x.jpg:stream",
            "/DCIM/100APPLE/a/b.jpg",
            "/DCIM/100APPLE/x.exe",
            "/DCIM/100APPLE/.hidden.jpg",
            "/DCIM/100APPLE/x.jpg.",
        ] {
            assert!(!valid_file(p), "{p}")
        }
        assert!(valid_file("/DCIM/100APPLE/IMG_1234.HEIC"));
        assert!(valid_file("/DCIM/202512__/IMG_1234.MOV"));
        assert!(!valid_device("127.0.0.1:27015"));
    }

    #[test]
    fn thumbnail_path_and_jpeg_bounds(){
        assert_eq!(thumbnail_path("/DCIM/100APPLE/IMG_1.HEIC").unwrap(),"/PhotoData/Thumbnails/V2/DCIM/100APPLE/IMG_1.HEIC/5005.JPG");
        assert!(thumbnail_path("/DCIM/100APPLE/../secret.jpg").is_none());
        assert!(thumbnail_path("/PhotoData/secret.jpg").is_none());
        assert!(valid_jpeg(&[255,216,255,217]));assert!(!valid_jpeg(b"not a jpeg"));
    }

    #[test]
    fn descending_cursor_continues_without_repeating_boundary(){
        let c=UsbCursor{folder:"102APPLE".into(),name:"IMG_0500.JPG".into()};
        assert!(!after_cursor("103APPLE","IMG_0001.JPG",Some(&c)));
        assert!(!after_cursor("102APPLE","IMG_0500.JPG",Some(&c)));
        assert!(!after_cursor("102APPLE","IMG_0501.JPG",Some(&c)));
        assert!(after_cursor("102APPLE","IMG_0499.JPG",Some(&c)));
        assert!(after_cursor("101APPLE","IMG_9000.JPG",Some(&c)));
        assert!(after_cursor("103APPLE","IMG_0001.JPG",None));
    }
    #[test]
    fn gallery_metadata_filters_hidden_snapshot_and_unclassified(){
        let dir=tempfile::tempdir().unwrap();let db=dir.path().join("Photos.sqlite");
        std::fs::write(&db,include_bytes!("test_fixtures/apple_metadata_db.bin")).unwrap();
        std::fs::write(dir.path().join("Photos.sqlite-wal"),include_bytes!("test_fixtures/apple_metadata_wal.bin")).unwrap();
        let i=ipixly_core::apple_metadata::read_photo_db(&db).unwrap();
        let paths:Vec<String>=vec!["/DCIM/100APPLE/SYNTHETIC.HEIC".into(),"/DCIM/100APPLE/SYNTHETIC.MOV".into()];
        assert!(metadata_for(&i,&paths[0],&paths).is_none());
        assert!(metadata_for(&i,&paths[1],&paths).is_none());
        assert!(metadata_for(&i,"/DCIM/100APPLE/UNKNOWN.JPG",&paths).is_none());
    }

    #[test]
    fn capture_date_changes_archive_date_not_identity(){
        let mut f=UsbFile{path:"/DCIM/100APPLE/IMG.JPG".into(),name:"IMG.JPG".into(),size:5,modified:123,rel:"imported/1970-01/iphone-IMG.JPG".into(),iso:"1970-01-01T00:00:00Z".into(),verified_metadata:None};
        apply_capture(&mut f,&GalleryMeta{primary:true,db_row_id:1,favorite:Some(true),live_photo:false,companion:None,captured:Some(978307201),timezone:Some(3600),local_iso:None});
        assert_eq!(f.iso,"2001-01-01T00:00:01Z");assert_eq!(f.rel,"imported/2001-01/iphone-IMG.JPG");assert_eq!(f.modified,123);let m=f.verified_metadata.as_ref().unwrap();assert_eq!(m.captured_iso.as_deref(),Some("2001-01-01T00:00:01Z"));assert_eq!(m.tz_offset_minutes,Some(60));assert_eq!(m.favorite,Some(true));
    }
    #[test]
    fn viewer_format_and_magic_are_bounded(){
        let mut f=UsbFile{path:"/DCIM/100APPLE/a.jpg".into(),name:"a.jpg".into(),size:3,modified:1,rel:"x".into(),iso:"x".into(),verified_metadata:None};
        assert_eq!(preview_format(&f),Some(("image",".jpg",32*1024*1024)));
        assert!(preview_magic(".jpg",&[255,216,255]));assert!(!preview_magic(".jpg",b"<svg"));
        f.name="a.MOV".into();assert_eq!(preview_format(&f),Some(("video",".mov",256*1024*1024)));
        assert!(preview_magic(".mov",b"\x00\x00\x00\x18ftypqt  "));assert!(!preview_magic(".mov",b"MZ"));
        f.name="a.exe".into();assert!(preview_format(&f).is_none());
    }
    #[test]
    fn transfer_session_reuses_only_exact_device_and_drops_stale_transport(){
        use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
        struct Fake(Arc<AtomicUsize>);
        impl Drop for Fake{fn drop(&mut self){self.0.fetch_add(1,Ordering::SeqCst);}}
        let closed=Arc::new(AtomicUsize::new(0));let mut cache=SessionCache::default();
        assert!(!cache.matches("AABB"));cache.set("AABB",Fake(closed.clone()));
        assert!(cache.matches("AABB"));assert!(cache.get_mut("AABB").is_some());
        assert!(!cache.matches("aabb"));assert!(cache.get_mut("other").is_none());
        assert_eq!(closed.load(Ordering::SeqCst),0);
        cache.clear();assert_eq!(closed.load(Ordering::SeqCst),1);
        cache.set("other",Fake(closed.clone()));assert!(cache.matches("other"));
        drop(cache);assert_eq!(closed.load(Ordering::SeqCst),2);
    }
    #[test]
    fn transfer_session_is_lazy_without_any_device_access(){
        let s=TransferSession::default();assert!(s.runtime.is_none());assert!(s.connection.current.is_none());
    }
    #[test]
    fn invalid_transfer_path_fails_before_connecting_or_runtime(){
        let root=tempfile::tempdir().unwrap();let store=Store::new(root.path()).unwrap();
        let f=UsbFile{path:"/PhotoData/secret.jpg".into(),name:"secret.jpg".into(),size:1,modified:1,rel:"x".into(),iso:"x".into(),verified_metadata:None};
        let mut s=TransferSession::default();
        assert!(s.download("aabb",&f,&store).is_err());assert!(s.runtime.is_none());assert!(s.connection.current.is_none());
    }
    // Explicit manual hardware check: enumeration/count only, not AFC.
    #[test]
    #[ignore = "requires installed local Apple Devices service"]
    fn usb_discovery_count() {
        match runtime().unwrap().block_on(devices()) {
            Ok(ids) => println!("USB discovery succeeded; connected count={}", ids.len()),
            Err(e) => panic!("USB discovery unavailable: {e}"),
        }
    }
}
