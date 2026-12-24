//! Windows updater handoff. Only a copied, already installed iPixly image may
//! enter the helper mode. The helper never accepts an installer path or shell
//! command from IPC. It independently checks the exact public GitHub release,
//! its bytes, Internet zone marker, and registered per-user destination, and
//! obtains a handle to the actual launching iPixly process before ACK/GO.
use super::{Result,UpdateInfo,verify,verify_mark,ordinary,version,fetch_exact_release,BROWSER_FALLBACK,shell_open};
use serde::{Deserialize,Serialize};
use std::{
    ffi::{OsString,c_void},fs::{self,File,OpenOptions},
    io::{self,BufRead,BufReader,Read,Write,Seek,SeekFrom},
    os::windows::{ffi::{OsStrExt,OsStringExt},process::CommandExt},
    path::{Path,PathBuf},process::{Command,Stdio},sync::mpsc,time::Duration,
};
use sha2::{Digest,Sha256};
use windows::{
    core::PWSTR,
    Win32::{Foundation::{HANDLE,CloseHandle,WAIT_OBJECT_0},
        System::{Com::{CoInitializeEx,CoUninitialize,COINIT_APARTMENTTHREADED,COINIT_DISABLE_OLE1DDE},
            Threading::{OpenProcess,QueryFullProcessImageNameW,PROCESS_NAME_WIN32,PROCESS_QUERY_LIMITED_INFORMATION,PROCESS_SYNCHRONIZE,WaitForSingleObject,GetExitCodeProcess}}}
};

const HELPER:&str="ipixly-update-helper.exe";
const MODE:&str="--ipixly-update-helper";
const STAGE_PREFIX:&str="ipixly-update-";
const HELPER_PREFIX:&str="ipixly-helper-";
const MAX_PLAN:usize=4096;
const MAX_IMAGE:u64=128*1024*1024;
const READY_TIMEOUT:Duration=Duration::from_secs(45);
const PARENT_TIMEOUT:u32=180_000;
const INSTALL_TIMEOUT:u32=30*60*1000;
const BAD:&str="Не удалось безопасно подготовить обновление. Приложение не изменено.";
#[derive(Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan{parent_pid:u32,info:UpdateInfo}
#[derive(Debug,Serialize,Deserialize)]
struct Reply{ready:bool,error:Option<String>}
struct Process(HANDLE);
impl Drop for Process{fn drop(&mut self){unsafe{let _=CloseHandle(self.0);}}}
impl Process{
    fn wait(&self,ms:u32)->Result<()>{if unsafe{WaitForSingleObject(self.0,ms)}==WAIT_OBJECT_0{Ok(())}else{Err("Ожидание процесса не завершилось.".into())}}
    fn exit_code(&self)->Result<u32>{let mut n=0;unsafe{GetExitCodeProcess(self.0,&mut n)}.map_err(|_|"Не удалось подтвердить результат установки")?;Ok(n)}
}

