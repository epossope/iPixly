//! Read-only AFC PhotoDB acquisition. Reference: Rollport 363673b phone.rs
//! photos()/moments()/pull(). A matched size/mtime snapshot is best effort,
//! not an atomic Apple API. Never silently turn errors into "WAL absent".
//! Own a dedicated connection: an interrupted AFC request can desynchronize
//! the stream. Only read-only fixed paths, never -shm or phone mutations.
use idevice::afc::{
    AfcClient, MAGIC,
    opcode::{AfcFopenMode, AfcOpcode},
    packet::AfcPacketHeader,
};
use ifoto_core::apple_metadata::{PhotoIndex, read_photo_db};
use std::{fmt, future::Future, path::Path, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    time::{Instant, timeout_at},
};

const DB: &str = "/PhotoData/Photos.sqlite";
const WAL: &str = "/PhotoData/Photos.sqlite-wal";
const MAX_DB: u64 = 512 * 1024 * 1024;
const MAX_WAL: u64 = 128 * 1024 * 1024;
const CHUNK: usize = 128 * 1024;
const BUDGET: Duration = Duration::from_secs(90);
const IO_LIMIT: Duration = Duration::from_secs(15);
const ATTEMPTS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcquisitionError {
    Unavailable,
    Timeout,
    InvalidRemoteFile,
    TooLarge,
    Partial,
    Busy,
    LocalIo,
    UnsupportedMetadata,
}
impl fmt::Display for AcquisitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "Apple metadata unavailable",
            Self::Timeout => "Apple metadata read timed out",
            Self::InvalidRemoteFile => "Apple metadata file is invalid",
            Self::TooLarge => "Apple metadata exceeds local safety limits",
            Self::Partial => "Apple metadata transfer incomplete",
            Self::Busy => "Apple metadata changed during transfer",
            Self::LocalIo => "Apple metadata scratch I/O failed",
            Self::UnsupportedMetadata => "Apple metadata schema/snapshot unsupported",
        })
    }
}
impl std::error::Error for AcquisitionError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Moment {
    pub(crate) size: u64,
    pub(crate) modified: i64,
}
type Result<T> = std::result::Result<T, AcquisitionError>;

