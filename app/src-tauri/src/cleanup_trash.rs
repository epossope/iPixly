//! Windows NTFS handle-based same-volume quarantine primitives.
//! Caller must hold all ancestors and journal the exact source before moving.
//! Never replace a destination, copy-delete or permanently delete a source.
#![cfg(windows)]
use std::{ffi::{OsString,c_void},fs::{File,OpenOptions},io::{Read,Write},mem::{offset_of,size_of},os::windows::{ffi::{OsStringExt,OsStrExt},fs::{MetadataExt,OpenOptionsExt},io::AsRawHandle},path::{Path,PathBuf},ptr};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};

#[link(name="kernel32")]
unsafe extern "system" {
    fn GetFinalPathNameByHandleW(handle:*mut c_void,path:*mut u16,count:u32,flags:u32)->u32;
    fn GetFileInformationByHandle(handle:*mut c_void,info:*mut u32)->i32;
    fn GetVolumeInformationByHandleW(handle:*mut c_void,volume:*mut u16,volume_len:u32,serial:*mut u32,max_component:*mut u32,flags:*mut u32,fs:*mut u16,fs_len:u32)->i32;
    fn GetDriveTypeW(root:*const u16)->u32;
    fn SetFileInformationByHandle(handle:*mut c_void,class:i32,info:*const c_void,len:u32)->i32;
}
#[repr(C)]
struct RenameInfo{replace_or_flags:u32,root_directory:*mut c_void,name_len:u32,name:[u16;1]}
const FILE_RENAME_INFO:i32=3;
const READ_DELETE:u32=0x8000_0000|0x0001_0000;
const OPEN_REPARSE_POINT:u32=0x0020_0000;
pub(crate) const MAX_BYTES:u64=64*1024*1024;
fn bad()->std::io::Error{std::io::Error::other("Quarantine precondition failed")}
pub(crate) fn final_path(f:&File)->std::io::Result<PathBuf>{
    let mut path=vec![0u16;32768];let n=unsafe{GetFinalPathNameByHandleW(f.as_raw_handle(),path.as_mut_ptr(),path.len() as u32,0)};
    if n==0||n as usize>=path.len(){return Err(bad())}Ok(PathBuf::from(OsString::from_wide(&path[..n as usize])))
}
fn file_info(f:&File)->std::io::Result<[u32;13]>{let mut info=[0;13];if unsafe{GetFileInformationByHandle(f.as_raw_handle(),info.as_mut_ptr())}==0{return Err(bad())}Ok(info)}
pub(crate) fn ntfs(f:&File)->bool{
    let Ok(path)=final_path(f)else{return false};let text=path.to_string_lossy();let bytes=text.as_bytes();if bytes.len()<7||!text.starts_with(r"\\?\")||!bytes[4].is_ascii_alphabetic()||bytes[5]!=b':'||bytes[6]!=b'\\'{return false}
    let drive=[bytes[4] as u16,b':' as u16,b'\\' as u16,0];if unsafe{GetDriveTypeW(drive.as_ptr())}!=3{return false}
    let mut fs=[0u16;32];let mut serial=0u32;let result=unsafe{GetVolumeInformationByHandleW(f.as_raw_handle(),ptr::null_mut(),0,&mut serial,ptr::null_mut(),ptr::null_mut(),fs.as_mut_ptr(),fs.len() as u32)};
    result!=0&&fs[..5]==[78,84,70,83,0]
}
pub(crate) fn basename(s:&str)->bool{!s.is_empty()&&s.len()<=200&&!s.starts_with('.')&&!s.ends_with(['.',' '])&&!s.chars().any(|c|c.is_control()||matches!(c,'/'|'\\'|':'|'*'|'?'|'"'|'<'|'>'|'|'))}
pub(crate) fn open_rename_source(path:&Path)->std::io::Result<File>{
    let before=std::fs::symlink_metadata(path)?;if !before.is_file()||before.file_type().is_symlink()||before.file_attributes()&(0x2|0x4|0x400)!=0{return Err(bad())}
    if path.canonicalize()?!=path{return Err(bad())}
    let f=OpenOptions::new().access_mode(READ_DELETE).share_mode(1).custom_flags(OPEN_REPARSE_POINT).open(path)?;
    let after=f.metadata()?;let info=file_info(&f)?;
    if !after.is_file()||after.file_attributes()&(0x2|0x4|0x400)!=0||info[10]!=1||after.len()!=before.len()||after.modified()?!=before.modified()?||final_path(&f)?!=path||!ntfs(&f){return Err(bad())}
    Ok(f)
}
/// The actual rename uses the source HANDLE and a checked full destination path under
/// a held destination-directory HANDLE and held ancestors. Relative RootDirectory form returned Win32 error 87 in the synthetic proof. ReplaceIfExists=FALSE, never fallback to
/// path rename, copy-delete, Recycle Bin or permanent deletion.
pub(crate) fn rename_no_replace(f:&File,dest:&File,name:&str)->std::io::Result<()> {
    if !basename(name)||!dest.metadata()?.is_dir()||!ntfs(dest)||!ntfs(f)||file_info(f)?[7]!=file_info(dest)?[7]{return Err(bad())}
    let dest_path=final_path(dest)?;if dest_path.canonicalize()?!=dest_path{return Err(bad())}let full=dest_path.join(name);let name=full.as_os_str().encode_wide().collect::<Vec<_>>();let name_bytes=name.len().checked_mul(2).ok_or_else(bad)?;
    let len=offset_of!(RenameInfo,name).checked_add(name_bytes+2).ok_or_else(bad)?;
    let mut storage=vec![0usize;len.div_ceil(size_of::<usize>())];
    // SAFETY: aligned allocation, initialized zero; write only struct members
    // and the NUL-terminated UTF-16 name within the allocation. Kernel copies
    // this buffer for the duration of the synchronous call.
    let p=storage.as_mut_ptr().cast::<RenameInfo>();
    let ok=unsafe{ptr::addr_of_mut!((*p).replace_or_flags).write(0);ptr::addr_of_mut!((*p).root_directory).write(ptr::null_mut());ptr::addr_of_mut!((*p).name_len).write(name_bytes as u32);ptr::copy_nonoverlapping(name.as_ptr(),ptr::addr_of_mut!((*p).name).cast::<u16>(),name.len());SetFileInformationByHandle(f.as_raw_handle(),FILE_RENAME_INFO,p.cast::<c_void>(),len as u32)};
    if ok==0{return Err(std::io::Error::last_os_error())}Ok(())
}
pub(crate) fn purge_handle(f:&File,expected:&Path)->std::io::Result<()>{
 if final_path(f)?!=expected||file_info(f)?[10]!=1||!ntfs(f)||!f.metadata()?.is_file(){return Err(bad())}
 let delete:u8=1;
 if unsafe{SetFileInformationByHandle(f.as_raw_handle(),4,(&delete as *const u8).cast(),1)}==0{return Err(std::io::Error::last_os_error())}Ok(())
}
pub(crate) fn hash(f:&mut File)->std::io::Result<(u64,String)>{hash_bounded(f,MAX_BYTES)}
pub(crate) fn hash_bounded(f:&mut File,max:u64)->std::io::Result<(u64,String)>{hash_with_buffer(f,max,&mut [0;64*1024])}
/// Large bounded sequential reads for explicit trash purge only; still hashes every byte.
pub(crate) fn hash_bounded_large(f:&mut File,max:u64)->std::io::Result<(u64,String)>{hash_with_buffer(f,max,&mut vec![0;1024*1024])}
fn hash_with_buffer(f:&mut File,max:u64,buf:&mut [u8])->std::io::Result<(u64,String)>{use std::io::{Seek,SeekFrom};f.seek(SeekFrom::Start(0))?;let m=f.metadata()?;if m.len()>max{return Err(bad())}let mut h=Sha256::new();let mut n=0u64;loop{let size=f.read(buf)?;if size==0{break}n+=size as u64;if n>m.len(){return Err(bad())}h.update(&buf[..size]);}if n!=m.len()||m.modified()?!=f.metadata()?.modified()?{return Err(bad())}Ok((n,h.finalize().iter().map(|b|format!("{b:02x}")).collect()))}
#[cfg(test)]
#[derive(Serialize,Deserialize,Debug,PartialEq)]
struct Intent {source_name:String,quarantine_name:String,size:u64,sha256:String,volume:u32,file_index:[u32;2]}
#[cfg(test)]
fn journal(dir:&Path,intent:&Intent)->std::io::Result<()> {
    // In production use one durable intent/operation directory and never reuse
    // an identifier. The intent precedes ANY namespace change. Crash recovery
    // must distinguish source-only, quarantined-only, collision and missing.
    let mut f=OpenOptions::new().write(true).create_new(true).share_mode(0).custom_flags(OPEN_REPARSE_POINT).open(dir.join("intent.json"))?;
    let data=serde_json::to_vec(intent).map_err(std::io::Error::other)?;f.write_all(&data)?;f.sync_all()
}
#[cfg(test)]
fn verify(f:&mut File,i:&Intent)->std::io::Result<()> {let info=file_info(f)?;let (size,sha)=hash(f)?;if info[7]!=i.volume||[info[11],info[12]]!=i.file_index||size!=i.size||sha!=i.sha256{return Err(bad())}Ok(())}

#[test]
fn quarantine_and_restore_same_file_fail_closed_on_collision_or_stale_identity(){
    let tmp=tempfile::tempdir().unwrap();let root=tmp.path().canonicalize().unwrap();
    let original=root.join("media.jpg");std::fs::write(&original,b"synthetic quarantine proof").unwrap();
    let trash=root.join(".ifoto-trash");std::fs::create_dir(&trash).unwrap();let op=trash.join("synthetic-operation");std::fs::create_dir(&op).unwrap();
    let root_hold=crate::recovery_commands::checked_handle(&root,true).unwrap();let _trash_hold=crate::recovery_commands::checked_handle(&trash,true).unwrap();let dest_hold=crate::recovery_commands::checked_handle(&op,true).unwrap();
    let mut f=open_rename_source(&original).unwrap();let info=file_info(&f).unwrap();let (size,sha)=hash(&mut f).unwrap();
    let intent=Intent{source_name:"media.jpg".into(),quarantine_name:"media.jpg".into(),size,sha256:sha,volume:info[7],file_index:[info[11],info[12]]};journal(&op,&intent).unwrap();
    let quarantined=op.join("media.jpg");std::fs::write(&quarantined,b"existing destination").unwrap();
    assert!(rename_no_replace(&f,&dest_hold,"media.jpg").is_err());assert_eq!(std::fs::read(&quarantined).unwrap(),b"existing destination");assert_eq!(final_path(&f).unwrap(),original);
    // Remove only the collision fixture created above, not a user file.
    std::fs::remove_file(&quarantined).unwrap();assert!(rename_no_replace(&f,&dest_hold,"../escape").is_err());
    rename_no_replace(&f,&dest_hold,"media.jpg").unwrap();assert!(!original.exists());assert_eq!(final_path(&f).unwrap(),quarantined);verify(&mut f,&intent).unwrap();drop(f);
    let saved:Intent=serde_json::from_slice(&std::fs::read(op.join("intent.json")).unwrap()).unwrap();assert_eq!(saved,intent);
    let mut f=open_rename_source(&quarantined).unwrap();verify(&mut f,&saved).unwrap();std::fs::write(&original,b"new destination").unwrap();
    assert!(rename_no_replace(&f,&root_hold,"media.jpg").is_err());assert_eq!(std::fs::read(&original).unwrap(),b"new destination");assert_eq!(final_path(&f).unwrap(),quarantined);verify(&mut f,&saved).unwrap();
    std::fs::remove_file(&original).unwrap();rename_no_replace(&f,&root_hold,"media.jpg").unwrap();verify(&mut f,&saved).unwrap();drop(f);assert_eq!(std::fs::read(&original).unwrap(),b"synthetic quarantine proof");assert!(!quarantined.exists());
}
#[test]
fn rejects_hardlink_and_replacement_content(){
    let tmp=tempfile::tempdir().unwrap();let root=tmp.path().canonicalize().unwrap();let path=root.join("a.jpg");std::fs::write(&path,b"abc").unwrap();let link=root.join("b.jpg");std::fs::hard_link(&path,&link).unwrap();assert!(open_rename_source(&path).is_err());assert_eq!(std::fs::read(&link).unwrap(),b"abc");
}