fn wide(s:&std::ffi::OsStr)->Vec<u16>{s.encode_wide().chain([0]).collect()}
fn path_suffix(p:&Path,prefix:&str)->bool{
    p.file_name().and_then(|n|n.to_str()).and_then(|n|n.strip_prefix(prefix)).is_some_and(|s|(6..=64).contains(&s.len())&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'))
}
pub(super) fn supported_release(i:&UpdateInfo)->bool{
    let Some(v)=version(&i.version)else{return false};
    let Some(current)=version(env!("CARGO_PKG_VERSION"))else{return false};
    v>current&&v.iter().all(|n|*n<=u16::MAX as u32)&&
        i.tag==format!("v{}",i.version)&&i.asset_name==format!("iPixly_{}_x64-setup.exe",i.version)&&
        i.size>0&&i.size<=super::MAX_INSTALLER&&i.sha256.len()==64&&i.sha256.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))
}
fn installer_args(dir:&Path)->Result<OsString>{
    // NSIS /D must be the LAST raw argument, without quoting. Only a verified
    // normal local absolute directory is allowed; no UNC, extended/device,
    // shell escapes, trailing whitespace, control characters or slash options.
    use std::path::{Component,Prefix};
    let mut parts=dir.components();
    if !matches!(parts.next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))||
        !matches!(parts.next(),Some(Component::RootDir))||!parts.clone().all(|p|matches!(p,Component::Normal(_)))||parts.count()==0{
        return Err("Недопустимый путь установки".into())
    }
    let raw=dir.to_str().ok_or("Недопустимый путь установки")?;
    if raw.len()>260||raw.ends_with(['\\',' '])||raw.contains(['"','/'])||raw.chars().any(char::is_control)||
        raw[2..].contains(':')||raw.split('\\').skip(1).any(|p|p.ends_with(['.',' '])||p=="."||p==".."){
        return Err("Недопустимый путь установки".into())
    }
    Ok(format!("/S /UPDATE /NS /IPIXLYEXISTING /D={raw}").into())
}
fn read_line_limited(r:&mut impl BufRead,limit:usize)->Result<Vec<u8>>{
    // Do not block on EOF following a newline: the parent keeps stdin open
    // through the independent helper readiness check and then sends GO.
    let mut line=Vec::new();
    r.take((limit+1) as u64).read_until(b'\n',&mut line).map_err(|_|BAD)?;
    if line.len()>limit||line.last()!=Some(&b'\n'){return Err(BAD.into())}
    line.pop();Ok(line)
}
fn write_line(w:&mut impl Write,data:&impl Serialize)->Result<()>{
    let mut line=serde_json::to_vec(data).map_err(|_|BAD)?;if line.len()>=MAX_PLAN{return Err(BAD.into())}line.push(b'\n');
    w.write_all(&line).and_then(|_|w.flush()).map_err(|_|BAD.into())
}
fn hash_image(f:&mut File)->Result<(u64,[u8;32])>{
    let n=f.metadata().map_err(|_|BAD)?.len();if n==0||n>MAX_IMAGE{return Err(BAD.into())}
    f.seek(SeekFrom::Start(0)).map_err(|_|BAD)?;
    let mut h=Sha256::new();let mut b=[0u8;128*1024];let mut len=0u64;
    loop{let m=f.read(&mut b).map_err(|_|BAD)?;if m==0{break}len+=m as u64;if len>n{return Err(BAD.into())}h.update(&b[..m]);}
    if len!=n{return Err(BAD.into())}Ok((len,h.finalize().into()))
}
fn held_image(p:&Path)->Result<File>{
    ordinary(p,false)?;
    let canonical=p.canonicalize().map_err(|_|BAD)?;
    let expected=p.parent().ok_or(BAD)?.canonicalize().map_err(|_|BAD)?.join(p.file_name().ok_or(BAD)?);
    if canonical!=expected{return Err(BAD.into())}
    crate::recovery_commands::checked_handle(&canonical,false).map_err(|_|BAD.into())
}

#[repr(C)]
struct ProcessEntry32{size:u32,usage:u32,pid:u32,heap:usize,module:u32,threads:u32,parent:u32,priority:i32,flags:u32,image:[u16;260]}
#[link(name="kernel32")]
unsafe extern "system" {
    fn CreateToolhelp32Snapshot(flags:u32,pid:u32)->HANDLE;
    fn Process32FirstW(snapshot:HANDLE,entry:*mut ProcessEntry32)->i32;
    fn Process32NextW(snapshot:HANDLE,entry:*mut ProcessEntry32)->i32;
}
fn actual_parent()->Result<u32>{
    // The launching parent is resolved by Windows, not trusted from a
    // CLI PID. Capture its live process HANDLE before reporting READY.
    let h=unsafe{CreateToolhelp32Snapshot(2,0)};
    if h.is_invalid(){return Err(BAD.into())}let snapshot=Process(h);
    let mut e:ProcessEntry32=unsafe{std::mem::zeroed()};
    e.size=std::mem::size_of::<ProcessEntry32>() as u32;
    let mut ok=unsafe{Process32FirstW(snapshot.0,&mut e)};
    while ok!=0{
        if e.pid==std::process::id(){return Ok(e.parent)}
        ok=unsafe{Process32NextW(snapshot.0,&mut e)};
    }
    Err(BAD.into())
}
fn open_parent(pid:u32)->Result<(Process,PathBuf)>{
    if pid==0||pid==std::process::id()||actual_parent()?!=pid{return Err(BAD.into())}
    let process=Process(unsafe{OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION|PROCESS_SYNCHRONIZE,false,pid)}.map_err(|_|BAD)?);
    let mut name=vec![0u16;32768];let mut len=name.len() as u32;
    unsafe{QueryFullProcessImageNameW(process.0,PROCESS_NAME_WIN32,PWSTR(name.as_mut_ptr()),&mut len)}.map_err(|_|BAD)?;
    if len==0||len as usize>=name.len(){return Err(BAD.into())}
    let p=PathBuf::from(OsString::from_wide(&name[..len as usize]));Ok((process,p))
}