pub(crate) trait SnapshotSource {
    fn stat(&mut self,path:&'static str,deadline:Instant)->impl Future<Output=Result<Option<Moment>>>+Send;
    fn open(&mut self,path:&'static str,deadline:Instant)->impl Future<Output=Result<u64>>+Send;
    fn read(&mut self,handle:u64,max:usize,deadline:Instant)->impl Future<Output=Result<Vec<u8>>>+Send;
    fn close(&mut self,handle:u64,deadline:Instant)->impl Future<Output=Result<()>>+Send;
}
async fn bounded<T>(deadline: Instant, op: impl Future<Output = T>) -> Result<T> {
    timeout_at(deadline.min(Instant::now() + IO_LIMIT), op)
        .await
        .map_err(|_| AcquisitionError::Timeout)
}

// idevice 0.1.68's AfcPacket::read logs complete payloads at debug level,
// and allocates based on untrusted packet lengths. Dedicated raw transport
// with the library's public header shape avoids both hazards. Never expose
// arbitrary modes/paths; wrapper solely implements SnapshotSource below.
struct ReadOnlyAfc {
    client: AfcClient,
    sequence: u64,
}
enum Reply {
    Data(Vec<u8>),
    Header(Vec<u8>),
    Status(u64),
}
impl ReadOnlyAfc {
    async fn request(
        &mut self,
        op: AfcOpcode,
        args: Vec<u8>,
        max_payload: usize,
        deadline: Instant,
    ) -> Result<Reply> {
        let seq = self.sequence;
        self.sequence += 1;
        let len = AfcPacketHeader::LEN + args.len() as u64;
        let header = AfcPacketHeader {
            magic: MAGIC,
            entire_len: len,
            header_payload_len: len,
            packet_num: seq,
            operation: op,
        };
        let mut request = header.serialize();
        request.extend(args);
        bounded(deadline, self.client.idevice.send_raw(&request))
            .await?
            .map_err(|_| AcquisitionError::Unavailable)?;
        let h = bounded(deadline, AfcPacketHeader::read(&mut self.client.idevice))
            .await?
            .map_err(|_| AcquisitionError::InvalidRemoteFile)?;
        let hlen = h.header_payload_len;
        let total = h.entire_len;
        if h.packet_num != seq
            || hlen < AfcPacketHeader::LEN
            || hlen > total
            || hlen - AfcPacketHeader::LEN > 8
            || total - hlen > max_payload as u64
        {
            return Err(AcquisitionError::InvalidRemoteFile);
        }
        let extra = bounded(
            deadline,
            self.client
                .idevice
                .read_raw((hlen - AfcPacketHeader::LEN) as usize),
        )
        .await?
        .map_err(|_| AcquisitionError::Unavailable)?;
        let bytes = bounded(
            deadline,
            self.client.idevice.read_raw((total - hlen) as usize),
        )
        .await?
        .map_err(|_| AcquisitionError::Unavailable)?;
        match h.operation {
            AfcOpcode::Status if extra.len() == 8 && bytes.is_empty() => {
                Ok(Reply::Status(u64::from_le_bytes(extra.try_into().unwrap())))
            }
            AfcOpcode::FileOpenRes if extra.len() == 8 && bytes.is_empty() => {
                Ok(Reply::Header(extra))
            }
            AfcOpcode::Data if extra.is_empty() => Ok(Reply::Data(bytes)),
            _ => Err(AcquisitionError::InvalidRemoteFile),
        }
    }
}
impl SnapshotSource for ReadOnlyAfc {
    async fn stat(&mut self, path: &'static str, deadline: Instant) -> Result<Option<Moment>> {
        let data = match self
            .request(
                AfcOpcode::GetFileInfo,
                path.as_bytes().to_vec(),
                8192,
                deadline,
            )
            .await?
        {
            Reply::Data(bytes) => bytes,
            Reply::Status(8) => return Ok(None), // AFC ObjectNotFound only
            Reply::Status(_) => return Err(AcquisitionError::Unavailable),
            _ => return Err(AcquisitionError::InvalidRemoteFile),
        };
        let mut raw = std::collections::BTreeMap::new();
        let strings =
            std::str::from_utf8(&data).map_err(|_| AcquisitionError::InvalidRemoteFile)?;
        let mut fields = strings.trim_end_matches('\0').split('\0');
        while let Some(key) = fields.next() {
            let value = fields.next().ok_or(AcquisitionError::InvalidRemoteFile)?;
            if raw.insert(key, value).is_some() {
                return Err(AcquisitionError::InvalidRemoteFile);
            }
        }
        if raw.get("st_ifmt") != Some(&"S_IFREG") || raw.contains_key("st_link_target") {
            return Err(AcquisitionError::InvalidRemoteFile);
        }
        let size = raw
            .get("st_size")
            .and_then(|s| s.parse().ok())
            .ok_or(AcquisitionError::InvalidRemoteFile)?;
        let modified = raw
            .get("st_mtime")
            .and_then(|s| s.parse().ok())
            .ok_or(AcquisitionError::InvalidRemoteFile)?;
        Ok(Some(Moment { size, modified }))
    }
    async fn open(&mut self, path: &'static str, deadline: Instant) -> Result<u64> {
        let mut args = (AfcFopenMode::RdOnly as u64).to_le_bytes().to_vec();
        args.extend(path.as_bytes());
        match self.request(AfcOpcode::FileOpen, args, 0, deadline).await? {
            Reply::Header(h) => Ok(u64::from_le_bytes(h.try_into().unwrap())),
            Reply::Status(_) => Err(AcquisitionError::Unavailable),
            _ => Err(AcquisitionError::InvalidRemoteFile),
        }
    }
    async fn read(&mut self, handle: u64, max: usize, deadline: Instant) -> Result<Vec<u8>> {
        let args = [handle.to_le_bytes(), (max as u64).to_le_bytes()].concat();
        match self.request(AfcOpcode::Read, args, max, deadline).await? {
            Reply::Data(bytes) => Ok(bytes),
            Reply::Status(14) => Ok(vec![]), // AFC EndOfData
            Reply::Status(_) => Err(AcquisitionError::Unavailable),
            _ => Err(AcquisitionError::InvalidRemoteFile),
        }
    }
    async fn close(&mut self, handle: u64, deadline: Instant) -> Result<()> {
        match self
            .request(
                AfcOpcode::FileClose,
                handle.to_le_bytes().to_vec(),
                0,
                deadline,
            )
            .await?
        {
            Reply::Status(0) => Ok(()),
            Reply::Status(_) => Err(AcquisitionError::Unavailable),
            _ => Err(AcquisitionError::InvalidRemoteFile),
        }
    }
}
async fn exact_copy(
    source: &mut impl SnapshotSource,
    remote: &'static str,
    path: &Path,
    moment: Moment,
    deadline: Instant,
) -> Result<()> {
    let sink = bounded(
        deadline,
        tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path),
    )
    .await?
    .map_err(|_| AcquisitionError::LocalIo)?;
    let handle = source.open(remote, deadline).await?;
    let mut sink = sink;
    let result = async {
        let mut left = moment.size;
        while left != 0 {
            let max = left.min(CHUNK as u64) as usize;
            let bytes = source.read(handle, max, deadline).await?;
            if bytes.is_empty() || bytes.len() > max {
                return Err(AcquisitionError::Partial);
            }
            bounded(deadline, sink.write_all(&bytes))
                .await?
                .map_err(|_| AcquisitionError::LocalIo)?;
            left -= bytes.len() as u64;
        }
        // Detect growth even if remote mtime has coarse granularity.
        if !source.read(handle, 1, deadline).await?.is_empty() {
            return Err(AcquisitionError::Partial);
        }
        bounded(deadline, sink.flush())
            .await?
            .map_err(|_| AcquisitionError::LocalIo)
    }
    .await;
    // A timeout/transport error can leave request framing uncertain. Do not
    // send another op in that case; caller drops the dedicated session.
    if matches!(
        result,
        Err(AcquisitionError::Timeout
            | AcquisitionError::Unavailable
            | AcquisitionError::InvalidRemoteFile)
    ) {
        return result;
    }
    let closed = source.close(handle, deadline).await;
    result.and(closed)
}

async fn snapshot(
    source: &mut impl SnapshotSource,
    deadline: Instant,
) -> Result<tempfile::TempDir> {
    for attempt in 0..ATTEMPTS {
        let db = source
            .stat(DB, deadline)
            .await?
            .ok_or(AcquisitionError::Unavailable)?;
        let wal = source.stat(WAL, deadline).await?;
        if db.size < 100 {
            return Err(AcquisitionError::InvalidRemoteFile);
        }
        if db.size > MAX_DB || wal.is_some_and(|m| m.size > MAX_WAL) {
            return Err(AcquisitionError::TooLarge);
        }
        // Tempfile uses an unguessable per-process directory under OS temp.
        // No archive path, no device ID, no logs. Drop cleans every failed try.
        let scratch = tempfile::Builder::new()
            .prefix("ifoto-photos-")
            .tempdir()
            .map_err(|_| AcquisitionError::LocalIo)?;
        let local_db = scratch.path().join("Photos.sqlite");
        exact_copy(source, DB, &local_db, db, deadline).await?;
        if let Some(wal) = wal {
            exact_copy(
                source,
                WAL,
                &scratch.path().join("Photos.sqlite-wal"),
                wal,
                deadline,
            )
            .await?;
        }
        // Check in reverse order: bracket both reads with stat observations.
        let final_wal = source.stat(WAL, deadline).await?;
        let final_db = source.stat(DB, deadline).await?;
        if final_db == Some(db) && final_wal == wal {
            return Ok(scratch);
        }
        drop(scratch);
        if attempt + 1 != ATTEMPTS {
            bounded(deadline, tokio::time::sleep(Duration::from_millis(500))).await?;
        }
    }
    Err(AcquisitionError::Busy)
}

fn check_wal(db: &Path, wal: &Path) -> Result<()> {
    use std::io::Read;
    if !wal.exists() {
        return Ok(());
    }
    let mut f = std::fs::File::open(wal).map_err(|_| AcquisitionError::LocalIo)?;
    let len = f.metadata().map_err(|_| AcquisitionError::LocalIo)?.len();
    if len == 0 {
        return Ok(());
    }
    let bad = AcquisitionError::UnsupportedMetadata;
    let mut h = [0u8; 32];
    f.read_exact(&mut h).map_err(|_| bad)?;
    let word = |b: &[u8]| u32::from_be_bytes(b.try_into().unwrap());
    let magic = word(&h[..4]);
    let page = word(&h[8..12]) as u64;
    if !matches!(magic, 0x377f0682 | 0x377f0683)
        || word(&h[4..8]) != 3_007_000
        || !(512..=65536).contains(&page)
        || !page.is_power_of_two()
        || (len - 32) % (24 + page) != 0
    {
        return Err(bad);
    }
    let mut db_header = [0u8; 100];
    std::fs::File::open(db)
        .map_err(|_| AcquisitionError::LocalIo)?
        .read_exact(&mut db_header)
        .map_err(|_| bad)?;
    let db_page = u16::from_be_bytes(db_header[16..18].try_into().unwrap());
    if &db_header[..16] != b"SQLite format 3\0"
        || (if db_page == 1 { 65536 } else { db_page as u64 }) != page
    {
        return Err(bad);
    }
    // SQLite WAL format: magic low bit selects endianness of input words;
    // checksum values stored in WAL headers are always big endian. Refuse
    // any corrupted/reused trailing frame instead of letting SQLite ignore
    // it. A false-negative metadata warning is safer than exposing hidden.
    let checksum = |data: &[u8], mut sum: [u32; 2]| {
        for pair in data.chunks_exact(8) {
            let decode = |b: &[u8]| {
                if magic == 0x377f0682 {
                    u32::from_le_bytes(b.try_into().unwrap())
                } else {
                    word(b)
                }
            };
            sum[0] = sum[0].wrapping_add(decode(&pair[..4])).wrapping_add(sum[1]);
            sum[1] = sum[1].wrapping_add(decode(&pair[4..])).wrapping_add(sum[0]);
        }
        sum
    };
    let mut sum = checksum(&h[..24], [0, 0]);
    if sum != [word(&h[24..28]), word(&h[28..])] {
        return Err(bad);
    }
    let mut frame = [0u8; 24];
    let mut data = vec![0u8; page as usize];
    for _ in 0..(len - 32) / (24 + page) {
        f.read_exact(&mut frame).map_err(|_| bad)?;
        f.read_exact(&mut data).map_err(|_| bad)?;
        if word(&frame[..4]) == 0 || frame[8..16] != h[16..24] {
            return Err(bad);
        }
        sum = checksum(&frame[..8], sum);
        sum = checksum(&data, sum);
        if sum != [word(&frame[16..20]), word(&frame[20..24])] {
            return Err(bad);
        }
    }
    Ok(())
}

fn parse(scratch: tempfile::TempDir) -> Result<PhotoIndex> {
    let db = scratch.path().join("Photos.sqlite");
    let wal = scratch.path().join("Photos.sqlite-wal");
    let result = check_wal(&db, &wal)
        .and_then(|_| read_photo_db(&db).map_err(|_| AcquisitionError::UnsupportedMetadata));
    // Close removes DB/WAL and the SQLite-generated local -shm, if any.
    scratch.close().map_err(|_| AcquisitionError::LocalIo)?;
    result
}
/// A dedicated read-only AFC connection is consumed, never returned.
/// On timeout/cancellation it drops and device reclaims its read-only handles.
/// Snapshot stat equality is not proof of atomicity; do not reuse metadata
/// indefinitely or claim hidden/trash filtering after an error.
pub async fn read_apple_photo_index(afc: AfcClient) -> Result<PhotoIndex> {
    // Must be a fresh dedicated connection from connect(udid), no prior AFC ops.
    let afc = ReadOnlyAfc {
        client: afc,
        sequence: 0,
    };
    read_index_from_source(afc).await
}
pub(crate) async fn read_index_from_source(mut afc:impl SnapshotSource)->Result<PhotoIndex>{
    let scratch = snapshot(&mut afc, Instant::now() + BUDGET).await?;
    drop(afc);
    tokio::task::spawn_blocking(move || parse(scratch))
        .await
        .map_err(|_| AcquisitionError::UnsupportedMetadata)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    struct Fixture {
        moments: VecDeque<(&'static str, Result<Option<Moment>>)>,
        db: Vec<u8>,
        wal: Vec<u8>,
        pos: usize,
        active: Option<&'static str>,
        closes: usize,
    }
    impl SnapshotSource for Fixture {
        async fn stat(&mut self, path: &'static str, _: Instant) -> Result<Option<Moment>> {
            let (expected, value) = self.moments.pop_front().unwrap();
            assert_eq!(expected, path);
            value
        }
        async fn open(&mut self, path: &'static str, _: Instant) -> Result<u64> {
            assert!(self.active.is_none());
            self.active = Some(path);
            self.pos = 0;
            Ok(1)
        }
        async fn read(&mut self, _: u64, max: usize, _: Instant) -> Result<Vec<u8>> {
            let bytes = if self.active == Some(DB) {
                &self.db
            } else {
                &self.wal
            };
            let end = (self.pos + max.min(17)).min(bytes.len());
            let chunk = bytes[self.pos..end].to_vec();
            self.pos = end;
            Ok(chunk)
        }
        async fn close(&mut self, _: u64, _: Instant) -> Result<()> {
            self.active = None;
            self.closes += 1;
            Ok(())
        }
    }
    fn moment(size: u64, modified: i64) -> Option<Moment> {
        Some(Moment { size, modified })
    }
    fn fixture(
        db: Vec<u8>,
        wal: Vec<u8>,
        stats: Vec<(&'static str, Result<Option<Moment>>)>,
    ) -> Fixture {
        Fixture {
            moments: stats.into(),
            db,
            wal,
            pos: 0,
            active: None,
            closes: 0,
        }
    }
    fn deadline() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }
    #[tokio::test]
    async fn fake_afc_wire_only_fixed_read_operations_and_bounded_reply() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (host, mut phone) = tokio::io::duplex(4096);
        let afc = AfcClient::new(idevice::Idevice::new(Box::new(host), "synthetic"));
        let server = tokio::spawn(async move {
            let db = include_bytes!("test_fixtures/apple_metadata_db.bin");
            let wal = include_bytes!("test_fixtures/apple_metadata_wal.bin");
            let mut pos = 0usize;
            let mut active: Option<&[u8]> = None;
            loop {
                let mut h = [0u8; 40];
                if phone.read_exact(&mut h).await.is_err() {
                    break;
                }
                let w = |i: usize| u64::from_le_bytes(h[i..i + 8].try_into().unwrap());
                assert_eq!(w(0), MAGIC);
                assert_eq!(w(8), w(16));
                let mut args = vec![0; (w(8) - 40) as usize];
                phone.read_exact(&mut args).await.unwrap();
                let (op, extra, bytes) = match AfcOpcode::try_from(w(32)).unwrap() {
                    AfcOpcode::GetFileInfo => {
                        let size = match args.as_slice() {
                            p if p == DB.as_bytes() => db.len(),
                            p if p == WAL.as_bytes() => wal.len(),
                            _ => panic!("unexpected path"),
                        };
                        let fields = format!("st_ifmt\0S_IFREG\0st_size\0{size}\0st_mtime\01\0")
                            .into_bytes();
                        (AfcOpcode::Data, vec![], fields)
                    }
                    AfcOpcode::FileOpen => {
                        assert_eq!(
                            u64::from_le_bytes(args[..8].try_into().unwrap()),
                            AfcFopenMode::RdOnly as u64
                        );
                        active = Some(match &args[8..] {
                            p if p == DB.as_bytes() => db.as_slice(),
                            p if p == WAL.as_bytes() => wal.as_slice(),
                            _ => panic!("unexpected path"),
                        });
                        pos = 0;
                        (AfcOpcode::FileOpenRes, 1u64.to_le_bytes().to_vec(), vec![])
                    }
                    AfcOpcode::Read => {
                        assert_eq!(u64::from_le_bytes(args[..8].try_into().unwrap()), 1);
                        let count = u64::from_le_bytes(args[8..16].try_into().unwrap()) as usize;
                        assert!(count <= CHUNK);
                        let file = active.unwrap();
                        let end = (pos + count).min(file.len());
                        let bytes = file[pos..end].to_vec();
                        pos = end;
                        (AfcOpcode::Data, vec![], bytes)
                    }
                    AfcOpcode::FileClose => {
                        assert_eq!(args, 1u64.to_le_bytes());
                        assert!(active.take().is_some());
                        (AfcOpcode::Status, 0u64.to_le_bytes().to_vec(), vec![])
                    }
                    _ => panic!("non-read operation"),
                };
                let hlen = 40 + extra.len() as u64;
                let h = AfcPacketHeader {
                    magic: MAGIC,
                    entire_len: hlen + bytes.len() as u64,
                    header_payload_len: hlen,
                    packet_num: w(24),
                    operation: op,
                };
                phone.write_all(&h.serialize()).await.unwrap();
                phone.write_all(&extra).await.unwrap();
                phone.write_all(&bytes).await.unwrap();
            }
        });
        assert!(
            read_apple_photo_index(afc)
                .await
                .unwrap()
                .excluded("/DCIM/100APPLE/SYNTHETIC.HEIC")
        );
        server.await.unwrap();
        // Malicious/invalid length rejected before any body read or allocation.
        let (host, mut phone) = tokio::io::duplex(4096);
        let mut afc = ReadOnlyAfc {
            client: AfcClient::new(idevice::Idevice::new(Box::new(host), "synthetic")),
            sequence: 0,
        };
        let server = tokio::spawn(async move {
            let h = AfcPacketHeader {
                magic: MAGIC,
                entire_len: u64::MAX,
                header_payload_len: 40,
                packet_num: 0,
                operation: AfcOpcode::Data,
            };
            phone.write_all(&h.serialize()).await.unwrap();
        });
        assert!(matches!(
            afc.stat(DB, deadline()).await,
            Err(AcquisitionError::InvalidRemoteFile)
        ));
        server.await.unwrap();
    }
    #[tokio::test]
    async fn missing_wal_snapshot_and_cleanup() {
        let d = moment(100, 1);
        let mut f = fixture(
            vec![42; 100],
            vec![],
            vec![(DB, Ok(d)), (WAL, Ok(None)), (WAL, Ok(None)), (DB, Ok(d))],
        );
        let scratch = snapshot(&mut f, deadline()).await.unwrap();
        let dir = scratch.path().to_owned();
        assert_eq!(std::fs::read(dir.join("Photos.sqlite")).unwrap(), f.db);
        assert!(!dir.join("Photos.sqlite-wal").exists());
        assert_eq!(f.closes, 1);
        drop(scratch);
        assert!(!dir.exists());
    }
    #[tokio::test]
    async fn changing_wal_retries_and_never_accepts_unstable_snapshot() {
        let d = moment(100, 1);
        let w1 = moment(32, 1);
        let w2 = moment(32, 2);
        let mut stats = vec![];
        for _ in 0..ATTEMPTS {
            stats.extend([(DB, Ok(d)), (WAL, Ok(w1)), (WAL, Ok(w2)), (DB, Ok(d))]);
        }
        let mut f = fixture(vec![0; 100], vec![0; 32], stats);
        assert!(matches!(
            snapshot(&mut f, deadline()).await,
            Err(AcquisitionError::Busy)
        ));
        assert_eq!(f.closes, ATTEMPTS * 2);
    }
    #[tokio::test]
    async fn one_wal_change_then_stable_snapshot() {
        let d = moment(100, 1);
        let w1 = moment(32, 1);
        let w2 = moment(32, 2);
        let mut f = fixture(
            vec![0; 100],
            vec![1; 32],
            vec![
                (DB, Ok(d)),
                (WAL, Ok(w1)),
                (WAL, Ok(w2)),
                (DB, Ok(d)),
                (DB, Ok(d)),
                (WAL, Ok(w2)),
                (WAL, Ok(w2)),
                (DB, Ok(d)),
            ],
        );
        let sc = snapshot(&mut f, deadline()).await.unwrap();
        assert_eq!(
            std::fs::read(sc.path().join("Photos.sqlite-wal")).unwrap(),
            f.wal
        );
        assert_eq!(f.closes, 4);
    }
    #[tokio::test]
    async fn rejects_short_and_grown_copy() {
        for size in [99, 101] {
            let mut f = fixture(
                vec![0; size],
                vec![],
                vec![(DB, Ok(moment(100, 1))), (WAL, Ok(None))],
            );
            assert!(matches!(
                snapshot(&mut f, deadline()).await,
                Err(AcquisitionError::Partial)
            ));
            assert_eq!(f.closes, 1);
        }
    }
    #[tokio::test]
    async fn rejects_oversize_and_unreadable_wal() {
        for (stats, error) in [
            (
                vec![(DB, Ok(moment(MAX_DB + 1, 1))), (WAL, Ok(None))],
                AcquisitionError::TooLarge,
            ),
            (
                vec![(DB, Ok(moment(100, 1))), (WAL, Ok(moment(MAX_WAL + 1, 1)))],
                AcquisitionError::TooLarge,
            ),
            (
                vec![
                    (DB, Ok(moment(100, 1))),
                    (WAL, Err(AcquisitionError::Unavailable)),
                ],
                AcquisitionError::Unavailable,
            ),
        ] {
            let mut f = fixture(vec![], vec![], stats);
            assert!(matches!(snapshot(&mut f,deadline()).await,Err(e) if e==error));
            assert_eq!(f.closes, 0);
        }
    }
    #[tokio::test]
    async fn coherent_valid_wal_hides_asset_and_corrupt_frame_fails() {
        // Generated from synthetic ZASSET by rusqlite, no personal DB.
        let db = include_bytes!("test_fixtures/apple_metadata_db.bin").to_vec();
        let original_wal = include_bytes!("test_fixtures/apple_metadata_wal.bin").to_vec();
        for corrupt in [false, true] {
            let mut wal = original_wal.clone();
            if corrupt {
                let i = wal.len() - 1;
                wal[i] ^= 1;
            }
            let d = moment(db.len() as u64, 1);
            let w = moment(wal.len() as u64, 1);
            let mut f = fixture(
                db.clone(),
                wal,
                vec![(DB, Ok(d)), (WAL, Ok(w)), (WAL, Ok(w)), (DB, Ok(d))],
            );
            let sc = snapshot(&mut f, deadline()).await.unwrap();
            let dir = sc.path().to_owned();
            let result = parse(sc);
            if corrupt {
                assert!(matches!(result, Err(AcquisitionError::UnsupportedMetadata)));
            } else {
                assert!(result.unwrap().excluded("/DCIM/100APPLE/SYNTHETIC.HEIC"));
            }
            assert!(!dir.exists());
        }
    }
    #[tokio::test]
    async fn invalid_local_snapshot_reports_error_and_removes_scratch() {
        let d = moment(100, 1);
        let mut f = fixture(
            vec![0; 100],
            vec![],
            vec![(DB, Ok(d)), (WAL, Ok(None)), (WAL, Ok(None)), (DB, Ok(d))],
        );
        let sc = snapshot(&mut f, deadline()).await.unwrap();
        let dir = sc.path().to_owned();
        assert!(matches!(
            parse(sc),
            Err(AcquisitionError::UnsupportedMetadata)
        ));
        assert!(!dir.exists());
    }
}
