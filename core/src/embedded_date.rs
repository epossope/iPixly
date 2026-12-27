//! Read-only capture timestamp evidence from a bounded, already-open media file.
//! EXIF DateTimeOriginal/OffsetTimeOriginal (CIPA DC-008) or exact QuickTime
//! com.apple.quicktime.creationdate UTF-8 metadata. No filesystem times, pixel
//! decoding, heuristic byte search, MakerNotes, XMP, or guessed timezone.
use std::io::{Read, Seek, SeekFrom};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbeddedDateSource {
    ExifOriginal,
    QuickTimeCreationDate,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddedCaptureDate {
    /// Civil time as recorded in the source, ISO local without a suffix.
    pub local_iso: String,
    pub utc_offset_minutes: Option<i32>,
    pub source: EmbeddedDateSource,
}
const READ_BUDGET: usize = 2 * 1024 * 1024;
const META_LIMIT: usize = 1024 * 1024;
struct Reader<'a, R> {
    file: &'a mut R,
    len: u64,
    read: usize,
    ops: usize,
}
impl<R: Read + Seek> Reader<'_, R> {
    fn at(&mut self, p: u64, n: usize) -> Option<Vec<u8>> {
        if p.checked_add(n as u64)? > self.len {
            return None;
        }
        self.read = self.read.checked_add(n)?;
        self.ops = self.ops.checked_add(1)?;
        if self.read > READ_BUDGET || self.ops > 8192 {
            return None;
        }
        let mut b = vec![0; n];
        self.file.seek(SeekFrom::Start(p)).ok()?;
        self.file.read_exact(&mut b).ok()?;
        Some(b)
    }
}
#[derive(Clone, Copy)]
struct BoxAt {
    tag: [u8; 4],
    start: u64,
    end: u64,
}
fn boxes<R: Read + Seek>(r: &mut Reader<R>, mut p: u64, end: u64) -> Option<Vec<BoxAt>> {
    let mut out = vec![];
    while p < end {
        if out.len() >= 4096 || end - p < 8 {
            return None;
        }
        let b = r.at(p, 8)?;
        let size = u32::from_be_bytes(b[..4].try_into().ok()?);
        let (len, head) = match size {
            0 => (end - p, 8),
            1 => {
                if end - p < 16 {
                    return None;
                }
                (u64::from_be_bytes(r.at(p + 8, 8)?.try_into().ok()?), 16)
            }
            v => (u64::from(v), 8),
        };
        let stop = p.checked_add(len)?;
        if len < head || stop > end {
            return None;
        }
        out.push(BoxAt {
            tag: b[4..].try_into().ok()?,
            start: p + head,
            end: stop,
        });
        p = stop;
    }
    Some(out)
}
fn unique(a: &[BoxAt], tag: &[u8; 4]) -> Option<Option<BoxAt>> {
    let mut s = a.iter().filter(|x| &x.tag == tag);
    let first = s.next().copied();
    if s.next().is_some() {
        return None;
    }
    Some(first)
}
fn body<R: Read + Seek>(r: &mut Reader<R>, b: BoxAt) -> Option<Vec<u8>> {
    let n = usize::try_from(b.end - b.start).ok()?;
    if n > META_LIMIT {
        return None;
    }
    r.at(b.start, n)
}
#[derive(Clone, Copy)]
enum Endian {
    Le,
    Be,
}
impl Endian {
    fn u16(self, b: &[u8]) -> Option<u16> {
        let a = b.get(..2)?.try_into().ok()?;
        Some(match self {
            Self::Le => u16::from_le_bytes(a),
            Self::Be => u16::from_be_bytes(a),
        })
    }
    fn u32(self, b: &[u8]) -> Option<u32> {
        let a = b.get(..4)?.try_into().ok()?;
        Some(match self {
            Self::Le => u32::from_le_bytes(a),
            Self::Be => u32::from_be_bytes(a),
        })
    }
}
fn tag<R: Read + Seek>(
    r: &mut Reader<R>,
    base: u64,
    end: u64,
    e: Endian,
    off: u32,
    want: u16,
) -> Option<Option<[u8; 12]>> {
    let p = base.checked_add(u64::from(off))?;
    if p.checked_add(2)? > end {
        return None;
    }
    let n = usize::from(e.u16(&r.at(p, 2)?)?);
    if n > 4096 {
        return None;
    }
    let bytes = n.checked_mul(12)?;
    if p.checked_add(2 + bytes as u64 + 4)? > end {
        return None;
    }
    let table = r.at(p + 2, bytes)?;
    let mut found = None;
    for ent in table.chunks_exact(12) {
        if e.u16(ent)? == want {
            if found.is_some() {
                return None;
            }
            found = Some(ent.try_into().ok()?);
        }
    }
    Some(found)
}
fn ascii<R: Read + Seek>(
    r: &mut Reader<R>,
    base: u64,
    end: u64,
    e: Endian,
    entry: [u8; 12],
    expected: usize,
) -> Option<String> {
    if e.u16(&entry[2..])? != 2 || usize::try_from(e.u32(&entry[4..])?).ok()? != expected {
        return None;
    }
    let b = if expected <= 4 {
        entry[8..8 + expected].to_vec()
    } else {
        let p = base.checked_add(u64::from(e.u32(&entry[8..])?))?;
        if p.checked_add(expected as u64)? > end {
            return None;
        }
        r.at(p, expected)?
    };
    let data = b.strip_suffix(&[0])?;
    if !data.iter().all(u8::is_ascii) {
        return None;
    }
    Some(std::str::from_utf8(data).ok()?.to_owned())
}
fn digits(b: &[u8]) -> Option<u32> {
    if b.is_empty() || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(b).ok()?.parse().ok()
}
fn date(b: &[u8], sep: u8, join: u8) -> Option<String> {
    if b.len() != 19
        || b[4] != sep
        || b[7] != sep
        || b[10] != join
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let (y, m, d, h, min, s) = (
        digits(&b[..4])?,
        digits(&b[5..7])?,
        digits(&b[8..10])?,
        digits(&b[11..13])?,
        digits(&b[14..16])?,
        digits(&b[17..19])?,
    );
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let md = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => return None,
    };
    if y == 0 || d == 0 || d > md || h > 23 || min > 59 || s > 59 {
        return None;
    }
    Some(format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}"))
}
fn offset(b: &[u8]) -> Option<i32> {
    if b == b"Z" {
        return Some(0);
    }
    if !matches!(b.len(), 5 | 6) || !matches!(b[0], b'+' | b'-') {
        return None;
    }
    let colon = b.len() == 6;
    if colon && b[3] != b':' {
        return None;
    }
    let (h, m) = (digits(&b[1..3])?, digits(&b[if colon { 4 } else { 3 }..])?);
    if h > 14 || m > 59 || (h == 14 && m != 0) || (b[0] == b'-' && h == 0 && m == 0) {
        return None;
    }
    let v = (h * 60 + m) as i32;
    Some(if b[0] == b'-' { -v } else { v })
}
fn tiff<R: Read + Seek>(r: &mut Reader<R>, base: u64, end: u64) -> Option<EmbeddedCaptureDate> {
    if base.checked_add(8)? > end {
        return None;
    }
    let h = r.at(base, 8)?;
    let e = match &h[..2] {
        b"II" => Endian::Le,
        b"MM" => Endian::Be,
        _ => return None,
    };
    if e.u16(&h[2..])? != 42 {
        return None;
    }
    let dir = e.u32(&h[4..])?;
    if dir < 8 {
        return None;
    }
    let ptr = tag(r, base, end, e, dir, 0x8769)??;
    if e.u16(&ptr[2..])? != 4 || e.u32(&ptr[4..])? != 1 {
        return None;
    }
    let ex = e.u32(&ptr[8..])?;
    if ex < 8 || ex == dir {
        return None;
    }
    let dt_entry = tag(r, base, end, e, ex, 0x9003)??;
    let dt = ascii(r, base, end, e, dt_entry, 20)?;
    let local_iso = date(dt.as_bytes(), b':', b' ')?;
    let utc_offset_minutes = match tag(r, base, end, e, ex, 0x9011)? {
        None => None,
        Some(entry) => {
            let s = ascii(r, base, end, e, entry, 7)?;
            Some(offset(s.as_bytes())?)
        }
    };
    Some(EmbeddedCaptureDate {
        local_iso,
        utc_offset_minutes,
        source: EmbeddedDateSource::ExifOriginal,
    })
}
fn jpeg<R: Read + Seek>(r: &mut Reader<R>) -> Option<EmbeddedCaptureDate> {
    if r.at(0, 2)? != [0xff, 0xd8] {
        return None;
    }
    let mut p = 2;
    let mut exif = None;
    for _ in 0..4096 {
        if r.at(p, 1)?[0] != 0xff {
            return None;
        }
        p += 1;
        let mut mark = r.at(p, 1)?[0];
        p += 1;
        while mark == 0xff {
            mark = r.at(p, 1)?[0];
            p += 1
        }
        if matches!(mark, 0xda | 0xd9) {
            return exif;
        }
        if matches!(mark, 0 | 0xd8 | 0xd0..=0xd7) {
            return None;
        }
        let n = u16::from_be_bytes(r.at(p, 2)?.try_into().ok()?) as u64;
        let end = p.checked_add(n)?;
        if n < 2 || end > r.len {
            return None;
        }
        if mark == 0xe1 && n >= 8 && r.at(p + 2, 6)? == b"Exif\0\0" {
            if exif.is_some() {
                return None;
            }
            exif = Some(tiff(r, p + 8, end)?)
        }
        p = end;
    }
    None
}
fn take_num(b: &[u8], p: &mut usize, n: usize) -> Option<u64> {
    if n > 8 {
        return None;
    }
    let end = p.checked_add(n)?;
    let mut v = 0;
    for x in b.get(*p..end)? {
        v = (v << 8) | u64::from(*x)
    }
    *p = end;
    Some(v)
}
fn heif<R: Read + Seek>(r: &mut Reader<R>) -> Option<EmbeddedCaptureDate> {
    let root = boxes(r, 0, r.len)?;
    let meta = unique(&root, b"meta")??;
    if r.at(meta.start, 4)? != [0, 0, 0, 0] {
        return None;
    }
    let children = boxes(r, meta.start + 4, meta.end)?;
    let pitm = body(r, unique(&children, b"pitm")??)?;
    let n = match *pitm.first()? {
        0 => 2,
        1 => 4,
        _ => return None,
    };
    let primary = take_num(&pitm, &mut 4usize, n)?;
    if primary == 0 {
        return None;
    }
    let iinf = unique(&children, b"iinf")??;
    let h = r.at(iinf.start, 6)?;
    let cb = match h[0] {
        0 => 2,
        1 => 4,
        _ => return None,
    };
    let entries = boxes(r, iinf.start + 4 + cb, iinf.end)?;
    let declared = take_num(
        &r.at(iinf.start + 4, cb as usize)?,
        &mut 0usize,
        cb as usize,
    )?;
    if declared != entries.len() as u64 {
        return None;
    }
    let mut exifs = vec![];
    for b in entries.iter().filter(|b| &b.tag == b"infe") {
        let v = body(r, *b)?;
        let (n, typ) = match *v.first()? {
            2 => (2, 8),
            3 => (4, 10),
            _ => continue,
        };
        if v.get(typ..typ + 4) == Some(b"Exif") {
            let id = take_num(&v, &mut 4usize, n)?;
            if id == 0 || exifs.contains(&id) {
                return None;
            }
            exifs.push(id)
        }
    }
    // Exact content-description edge: metadata item -> primary image. Other
    // image Exif blocks must not supply the main image's date.
    let iref = unique(&children, b"iref")??;
    let h = r.at(iref.start, 4)?;
    let n = match h[0] {
        0 => 2,
        1 => 4,
        _ => return None,
    };
    let refs = boxes(r, iref.start + 4, iref.end)?;
    let mut selected = None;
    for b in refs.iter().filter(|b| &b.tag == b"cdsc") {
        let v = body(r, *b)?;
        let mut p = 0;
        let from = take_num(&v, &mut p, n)?;
        let count = take_num(&v, &mut p, 2)?;
        if count > 4096 {
            return None;
        }
        let mut targets = vec![];
        for _ in 0..count {
            targets.push(take_num(&v, &mut p, n)?);
        }
        if p != v.len() {
            return None;
        }
        if exifs.contains(&from) && targets.contains(&primary) {
            if selected.is_some() || targets.len() != 1 {
                return None;
            }
            selected = Some(from)
        }
    }
    let id = selected?;
    let loc = body(r, unique(&children, b"iloc")??)?;
    let ver = *loc.first()?;
    if ver > 2 {
        return None;
    }
    let x = *loc.get(4)?;
    let y = *loc.get(5)?;
    let (os, ls, bs, is) = (
        (x >> 4) as usize,
        (x & 15) as usize,
        (y >> 4) as usize,
        if ver > 0 { (y & 15) as usize } else { 0 },
    );
    if [os, ls, bs, is].into_iter().any(|v| v > 8) {
        return None;
    }
    let mut p = 6;
    let cnt = take_num(&loc, &mut p, if ver < 2 { 2 } else { 4 })?;
    if cnt > 4096 {
        return None;
    }
    let mut selected_data = None;
    for _ in 0..cnt {
        let item = take_num(&loc, &mut p, if ver < 2 { 2 } else { 4 })?;
        let method = if ver > 0 {
            take_num(&loc, &mut p, 2)?
        } else {
            0
        };
        let reference = take_num(&loc, &mut p, 2)?;
        let base = take_num(&loc, &mut p, bs)?;
        let extents = take_num(&loc, &mut p, 2)?;
        if extents > 4096 {
            return None;
        }
        let mut v = vec![];
        for _ in 0..extents {
            let _index = take_num(&loc, &mut p, is)?;
            let off = take_num(&loc, &mut p, os)?;
            let len = take_num(&loc, &mut p, ls)?;
            if item != id {
                continue;
            }
            if extents > 16 || reference != 0 || method > 1 || len == 0 || len > META_LIMIT as u64 {
                return None;
            }
            let off = base.checked_add(off)?;
            let n = usize::try_from(len).ok()?;
            if v.len().checked_add(n)? > META_LIMIT {
                return None;
            }
            let (start, end) = if method == 0 {
                let b = root.iter().find(|b| {
                    &b.tag == b"mdat"
                        && off >= b.start
                        && off.checked_add(len).is_some_and(|stop| stop <= b.end)
                })?;
                (off, b.end)
            } else {
                let b = unique(&children, b"idat")??;
                (b.start.checked_add(off)?, b.end)
            };
            if start.checked_add(len)? > end {
                return None;
            }
            v.extend(r.at(start, n)?);
        }
        if item == id {
            if selected_data.is_some() {
                return None;
            }
            selected_data = Some(v);
        }
    }
    if p != loc.len() {
        return None;
    }
    let data = selected_data?;
    let off = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as u64;
    let len = data.len() as u64;
    let mut cursor = std::io::Cursor::new(data);
    let mut t = Reader {
        file: &mut cursor,
        len,
        read: 0,
        ops: 0,
    };
    tiff(&mut t, 4u64.checked_add(off)?, len)
}
fn qt_date(s: &[u8]) -> Option<EmbeddedCaptureDate> {
    let join = *s.get(10)?;
    if !matches!(join, b'T' | b' ') {
        return None;
    }
    let local_iso = date(s.get(..19)?, b'-', join)?;
    let mut tail = s.get(19..)?;
    if tail.first() == Some(&b'.') {
        tail = &tail[1..];
        let n = tail.iter().take_while(|c| c.is_ascii_digit()).count();
        if n == 0 || n > 9 {
            return None;
        }
        tail = &tail[n..];
    }
    let utc_offset_minutes = Some(offset(tail)?);
    Some(EmbeddedCaptureDate {
        local_iso,
        utc_offset_minutes,
        source: EmbeddedDateSource::QuickTimeCreationDate,
    })
}
fn qt_meta<R: Read + Seek>(r: &mut Reader<R>, meta: BoxAt) -> Option<Option<EmbeddedCaptureDate>> {
    // Apple QuickTime 'meta' is a plain container (unlike ISO BMFF's
    // FullBox). Apple's specification requires the hdlr type mdta:
    // https://developer.apple.com/documentation/quicktime-file-format/metadata_atom
    // https://developer.apple.com/documentation/quicktime-file-format/metadata_handler_atom
    // A zero version/flags word identifies the distinct ISO FullBox form.
    if meta.end.checked_sub(meta.start)? < 8 {
        return None;
    }
    let start = if r.at(meta.start, 4)? == [0, 0, 0, 0] {
        meta.start.checked_add(4)?
    } else {
        meta.start
    };
    let children = boxes(r, start, meta.end)?;
    let handler = unique(&children, b"hdlr")??;
    if handler.end.checked_sub(handler.start)? < 24 {
        return None;
    }
    let h = r.at(handler.start, 12)?;
    if h[..4] != [0, 0, 0, 0] {
        return None;
    }
    if &h[8..12] != b"mdta" {
        return Some(None);
    }
    let Some(keys) = unique(&children, b"keys")? else {
        return Some(None);
    };
    let k = body(r, keys)?;
    if k.get(..4)? != [0, 0, 0, 0] {
        return None;
    }
    let count = u32::from_be_bytes(k.get(4..8)?.try_into().ok()?);
    if count > 4096 {
        return None;
    }
    let mut p = 8usize;
    let mut index = None;
    for i in 1..=count {
        let n = u32::from_be_bytes(k.get(p..p + 4)?.try_into().ok()?) as usize;
        let end = p.checked_add(n)?;
        if n < 8 || end > k.len() {
            return None;
        }
        if &k[p + 4..p + 8] == b"mdta"
            && &k[p + 8..end] == b"com.apple.quicktime.content.identifier"
        {
            return None;
        }
        if &k[p + 4..p + 8] == b"mdta" && &k[p + 8..end] == b"com.apple.quicktime.creationdate" {
            if index.is_some() {
                return None;
            }
            index = Some(i)
        }
        p = end;
    }
    if p != k.len() {
        return None;
    }
    let Some(index) = index else {
        return Some(None);
    };
    let ilst = unique(&children, b"ilst")??;
    let items = boxes(r, ilst.start, ilst.end)?;
    let item = unique(&items, &index.to_be_bytes())??;
    let data = unique(&boxes(r, item.start, item.end)?, b"data")??;
    let b = body(r, data)?;
    if b.get(..8)? != [0, 0, 0, 1, 0, 0, 0, 0] || b.len() > 128 {
        return None;
    }
    Some(Some(qt_date(&b[8..])?))
}
fn mov<R: Read + Seek>(r: &mut Reader<R>) -> Option<EmbeddedCaptureDate> {
    let root = boxes(r, 0, r.len)?;
    let moov = unique(&root, b"moov")??;
    let children = boxes(r, moov.start, moov.end)?;
    let mut metas = vec![];
    if let Some(m) = unique(&children, b"meta")? {
        metas.push(m)
    }
    if let Some(u) = unique(&children, b"udta")? {
        if let Some(m) = unique(&boxes(r, u.start, u.end)?, b"meta")? {
            metas.push(m)
        }
    }
    let mut result = None;
    for m in metas {
        if let Some(v) = qt_meta(r, m)? {
            if result.as_ref().is_some_and(|old| old != &v) {
                return None;
            }
            result = Some(v)
        }
    }
    result
}
/// Extension without dot, lowercase. Input must be an already-authorized,
/// ordinary read-only file. No path opening or catalog writes here.
pub fn extract_embedded_capture_date<R: Read + Seek>(
    file: &mut R,
    extension: &str,
) -> Option<EmbeddedCaptureDate> {
    let len = file.seek(SeekFrom::End(0)).ok()?;
    let mut r = Reader {
        file,
        len,
        read: 0,
        ops: 0,
    };
    match extension {
        "jpg" | "jpeg" => jpeg(&mut r),
        "heic" | "heif" | "avif" => heif(&mut r),
        "dng" | "tif" | "tiff" => tiff(&mut r, 0, len),
        "mov" | "mp4" | "m4v" => mov(&mut r),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn read(b: Vec<u8>, ext: &str) -> Option<EmbeddedCaptureDate> {
        extract_embedded_capture_date(&mut Cursor::new(b), ext)
    }
    fn tiff_fixture(little: bool, dt: &str, zone: Option<&str>) -> Vec<u8> {
        let u16b = |v: u16| {
            if little {
                v.to_le_bytes()
            } else {
                v.to_be_bytes()
            }
        };
        let u32b = |v: u32| {
            if little {
                v.to_le_bytes()
            } else {
                v.to_be_bytes()
            }
        };
        let entry = |tag: u16, kind: u16, n: u32, v: u32| {
            let mut b = u16b(tag).to_vec();
            b.extend(u16b(kind));
            b.extend(u32b(n));
            b.extend(u32b(v));
            b
        };
        let mut b = if little {
            b"II".to_vec()
        } else {
            b"MM".to_vec()
        };
        b.extend(u16b(42));
        b.extend(u32b(8));
        b.extend(u16b(1));
        b.extend(entry(0x8769, 4, 1, 26));
        b.extend([0; 4]);
        let n = if zone.is_some() { 2 } else { 1 };
        let d = 26 + 2 + 12 * n + 4;
        b.extend(u16b(n as u16));
        b.extend(entry(0x9003, 2, 20, d));
        if zone.is_some() {
            b.extend(entry(0x9011, 2, 7, d + 20));
        }
        b.extend([0; 4]);
        b.extend(dt.as_bytes());
        b.push(0);
        if let Some(z) = zone {
            b.extend(z.as_bytes());
            b.push(0)
        }
        b
    }
    fn jpeg_fixture(tiff: Vec<u8>) -> Vec<u8> {
        let mut b = vec![0xff, 0xd8, 0xff, 0xe1];
        b.extend(((tiff.len() + 8) as u16).to_be_bytes());
        b.extend(b"Exif\0\0");
        b.extend(tiff);
        b.extend([0xff, 0xd9]);
        b
    }
    fn bx(tag: &[u8; 4], data: Vec<u8>) -> Vec<u8> {
        let mut b = ((data.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend(tag);
        b.extend(data);
        b
    }
    fn heif_fixture(tiff: Vec<u8>, target: u16, method: u16) -> Vec<u8> {
        let mut info = vec![0; 4];
        info.extend(1u16.to_be_bytes());
        let mut e = vec![2, 0, 0, 0, 0, 7, 0, 0];
        e.extend(b"Exif\0");
        info.extend(bx(b"infe", e));
        let mut refs = vec![0; 4];
        let mut rel = 7u16.to_be_bytes().to_vec();
        rel.extend(1u16.to_be_bytes());
        rel.extend(target.to_be_bytes());
        refs.extend(bx(b"cdsc", rel));
        let mut exif = vec![0; 4];
        exif.extend(tiff);
        let mut iloc = vec![1, 0, 0, 0, 0x44, 0, 0, 1];
        iloc.extend(7u16.to_be_bytes());
        iloc.extend(method.to_be_bytes());
        iloc.extend([0, 0, 0, 1]);
        iloc.extend((if method == 0 { 8u32 } else { 0u32 }).to_be_bytes());
        iloc.extend((exif.len() as u32).to_be_bytes());
        let mut meta = vec![0; 4];
        meta.extend(bx(b"pitm", vec![0, 0, 0, 0, 0, 10]));
        meta.extend(bx(b"iinf", info));
        meta.extend(bx(b"iref", refs));
        meta.extend(bx(b"iloc", iloc));
        if method == 0 {
            let mut out = bx(b"mdat", exif);
            out.extend(bx(b"meta", meta));
            out
        } else {
            meta.extend(bx(b"idat", exif));
            bx(b"meta", meta)
        }
    }
    fn mov_fixture(value: &str, key: &[u8], duplicate: bool) -> Vec<u8> {
        mov_fixture_layout(value, key, duplicate, true, *b"mdta")
    }
    fn mov_fixture_layout(
        value: &str,
        key: &[u8],
        duplicate: bool,
        fullbox: bool,
        handler: [u8; 4],
    ) -> Vec<u8> {
        let mut keys = vec![0; 4];
        keys.extend((if duplicate { 2u32 } else { 1u32 }).to_be_bytes());
        let k = bx(b"mdta", key.to_vec());
        keys.extend(&k);
        if duplicate {
            keys.extend(&k)
        }
        let mut data = vec![0, 0, 0, 1, 0, 0, 0, 0];
        data.extend(value.as_bytes());
        let mut meta = if fullbox { vec![0; 4] } else { vec![] };
        let mut h = vec![0; 24];
        h[8..12].copy_from_slice(&handler);
        meta.extend(bx(b"hdlr", h));
        meta.extend(bx(b"keys", keys));
        meta.extend(bx(b"ilst", bx(&1u32.to_be_bytes(), bx(b"data", data))));
        bx(b"moov", bx(b"udta", bx(b"meta", meta)))
    }
    #[test]
    fn exif_old_dates_and_zone() {
        for little in [false, true] {
            for ext in ["jpg", "dng", "tiff"] {
                let b = tiff_fixture(little, "2015:06:30 23:59:58", Some("+03:00"));
                let f = if ext == "jpg" { jpeg_fixture(b) } else { b };
                let d = read(f, ext).unwrap();
                assert_eq!(d.local_iso, "2015-06-30T23:59:58");
                assert_eq!(d.utc_offset_minutes, Some(180));
                assert_eq!(d.source, EmbeddedDateSource::ExifOriginal);
            }
        }
    }
    #[test]
    fn timezone_unknown_is_not_utc() {
        let d = read(
            jpeg_fixture(tiff_fixture(false, "2019:12:31 00:00:00", None)),
            "jpeg",
        )
        .unwrap();
        assert_eq!(d.utc_offset_minutes, None);
        assert!(read(
            jpeg_fixture(tiff_fixture(true, "2019:12:31 00:00:00", Some("-00:00"))),
            "jpg"
        )
        .is_none());
        assert!(read(
            jpeg_fixture(tiff_fixture(true, "2019:12:31 00:00:00", Some("+28:00"))),
            "jpg"
        )
        .is_none());
    }
    #[test]
    fn invalid_dates_and_truncation_fail() {
        for s in [
            "2019:02:29 00:00:00",
            "2019:06:31 00:00:00",
            "0000:01:01 00:00:00",
            "2015:03:15 25:00:00",
            "2015:03:15 23:60:00",
            "2015:03:15 23:59:60",
        ] {
            assert!(
                read(jpeg_fixture(tiff_fixture(false, s, None)), "jpeg").is_none(),
                "{s}"
            );
        }
        let b = jpeg_fixture(tiff_fixture(false, "2016:02:29 23:59:59", Some("-05:30")));
        assert_eq!(
            read(b.clone(), "jpg").unwrap().utc_offset_minutes,
            Some(-330)
        );
        for n in 0..b.len() {
            assert!(read(b[..n].to_vec(), "jpg").is_none());
        }
    }
    #[test]
    fn exif_only_original_no_ifd_datetime() {
        let mut b = tiff_fixture(false, "2018:01:02 03:04:05", None);
        b[28..30].copy_from_slice(&0x0132u16.to_be_bytes());
        assert!(read(b, "dng").is_none());
    }
    #[test]
    fn heif_exact_primary_link() {
        let t = tiff_fixture(true, "2017:01:02 03:04:05", Some("+12:45"));
        for method in [0, 1] {
            let b = heif_fixture(t.clone(), 10, method);
            let d = read(b, "heic").unwrap();
            assert_eq!(d.local_iso, "2017-01-02T03:04:05");
            assert_eq!(d.utc_offset_minutes, Some(765));
        }
        assert!(read(heif_fixture(t.clone(), 11, 1), "heic").is_none());
        assert!(read(heif_fixture(t, 10, 2), "heic").is_none());
    }
    #[test]
    fn quicktime_explicit_zoned_creation_only() {
        let key = b"com.apple.quicktime.creationdate";
        for (s, z) in [
            ("2015-12-31T23:00:00-05:30", -330),
            ("2018-02-28T01:02:03.12+0300", 180),
            ("2019-01-01T12:00:00Z", 0),
        ] {
            for fullbox in [false, true] {
                let d = read(mov_fixture_layout(s, key, false, fullbox, *b"mdta"), "mov").unwrap();
                assert_eq!(d.utc_offset_minutes, Some(z));
                assert_eq!(d.source, EmbeddedDateSource::QuickTimeCreationDate)
            }
        }
        assert!(read(
            mov_fixture_layout("2019-01-01T12:00:00Z", key, false, false, *b"mdir"),
            "mov"
        )
        .is_none());
        assert!(read(mov_fixture("2019-01-01T12:00:00", key, false), "mov").is_none());
        assert!(read(mov_fixture("2019-01-01T12:00:00Z", key, true), "mov").is_none());
        assert!(read(
            mov_fixture("2019-01-01T12:00:00Z", b"com.apple.quicktime.title", false),
            "mov"
        )
        .is_none());
        assert!(read(
            bx(
                b"mdat",
                b"com.apple.quicktime.creationdate2019-01-01T12:00:00Z".to_vec()
            ),
            "mov"
        )
        .is_none());
    }
    #[test]
    fn quicktime_live_content_id_excluded_even_with_creation_date() {
        let mut h = vec![0; 24];
        h[8..12].copy_from_slice(b"mdta");
        let mut keys = vec![0; 4];
        keys.extend(2u32.to_be_bytes());
        keys.extend(bx(b"mdta", b"com.apple.quicktime.creationdate".to_vec()));
        keys.extend(bx(
            b"mdta",
            b"com.apple.quicktime.content.identifier".to_vec(),
        ));
        let mut data = vec![0, 0, 0, 1, 0, 0, 0, 0];
        data.extend(b"2015-12-31T23:59:59Z");
        let mut meta = bx(b"hdlr", h);
        meta.extend(bx(b"keys", keys));
        meta.extend(bx(b"ilst", bx(&1u32.to_be_bytes(), bx(b"data", data))));
        assert!(read(bx(b"moov", bx(b"meta", meta)), "mov").is_none());
    }
    #[test]
    fn huge_media_payload_is_skipped() {
        // Sparse cursor simulates 4 GB mdat; never reads any video bytes.
        struct Sparse {
            head: Vec<u8>,
            tail: Vec<u8>,
            pos: u64,
        }
        impl Seek for Sparse {
            fn seek(&mut self, s: SeekFrom) -> std::io::Result<u64> {
                self.pos = match s {
                    SeekFrom::Start(p) => p,
                    SeekFrom::End(0) => 4_000_000_000 + self.tail.len() as u64,
                    _ => return Err(std::io::ErrorKind::InvalidInput.into()),
                };
                Ok(self.pos)
            }
        }
        impl Read for Sparse {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                let src = if self.pos < 8 {
                    &self.head[self.pos as usize..]
                } else if self.pos >= 4_000_000_000 {
                    &self.tail[(self.pos - 4_000_000_000) as usize..]
                } else {
                    panic!("read media payload")
                };
                let n = src.len().min(b.len());
                b[..n].copy_from_slice(&src[..n]);
                self.pos += n as u64;
                Ok(n)
            }
        }
        let mut h = 4_000_000_000u32.to_be_bytes().to_vec();
        h.extend(b"mdat");
        let mut f = Sparse {
            head: h,
            tail: mov_fixture(
                "2015-01-02T03:04:05Z",
                b"com.apple.quicktime.creationdate",
                false,
            ),
            pos: 0,
        };
        assert_eq!(
            extract_embedded_capture_date(&mut f, "mov")
                .unwrap()
                .local_iso,
            "2015-01-02T03:04:05"
        )
    }
}
pub(crate) fn valid_evidence(value: &EmbeddedCaptureDate) -> bool {
    date(value.local_iso.as_bytes(), b'-', b'T').as_deref() == Some(value.local_iso.as_str())
        && value
            .utc_offset_minutes
            .is_none_or(|v| (-840..=840).contains(&v))
        && (value.source == EmbeddedDateSource::ExifOriginal || value.utc_offset_minutes.is_some())
}