pub(super) fn readiness()->Result<()>{
    let exe=std::env::current_exe().map_err(|_|BAD)?;
    let (dir,installed_version,_held)=crate::uninstall_data::registered_update_destination(&exe).map_err(|_|"Текущая установка не подтверждена. Используйте официальный установщик вручную.")?;
    if installed_version!=env!("CARGO_PKG_VERSION")||Some(file_version(&exe)?)!=version(env!("CARGO_PKG_VERSION")){
        return Err("Версия регистрации не соответствует запущенному приложению. Установите вручную.".into())
    }
    let _=installer_args(&dir)?;Ok(())
}

/// Copy only the exact existing app; never launch the new downloaded EXE
/// using CreateProcess. The helper is an ordinary non-elevated local copy.
pub(super) fn spawn(stage:&Path,info:&UpdateInfo)->Result<()>{
    if !supported_release(info){return Err(BAD.into())}
    let registered=std::env::current_exe().map_err(|_|BAD)?;
    let (dir,installed_version,_held)=crate::uninstall_data::registered_update_destination(&registered).map_err(|_|BAD)?;
    if installed_version!=env!("CARGO_PKG_VERSION"){return Err("Версия регистрации не соответствует запущенному приложению. Установите вручную.".into())}
    let _=installer_args(&dir)?;
    let helper_dir=tempfile::Builder::new().prefix(HELPER_PREFIX).tempdir_in(stage).map_err(|_|BAD)?;
    let _dir_holds=crate::uninstall_data::hold_chain(helper_dir.path()).map_err(|_|BAD)?;
    let helper=helper_dir.path().join(HELPER);
    let mut source=held_image(&registered)?;
    let expected=hash_image(&mut source)?;
    source.seek(SeekFrom::Start(0)).map_err(|_|BAD)?;
    let mut output=OpenOptions::new().write(true).create_new(true).open(&helper).map_err(|_|BAD)?;
    let copied=io::copy(&mut source,&mut output).map_err(|_|BAD)?;
    output.sync_all().map_err(|_|BAD)?;drop(output);
    if copied!=expected.0{return Err(BAD.into())}
    let mut locked=held_image(&helper)?;
    if hash_image(&mut locked)?!=expected{return Err(BAD.into())}
    let plan=Plan{parent_pid:std::process::id(),info:info.clone()};
    let mut proc=Command::new(&helper).arg(MODE).current_dir(helper_dir.path())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        // Only the already installed helper copy runs without a console.
        .creation_flags(0x0800_0000).spawn().map_err(|_|BAD)?;
    let result=(||->Result<()>{
        let mut stdin=proc.stdin.take().ok_or(BAD)?;
        let stdout=proc.stdout.take().ok_or(BAD)?;
        let (tx,rx)=mpsc::sync_channel(1);
        std::thread::spawn(move||{
            let reply=read_line_limited(&mut BufReader::new(stdout),MAX_PLAN).and_then(|line|
                serde_json::from_slice::<Reply>(&line).map_err(|_|BAD.into()));
            let _=tx.send(reply);
        });
        write_line(&mut stdin,&plan)?;
        let reply=rx.recv_timeout(READY_TIMEOUT).map_err(|_|"Помощник обновления не ответил; приложение остаётся открытым.")??;
        if !reply.ready{return Err(reply.error.unwrap_or_else(||BAD.into()))}
        // No GO until exact identity and official digest were proven and the
        // main process has parked its queue. Closing stdin without GO fails.
        stdin.write_all(b"GO\n").and_then(|_|stdin.flush()).map_err(|_|BAD)?;
        drop(stdin);Ok(())
    })();
    match result{
        Ok(())=>{let _persisted=helper_dir.keep();Ok(())}
        Err(e)=>{let _=proc.kill();let _=proc.wait();drop(locked);drop(_dir_holds);Err(e)}
    }
}

