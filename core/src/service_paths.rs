//! Exact service directory compatibility. Never moves or merges existing data.
use std::{fs,io,path::{Path,PathBuf}};
pub const STAGING:&str=".ipixly-staging";
pub const TRASH:&str=".ipixly-trash";
pub const CONFIG_MARKER:&[u8]=b"ipixly-install-config-v1";
pub fn valid_config_marker(value:&[u8])->bool{value==CONFIG_MARKER||value==b"ifoto-install-config-v1"}
fn ordinary(root:&Path,name:&str)->io::Result<bool>{
    let p=root.join(name);
    match fs::symlink_metadata(&p){
        Ok(m)=>{
            #[cfg(windows)] {use std::os::windows::fs::MetadataExt;if m.file_attributes()&0x400!=0{return Err(io::Error::other("Небезопасный служебный каталог"))}}
            if !m.is_dir()||m.file_type().is_symlink()||p.canonicalize()?!=p{return Err(io::Error::other("Небезопасный служебный каталог"))}
            Ok(true)
        }
        Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(false),
        Err(e)=>Err(e)
    }
}
fn choose(root:&Path,new:&str,legacy:&str)->io::Result<PathBuf>{
    let root=root.canonicalize()?;
    let old_exists=ordinary(&root,legacy)?;
    let new_exists=ordinary(&root,new)?;
    if old_exists&&new_exists{return Err(io::Error::other("Найдены две служебные папки iPixly. Данные не изменены; требуется проверка."))}
    Ok(root.join(if old_exists{legacy}else{new}))
}
pub fn staging(root:&Path)->io::Result<PathBuf>{choose(root,STAGING,".ifoto-staging")}
pub fn trash(root:&Path)->io::Result<PathBuf>{choose(root,TRASH,".ifoto-trash")}
pub fn reserved(name:&str)->bool{[".ifoto",".ipixly",".ifoto-staging",STAGING,".ifoto-trash",TRASH].iter().any(|v|name.eq_ignore_ascii_case(v))}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn directory_compatibility(){
        let d=tempfile::tempdir().unwrap();let r=d.path().canonicalize().unwrap();
        for (new,old,choose) in [(STAGING,".ifoto-staging",staging as fn(&Path)->io::Result<PathBuf>),(TRASH,".ifoto-trash",trash)]{
            assert_eq!(choose(&r).unwrap(),r.join(new));assert!(!r.join(new).exists());
            fs::create_dir(r.join(old)).unwrap();fs::write(r.join(old).join("retained"),b"synthetic").unwrap();
            assert_eq!(choose(&r).unwrap(),r.join(old));
            fs::create_dir(r.join(new)).unwrap();assert!(choose(&r).is_err());
            assert_eq!(fs::read(r.join(old).join("retained")).unwrap(),b"synthetic");
            fs::remove_dir(r.join(new)).unwrap();
            assert_eq!(choose(&r).unwrap(),r.join(old));
            fs::remove_file(r.join(old).join("retained")).unwrap();fs::remove_dir(r.join(old)).unwrap();
            fs::write(r.join(new),b"not a directory").unwrap();assert!(choose(&r).is_err());fs::remove_file(r.join(new)).unwrap();
        }
        assert!(reserved(".IFOTO-TRASH")&&reserved(".IPIXLY-STAGING"));
        assert!(valid_config_marker(CONFIG_MARKER)&&valid_config_marker(b"ifoto-install-config-v1")&&!valid_config_marker(b"other"));
    }
}
