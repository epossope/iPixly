//! Bounded ISO BMFF/QuickTime display matrix for a decoded video thumbnail.
//! Parse only structural boxes and one established video track orientation;
//! never scan media data for a magic string or trust an arbitrary matrix.
//! https://developer.apple.com/documentation/quicktime-file-format/matrices
use std::io::{Read,Seek,SeekFrom};
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(crate) struct Orientation {a:i8,b:i8,c:i8,d:i8}
impl Orientation {
    pub(crate) const ID:Self=Self{a:1,b:0,c:0,d:1};
    fn compose(self,next:Self)->Self{Self{a:next.a*self.a+next.c*self.b,b:next.b*self.a+next.d*self.b,c:next.a*self.c+next.c*self.d,d:next.b*self.c+next.d*self.d}}
    pub(crate) fn apply_rgb(self, rgb:Vec<u8>,w:usize,h:usize)->Option<(Vec<u8>,usize,usize)>{
        if w==0||h==0||w>1600||h>1600||rgb.len()!=w.checked_mul(h)?.checked_mul(3)?{return None}
        if self==Self::ID{return Some((rgb,w,h))}
        let (ow,oh)=if self.a==0{(h,w)}else{(w,h)};
        let mut out=vec![0u8;rgb.len()];
        let axis=|a:i8,b:i8,x:usize,y:usize|->Option<usize>{match(a,b){(1,0)=>Some(x),(-1,0)=>Some(w-1-x),(0,1)=>Some(y),(0,-1)=>Some(h-1-y),_=>None}};
        for y in 0..h{for x in 0..w{let dx=axis(self.a,self.c,x,y)?;let dy=axis(self.b,self.d,x,y)?;let src=(y*w+x)*3;let dst=(dy*ow+dx)*3;out.get_mut(dst..dst+3)?.copy_from_slice(&rgb[src..src+3]);}}
        Some((out,ow,oh))
    }
}
#[derive(Clone,Copy)]struct Atom{kind:[u8;4],start:u64,end:u64}
struct Parser<'a,R>{file:&'a mut R,headers:usize}
impl<R:Read+Seek> Parser<'_,R>{
    fn read<const N:usize>(&mut self,pos:u64,end:u64)->Option<[u8;N]>{if pos.checked_add(N as u64)?>end{return None}let mut b=[0u8;N];self.file.seek(SeekFrom::Start(pos)).ok()?;self.file.read_exact(&mut b).ok()?;Some(b)}
    fn children(&mut self,mut pos:u64,end:u64)->Option<Vec<Atom>>{
        let mut result=Vec::new();while pos<end{
            self.headers=self.headers.checked_add(1)?;if self.headers>4096{return None}
            let h=self.read::<8>(pos,end)?;let kind=h[4..8].try_into().ok()?;let n=u32::from_be_bytes(h[..4].try_into().ok()?);
            let (len,head)=match n{0=>(end.checked_sub(pos)?,8),1=>(u64::from_be_bytes(self.read::<8>(pos.checked_add(8)?,end)?),16),x=>(x as u64,8)};
            let stop=pos.checked_add(len)?;if len<head||stop>end{return None}
            result.push(Atom{kind,start:pos.checked_add(head)?,end:stop});pos=stop;
        }Some(result)
    }
    fn matrix(&mut self,atom:Atom,kind:&[u8;4])->Option<Orientation>{
        let v=self.read::<1>(atom.start,atom.end)?[0];let off=match(kind,v){(b"tkhd",0)=>40,(b"tkhd",1)=>52,(b"mvhd",0)=>36,(b"mvhd",1)=>48,_=>return None};
        let b=self.read::<36>(atom.start.checked_add(off)?,atom.end)?;
        let mut m=[0i32;9];for(i,part) in b.chunks_exact(4).enumerate(){m[i]=i32::from_be_bytes(part.try_into().ok()?)}
        if m[2]!=0||m[5]!=0||m[8]!=(1<<30){return None}
        let unit=|x|match x{-65536=>Some(-1i8),0=>Some(0),65536=>Some(1),_=>None};
        let[a,b,c,d]=[unit(m[0])?,unit(m[1])?,unit(m[3])?,unit(m[4])?];
        if a.abs()+c.abs()!=1||b.abs()+d.abs()!=1||a.abs()+b.abs()!=1||c.abs()+d.abs()!=1{return None}
        Some(Orientation{a,b,c,d})
    }
}
fn unique(atoms:&[Atom],kind:&[u8;4])->Option<Atom>{let mut a=atoms.iter().filter(|a|&a.kind==kind);let first=*a.next()?;if a.next().is_some(){return None}Some(first)}
/// All video tracks must agree; a nontrivial movie matrix is composed after
/// the track matrix. Source is an already-open file or synthetic cursor.
pub(crate) fn mov_orientation<R:Read+Seek>(file:&mut R)->Option<Orientation>{
    let len=file.seek(SeekFrom::End(0)).ok()?;let mut p=Parser{file,headers:0};let top=p.children(0,len)?;
    let moov=unique(&top,b"moov")?;let children=p.children(moov.start,moov.end)?;
    let movie=p.matrix(unique(&children,b"mvhd")?,b"mvhd")?;let mut result=None;
    for track in children.iter().filter(|a|&a.kind==b"trak"){
        let tr=p.children(track.start,track.end)?;let mdia=unique(&tr,b"mdia")?;let media=p.children(mdia.start,mdia.end)?;let hdlr=unique(&media,b"hdlr")?;
        if p.read::<4>(hdlr.start.checked_add(8)?,hdlr.end)?!=*b"vide"{continue}
        let orientation=p.matrix(unique(&tr,b"tkhd")?,b"tkhd")?.compose(movie);
        if result.is_some_and(|old|old!=orientation){return None}result=Some(orientation);
    }result
}
#[cfg(test)]mod tests{
    use super::*;use std::io::Cursor;
    fn box_(kind:&[u8;4],body:Vec<u8>)->Vec<u8>{let mut out=(body.len() as u32+8).to_be_bytes().to_vec();out.extend(kind);out.extend(body);out}
    fn matrix_box(kind:&[u8;4],v:u8,m:[i32;4])->Vec<u8>{let off=match(kind,v){(b"tkhd",0)=>40,(b"tkhd",1)=>52,(b"mvhd",0)=>36,_=>48};let mut b=vec![0;off+36];b[0]=v;for(i,a)in [m[0],m[1],0,m[2],m[3],0,0,0,1<<30].into_iter().enumerate(){b[off+i*4..off+i*4+4].copy_from_slice(&a.to_be_bytes())}box_(kind,b)}
    fn track(m:[i32;4],handler:&[u8;4],v:u8)->Vec<u8>{let mut body=matrix_box(b"tkhd",v,m);let mut h=vec![0;12];h[8..12].copy_from_slice(handler);body.extend(box_(b"mdia",box_(b"hdlr",h)));box_(b"trak",body)}
    fn movie(tracks:Vec<Vec<u8>>,m:[i32;4])->Vec<u8>{let mut body=matrix_box(b"mvhd",0,m);for t in tracks{body.extend(t)}let mut f=box_(b"mdat",vec![0;12]);f.extend(box_(b"moov",body));f}
    const I:[i32;4]=[65536,0,0,65536];
    #[test]fn all_eight_orthogonal_variants(){let src=vec![1,0,0,2,0,0,3,0,0,4,0,0,5,0,0,6,0,0];for(m,expected,dim)in [
        (I,vec![1,2,3,4,5,6],(3,2)),([0,-65536,65536,0],vec![3,6,2,5,1,4],(2,3)),([-65536,0,0,-65536],vec![6,5,4,3,2,1],(3,2)),([0,65536,-65536,0],vec![4,1,5,2,6,3],(2,3)),([-65536,0,0,65536],vec![3,2,1,6,5,4],(3,2)),([65536,0,0,-65536],vec![4,5,6,1,2,3],(3,2)),([0,65536,65536,0],vec![1,4,2,5,3,6],(2,3)),([0,-65536,-65536,0],vec![6,3,5,2,4,1],(2,3))]{let f=movie(vec![track(m,b"vide",0),track(I,b"soun",1)],I);let o=mov_orientation(&mut Cursor::new(f)).unwrap();let(out,w,h)=o.apply_rgb(src.clone(),3,2).unwrap();assert_eq!((w,h),dim);assert_eq!(out.chunks_exact(3).map(|x|x[0]).collect::<Vec<_>>(),expected)}}
    #[test]fn composition_and_conflicts(){let r=[0,-65536,65536,0];let f=movie(vec![track(r,b"vide",1)],r);assert_eq!(mov_orientation(&mut Cursor::new(f)),Some(Orientation{a:-1,b:0,c:0,d:-1}));assert!(mov_orientation(&mut Cursor::new(movie(vec![track(r,b"vide",0),track(I,b"vide",0)],I))).is_none());assert!(mov_orientation(&mut Cursor::new(movie(vec![track([1,0,0,1],b"vide",0)],I))).is_none());}
    #[test]fn malformed_or_missing_never_guessed(){let mut f=movie(vec![track(I,b"vide",0)],I);f.pop();assert!(mov_orientation(&mut Cursor::new(f)).is_none());assert!(mov_orientation(&mut Cursor::new(box_(b"mdat",b"tkhdvide".to_vec()))).is_none());}
}