struct Prepared{
    plan:Plan,parent:Process,parent_image:PathBuf,install:PathBuf,stage:PathBuf,installer:PathBuf,
    _dir_holds:Vec<File>,_install_holds:Vec<File>,_installer:File,_mark:File,
}
fn prepare(plan:Plan)->Result<Prepared>{
    if !supported_release(&plan.info){return Err(BAD.into())}
    let (parent,parent_image)=open_parent(plan.parent_pid)?;
    let (install,old_version,install_holds)=crate::uninstall_data::registered_update_destination(&parent_image).map_err(|_|BAD)?;
    if old_version!=env!("CARGO_PKG_VERSION")||Some(file_version(&parent_image)?)!=version(env!("CARGO_PKG_VERSION")){return Err(BAD.into())}
    let _=installer_args(&install)?;
    let exe=std::env::current_exe().map_err(|_|BAD)?.canonicalize().map_err(|_|BAD)?;
    if exe.file_name().and_then(|n|n.to_str())!=Some(HELPER){return Err(BAD.into())}
    let helper=exe.parent().ok_or(BAD)?;
    let stage=helper.parent().ok_or(BAD)?.to_owned();
    let temp=std::env::temp_dir().canonicalize().map_err(|_|BAD)?;
    if stage.parent()!=Some(temp.as_path())||!path_suffix(&stage,STAGE_PREFIX)||!path_suffix(helper,HELPER_PREFIX){return Err(BAD.into())}
    ordinary(&stage,true)?;ordinary(helper,true)?;
    let dir_holds=crate::uninstall_data::hold_chain(helper).map_err(|_|BAD)?;
    let installer=stage.join(&plan.info.asset_name);
    let stage_entries=fs::read_dir(&stage).map_err(|_|BAD)?.collect::<io::Result<Vec<_>>>().map_err(|_|BAD)?;
    if stage_entries.len()!=2||!stage_entries.iter().any(|e|e.path()==installer)||!stage_entries.iter().any(|e|e.path()==helper){return Err(BAD.into())}
    let helper_entries=fs::read_dir(helper).map_err(|_|BAD)?.collect::<io::Result<Vec<_>>>().map_err(|_|BAD)?;
    if helper_entries.len()!=1||helper_entries[0].path()!=exe{return Err(BAD.into())}
    if hash_image(&mut held_image(&exe)?)?!=hash_image(&mut held_image(&parent_image)?)?{return Err(BAD.into())}
    let locked=verify(&installer,&plan.info)?;let mark=verify_mark(&installer)?;
    // An unauthenticated direct helper invocation cannot convert its own
    // supplied SHA into installation authority. Re-fetch the same exact tag
    // from the configured public GitHub API while the app remains open.
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|BAD)?;
    rt.block_on(fetch_exact_release(&plan.info))?;
    Ok(Prepared{plan,parent,parent_image,install,stage,installer,_dir_holds:dir_holds,_install_holds:install_holds,_installer:locked,_mark:mark})
}

