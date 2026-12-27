//! Bounded Apple-authored face crop. No recognition or arbitrary crop geometry.
use sha2::{Digest, Sha256};
use std::sync::Arc;
pub const MAX_FACE_CROP: usize = 131072;
#[derive(Clone, PartialEq, Eq)]
pub struct AppleFaceCrop {
    jpeg: Arc<[u8]>,
    sha: String,
}
impl std::fmt::Debug for AppleFaceCrop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AppleFaceCrop(<local derivative>)")
    }
}
impl AppleFaceCrop {
    pub fn new(jpeg: Vec<u8>) -> Option<Self> {
        if !valid_jpeg(&jpeg) {
            return None;
        }
        let sha = Sha256::digest(&jpeg)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Some(Self {
            jpeg: Arc::from(jpeg),
            sha,
        })
    }
    pub fn jpeg(&self) -> &[u8] {
        &self.jpeg
    }
    pub fn sha(&self) -> &str {
        &self.sha
    }
}
/// JPEG marker/length validation, bounded decoded dimensions, no external
/// references. Browser receives only image/jpeg; never an HTML or SVG payload.
/// EXIF transforms attached to the already-cropped Apple image are preserved.
fn valid_jpeg(b: &[u8]) -> bool {
    if !(32..=MAX_FACE_CROP).contains(&b.len())
        || !b.starts_with(&[0xff, 0xd8])
        || !b.ends_with(&[0xff, 0xd9])
    {
        return false;
    }
    let mut p = 2usize;
    let mut dims = false;
    let mut scan = false;
    let mut count = 0usize;
    while p < b.len() {
        count += 1;
        if count > 4096 || b[p] != 0xff {
            return false;
        }
        while p < b.len() && b[p] == 0xff {
            p += 1
        }
        let Some(&m) = b.get(p) else { return false };
        p += 1;
        if m == 0xd9 {
            return dims && scan && p == b.len();
        }
        if m == 0 || m == 0xd8 || (0xd0..=0xd7).contains(&m) {
            return false;
        }
        let Some(n) = b
            .get(p..p + 2)
            .and_then(|x| x.try_into().ok())
            .map(u16::from_be_bytes)
            .map(usize::from)
        else {
            return false;
        };
        if n < 2 || p.checked_add(n).is_none_or(|end| end > b.len()) {
            return false;
        }
        let v = &b[p + 2..p + n];
        p += n;
        if matches!(m, 0xc0 | 0xc1 | 0xc2) {
            if dims || v.len() < 6 || v[0] != 8 {
                return false;
            }
            let h = u16::from_be_bytes([v[1], v[2]]) as usize;
            let w = u16::from_be_bytes([v[3], v[4]]) as usize;
            let c = v[5] as usize;
            if !(16..=1024).contains(&w)
                || !(16..=1024).contains(&h)
                || w > 2 * h
                || h > 2 * w
                || !matches!(c, 1 | 3)
                || v.len() != 6 + 3 * c
            {
                return false;
            }
            dims = true;
        } else if matches!(m,0xc3|0xc5..=0xc7|0xc9..=0xcb|0xcd..=0xcf) {
            return false;
        }
        if m == 0xda {
            if !dims || v.len() < 4 {
                return false;
            }
            scan = true;
            // Entropy-coded data contains escaped FF00 and restart markers, but
            // no arbitrary nested JPEG streams. Resume only at a structural marker.
            loop {
                let Some(&x) = b.get(p) else { return false };
                if x != 0xff {
                    p += 1;
                    continue;
                }
                let start = p;
                p += 1;
                while b.get(p) == Some(&0xff) {
                    p += 1
                }
                let Some(&next) = b.get(p) else { return false };
                if next == 0 || (0xd0..=0xd7).contains(&next) {
                    p += 1;
                    continue;
                }
                p = start;
                break;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(crate) fn fixture() -> Vec<u8> {
        include_bytes!("../tests/synthetic_face_crop.jpg").to_vec()
    }
    #[test]
    fn apple_crop_exif_orientation_is_preserved() {
        let b = fixture();
        let mut exif =
            b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0".to_vec();
        let mut j = vec![0xff, 0xd8, 0xff, 0xe1];
        j.extend(((exif.len() + 2) as u16).to_be_bytes());
        j.append(&mut exif);
        j.extend(&b[2..]);
        let crop = AppleFaceCrop::new(j.clone()).unwrap();
        assert_eq!(crop.jpeg(), j);
    }
    #[test]
    fn bounded_jpeg_rejects_nonimage_truncated_dimensions_and_appended() {
        let b = fixture();
        assert!(AppleFaceCrop::new(b.clone()).is_some());
        assert!(AppleFaceCrop::new(b"<svg onload=alert(1)>".to_vec()).is_none());
        let mut big = b.clone();
        let sof = big.windows(2).position(|v| v == [0xff, 0xc0]).unwrap();
        big[sof + 5] = 0x10;
        assert!(AppleFaceCrop::new(big).is_none());
        let mut extra = b.clone();
        extra.extend(b"other");
        assert!(AppleFaceCrop::new(extra).is_none());
        for n in 0..b.len() {
            assert!(AppleFaceCrop::new(b[..n].to_vec()).is_none())
        }
    }
}
