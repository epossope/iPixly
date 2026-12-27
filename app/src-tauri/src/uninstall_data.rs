//! Explicit installed-app metadata purge. Never follows archive paths for
//! deletion; only exact proven generated service files under exe-parent/data.
//! Unknown cache, rollback/backup files and legacy AppData are retained.
#![cfg(windows)]
use std::{ffi::{c_void,OsString},fs::{self,File,OpenOptions},io::{self,Read,Seek,SeekFrom},os::windows::{ffi::OsStringExt,fs::{MetadataExt,OpenOptionsExt},io::AsRawHandle},path::{Path,PathBuf}};
use sha2::{Digest,Sha256};

#[link(name="kernel32")]
unsafe extern "system" {
    fn GetFinalPathNameByHandleW(h:*mut c_void,p:*mut u16,n:u32,flags:u32)->u32;
    fn GetFileInformationByHandle(h:*mut c_void,info:*mut u32)->i32;
    fn SetFileInformationByHandle(h:*mut c_void,class:i32,info:*const c_void,len:u32)->i32;
}
#[link(name="advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(key:isize,sub:*const u16,options:u32,access:u32,out:*mut isize)->i32;
    fn RegCloseKey(key:isize)->i32;
    fn RegGetValueW(key:isize,sub:*const u16,value:*const u16,flags:u32,kind:*mut u32,out:*mut c_void,size:*mut u32)->i32;
}
#[link(name="user32")]
unsafe extern "system" {
    fn MessageBoxW(hwnd:*mut c_void,text:*const u16,caption:*const u16,style:u32)->i32;
}
const BAD:&str="Небезопасное или неизвестное расположение служебных данных. Данные сохранены.";
fn bad()->io::Error {io::Error::other(BAD)}
fn wide(s:&str)->Vec<u16>{s.encode_utf16().chain([0]).collect()}
fn message(text:&str,style:u32)->i32{unsafe{MessageBoxW(std::ptr::null_mut(),wide(text).as_ptr(),wide("iPixly — удаление данных").as_ptr(),style)}}
const HKCU:isize=0x80000001u32 as i32 as isize;
const HKLM:isize=0x80000002u32 as i32 as isize;
const CANONICAL:&str=r"Software\Microsoft\Windows\CurrentVersion\Uninstall\iPixly";
const LEGACY:&str=r"Software\Microsoft\Windows\CurrentVersion\Uninstall\iFoto";
struct Registration(isize);
impl Drop for Registration{fn drop(&mut self){unsafe{RegCloseKey(self.0);}}}
fn registry_key(hive:isize,path:&str,view:u32)->io::Result<Option<Registration>>{
    let mut handle=0;let rc=unsafe{RegOpenKeyExW(hive,wide(path).as_ptr(),0,0x20019|view,&mut handle)};
    match rc{0=>Ok(Some(Registration(handle))),2=>Ok(None),_=>Err(bad())}
}
fn choose_registration<T>(canonical:Option<T>,legacy:Option<T>)->io::Result<T>{
    match (canonical,legacy){(Some(v),None)|(None,Some(v))=>Ok(v),_=>Err(bad())}
}
fn registration()->io::Result<Registration>{
    for view in [0x100,0x200]{for path in [CANONICAL,LEGACY]{
        if registry_key(HKLM,path,view)?.is_some(){return Err(bad())}
    }}
    choose_registration(registry_key(HKCU,CANONICAL,0x100)?,registry_key(HKCU,LEGACY,0x100)?)
}
impl Registration{
fn reg(&self,name:&str)->io::Result<String>{
    let n=wide(name);let mut b=vec![0u16;32768];let mut size=(b.len()*2) as u32;let mut kind=0;
    let rc=unsafe{RegGetValueW(self.0,std::ptr::null(),n.as_ptr(),2,&mut kind,b.as_mut_ptr().cast(),&mut size)};
    if rc!=0||kind!=1||size<2||size as usize>b.len()*2||size%2!=0{return Err(bad())}
    let units=&b[..size as usize/2];if units.last()!=Some(&0)||units[..units.len()-1].contains(&0){return Err(bad())}
    String::from_utf16(&units[..units.len()-1]).map_err(|_|bad())
}
}
fn quoted(s:&str)->io::Result<PathBuf>{
    let x=s.strip_prefix('"').and_then(|x|x.strip_suffix('"')).ok_or_else(bad)?;
    if x.contains('"'){return Err(bad())}let p=PathBuf::from(x);if !p.is_absolute(){return Err(bad())}Ok(p)
}
fn exists(p:&Path)->io::Result<bool>{match fs::symlink_metadata(p){Ok(_)=>Ok(true),Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(false),Err(e)=>Err(e)}}
pub(crate) fn hold_chain(p:&Path)->io::Result<Vec<File>> {
    if !p.is_absolute(){return Err(bad())}
    let mut a:Vec<_>=p.ancestors().filter(|p|p.is_absolute()).collect();a.reverse();
    if a.is_empty(){return Err(bad())}
    let mut holds=Vec::new();
    for d in a {
        let m=fs::symlink_metadata(d)?;
        if !m.is_dir()||m.file_attributes()&0x400!=0{return Err(bad())}
        let canonical=d.canonicalize()?;
        holds.push(crate::recovery_commands::checked_handle(&canonical,true)?);
    }
    Ok(holds)
}
fn exact_file(path:&Path)->io::Result<File>{
    let f=OpenOptions::new().access_mode(0x8000_0000|0x0001_0000).share_mode(1).custom_flags(0x0020_0000).open(path)?;
    let m=f.metadata()?;if !m.is_file()||m.file_attributes()&0x400!=0{return Err(bad())}
    let mut info=[0u32;13];
    if unsafe{GetFileInformationByHandle(f.as_raw_handle(),info.as_mut_ptr())}==0||info[10]!=1{return Err(bad())}
    let mut buf=vec![0u16;32768];let n=unsafe{GetFinalPathNameByHandleW(f.as_raw_handle(),buf.as_mut_ptr(),buf.len() as u32,0)};
    if n==0||n as usize>=buf.len(){return Err(bad())}
    let actual=PathBuf::from(OsString::from_wide(&buf[..n as usize]));
    if actual!=path{return Err(bad())}
    Ok(f)
}
fn small(f:&mut File)->io::Result<Vec<u8>>{
    if f.metadata()?.len()>1024*1024{return Err(bad())}f.seek(SeekFrom::Start(0))?;
    let mut b=Vec::new();f.take(1024*1024+1).read_to_end(&mut b)?;if b.len()>1024*1024{return Err(bad())}Ok(b)
}
fn outside_install(p:&Path,install:&Path)->io::Result<PathBuf>{
    if !p.is_absolute(){return Err(bad())}
    let canonical=p.canonicalize()?;if canonical.starts_with(install)||install.starts_with(&canonical){return Err(bad())}Ok(canonical)
}
fn hex_key(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
struct Plan{_dirs:Vec<File>,files:Vec<File>,retained:usize}
impl Plan{
    fn hold_dir(&mut self,p:&Path)->io::Result<()>{
        let m=fs::symlink_metadata(p)?;if !m.is_dir()||m.file_attributes()&0x400!=0{return Err(bad())}
        self._dirs.push(crate::recovery_commands::checked_handle(p,true)?);Ok(())
    }
    fn file(&mut self,p:&Path)->io::Result<Option<File>>{if !exists(p)?{return Ok(None)}exact_file(p).map(Some)}
    fn optional(&mut self,p:&Path)->io::Result<()> {if let Some(f)=self.file(p)?{self.files.push(f)}Ok(())}
}
fn plan(install:&Path)->io::Result<Plan>{
    let mut dirs=hold_chain(install)?;let installed=install.canonicalize()?;let data=installed.join("data");
    let mut out=Plan{_dirs:std::mem::take(&mut dirs),files:Vec::new(),retained:0};
    if !exists(&data)?{return Ok(out)}out.hold_dir(&data)?;
    // A valid installation lock must exist and be exclusively available to us.
    // Hold this exact handle until all other deletions complete.
    let lock=out.file(&data.join("installation.lock"))?.ok_or_else(bad)?;
    let config=data.join("config");
    if exists(&config)?{
        out.hold_dir(&config)?;
        let marker=config.join("layout-v1");let mut mark=out.file(&marker)?.ok_or_else(bad)?;
        if !ipixly_core::service_paths::valid_config_marker(&small(&mut mark)?){return Err(bad())}
        let mut unknown=false;
        for e in fs::read_dir(&config)?{
            let e=e?;let name=e.file_name();let Some(name)=name.to_str()else{unknown=true;out.retained+=1;continue};
            if name=="layout-v1"{continue}
            if name=="settings.json"{
                let mut f=exact_file(&e.path())?;let v:serde_json::Value=serde_json::from_slice(&small(&mut f)?).map_err(|_|bad())?;
                let path=v.get("archive").and_then(|v|v.as_str()).ok_or_else(bad)?;
                outside_install(Path::new(path),&installed)?;out.files.push(f);
            }else if name.strip_prefix("import-sources-").and_then(|x|x.strip_suffix(".json")).is_some_and(hex_key){
                let mut f=exact_file(&e.path())?;let paths:Vec<PathBuf>=serde_json::from_slice(&small(&mut f)?).map_err(|_|bad())?;
                for p in paths{outside_install(&p,&installed)?;}out.files.push(f);
            }else{unknown=true;out.retained+=1;}
        }
        if !unknown{out.files.push(mark)}else{out.retained+=1}
    }
    let archives=data.join("archives");
    if exists(&archives)?{
        out.hold_dir(&archives)?;
        let mut layout_locks=Vec::new();let mut verified=std::collections::HashSet::new();
        for e in fs::read_dir(&archives)?{
            let e=e?;let name=e.file_name();let Some(name)=name.to_str()else{out.retained+=1;continue};
            if name.strip_suffix(".layout.lock").is_some_and(hex_key){layout_locks.push(e.path());continue}
            if !hex_key(name){out.retained+=1;continue}
            let dir=e.path();out.hold_dir(&dir)?;
            let mut marker=out.file(&dir.join("archive.path"))?.ok_or_else(bad)?;
            let bytes=small(&mut marker)?;
            let identity=std::str::from_utf8(&bytes).map_err(|_|bad())?;
            let key:String=Sha256::digest(identity.as_bytes()).iter().map(|b|format!("{b:02x}")).collect();if key!=name{return Err(bad())}
            let original=outside_install(Path::new(identity),&installed)?;
            if original.to_str()!=Some(identity){return Err(bad())}
            let mut group=Vec::new();let mut unknown=false;
            for f in fs::read_dir(&dir)?{
                let f=f?;let n=f.file_name();let Some(n)=n.to_str()else{unknown=true;out.retained+=1;continue};
                if n=="archive.path"{continue}
                if matches!(n,"catalog.db"|"queue.db"){
                    let mut h=exact_file(&f.path())?;let mut header=[0u8;16];h.read_exact(&mut header)?;if &header!=b"SQLite format 3\0"{return Err(bad())}group.push(h);
                }else if matches!(n,"catalog.db-wal"|"catalog.db-shm"|"queue.db-wal"|"queue.db-shm"|"import-worker.lock"){
                    group.push(exact_file(&f.path())?);
                }else{unknown=true;out.retained+=1}
            }
            verified.insert(name.to_owned());
            out.files.append(&mut group);
            if !unknown{out.files.push(marker)}else{out.retained+=1;}
            // Layout lock is owned only when this exact marker was validated.
        }
        for path in layout_locks{
            let name=path.file_name().and_then(|n|n.to_str()).and_then(|n|n.strip_suffix(".layout.lock")).ok_or_else(bad)?;
            if verified.contains(name){out.optional(&path)?}else{out.retained+=1}
        }
    }
    for e in fs::read_dir(&data)?{let e=e?;if !matches!(e.file_name().to_str(),Some("installation.lock"|"config"|"archives")){out.retained+=1}}
    // Do not unlink installation lock if unknown files remain; app can reopen
    // and recover conservatively. It stayed held while all targets were opened.
    if out.retained==0{out.files.push(lock)}else{out._dirs.push(lock)}
    Ok(out)
}
fn apply(plan:Plan)->io::Result<usize>{
    let Plan{_dirs,files,retained}=plan;
    // Every target is an already held single-link exact file. Windows marks
    // it for unlink on close; no path-based delete, recursive remove, or fallback.
    for f in files{
        let flag=1u8;
        if unsafe{SetFileInformationByHandle(f.as_raw_handle(),4,(&flag as *const u8).cast(),1)}==0{return Err(io::Error::last_os_error())}
    }
    drop(_dirs);Ok(retained)
}
/// Exact per-user installation for the running executable (or the helper's
/// held live parent process image). The returned path is the original DOS
/// path from NSIS registration, not a caller-supplied relocation. Only
/// directory handles are retained: the closed executable may be replaced.
pub(crate) fn registered_update_destination(exe:&Path)->io::Result<(PathBuf,String,Vec<File>)>{
    if exe.file_name().and_then(|n|n.to_str())!=Some("ipixly.exe"){return Err(bad())}
    let registration=registration()?;
    let installed=quoted(&registration.reg("InstallLocation")?)?;
    let display=registration.reg("DisplayVersion")?;
    let parent=exe.parent().ok_or_else(bad)?;
    if registration.reg("MainBinaryName")?!="ipixly.exe"||registration.reg("DisplayName")?!="iPixly"||
        quoted(&registration.reg("UninstallString")?)?!=installed.join("uninstall.exe")||
        installed.canonicalize()?!=parent.canonicalize()?{return Err(bad())}
    let holds=hold_chain(&installed)?;
    let root=installed.canonicalize()?;
    // Check ordinary exact known files including link count under held
    // ancestors, but release file handles before the installer writes.
    let main=root.join("ipixly.exe");
    if exe.canonicalize()?!=main{return Err(bad())}
    let _main=crate::recovery_commands::checked_handle(&main,false)?;
    let _uninstaller=crate::recovery_commands::checked_handle(&root.join("uninstall.exe"),false)?;
    Ok((installed,display,holds))
}
pub(crate) fn registered_parent()->io::Result<(PathBuf,Vec<File>)>{
    let exe=std::env::current_exe()?;if exe.file_name().and_then(|x|x.to_str())!=Some("ipixly.exe"){return Err(bad())}
    let parent=exe.parent().ok_or_else(bad)?;
    let registration=registration()?;
    let installed=quoted(&registration.reg("InstallLocation")?)?;
    if registration.reg("MainBinaryName")?!="ipixly.exe"||registration.reg("DisplayName")?!="iPixly"||quoted(&registration.reg("UninstallString")?)?!=installed.join("uninstall.exe")||installed.canonicalize()?!=parent.canonicalize()?{return Err(bad())}
    let registered=hold_chain(&installed)?;
    Ok((parent.to_owned(),registered))
}
fn remove_matching_decoder(install:&Path,size:u64,sha:&str)->io::Result<bool>{
    let _held=hold_chain(install)?;
    let dir=install.canonicalize()?.join("native-decoder");
    if !exists(&dir)?{return Ok(true)}
    let _decoder=crate::recovery_commands::checked_handle(&dir,true)?;
    let path=dir.join("libmpv-2.dll");
    if !exists(&path)?{return Ok(true)}
    let mut f=exact_file(&path)?;
    if f.metadata()?.len()!=size{return Ok(false)}
    let mut hash=Sha256::new();let mut buf=[0u8;128*1024];let mut total=0u64;
    loop{let n=f.read(&mut buf)?;if n==0{break}total+=n as u64;if total>size{return Ok(false)}hash.update(&buf[..n]);}
    let got:String=hash.finalize().iter().map(|b|format!("{b:02x}")).collect();
    if total!=size||got!=sha{return Ok(false)}
    apply(Plan{_dirs:vec![_decoder],files:vec![f],retained:0})?;
    Ok(true)
}
/// Uninstallation removes the exact official opt-in decoder as app-owned
/// program content, never a user replacement or another linked file.
pub(crate) fn remove_pinned_decoder()->i32{
    match registered_parent().and_then(|(parent,_holds)|remove_matching_decoder(&parent,125790720,"94fb87247732c59915cd59808bc582e843a71c22214b7b6c1e5563aa8149cef4")){
        Ok(true)=>0,Ok(false)=>2,Err(_)=>1
    }
}
pub(crate) fn run()->i32{
    let result=(||->io::Result<i32>{
        let (parent,_registered)=registered_parent()?;
        let p=plan(&parent)?;
        if message("Удалить проверенные служебные файлы iPixly (настройки, каталог, история очереди)? Оригиналы фото и видео, отдельные архивы и резервные копии не удаляются. Это действие нельзя отменить.",0x4|0x30|0x100)!=6{return Ok(2)}
        let retained=apply(p)?;
        if retained>0{message("Проверенные служебные файлы удалены. Неизвестные файлы, кэш или резервные копии оставлены на месте для безопасности.",0x40);}
        Ok(0)
    })();
    match result{Ok(code)=>code,Err(_)=>{message("Удаление служебных данных не завершено. Непроверенные файлы сохранены; не удаляйте их вручную, если там могут быть оригиналы.",0x10);1}}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn registry_identity_requires_one_exact_registration(){
        assert_eq!(choose_registration(Some("canonical"),None).unwrap(),"canonical");
        assert_eq!(choose_registration(None,Some("legacy")).unwrap(),"legacy");
        assert!(choose_registration(Some("canonical"),Some("legacy")).is_err());
        assert!(choose_registration::<&str>(None,None).is_err());
    }
    fn setup()->(tempfile::TempDir,PathBuf,PathBuf){
        let t=tempfile::tempdir().unwrap();let root=t.path().canonicalize().unwrap();let install=root.join("app");let original=root.join("originals");
        fs::create_dir_all(install.join("data/config")).unwrap();fs::create_dir(&original).unwrap();
        fs::write(install.join("data/installation.lock"),b"").unwrap();
        fs::write(install.join("data/config/layout-v1"),b"ifoto-install-config-v1").unwrap();
        fs::write(install.join("data/config/settings.json"),serde_json::to_vec(&serde_json::json!({"archive":original.to_str().unwrap()})).unwrap()).unwrap();
        fs::write(original.join("keep.jpg"),b"synthetic original").unwrap();
        (t,install,original)
    }
    #[test]
    fn purge_exact_config_retains_unknown_original_and_backups(){
        let (_t,i,o)=setup();fs::write(i.join("data/config/unknown.jpg"),b"keep").unwrap();
        fs::write(i.join("data/backup.db"),b"backup").unwrap();
        assert!(apply(plan(&i).unwrap()).unwrap()>0);assert!(!i.join("data/config/settings.json").exists());
        assert!(i.join("data/config/layout-v1").exists());assert!(i.join("data/config/unknown.jpg").exists());assert!(i.join("data/backup.db").exists());assert_eq!(fs::read(o.join("keep.jpg")).unwrap(),b"synthetic original");
    }
    #[test]
    fn purge_rejects_archive_inside_install_and_link_without_changes(){
        let (_t,i,o)=setup();let inside=i.join("data");fs::write(i.join("data/config/settings.json"),serde_json::to_vec(&serde_json::json!({"archive":inside.to_str().unwrap()})).unwrap()).unwrap();
        assert!(plan(&i).is_err());assert!(i.join("data/config/settings.json").exists());
        fs::write(i.join("data/config/settings.json"),serde_json::to_vec(&serde_json::json!({"archive":o.to_str().unwrap()})).unwrap()).unwrap();
        fs::hard_link(i.join("data/config/settings.json"),o.join("hardlinked.json")).unwrap();
        assert!(plan(&i).is_err());assert!(o.join("hardlinked.json").exists());assert!(i.join("data/config/settings.json").exists());
    }
    #[test]
    fn purge_verified_catalog_and_queue_preserves_archive_originals(){
        let (_t,i,o)=setup();let identity=o.to_str().unwrap();
        let key:String=Sha256::digest(identity.as_bytes()).iter().map(|b|format!("{b:02x}")).collect();
        let archives=i.join("data/archives");let meta=archives.join(&key);fs::create_dir_all(&meta).unwrap();
        fs::write(meta.join("archive.path"),identity.as_bytes()).unwrap();
        drop(ipixly_core::catalog::Catalog::open(&meta.join("catalog.db")).unwrap());
        drop(ipixly_core::jobs::JobManager::open(&meta.join("queue.db")).unwrap());
        fs::write(archives.join(format!("{key}.layout.lock")),b"").unwrap();
        assert_eq!(apply(plan(&i).unwrap()).unwrap(),0);
        assert!(!meta.join("catalog.db").exists());assert!(!meta.join("queue.db").exists());
        assert!(!meta.join("archive.path").exists());assert!(!i.join("data/installation.lock").exists());
        assert_eq!(fs::read(o.join("keep.jpg")).unwrap(),b"synthetic original");
    }
    #[test]
    fn purge_refuses_reparse_config_directory(){
        let (_t,i,o)=setup();
        // Use a synthetic junction without administrative symlink privileges.
        let config=i.join("data/config");let own=i.join("data/config-backup");fs::rename(&config,&own).unwrap();
        let status=std::process::Command::new("cmd.exe").args(["/d","/c","mklink","/J"]).arg(&config).arg(&o).output().unwrap();
        assert!(status.status.success(),"synthetic junction creation failed");
        let refused=plan(&i).is_err();
        // Remove only the fixture junction itself, before TempDir cleanup.
        fs::remove_dir(&config).unwrap();
        assert!(refused);assert_eq!(fs::read(o.join("keep.jpg")).unwrap(),b"synthetic original");assert!(own.join("settings.json").exists());
    }
    #[test]
    fn uninstall_decoder_removes_only_exact_matching_fixture(){
        let (_t,i,o)=setup();let dir=i.join("native-decoder");fs::create_dir(&dir).unwrap();
        let p=dir.join("libmpv-2.dll");let data=b"synthetic decoder bytes";
        fs::write(&p,data).unwrap();fs::write(dir.join("unknown.txt"),b"keep").unwrap();
        assert!(!remove_matching_decoder(&i,data.len() as u64,&"0".repeat(64)).unwrap());assert!(p.exists());
        let sha:String=Sha256::digest(data).iter().map(|b|format!("{b:02x}")).collect();
        fs::hard_link(&p,o.join("linked.dll")).unwrap();assert!(remove_matching_decoder(&i,data.len() as u64,&sha).is_err());
        fs::remove_file(o.join("linked.dll")).unwrap();assert!(remove_matching_decoder(&i,data.len() as u64,&sha).unwrap());
        assert!(!p.exists());assert!(dir.join("unknown.txt").exists());assert!(o.join("keep.jpg").exists());
    }
}