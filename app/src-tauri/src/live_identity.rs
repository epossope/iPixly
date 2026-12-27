//! Strict read-only Live Photo resource verification. Apple AVFoundation
//! livePhotoMovieMetadata and WWDC16 Advances in iOS Photography document
//! the same content UUID in the still's MakerNote and QuickTime metadata.
//! Apple MakerNote tag 0x0011 and offset layout independently implemented
//! using ExifTool's published tag/format descriptions. No filename-only match.
use std::{fs::File,io::{Read,Seek,SeekFrom},path::Path};
const MAX_STILL:u64=32*1024*1024;
const MAX_META:usize=16*1024*1024;
fn be16(b:&[u8],p:usize)->Option<u16>{Some(u16::from_be_bytes(b.get(p..p.checked_add(2)?)?.try_into().ok()?))}
fn be32(b:&[u8],p:usize)->Option<u32>{Some(u32::from_be_bytes(b.get(p..p.checked_add(4)?)?.try_into().ok()?))}
fn be64(b:&[u8],p:usize)->Option<u64>{Some(u64::from_be_bytes(b.get(p..p.checked_add(8)?)?.try_into().ok()?))}
fn uuid(b:&[u8])->Option<String>{
    let b=b.strip_suffix(&[0]).unwrap_or(b);
    if b.len()!=36||!b.iter().enumerate().all(|(i,c)|if matches!(i,8|13|18|23){*c==b'-'}else{c.is_ascii_hexdigit()}){return None}
    Some(std::str::from_utf8(b).ok()?.to_ascii_lowercase())
}
#[derive(Clone,Copy)]enum Endian{Little,Big}
impl Endian{
    fn at(b:&[u8])->Option<Self>{match b{b"II"=>Some(Self::Little),b"MM"=>Some(Self::Big),_=>None}}
    fn u16(self,b:&[u8],p:usize)->Option<u16>{let a=b.get(p..p.checked_add(2)?)?.try_into().ok()?;Some(match self{Self::Little=>u16::from_le_bytes(a),Self::Big=>u16::from_be_bytes(a)})}
    fn u32(self,b:&[u8],p:usize)->Option<u32>{let a=b.get(p..p.checked_add(4)?)?.try_into().ok()?;Some(match self{Self::Little=>u32::from_le_bytes(a),Self::Big=>u32::from_be_bytes(a)})}
}
fn ifd_entry(b:&[u8],e:Endian,ifd:usize,tag:u16)->Option<(u16,usize,usize)>{
    let count=e.u16(b,ifd)? as usize;if count>4096{return None}
    let start=ifd.checked_add(2)?;b.get(start..start.checked_add(count.checked_mul(12)?)?)?;
    let mut found=None;
    for i in 0..count{
        let p=start+i*12;
        if e.u16(b,p)?==tag{
            if found.is_some(){return None}
            found=Some((e.u16(b,p+2)?,e.u32(b,p+4)? as usize,p+8));
        }
    }found
}
fn exif_id(tiff:&[u8])->Option<String>{
    let e=Endian::at(tiff.get(..2)?)?;if e.u16(tiff,2)?!=42{return None}
    let ifd=e.u32(tiff,4)? as usize;
    let (kind,count,v)=ifd_entry(tiff,e,ifd,0x8769)?;
    if kind!=4||count!=1{return None}
    let exif=e.u32(tiff,v)? as usize;
    let (kind,n,v)=ifd_entry(tiff,e,exif,0x927c)?;
    if kind!=7||n<14||n>MAX_META{return None}
    let off=e.u32(tiff,v)? as usize;let maker=tiff.get(off..off.checked_add(n)?)?;
    if !maker.starts_with(b"Apple iOS\0"){return None}
    let me=Endian::at(maker.get(12..14)?)?;
    let (kind,n,v)=ifd_entry(maker,me,14,0x0011)?;
    if kind!=2||!(36..=37).contains(&n){return None}
    let off=me.u32(maker,v)? as usize;uuid(maker.get(off..off.checked_add(n)?)?)
}
fn jpeg_id(b:&[u8])->Option<String>{
    if !b.starts_with(&[0xff,0xd8]){return None}
    let mut p=2;let mut found=None;let mut count=0;
    while p<b.len(){
        count+=1;if count>4096{return None}
        if *b.get(p)?!=0xff{return None}
        while *b.get(p)?==0xff{p+=1;}let marker=*b.get(p)?;p+=1;
        if matches!(marker,0xda|0xd9){break}
        let n=be16(b,p)? as usize;if n<2{return None}
        let seg=b.get(p+2..p.checked_add(n)?)?;p+=n;
        if marker==0xe1&&seg.starts_with(b"Exif\0\0"){
            if found.is_some(){return None}found=Some(exif_id(&seg[6..])?);
        }
    }found
}
#[derive(Clone,Copy)]struct Atom<'a>{tag:[u8;4],data:&'a [u8]}
fn atoms(mut b:&[u8])->Option<Vec<Atom<'_>>>{
    let mut out=Vec::new();
    while !b.is_empty(){
        if out.len()>4096{return None}
        let sz=be32(b,0)? as u64;let tag=b.get(4..8)?.try_into().ok()?;
        let (n,h)=match sz{0=>(b.len(),8),1=>(usize::try_from(be64(b,8)?).ok()?,16),_=>(usize::try_from(sz).ok()?,8)};
        if n<h||n>b.len(){return None}out.push(Atom{tag,data:&b[h..n]});b=&b[n..];
    }Some(out)
}
fn one<'a>(atoms:&[Atom<'a>],tag:&[u8;4])->Option<&'a [u8]>{
    let mut x=atoms.iter().filter(|a|&a.tag==tag);let v=x.next()?.data;if x.next().is_some(){return None}Some(v)
}
fn sized(b:&[u8],p:&mut usize,n:usize)->Option<u64>{
    if n>8{return None}let end=p.checked_add(n)?;let mut v=0u64;for c in b.get(*p..end)?{v=(v<<8)|u64::from(*c)}*p=end;Some(v)
}
fn heic_id(b:&[u8])->Option<String>{
    let root=atoms(b)?;let meta=one(&root,b"meta")?;let children=atoms(meta.get(4..)?)?;
    let info=one(&children,b"iinf")?;let count_bytes=if *info.first()?==0{2}else{4};
    let entries=atoms(info.get(4+count_bytes..)?)?;
    let mut exif=None;
    for a in entries.iter().filter(|a|&a.tag==b"infe"){
        let v=*a.data.first()?;let (n,p)=match v{2=>(2,8),3=>(4,10),_=>continue};
        if a.data.get(p..p+4)==Some(b"Exif"){
            if exif.is_some(){return None}
            let mut at=4;exif=Some(sized(a.data,&mut at,n)?);
        }
    }
    let id=exif?;let loc=one(&children,b"iloc")?;let ver=*loc.first()?;
    if ver>2{return None}
    let x=*loc.get(4)?;let y=*loc.get(5)?;
    let (os,ls,bs,is)=((x>>4) as usize,(x&15) as usize,(y>>4) as usize,if ver>0{(y&15) as usize}else{0});
    let mut p=6;let n=sized(loc,&mut p,if ver<2{2}else{4})?;
    if n>4096{return None}
    let mut data=None;
    for _ in 0..n{
        let item=sized(loc,&mut p,if ver<2{2}else{4})?;
        let method=if ver>0{sized(loc,&mut p,2)?&15}else{0};
        let reference=sized(loc,&mut p,2)?;let base=sized(loc,&mut p,bs)?;
        let cnt=sized(loc,&mut p,2)?;if cnt>4096{return None}
        let mut buf=Vec::new();
        for _ in 0..cnt{
            if ver>0&&is>0{let _=sized(loc,&mut p,is)?;}
            let offset=sized(loc,&mut p,os)?;let len=sized(loc,&mut p,ls)?;
            if item!=id{continue}
            if reference!=0||method>1||len==0{return None}
            let src=if method==0{b}else{one(&children,b"idat")?};
            let off=usize::try_from(base.checked_add(offset)?).ok()?;
            let len=usize::try_from(len).ok()?;if buf.len().checked_add(len)?>MAX_META{return None}
            buf.extend_from_slice(src.get(off..off.checked_add(len)?)?);
        }
        if item==id{if data.is_some(){return None}data=Some(buf)}
    }
    let data=data?;let off=4usize.checked_add(be32(&data,0)? as usize)?;
    exif_id(data.get(off..)?)
}
fn still_id(path:&Path)->Option<String>{
    let f=File::open(path).ok()?;let n=f.metadata().ok()?.len();
    if n==0||n>MAX_STILL{return None}
    let mut b=Vec::with_capacity(n as usize);f.take(MAX_STILL+1).read_to_end(&mut b).ok()?;
    if b.len() as u64!=n{return None}if b.starts_with(&[0xff,0xd8]){jpeg_id(&b)}else{heic_id(&b)}
}
fn meta_id(b:&[u8])->Option<String>{
    let a=atoms(b.get(4..)?).or_else(||atoms(b))?;
    let keys=one(&a,b"keys")?;let count=be32(keys,4)? as usize;if count>4096{return None}
    let mut p=8;let mut key=None;
    for i in 1..=count{
        let n=be32(keys,p)? as usize;if n<8{return None}let end=p.checked_add(n)?;
        if keys.get(p+4..p+8)==Some(b"mdta")&&keys.get(p+8..end)==Some(b"com.apple.quicktime.content.identifier"){
            if key.is_some(){return None}key=Some((i as u32).to_be_bytes());
        }p=end;
    }
    let ilst=atoms(one(&a,b"ilst")?)?;
    let item=atoms(one(&ilst,&key?)?)?;
    let data=one(&item,b"data")?;
    if be32(data,0)?!=1{return None}uuid(data.get(8..)?)
}
fn mov_id(path:&Path)->Option<String>{
    let mut f=File::open(path).ok()?;let len=f.metadata().ok()?.len();let mut p=0u64;let mut result=None;let mut count=0;
    while p<len{
        count+=1;if count>4096{return None}
        f.seek(SeekFrom::Start(p)).ok()?;let mut h=[0u8;8];f.read_exact(&mut h).ok()?;
        let n=be32(&h,0)? as u64;let (n,head)=match n{0=>(len.checked_sub(p)?,8),1=>{let mut x=[0;8];f.read_exact(&mut x).ok()?;(be64(&x,0)?,16)},_=>(n,8)};
        if n<head||p.checked_add(n)?>len{return None}
        if &h[4..8]==b"moov"{
            if n-head>MAX_META as u64{return None}
            let mut b=vec![0;(n-head) as usize];f.read_exact(&mut b).ok()?;
            let top=atoms(&b)?;
            let mut metas=Vec::new();
            for a in &top{if &a.tag==b"meta"{metas.push(a.data)}else if &a.tag==b"udta"{for m in atoms(a.data)?{if &m.tag==b"meta"{metas.push(m.data)}}}}
            for m in metas{if let Some(id)=meta_id(m){if result.is_some(){return None}result=Some(id)}}
        }p=p.checked_add(n)?;
    }result
}
/// Role and digest of a verified embedded Apple content identifier. The raw
/// identifier never leaves this local parser or enters the catalog.
pub fn identify(path:&Path,logical_path:&Path)->Option<(&'static str,String)>{
    use sha2::{Digest,Sha256};
    let ext=logical_path.extension()?.to_str()?.to_ascii_lowercase();
    let (role,id)=match ext.as_str(){
        "jpg"|"jpeg"|"heic"|"heif"=>("still",still_id(path)?),
        "mov"|"mp4"|"m4v"=>("motion",mov_id(path)?),
        _=>return None,
    };
    let key=Sha256::digest(id.as_bytes()).iter().map(|b|format!("{b:02x}")).collect();
    Some((role,key))
}
pub fn eligible(logical_path:&Path)->bool{
    logical_path.extension().and_then(|v|v.to_str()).is_some_and(|v|matches!(v.to_ascii_lowercase().as_str(),"jpg"|"jpeg"|"heic"|"heif"|"mov"|"mp4"|"m4v"))
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum PairVerification{Match,MissingStill,MissingMotion,Mismatch}
pub fn verify_pair_detail(still:&Path,motion:&Path)->PairVerification{
    let Some(a)=still_id(still)else{return PairVerification::MissingStill};
    let Some(b)=mov_id(motion)else{return PairVerification::MissingMotion};
    if a==b{PairVerification::Match}else{PairVerification::Mismatch}
}
pub fn verify_pair(still:&Path,motion:&Path)->bool{
    verify_pair_detail(still,motion)==PairVerification::Match
}
#[cfg(test)]
mod tests{
    use super::*;
    const ID:&str="01234567-89ab-cdef-0123-456789abcdef";
    fn atom(tag:&[u8;4],data:Vec<u8>)->Vec<u8>{let mut b=((data.len()+8) as u32).to_be_bytes().to_vec();b.extend(tag);b.extend(data);b}
    fn entry(tag:u16,kind:u16,n:u32,v:u32)->Vec<u8>{let mut b=tag.to_be_bytes().to_vec();b.extend(kind.to_be_bytes());b.extend(n.to_be_bytes());b.extend(v.to_be_bytes());b}
    fn tiff(id:&str)->Vec<u8>{
        let mut maker=b"Apple iOS\0\x00\x01MM".to_vec();maker.extend(1u16.to_be_bytes());maker.extend(entry(17,2,37,32));maker.extend([0;4]);maker.extend(id.as_bytes());maker.push(0);
        let mut b=b"MM\0*\0\0\0\x08".to_vec();b.extend(1u16.to_be_bytes());b.extend(entry(0x8769,4,1,26));b.extend([0;4]);b.extend(1u16.to_be_bytes());b.extend(entry(0x927c,7,maker.len() as u32,44));b.extend([0;4]);b.extend(maker);b
    }
    fn jpeg(id:&str)->Vec<u8>{let mut data=b"Exif\0\0".to_vec();data.extend(tiff(id));let mut b=vec![0xff,0xd8,0xff,0xe1];b.extend(((data.len()+2)as u16).to_be_bytes());b.extend(data);b.extend([0xff,0xd9]);b}
    fn heic(id:&str)->Vec<u8>{
        let mut infe=vec![2,0,0,0,0,1,0,0];infe.extend(b"Exif");let mut iinf=vec![0,0,0,0,0,1];iinf.extend(atom(b"infe",infe));
        let mut exif=vec![0;4];exif.extend(tiff(id));let mut iloc=vec![1,0,0,0,0x44,0,0,1,0,1,0,1,0,0,0,1];iloc.extend(0u32.to_be_bytes());iloc.extend((exif.len()as u32).to_be_bytes());
        let mut meta=vec![0;4];meta.extend(atom(b"iinf",iinf));meta.extend(atom(b"iloc",iloc));meta.extend(atom(b"idat",exif));atom(b"meta",meta)
    }
    fn mov(id:&str)->Vec<u8>{
        let key=b"com.apple.quicktime.content.identifier";let mut keys=vec![0;4];keys.extend(1u32.to_be_bytes());keys.extend(((key.len()+8)as u32).to_be_bytes());keys.extend(b"mdta");keys.extend(key);
        let mut data=vec![0,0,0,1,0,0,0,0];data.extend(id.as_bytes());let mut meta=vec![0;4];meta.extend(atom(b"keys",keys));meta.extend(atom(b"ilst",atom(&1u32.to_be_bytes(),atom(b"data",data))));atom(b"moov",atom(b"udta",atom(b"meta",meta)))
    }
    #[test]
    fn archive_reindex_links_verified_independent_resources_without_moving(){
        use ipixly_core::catalog::{Catalog,ResourceKind};use sha2::{Digest,Sha256};
        let d=tempfile::tempdir().unwrap();let root=d.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("imported")).unwrap();
        let a="imported/first.jpg";let b="imported/other.mov";let still=jpeg(ID);let motion=mov(ID);
        std::fs::write(root.join(a),&still).unwrap();std::fs::write(root.join(b),&motion).unwrap();
        let c=Catalog::open(&root.join("synthetic-catalog.db")).unwrap();let dev=c.device("apple_usb","synthetic",None).unwrap();
        let ai=c.upsert_asset(dev,"photo","photo",None,None,true,false,false).unwrap();let bi=c.upsert_asset(dev,"video","video",None,None,false,false,false).unwrap();
        let hash=|v:&[u8]|->String{Sha256::digest(v).iter().map(|b|format!("{b:02x}")).collect()};
        let ha=hash(&still);let hb=hash(&motion);
        let ra=c.record_resource(ai,ResourceKind::Original,a,still.len() as u64,&ha).unwrap();
        let rb=c.record_resource(bi,ResourceKind::Original,b,motion.len() as u64,&hb).unwrap();
        assert!(c.live_links().unwrap().is_empty());
        for r in c.unindexed_live_resources(0,32).unwrap(){assert!(crate::archive_preview::index_live_resource(&root,&c,&r,&std::sync::atomic::AtomicBool::new(false)).unwrap());}
        let links=c.live_links().unwrap();assert_eq!(links.len(),2);assert!(links.iter().any(|l|l.sha256==ha&&l.companion_asset_id==bi&&!l.is_motion));
        assert_eq!(c.find_resource_by_hash(&ha).unwrap().unwrap().id,ra);assert_eq!(c.find_resource_by_hash(&hb).unwrap().unwrap().id,rb);
        assert_eq!(std::fs::read(root.join(a)).unwrap(),still);assert_eq!(std::fs::read(root.join(b)).unwrap(),motion);
        assert!(c.unindexed_live_resources(0,32).unwrap().is_empty());
    }
    #[test]fn matched_jpeg_heic_motion_and_reject_mismatch(){
        let d=tempfile::tempdir().unwrap();let p=d.path().join("a.jpg");let h=d.path().join("a.heic");let m=d.path().join("a.mov");
        std::fs::write(&p,jpeg(ID)).unwrap();std::fs::write(&h,heic(ID)).unwrap();std::fs::write(&m,mov(ID)).unwrap();
        assert!(verify_pair(&p,&m));assert!(verify_pair(&h,&m));assert_eq!(verify_pair_detail(&p,&m),PairVerification::Match);
        std::fs::write(&m,mov("11234567-89ab-cdef-0123-456789abcdef")).unwrap();assert!(!verify_pair(&p,&m));assert!(!verify_pair(&h,&m));assert_eq!(verify_pair_detail(&p,&m),PairVerification::Mismatch);
        std::fs::write(&m,ID).unwrap();assert!(!verify_pair(&p,&m));assert_eq!(verify_pair_detail(&p,&m),PairVerification::MissingMotion);
    }
    #[test]#[ignore="requires local installed FFmpeg; synthetic inputs only"]
    fn real_motion_metadata_and_compatibility_copy(){
        let d=tempfile::tempdir().unwrap();let p=d.path().join("a.jpg");let m=d.path().join("a.mov");
        std::fs::write(&p,jpeg(ID)).unwrap();
        let ff=std::path::PathBuf::from(std::env::var_os("IPIXLY_FFMPEG_EXE").or_else(||std::env::var_os("IFOTO_FFMPEG_EXE")).expect("set IPIXLY_FFMPEG_EXE to an installed FFmpeg binary"));
        let mut cmd=std::process::Command::new(ff);
        #[cfg(windows)]{use std::os::windows::process::CommandExt;cmd.creation_flags(0x08000000);}
        let status=cmd.args(["-hide_banner","-loglevel","error","-y","-f","lavfi","-i","testsrc2=size=320x240:rate=24","-t","1","-c:v","libx264","-pix_fmt","yuv420p","-movflags","use_metadata_tags","-metadata",&format!("com.apple.quicktime.content.identifier={ID}")]).arg(&m).status().unwrap();
        assert!(status.success());assert!(verify_pair(&p,&m));
        let before=std::fs::read(&m).unwrap();
        let play=crate::video_preview::compatible_video(&m,&std::sync::atomic::AtomicBool::new(false)).expect("verified motion conversion");
        assert!(play.path().exists());assert_eq!(std::fs::read(&m).unwrap(),before);
    }    #[test]fn malformed_metadata_never_matches(){for n in 0..jpeg(ID).len(){assert!(jpeg_id(&jpeg(ID)[..n]).is_none()||n>jpeg(ID).len()-3)}assert!(heic_id(b"random").is_none());assert!(uuid(b"0123456789abcdef").is_none());}
}