// ShellExecuteExW, normal "open": with Internet zone marker and no flag that
// removes, bypasses, or hides Windows security warnings. /S is NSIS-only.
#[repr(C)]
struct ShellInfo{
    size:u32,mask:u32,hwnd:*mut c_void,verb:*const u16,file:*const u16,args:*const u16,dir:*const u16,
    show:i32,instance:*mut c_void,id_list:*mut c_void,class:*const u16,class_key:*mut c_void,
    hotkey:u32,icon:*mut c_void,process:HANDLE,
}
#[cfg(target_pointer_width="64")]
const _:()=assert!(std::mem::size_of::<ShellInfo>()==112);
#[link(name="shell32")]
unsafe extern "system"{fn ShellExecuteExW(info:*mut ShellInfo)->i32;}
fn launch_installer(path:&Path,stage:&Path,params:&std::ffi::OsStr)->Result<Process>{
    let file=wide(path.as_os_str());let dir=wide(stage.as_os_str());let args=wide(params);let verb=wide(std::ffi::OsStr::new("open"));
    unsafe{
        CoInitializeEx(None,COINIT_APARTMENTTHREADED|COINIT_DISABLE_OLE1DDE).ok().map_err(|_|BROWSER_FALLBACK)?;
        let mut info:ShellInfo=std::mem::zeroed();
        info.size=std::mem::size_of::<ShellInfo>() as u32;
        // SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC
        info.mask=0x40|0x100;
        info.verb=verb.as_ptr();info.file=file.as_ptr();info.args=args.as_ptr();info.dir=dir.as_ptr();info.show=1;
        let ok=ShellExecuteExW(&mut info);
        CoUninitialize();
        if ok==0||info.process.is_invalid(){return Err("Установщик не запущен или Windows отклонила запуск. Проверьте предупреждение безопасности.".into())}
        Ok(Process(info.process))
    }
}
#[link(name="version")]
unsafe extern "system"{
    fn GetFileVersionInfoSizeW(file:*const u16,handle:*mut u32)->u32;
    fn GetFileVersionInfoW(file:*const u16,handle:u32,len:u32,data:*mut c_void)->i32;
    fn VerQueryValueW(block:*const c_void,sub:*const u16,data:*mut *mut c_void,len:*mut u32)->i32;
}
fn file_version(path:&Path)->Result<[u32;3]>{
    let path=wide(path.as_os_str());let mut unused=0;
    let size=unsafe{GetFileVersionInfoSizeW(path.as_ptr(),&mut unused)};
    if size==0||size>1024*1024{return Err("Версия установленного файла не подтверждена.".into())}
    let mut data=vec![0u8;size as usize];
    if unsafe{GetFileVersionInfoW(path.as_ptr(),0,size,data.as_mut_ptr().cast())}==0{return Err("Версия установленного файла не подтверждена.".into())}
    let sub=wide(std::ffi::OsStr::new("\\"));let mut ptr=std::ptr::null_mut();let mut len=0;
    if unsafe{VerQueryValueW(data.as_ptr().cast(),sub.as_ptr(),&mut ptr,&mut len)}==0||
        ptr.is_null()||len<52{return Err("Версия установленного файла не подтверждена.".into())}
    let start=data.as_ptr() as usize;let at=ptr as usize;
    if at<start||at.checked_add(52).is_none_or(|end|end>start+data.len()){return Err("Некорректная версия установленного файла.".into())}
    let fixed=unsafe{std::ptr::read_unaligned(ptr.cast::<[u32;13]>())};
    if fixed[0]!=0xfeef04bd{return Err("Некорректная версия установленного файла.".into())}
    Ok([fixed[2]>>16,fixed[2]&0xffff,fixed[3]>>16])
}
fn install_prepared(p:Prepared)->Result<()>{
    p.parent.wait(PARENT_TIMEOUT).map_err(|_|"iPixly не завершил работу. Установка не начата.")?;
    if p.parent.exit_code()?!=0{return Err("iPixly завершился с ошибкой. Установка не начата.".into())}
    // Registry/path must still be exactly the previous registered copy; an
    // accidentally opened second instance is refused by NSIS RestartManager.
    let (again,old_version,_holds)=crate::uninstall_data::registered_update_destination(&p.parent_image).map_err(|_|BAD)?;
    if again!=p.install||old_version!=env!("CARGO_PKG_VERSION"){return Err("Регистрация iPixly изменилась. Установка не начата.".into())}
    let _again=verify(&p.installer,&p.plan.info)?;let _zone=verify_mark(&p.installer)?;
    let args=installer_args(&p.install)?;
    let installer=launch_installer(&p.installer,&p.stage,&args)?;
    installer.wait(INSTALL_TIMEOUT).map_err(|_|"Установщик ещё работает или ожидает Windows. Автоматический перезапуск отменён.")?;
    let code=installer.exit_code()?;
    if code!=0{return Err(format!("Установщик завершился с кодом {code}. iPixly автоматически не запущен."))}
    let main=p.install.join("ipixly.exe");
    let (confirmed,registered_version,_new_holds)=crate::uninstall_data::registered_update_destination(&main).map_err(|_|"Не удалось подтвердить регистрацию новой версии")?;
    if confirmed!=p.install||registered_version!=p.plan.info.version{return Err("Регистрация новой версии не подтверждена. Автоматический запуск отменён.".into())}
    let _new_image=held_image(&main)?;
    if Some(file_version(&main)?)!=version(&p.plan.info.version){return Err("Версия нового исполняемого файла не подтверждена. Автоматический запуск отменён.".into())}
    shell_open(&main,&p.install).map_err(|_|"Обновление установлено, но не удалось запустить iPixly. Откройте его вручную.".into())
}
#[link(name="user32")]
unsafe extern "system"{fn MessageBoxW(hwnd:*mut c_void,text:*const u16,caption:*const u16,style:u32)->i32;}
fn show_failure(e:&str){
    let text=wide(std::ffi::OsStr::new(&format!("{e}\n\nПапки архива и история очереди не очищались. Откройте iPixly вручную или скачайте проверенный установщик с https://github.com/epossope/iPixly/releases")));
    let title=wide(std::ffi::OsStr::new("iPixly — обновление"));
    unsafe{MessageBoxW(std::ptr::null_mut(),text.as_ptr(),title.as_ptr(),0x10);}
}
pub(crate) fn run()->i32{
    let mut stdin=BufReader::new(io::stdin().lock());let mut stdout=io::stdout().lock();
    let prep=read_line_limited(&mut stdin,MAX_PLAN)
        .and_then(|line|serde_json::from_slice::<Plan>(&line).map_err(|_|BAD.into()))
        .and_then(prepare);
    let p=match prep{
        Ok(p)=>p,
        Err(e)=>{let _=write_line(&mut stdout,&Reply{ready:false,error:Some(e)});return 1}
    };
    if write_line(&mut stdout,&Reply{ready:true,error:None}).is_err(){return 1}
    if read_line_limited(&mut stdin,16).ok().as_deref()!=Some(b"GO"){return 1}
    drop(stdin);drop(stdout);
    match install_prepared(p){Ok(())=>0,Err(e)=>{show_failure(&e);1}}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn safe_nsis_destination_is_last_and_unquoted(){
        assert_eq!(installer_args(Path::new(r"F:\Мои программы\iPixly")).unwrap().to_string_lossy(),r"/S /UPDATE /NS /IPIXLYEXISTING /D=F:\Мои программы\iPixly");
        for bad in [r"F:\",r"..\iPixly",r"\\server\share\iPixly",r"\\?\F:\iPixly",r"F:\bad\..\iPixly",r"F:\bad\.\iPixly",r#"F:\iPixly""#,r"F:\iPixly ",r"F:/iPixly",r"F:\iPixly:stream"]{assert!(installer_args(Path::new(bad)).is_err(),"{bad}")}
    }
    #[test]fn helper_checks_exact_higher_release_and_no_arbitrary_exe(){
        let mut i=UpdateInfo{version:"999.0.0".into(),tag:"v999.0.0".into(),asset_name:"iPixly_999.0.0_x64-setup.exe".into(),size:555,sha256:"a".repeat(64)};
        assert!(supported_release(&i));i.asset_name="not-ipixly.exe".into();assert!(!supported_release(&i));i.asset_name="iPixly_999.0.0_x64-setup.exe".into();i.sha256="x".repeat(64);assert!(!supported_release(&i));
    }
    #[test]fn one_shot_pipe_requires_bounded_complete_lines(){
        let mut r=BufReader::new(&b"{\"plan\":1}\nGO\n"[..]);
        assert_eq!(read_line_limited(&mut r,MAX_PLAN).unwrap(),b"{\"plan\":1}");
        assert_eq!(read_line_limited(&mut r,16).unwrap(),b"GO");
        assert!(read_line_limited(&mut r,16).is_err());
        assert!(read_line_limited(&mut BufReader::new(&b"bad without newline"[..]),4).is_err());
    }
    // Real Windows process-handle regression on disposable test-harness
    // subprocesses. No installed app, registry or release is used.
    #[test]fn parent_handoff_waits_for_actual_process_exit(){
        const ROLE:&str="IPIXLY_SYNTHETIC_HANDOFF_ROLE";
        const DIR:&str="IPIXLY_SYNTHETIC_HANDOFF_DIR";
        const TEST:&str="app_update::helper::tests::parent_handoff_waits_for_actual_process_exit";
        let wait_marker=|p:&Path|{let deadline=std::time::Instant::now()+Duration::from_secs(8);
            while !p.is_file(){assert!(std::time::Instant::now()<deadline,"synthetic subprocess did not report readiness");std::thread::sleep(Duration::from_millis(20))}
        };
        let exe=std::env::current_exe().unwrap();
        let launch=|role:&str,dir:&Path|Command::new(&exe).args(["--exact",TEST,"--nocapture"])
            .env(ROLE,role).env(DIR,dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .creation_flags(0x0800_0000).spawn().unwrap();
        match std::env::var(ROLE).as_deref(){
            Ok("watcher")=>{
                let dir=PathBuf::from(std::env::var_os(DIR).unwrap());
                let (parent,image)=open_parent(actual_parent().unwrap()).unwrap();
                assert_eq!(image.canonicalize().unwrap(),exe.canonicalize().unwrap());
                assert!(parent.wait(1).is_err()); // must not run while parent alive
                fs::write(dir.join("ready"),b"held live parent").unwrap();
                parent.wait(10_000).unwrap();assert_eq!(parent.exit_code().unwrap(),0);
                fs::write(dir.join("done"),b"confirmed normal exit").unwrap();
            }
            Ok("supervisor")=>{
                let dir=PathBuf::from(std::env::var_os(DIR).unwrap());
                let _watcher=launch("watcher",&dir);
                wait_marker(&dir.join("ready"));
                assert!(!dir.join("done").exists()); // child could not skip wait
                // Normal test-harness exit gives the watcher an exit event.
            }
            _=>{
                let temp=tempfile::tempdir().unwrap();
                let mut supervisor=launch("supervisor",temp.path());
                let deadline=std::time::Instant::now()+Duration::from_secs(12);
                loop{if let Some(status)=supervisor.try_wait().unwrap(){assert!(status.success());break}
                    if std::time::Instant::now()>=deadline{let _=supervisor.kill();let _=supervisor.wait();panic!("supervisor did not exit")}
                    std::thread::sleep(Duration::from_millis(25))}
                wait_marker(&temp.path().join("done"));
                assert_eq!(fs::read(temp.path().join("done")).unwrap(),b"confirmed normal exit");
            }
        }
    }

    /// Verified manually by the isolated scripts/test-updater-nsis.ps1 fixture.
    /// No test ever invokes a real downloaded asset or installed updater.
    #[test]
    #[ignore="requires disposable locally compiled NSIS regression fixture"]
    fn shell_execute_waits_for_synthetic_nsis_exit_code(){
        let exe=PathBuf::from(std::env::var_os("IPIXLY_TEST_NSIS_EXE").expect("synthetic regression.exe"));
        let stage=exe.parent().unwrap().canonicalize().unwrap();
        assert!(stage.file_name().unwrap().to_string_lossy().starts_with("nsis-update-regression-"));
        assert_eq!(exe.file_name().unwrap(),"regression.exe");
        let target=exe.parent().unwrap().join("other");
        assert!(target.is_dir());
        let params=installer_args(&target).unwrap();
        let process=launch_installer(&exe.canonicalize().unwrap(),&stage,&params).unwrap();
        process.wait(15_000).unwrap();
        assert_eq!(process.exit_code().unwrap(),41); // unique test key absent
        assert!(!target.join("synthetic-update.marker").exists());
    }
    #[test]fn synthetic_file_versions_and_process_wait_fail_closed(){
        let temp=tempfile::tempdir().unwrap();let f=temp.path().join("not-executable.exe");fs::write(&f,b"synthetic").unwrap();
        assert!(file_version(&f).is_err());assert!(open_parent(0).is_err());assert!(open_parent(std::process::id()).is_err());
    }
}
