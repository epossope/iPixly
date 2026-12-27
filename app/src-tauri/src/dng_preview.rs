//! Narrow read-only embedded JPEG fallback for classic TIFF-based DNG.
//! This product includes DNG technology under license by Adobe.
//! An embedded primary rendered preview is not a RAW developer. No scan
//! for accidental SOI/EOI bytes, lossless RAW JPEG, multi-strip assembly,
//! guessed orientation, private tags, or arbitrary decoder dependencies.
use std::{collections::{BTreeMap,HashSet},io::{Read,Seek,SeekFrom},ops::Range};

const MAX_IFDS:usize=64;
const MAX_ENTRIES:usize=512;
const MAX_SUBIFDS:usize=32;
const MAX_DEPTH:usize=16;
const MAX_META_BYTES:usize=512*1024;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum PreviewQuality{EmbeddedJpeg}
#[derive(Debug)]
pub(crate) struct EmbeddedPreview{
    /// Single valid-orientation EXIF is inserted into this preview JPEG;
    /// a consumer must honor its orientation exactly once (as browsers do).
    pub jpeg:Vec<u8>,
    pub encoded_width:u32,pub encoded_height:u32,
    pub display_width:u32,pub display_height:u32,
    pub orientation:u8,pub quality:PreviewQuality,
}
#[derive(Clone,Copy)]
enum Endian{Little,Big}
impl Endian{
    fn from_header(bytes:&[u8])->Option<Self>{match bytes.get(..2)?{b"II"=>Some(Self::Little),b"MM"=>Some(Self::Big),_=>None}}
    fn u16(self,b:&[u8])->Option<u16>{let a=b.get(..2)?.try_into().ok()?;Some(match self{Self::Little=>u16::from_le_bytes(a),Self::Big=>u16::from_be_bytes(a)})}
    fn u32(self,b:&[u8])->Option<u32>{let a=b.get(..4)?.try_into().ok()?;Some(match self{Self::Little=>u32::from_le_bytes(a),Self::Big=>u32::from_be_bytes(a)})}
}
#[derive(Clone,Copy)]
struct Entry{typ:u16,count:u32,value:[u8;4]}
type Entries=BTreeMap<u16,Entry>;
struct Tiff<'a,R>{reader:&'a mut R,len:u64,endian:Endian,meta_remaining:usize,meta_ranges:Vec<Range<u64>>}
impl<R:Read+Seek> Tiff<'_,R>{
    fn read_at(&mut self,offset:u64,n:usize,meta:bool)->Option<Vec<u8>>{
        if offset.checked_add(n as u64)?>self.len{return None}
        if meta{self.meta_remaining=self.meta_remaining.checked_sub(n)?;}
        self.reader.seek(SeekFrom::Start(offset)).ok()?;
        let mut data=vec![0;n];self.reader.read_exact(&mut data).ok()?;Some(data)
    }
    fn record_meta(&mut self,start:u64,n:usize)->Option<()>{
        let end=start.checked_add(n as u64)?;
        if start<8||end>self.len{return None}
        if self.meta_ranges.iter().any(|r|start<r.end&&end>r.start&&(r.start!=start||r.end!=end)){return None}
        self.meta_ranges.push(start..end);Some(())
    }
    fn ifd(&mut self,offset:u64)->Option<(Entries,u32)>{
        if offset<8||offset%2!=0{return None}
        let count=usize::from(self.endian.u16(&self.read_at(offset,2,true)?)?);
        if count==0||count>MAX_ENTRIES{return None}
        let length=count.checked_mul(12)?.checked_add(4)?;
        // IFD metadata cannot overlap a different previously parsed region.
        self.record_meta(offset,length.checked_add(2)?)?;
        let bytes=self.read_at(offset.checked_add(2)?,length,true)?;
        let mut entries=Entries::new();
        for item in bytes[..count*12].chunks_exact(12){
            let tag=self.endian.u16(item)?;let typ=self.endian.u16(&item[2..])?;let count=self.endian.u32(&item[4..])?;
            if count==0||entries.insert(tag,Entry{typ,count,value:item[8..12].try_into().ok()?}).is_some(){return None}
        }
        Some((entries,self.endian.u32(&bytes[count*12..])?))
    }
    fn values(&mut self,e:Entry,allowed:&[u16],max:usize)->Option<Vec<u32>>{
        if !allowed.contains(&e.typ){return None}
        let n=usize::try_from(e.count).ok()?;if n==0||n>max{return None}
        let unit=match e.typ{1=>1,3=>2,4|13=>4,_=>return None};
        let len=n.checked_mul(unit)?;
        let raw=if len<=4{e.value[..len].to_vec()}else{
            let start=u64::from(self.endian.u32(&e.value)?);if start%2!=0{return None}
            self.record_meta(start,len)?;self.read_at(start,len,true)?
        };
        raw.chunks_exact(unit).map(|v|match e.typ{1=>Some(u32::from(v[0])),3=>self.endian.u16(v).map(u32::from),4|13=>self.endian.u32(v),_=>None}).collect()
    }
    fn one(&mut self,e:&Entries,tag:u16,allowed:&[u16])->Option<u32>{
        let v=self.values(*e.get(&tag)?,allowed,1)?;v.first().copied()
    }
    fn default_one(&mut self,e:&Entries,tag:u16,allowed:&[u16],default:u32)->Option<u32>{
        if e.contains_key(&tag){self.one(e,tag,allowed)}else{Some(default)}
    }
}
#[derive(Clone,Copy)]
struct Limits{max_bytes:usize,max_pixels:u64,max_edge:u32,read_total:usize}
fn limits(requested:u32)->Option<Limits>{
    match requested{
        256=>Some(Limits{max_bytes:2*1024*1024,max_pixels:2_100_000,max_edge:2048,read_total:8*1024*1024}),
        1600=>Some(Limits{max_bytes:8*1024*1024,max_pixels:16_000_000,max_edge:8192,read_total:24*1024*1024}),
        _=>None
    }
}
#[derive(Clone,Copy,Debug)]
struct Candidate{offset:u64,len:usize,w:u32,h:u32,orientation:u8,components:u8}
fn candidate<R:Read+Seek>(t:&mut Tiff<'_,R>,e:&Entries,lim:Limits)->Option<Candidate>{
    // Adobe DNG 1.7.1 §3: primary rendered preview only. In DNG,
    // Compression 7 with CFA/LinearRaw can be a lossless raw bitstream.
    if t.one(e,254,&[4])?!=1||t.one(e,259,&[3])?!=7{return None}
    let w=t.one(e,256,&[3,4])?;let h=t.one(e,257,&[3,4])?;
    if w==0||h==0||w>lim.max_edge||h>lim.max_edge||u64::from(w)*u64::from(h)>lim.max_pixels{return None}
    let orientation=t.one(e,274,&[3])?;if !(1..=8).contains(&orientation){return None}
    let components=match t.one(e,262,&[3])?{1=>1,6=>3,_=>return None};
    if t.default_one(e,277,&[3],1)?!=components||t.default_one(e,284,&[3],1)?!=1||t.default_one(e,266,&[3],1)?!=1{return None}
    let bits=t.values(*e.get(&258)?,&[3],3)?;if bits.len()!=components as usize||bits.iter().any(|&b|b!=8){return None}
    if let Some(&sample)=e.get(&339){let s=t.values(sample,&[3],3)?;if s.len()!=components as usize||s.iter().any(|&v|v!=1){return None}}
    if e.contains_key(&338)||e.contains_key(&347)||e.contains_key(&513)||e.contains_key(&514){return None}
    // Only the declared default browser-display color spaces; no guessed
    // conversion of unknown, AdobeRGB or ProPhotoRGB preview bytes.
    let color=if components==1{1}else{2};
    if t.default_one(e,50970,&[4],color)?!=color{return None}
    let has_strip=[273,278,279].iter().any(|k|e.contains_key(k));
    let has_tile=[322,323,324,325].iter().any(|k|e.contains_key(k));
    if has_strip==has_tile{return None}
    let (offset,len)=if has_strip{
        if t.one(e,278,&[3,4])?<h{return None}
        (t.one(e,273,&[3,4])?,t.one(e,279,&[3,4])?)
    }else{
        // No padded edge tiles or compositing independent JPEG segments.
        if t.one(e,322,&[3,4])?!=w||t.one(e,323,&[3,4])?!=h{return None}
        (t.one(e,324,&[4])?,t.one(e,325,&[3,4])?)
    };
    let offset=u64::from(offset);let len=usize::try_from(len).ok()?;
    if offset<8||len<16||len>lim.max_bytes||offset.checked_add(len as u64)?>t.len{return None}
    Some(Candidate{offset,len,w,h,orientation:orientation as u8,components:components as u8})
}
/// Read the best declared self-contained baseline JPEG for a bounded preview.
/// Caller supplies an already authorized held read-only file. No path opens,
/// writes, RAW rendering, or scanning beyond declared TIFF regions.
pub(crate) fn extract_dng_preview<R:Read+Seek>(reader:&mut R,requested:u32)->Option<EmbeddedPreview>{
    let lim=limits(requested)?;
    let len=reader.seek(SeekFrom::End(0)).ok()?;
    if len<8{return None}reader.seek(SeekFrom::Start(0)).ok()?;let mut header=[0;8];reader.read_exact(&mut header).ok()?;
    let endian=Endian::from_header(&header)?;
    if endian.u16(&header[2..])?!=42{return None} // BigTIFF is not classic TIFF.
    let first=u64::from(endian.u32(&header[4..])?);
    let mut t=Tiff{reader,len,endian,meta_remaining:MAX_META_BYTES-8,meta_ranges:Vec::new()};
    let mut pending=vec![(first,0usize,true)];let mut seen=HashSet::new();let mut candidates=Vec::new();
    while let Some((offset,depth,root))=pending.pop(){
        if depth>MAX_DEPTH||seen.len()>=MAX_IFDS||!seen.insert(offset){return None}
        let (e,next)=t.ifd(offset)?;
        if root{
            let v=t.values(*e.get(&50706)?,&[1],4)?;
            if v.len()!=4||v[0]!=1||v.as_slice()>[1,7,1,0].as_slice(){return None}
            if let Some(&back)=e.get(&50707){let b=t.values(back,&[1],4)?;if b.len()!=4||b[0]!=1||b>v{return None}}
            if !(1..=8).contains(&t.one(&e,274,&[3])?){return None}
        }
        if let Some(c)=candidate(&mut t,&e,lim){candidates.push(c);}
        if let Some(&sub)=e.get(&330){
            let sub=t.values(sub,&[4,13],MAX_SUBIFDS)?;
            if sub.iter().any(|&v|v==0){return None}
            for v in sub{pending.push((u64::from(v),depth+1,false))}
        }
        // TIFF top-level next-IFDs are bounded. DNG SubIFD chains are not
        // part of the supported tree structure, so refuse them.
        if next!=0{if depth!=0{return None}pending.push((u64::from(next),0,false));}
    }
    // For a grid prefer the smallest sufficient embedded preview; otherwise
    // the largest smaller preview. Exact declared dimensions must match SOF.
    candidates.sort_unstable_by_key(|c|{
        let edge=c.w.max(c.h);let area=u64::from(c.w)*u64::from(c.h);
        if edge>=requested{(0,area,c.len,c.offset)}else{(1,u64::MAX-area,c.len,c.offset)}
    });
    let mut remaining=lim.read_total;
    for c in candidates.into_iter().take(8){
        let end=c.offset.checked_add(c.len as u64)?;
        if t.meta_ranges.iter().any(|r|c.offset<r.end&&end>r.start)||c.len>remaining{continue}
        remaining-=c.len;
        let Some(jpeg)=t.read_at(c.offset,c.len,false)else{continue};
        let Some(jpeg)=normalize_jpeg(&jpeg,c)else{continue};
        if jpeg.len()>lim.max_bytes{continue}
        let (display_width,display_height)=if c.orientation>=5{(c.h,c.w)}else{(c.w,c.h)};
        return Some(EmbeddedPreview{jpeg,encoded_width:c.w,encoded_height:c.h,display_width,display_height,orientation:c.orientation,quality:PreviewQuality::EmbeddedJpeg});
    }
    None
}
// Parse just the primary EXIF IFD's orientation. The JPEG marker bounds
// already cap this to <=64KiB. Malformed or ambiguous metadata is refused.
fn exif_orientation(bytes:&[u8])->Option<Option<u8>>{
    let endian=Endian::from_header(bytes)?;if endian.u16(bytes.get(2..)?)?!=42{return None}
    let start=usize::try_from(endian.u32(bytes.get(4..)?)?).ok()?;if start<8||start%2!=0{return None}
    let count=usize::from(endian.u16(bytes.get(start..)?)?);if count>MAX_ENTRIES{return None}
    let begin=start.checked_add(2)?;let end=begin.checked_add(count.checked_mul(12)?)?;
    let entries=bytes.get(begin..end)?;let next=usize::try_from(endian.u32(bytes.get(end..)?)?).ok()?;
    if next!=0&&(next<8||next>=bytes.len()||next==start){return None}
    let mut orientation=None;
    for item in entries.chunks_exact(12){
        if endian.u16(item)?==274{
            if orientation.is_some()||endian.u16(&item[2..])?!=3||endian.u32(&item[4..])?!=1{return None}
            let v=endian.u16(&item[8..])?;if !(1..=8).contains(&v){return None}orientation=Some(v as u8);
        }
    }
    Some(orientation)
}
fn minimal_exif(orientation:u8)->[u8;36]{
    // APP1 marker, segment length=34, Exif header, little-endian TIFF with
    // exactly one Orientation SHORT and no secondary IFD.
    [0xff,0xe1,0,34,b'E',b'x',b'i',b'f',0,0,b'I',b'I',42,0,8,0,0,0,1,0,0x12,1,3,0,1,0,0,0,orientation,0,0,0,0,0,0,0]
}
fn normalize_jpeg(jpeg:&[u8],c:Candidate)->Option<Vec<u8>>{
    if jpeg.get(..2)?!=[0xff,0xd8]{return None}
    let mut out=Vec::with_capacity(jpeg.len().checked_add(36)?);out.extend_from_slice(&jpeg[..2]);out.extend_from_slice(&minimal_exif(c.orientation));
    let mut i=2;let mut frame:Option<Vec<(u8,u8)>>=None;let mut qt=0u8;let mut dc=0u8;let mut ac=0u8;let mut restart=false;let mut exif=false;
    while i<jpeg.len(){
        let start=i;if *jpeg.get(i)?!=0xff{return None}
        while jpeg.get(i)==Some(&0xff){i+=1}
        let marker=*jpeg.get(i)?;i+=1;
        let len=usize::from(u16::from_be_bytes(jpeg.get(i..i+2)?.try_into().ok()?));
        if len<2{return None}let end=i.checked_add(len)?;let payload=jpeg.get(i+2..end)?;
        match marker{
            0xc0=>{
                if frame.is_some()||payload.len()<6||payload[0]!=8||u32::from(u16::from_be_bytes(payload[1..3].try_into().ok()?))!=c.h||u32::from(u16::from_be_bytes(payload[3..5].try_into().ok()?))!=c.w||payload[5]!=c.components||payload.len()!=6+usize::from(c.components)*3{return None}
                let mut comps=Vec::new();
                for part in payload[6..].chunks_exact(3){
                    let h=part[1]>>4;let v=part[1]&15;
                    if !(1..=4).contains(&h)||!(1..=4).contains(&v)||part[2]>3||comps.iter().any(|(id,_)|*id==part[0]){return None}
                    comps.push((part[0],part[2]));
                }
                frame=Some(comps);
            }
            0xdb=>{
                let mut p=payload;
                while !p.is_empty(){
                    let table=*p.first()?;if table>3{return None}
                    let values=p.get(1..65)?;if values.contains(&0){return None}qt|=1<<table;p=&p[65..];
                }
            }
            0xc4=>{
                let mut p=payload;
                while !p.is_empty(){
                    let table=*p.first()?;let id=table&15;if id>3||table>>4>1{return None}
                    let counts=p.get(1..17)?;let sum=counts.iter().map(|&n|usize::from(n)).sum::<usize>();if sum==0||sum>256{return None}
                    let mut remaining=1i32;for &n in counts{remaining=remaining*2-i32::from(n);if remaining<0{return None}}
                    p=p.get(17+sum..)?;if table>>4==0{dc|=1<<id}else{ac|=1<<id}
                }
            }
            0xdd=>{if payload.len()!=2{return None}restart=payload!=[0,0];}
            0xe1=>{
                if let Some(data)=payload.strip_prefix(b"Exif\0\0"){
                    if exif{return None}exif=true;
                    if exif_orientation(data)?.is_some_and(|v|v!=c.orientation){return None}
                }
                // Strip all old APP1 (EXIF/XMP) in returned preview to avoid
                // duplicate/conflicting orientation and unrelated metadata.
                i=end;continue
            }
            0xe0|0xe2..=0xef|0xfe=>{}
            0xda=>{
                let frame=frame.as_ref()?;if payload.first().copied()!=Some(c.components)||payload.len()!=1+usize::from(c.components)*2+3||payload[payload.len()-3..]!=[0,63,0]{return None}
                let mut scanned=HashSet::new();
                for pair in payload[1..1+usize::from(c.components)*2].chunks_exact(2){
                    let (_,q)=frame.iter().find(|(id,_)|*id==pair[0])?;
                    let d=pair[1]>>4;let a=pair[1]&15;if d>3||a>3||!scanned.insert(pair[0])||qt&(1<<q)==0||dc&(1<<d)==0||ac&(1<<a)==0{return None}
                }
                // Bounded entropy syntax only: we don't claim to decode DCT
                // coefficients. Reject nested/multiple scans or trailing bytes.
                let mut p=end;let mut entropy=false;
                while p<jpeg.len(){
                    if jpeg[p]!=0xff{entropy=true;p+=1;continue}
                    p+=1;while jpeg.get(p)==Some(&0xff){p+=1}
                    match *jpeg.get(p)?{
                        0=>{entropy=true;p+=1}
                        0xd0..=0xd7 if restart=>{p+=1}
                        0xd9 if entropy&&p+1==jpeg.len()=>{out.extend_from_slice(&jpeg[start..]);return Some(out)}
                        _=>return None
                    }
                }
                return None
            }
            // Lossless RAW, progressive, hierarchical, missing bounds and
            // unknown marker families are deliberately unsupported.
            _=>return None
        }
        out.extend_from_slice(&jpeg[start..end]);i=end;
    }
    None
}
#[cfg(test)]
mod tests{
    use super::*;
    use std::io::Cursor;
    const SMALL:&[u8]=include_bytes!("../../tests/orientation-synthetic.jpg");
    const LARGE:&[u8]=include_bytes!("../../tests/dng-preview-large-synthetic.jpg");
    impl Endian{
        fn p16(self,n:u16)->[u8;2]{match self{Self::Little=>n.to_le_bytes(),Self::Big=>n.to_be_bytes()}}
        fn p32(self,n:u32)->[u8;4]{match self{Self::Little=>n.to_le_bytes(),Self::Big=>n.to_be_bytes()}}
    }
    type Tag=(u16,u16,u32,[u8;4]);
    fn short(end:Endian,tag:u16,v:u16)->Tag{let mut b=[0;4];b[..2].copy_from_slice(&end.p16(v));(tag,3,1,b)}
    fn long(end:Endian,tag:u16,v:u32)->Tag{(tag,4,1,end.p32(v))}
    fn push_aligned(data:&mut Vec<u8>,value:&[u8])->u32{
        if data.len()%2!=0{data.push(0)}
        let at=data.len() as u32;data.extend_from_slice(value);at
    }
    #[derive(Clone,Copy)]
    struct Image<'a>{jpeg:&'a[u8],w:u32,h:u32,orientation:u16,kind:u32,photometric:u16,compression:u16,tile:bool,tables:bool}
    fn image(jpeg:&[u8],w:u32,h:u32,orientation:u16)->Image<'_>{
        Image{jpeg,w,h,orientation,kind:1,photometric:6,compression:7,tile:false,tables:false}
    }
    fn tags(data:&mut Vec<u8>,end:Endian,p:Image<'_>)->Vec<Tag>{
        let mut bits=Vec::new();for _ in 0..3{bits.extend_from_slice(&end.p16(8));}
        let bits_at=push_aligned(data,&bits);let jpeg_at=push_aligned(data,p.jpeg);
        let mut tags=vec![long(end,254,p.kind),long(end,256,p.w),long(end,257,p.h),(258,3,3,end.p32(bits_at)),short(end,259,p.compression),short(end,262,p.photometric),short(end,274,p.orientation),short(end,277,3),short(end,284,1)];
        if p.tile{tags.extend([long(end,322,p.w),long(end,323,p.h),long(end,324,jpeg_at),long(end,325,p.jpeg.len() as u32)])}
        else{tags.extend([long(end,273,jpeg_at),long(end,278,p.h),long(end,279,p.jpeg.len() as u32)])}
        if p.tables{tags.push((347,7,4,[0xff,0xd8,0xff,0xd9]));}
        tags
    }
    fn emit(data:&mut [u8],end:Endian,at:usize,mut tags:Vec<Tag>){
        tags.sort_unstable_by_key(|v|v.0);
        data[at..at+2].copy_from_slice(&end.p16(tags.len() as u16));
        for (n,(tag,typ,count,value)) in tags.into_iter().enumerate(){
            let i=at+2+n*12;
            data[i..i+2].copy_from_slice(&end.p16(tag));data[i+2..i+4].copy_from_slice(&end.p16(typ));data[i+4..i+8].copy_from_slice(&end.p32(count));data[i+8..i+12].copy_from_slice(&value);
        }
    }
    fn fixture(end:Endian,root:Option<Image<'_>>,subs:&[Image<'_>])->Vec<u8>{
        let mut data=vec![0;8+512*(1+subs.len())];
        data[..2].copy_from_slice(match end{Endian::Little=>b"II",Endian::Big=>b"MM"});data[2..4].copy_from_slice(&end.p16(42));data[4..8].copy_from_slice(&end.p32(8));
        let mut root_tags=vec![(50706,1,4,[1,4,0,0])];
        if let Some(p)=root{root_tags.extend(tags(&mut data,end,p))}
        else{root_tags.extend([long(end,254,0),short(end,274,1)]);}
        if subs.len()==1{root_tags.push(long(end,330,520))}
        else if !subs.is_empty(){let mut bytes=Vec::new();for n in 0..subs.len(){bytes.extend_from_slice(&end.p32((520+n*512) as u32));}let at=push_aligned(&mut data,&bytes);root_tags.push((330,4,subs.len() as u32,end.p32(at)));}
        emit(&mut data,end,8,root_tags);
        for (n,&p) in subs.iter().enumerate(){let values=tags(&mut data,end,p);emit(&mut data,end,520+n*512,values);}
        data
    }
    fn find_tag(data:&[u8],end:Endian,ifd:usize,tag:u16)->usize{
        let n=end.u16(&data[ifd..]).unwrap();
        (0..usize::from(n)).map(|i|ifd+2+12*i).find(|&i|end.u16(&data[i..])==Some(tag)).unwrap()
    }
    fn set_value(data:&mut [u8],end:Endian,ifd:usize,tag:u16,value:u32){let at=find_tag(data,end,ifd,tag);data[at+8..at+12].copy_from_slice(&end.p32(value));}
    fn get(data:Vec<u8>)->Option<EmbeddedPreview>{extract_dng_preview(&mut Cursor::new(data),256)}
    #[test]
    fn both_endian_and_all_eight_orientations_no_pixel_transform(){
        for endian in [Endian::Little,Endian::Big]{
            for o in 1..=8{
                let p=get(fixture(endian,Some(image(SMALL,80,40,o)),&[])).unwrap();
                assert_eq!((p.encoded_width,p.encoded_height),(80,40));assert_eq!(p.orientation,o as u8);
                assert_eq!((p.display_width,p.display_height),if o>=5{(40,80)}else{(80,40)});
                assert_eq!(p.quality,PreviewQuality::EmbeddedJpeg);
                assert_eq!(&p.jpeg[2..38],&minimal_exif(o as u8));
                assert_eq!(exif_orientation(&p.jpeg[12..38]),Some(Some(o as u8)));
                // Original encoded JPEG bytes (apart from one inserted
                // metadata segment) unchanged. Consumer orients once.
                assert_eq!(&p.jpeg[38..],&SMALL[2..]);
            }
        }
    }
    #[test]
    fn primary_tree_prefers_sufficient_declared_preview_and_exact_tile(){
        let mut big=image(LARGE,320,160,6);big.tile=true;
        let tree=fixture(Endian::Big,None,&[image(SMALL,80,40,1),big]);
        let p=get(tree.clone()).unwrap();assert_eq!((p.encoded_width,p.encoded_height,p.orientation),(320,160,6));
        let p=extract_dng_preview(&mut Cursor::new(tree),1600).unwrap();assert_eq!(p.encoded_width,320);
        // An alternative rendering (not a primary preview) is never used.
        big.kind=65537;
        let p=get(fixture(Endian::Little,None,&[image(SMALL,80,40,1),big])).unwrap();assert_eq!(p.encoded_width,80);
    }
    #[test]
    fn no_raw_stream_guess_or_unsupported_preview(){
        let lim=limits(256).unwrap();assert_eq!(lim.max_bytes,2*1024*1024);assert_eq!(lim.max_pixels,2_100_000);assert_eq!(lim.max_edge,2048);
        let mut p=image(SMALL,80,40,1);p.kind=0;
        assert!(get(fixture(Endian::Little,Some(p),&[])).is_none());
        p.kind=1;p.photometric=32803;assert!(get(fixture(Endian::Little,Some(p),&[])).is_none());
        p.photometric=6;p.compression=34892;assert!(get(fixture(Endian::Little,Some(p),&[])).is_none());
        p.compression=7;p.tables=true;assert!(get(fixture(Endian::Little,Some(p),&[])).is_none());
        p.tables=false;p.orientation=0;assert!(get(fixture(Endian::Little,Some(p),&[])).is_none());
        p.orientation=1;p.w=100;assert!(get(fixture(Endian::Little,Some(p),&[])).is_none());
        p.w=9000;assert!(get(fixture(Endian::Little,Some(p),&[])).is_none());
        let mut raw=fixture(Endian::Little,None,&[]);raw.extend_from_slice(SMALL);
        assert!(get(raw).is_none());
    }
    #[test]
    fn malformed_offsets_counts_cycles_and_wrong_dng_version_refused(){
        let end=Endian::Little;
        let src=fixture(end,Some(image(SMALL,80,40,1)),&[]);
        let mut d=src.clone();set_value(&mut d,end,8,273,u32::MAX);assert!(get(d).is_none());
        let mut d=src.clone();set_value(&mut d,end,8,279,u32::MAX);assert!(get(d).is_none());
        let mut d=src.clone();set_value(&mut d,end,8,273,8);assert!(get(d).is_none());
        let mut d=src.clone();let at=find_tag(&d,end,8,273);d[at+4..at+8].copy_from_slice(&end.p32(2));assert!(get(d).is_none());
        let mut d=src.clone();let at=find_tag(&d,end,8,50706);d[at+8]=2;assert!(get(d).is_none());
        let mut d=src.clone();d[2..4].copy_from_slice(&end.p16(43));assert!(get(d).is_none());
        let mut d=fixture(end,None,&[image(SMALL,80,40,1)]);set_value(&mut d,end,8,330,8);assert!(get(d).is_none());
        let mut d=fixture(end,None,&[image(SMALL,80,40,1)]);let n=usize::from(end.u16(&d[520..]).unwrap());let next=520+2+n*12;d[next..next+4].copy_from_slice(&end.p32(520));assert!(get(d).is_none());
        assert!(get(src[..src.len()-1].to_vec()).is_none());
    }
    fn with_exif(jpeg:&[u8],orientation:u8)->Vec<u8>{let mut out=jpeg[..2].to_vec();out.extend_from_slice(&minimal_exif(orientation));out.extend_from_slice(&jpeg[2..]);out}
    #[test]
    fn embedded_exif_conflict_and_malformed_jpeg_refused(){
        let end=Endian::Little;
        let j=with_exif(SMALL,6);
        let p=get(fixture(end,Some(image(&j,80,40,6)),&[])).unwrap();
        assert_eq!(&p.jpeg[2..38],&minimal_exif(6));assert_eq!(&p.jpeg[38..],&SMALL[2..]);
        assert!(get(fixture(end,Some(image(&j,80,40,1)),&[])).is_none());
        let j=with_exif(&j,6);assert!(get(fixture(end,Some(image(&j,80,40,6)),&[])).is_none());
        let mut j=SMALL.to_vec();let at=j.windows(2).position(|p|p==[0xff,0xc0]).unwrap();j[at+1]=0xc3;assert!(get(fixture(end,Some(image(&j,80,40,1)),&[])).is_none());
        let mut j=SMALL.to_vec();j.pop();assert!(get(fixture(end,Some(image(&j,80,40,1)),&[])).is_none());
        let mut j=SMALL.to_vec();j.push(0);assert!(get(fixture(end,Some(image(&j,80,40,1)),&[])).is_none());
        let mut j=SMALL.to_vec();let at=j.windows(2).position(|p|p==[0xff,0xdb]).unwrap();j[at+3]=0xff;assert!(get(fixture(end,Some(image(&j,80,40,1)),&[])).is_none());
    }
    #[test]
    fn only_declared_regions_read_not_large_raw_payload(){
        struct Counted{cursor:Cursor<Vec<u8>>,read:usize}
        impl Read for Counted{fn read(&mut self,buf:&mut[u8])->std::io::Result<usize>{let n=self.cursor.read(buf)?;self.read+=n;Ok(n)}}
        impl Seek for Counted{fn seek(&mut self,s:SeekFrom)->std::io::Result<u64>{self.cursor.seek(s)}}
        let mut d=fixture(Endian::Little,Some(image(SMALL,80,40,1)),&[]);
        d.resize(3*1024*1024,0x55);let off=push_aligned(&mut d,SMALL);set_value(&mut d,Endian::Little,8,273,off);
        let mut r=Counted{cursor:Cursor::new(d),read:0};
        let p=extract_dng_preview(&mut r,256).unwrap();assert_eq!(p.encoded_width,80);assert!(r.read<4096,"read only declared metadata and selected JPEG, not RAW");
    }
}
