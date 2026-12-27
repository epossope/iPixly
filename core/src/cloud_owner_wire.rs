//! Disabled native parent-side authentication wire for private worker IPC V1.
//! No worker factory, process launch, network, credential persistence or UI.
//! The verified native launcher must supply a private bounded transport and
//! known child PID; the Python synthetic launcher must never be used as real.
use crate::cloud_owner_dialog::{Mode, OperationScope, OwnerInput};
use std::{
    ptr,
    sync::atomic::{Ordering, compiler_fence},
};
const MAX_FRAME: usize = 4096;
const MAX_TOTAL: usize = 65536;
const MAX_FRAMES: u32 = 64;
const MAX_BYTES: u32 = 16 * 1024 * 1024;
const HEADER: usize = 16;
#[cfg(feature="experimental-cloud-v4-wire")]
#[path="cloud_v4_wire.rs"]
pub mod v4;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Grant,
    Protocol,
    Transport,
    Stale,
    Cancelled,
    Refused,
    AuthenticationPhase(u8),
}

/// Native-owned, verified reference only. Do not construct this from a renderer
/// path, guessed filename or unverified catalog row. Caller proves real held
/// local original scope/SHA and explicit owner reference authorization first.
pub struct Grant {
    operation: [u8; 32],
    epoch: u64,
    size: u32,
    minute: u64,
    sha: [u8; 32],
    name: String,
}
impl Grant {
    pub fn from_reviewed_reference(
        operation: [u8; 32],
        epoch: u64,
        size: u32,
        minute: u64,
        sha: [u8; 32],
        name: &str,
    ) -> Result<Self, Error> {
        let (stem, ext) = name.rsplit_once('.').ok_or(Error::Grant)?;
        if operation == [0; 32]
            || epoch == 0
            || size == 0
            || size > MAX_BYTES
            || minute % 60000 != 0
            || !(946684800000..=4102444740000).contains(&minute)
            || sha == [0; 32]
            || stem.is_empty()
            || stem.len() > 120
            || !stem
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
            || name.contains("..")
            || !matches!(
                ext.to_ascii_lowercase().as_str(),
                "jpg" | "jpeg" | "heic" | "heif" | "png"
            )
        {
            return Err(Error::Grant);
        }
        Ok(Self {
            operation,
            epoch,
            size,
            minute,
            sha,
            name: name.into(),
        })
    }
    #[cfg(feature = "experimental-cloud-worker-factory")]
    pub(crate) fn expected_original(&self) -> (u32, [u8; 32]) {
        (self.size, self.sha)
    }
    pub fn operation_scope(&self) -> OperationScope {
        OperationScope::new(self.operation, self.epoch).expect("validated native scope")
    }
    fn hello(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(86 + self.name.len());
        out.extend(self.operation);
        out.extend(self.epoch.to_le_bytes());
        out.extend(self.size.to_le_bytes());
        out.extend(self.minute.to_le_bytes());
        out.extend(self.sha);
        out.extend((self.name.len() as u16).to_le_bytes());
        out.extend(self.name.as_bytes());
        out
    }
}

/// Connect-only owner scope, without file identity or media permission.
pub struct ConnectGrant {
    operation: [u8; 32],
    epoch: u64,
    version: u8,
}
impl ConnectGrant {
    pub fn new(operation: [u8; 32], epoch: u64) -> Result<Self, Error> {
        OperationScope::new(operation, epoch).map_err(|_| Error::Grant)?;
        Ok(Self {
            operation,
            epoch,
            version: 3,
        })
    }
}
enum SessionGrant {
    Original(Grant),
    Connect(ConnectGrant),
    #[cfg(feature="experimental-cloud-v4-wire")]
    V4(v4::Grant),
}
impl SessionGrant {
    fn version(&self) -> u8 {
        match self {
            Self::Original(_) => 1,
            Self::Connect(g) => g.version,
            #[cfg(feature="experimental-cloud-v4-wire")]
            Self::V4(_) => 4,
        }
    }
    fn operation(&self) -> [u8; 32] {
        match self {
            Self::Original(g) => g.operation,
            Self::Connect(g) => g.operation,
            #[cfg(feature="experimental-cloud-v4-wire")]
            Self::V4(g) => g.operation(),
        }
    }
    fn operation_scope(&self) -> OperationScope {
        match self {
            Self::Original(g) => g.operation_scope(),
            Self::Connect(g) => OperationScope::new(g.operation, g.epoch).expect("valid scope"),
            #[cfg(feature="experimental-cloud-v4-wire")]
            Self::V4(g) => g.scope(),
        }
    }
    fn hello(&self) -> Vec<u8> {
        match self {
            Self::Original(g) => g.hello(),
            Self::Connect(g) => {
                let mut v = g.operation.to_vec();
                v.extend(g.epoch.to_le_bytes());
                v
            }
            #[cfg(feature="experimental-cloud-v4-wire")]
            Self::V4(g) => g.hello(),
        }
    }
}
/// Transport contract: inherited private handles to exact child PID, each
/// read/write and entire process bounded by verified external hard Job deadline;
/// no network listener, stdout recording, generic command/argv, or fallback.
/// `terminate` must kill/close the exact owned process Job and handles, no other
/// process. No actual implementation is exposed here until factory is proven.
pub trait PrivatePipe {
    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), Error>;
    fn write_all(&mut self, buf: &[u8]) -> Result<(), Error>;
    fn wait_exit(&mut self) -> Result<u32, Error>;
    fn terminate(&mut self);
}

struct SecretPayload {
    mode: Mode,
    bytes: Vec<u8>,
}
impl Drop for SecretPayload {
    fn drop(&mut self) {
        for x in &mut self.bytes {
            unsafe { ptr::write_volatile(x, 0) }
        }
        compiler_fence(Ordering::SeqCst);
    }
}
impl SecretPayload {
    // Provider currently imposes stricter 254/256 bounds than handshake wire.
    // Never truncate. The downstream provider must independently validate all
    // Unicode categories and its own field limits. No generic secret setter.
    fn login(account: &[u16], password: &[u16]) -> Result<Self, Error> {
        if account.is_empty() || account.len() > 254 || password.is_empty() || password.len() > 256
        {
            return Err(Error::Grant);
        }
        let mut bytes = Vec::with_capacity(4 + 2 * (account.len() + password.len()));
        bytes.extend((account.len() as u16).to_le_bytes());
        bytes.extend((password.len() as u16).to_le_bytes());
        for x in account.iter().chain(password) {
            bytes.extend(x.to_le_bytes())
        }
        Ok(Self {
            mode: Mode::AppleAccount,
            bytes,
        })
    }
    fn code(code: &[u16]) -> Result<Self, Error> {
        if code.len() != 6 || !code.iter().all(|x| (48..=57).contains(x)) {
            return Err(Error::Grant);
        }
        let mut bytes = Vec::with_capacity(12);
        for x in code {
            bytes.extend(x.to_le_bytes())
        }
        Ok(Self {
            mode: Mode::VerificationCode,
            bytes,
        })
    }
    fn from_native(input: OwnerInput, scope: OperationScope, mode: Mode) -> Result<Self, Error> {
        match mode {
            Mode::AppleAccount => input.consume_login(scope, false, Self::login),
            Mode::VerificationCode => input.consume_code(scope, false, Self::code),
        }
        .map_err(|_| Error::Stale)?
    }
}

/// Worker-reported bounded proof schedule receipt, NOT verified file bytes or
/// media authorization. Parent must independently hold/check exact stage SHA,
/// size, expected single output, and archive/lease before any publication.
pub struct WorkerReportedProof {
    pub count: u64,
    pub reported_bytes: u64,
}
pub struct Session<P: PrivatePipe> {
    pipe: P,
    grant: SessionGrant,
    pid: u32,
    sent: u32,
    received: u32,
    send_bytes: usize,
    receive_bytes: usize,
    failed: bool,
    authenticated: bool,
    proof_done: bool,
    #[cfg(feature="experimental-cloud-v4-wire")]
    v4:Option<v4::State>,
}
impl<P: PrivatePipe> Drop for Session<P> {
    fn drop(&mut self) {
        self.pipe.terminate();
    }
}
impl<P: PrivatePipe> Session<P> {
    /// PID must come from exact held native worker process, not child payload.
    pub fn new(pipe: P, grant: Grant, pid: u32) -> Result<Self, Error> {
        Self::new_grant(pipe, SessionGrant::Original(grant), pid)
    }
    pub fn connect(pipe: P, grant: ConnectGrant, pid: u32) -> Result<Self, Error> {
        Self::new_grant(pipe, SessionGrant::Connect(grant), pid)
    }
    fn new_grant(mut pipe: P, grant: SessionGrant, pid: u32) -> Result<Self, Error> {
        if pid == 0 {
            pipe.terminate();
            return Err(Error::Grant);
        }
        #[cfg(feature="experimental-cloud-v4-wire")]
        let v4=(grant.version()==4).then(v4::State::default);
        Ok(Self {
            pipe,
            grant,
            pid,
            sent: 0,
            received: 0,
            send_bytes: 0,
            receive_bytes: 0,
            failed: false,
            authenticated: false,
            proof_done: false,
            #[cfg(feature="experimental-cloud-v4-wire")]
            v4,
        })
    }
    #[cfg(feature = "experimental-cloud-worker-factory")]
    pub(crate) fn pipe_mut(&mut self) -> &mut P {
        &mut self.pipe
    }
    fn send(&mut self, kind: u8, payload: &[u8]) -> Result<(), Error> {
        let mut allowed=matches!(kind, 1 | 3 | 5 | 6 | 10 | 11 | 12 | 13 | 14);
        let (mut max_frames,mut max_total)=(MAX_FRAMES,MAX_TOTAL);
        #[cfg(feature="experimental-cloud-v4-wire")]
        if self.grant.version()==4{
            allowed=matches!(kind,1|3|5|6|13|14|20|22|25|27|29|30|31);
            #[cfg(feature="experimental-cloud-v4-session-wire")]
            {allowed|=matches!((kind,payload.len()),(34,32)|(37,172))||(kind==38&&(5..=MAX_FRAME).contains(&payload.len()));}
            max_frames=v4::MAX_FRAMES;max_total=v4::MAX_TOTAL;
        }
        if self.failed || payload.len()>MAX_FRAME || !allowed {
            return Err(Error::Protocol);
        }
        self.sent += 1;
        self.send_bytes += HEADER + payload.len();
        if self.sent > max_frames || self.send_bytes > max_total {
            return Err(Error::Protocol);
        }
        let mut h = [0u8; HEADER];
        h[..4].copy_from_slice(b"IPX1");
        h[4] = self.grant.version();
        h[5] = kind;
        h[8..12].copy_from_slice(&self.sent.to_le_bytes());
        h[12..16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        self.pipe.write_all(&h)?;
        if !payload.is_empty() {
            self.pipe.write_all(payload)?
        }
        Ok(())
    }
    fn receive(&mut self) -> Result<(u8, Vec<u8>), Error> {
        if self.failed {
            return Err(Error::Protocol);
        }
        let mut h = [0u8; HEADER];
        self.pipe.read_exact(&mut h)?;
        let kind = h[5];
        let seq = u32::from_le_bytes(h[8..12].try_into().unwrap());
        let n = u32::from_le_bytes(h[12..16].try_into().unwrap()) as usize;
        let (mut max_frames,mut max_total)=(MAX_FRAMES,MAX_TOTAL);
        let mut allowed=matches!((kind,n),(2,36)|(4,1)|(7,24))||(self.grant.version()==3&&(kind,n)==(8,40));
        #[cfg(feature="experimental-cloud-v4-wire")]
        if self.grant.version()==4{
            max_frames=v4::MAX_FRAMES;max_total=v4::MAX_TOTAL;
            allowed=(kind==23&&(110..=1580).contains(&n)&&(n-12)%98==0)||matches!((kind,n),(2,36)|(4,1)|(7,24)|(21,104)|(23,12)|(40,1)|(41,32)|(24,172)|(24,184)|(26,36)|(28,104)|(32,8)|(33,172));
            #[cfg(feature="experimental-cloud-v4-session-wire")]
            {allowed|=matches!((kind,n),(35,48)|(39,4))||(kind==36&&(5..=MAX_FRAME).contains(&n));}
        }
        if &h[..4] != b"IPX1"
            || h[4] != self.grant.version()
            || h[6] != 0
            || h[7] != 0
            || seq != self.received + 1
            || seq > max_frames
            || n > MAX_FRAME
            || !allowed
        {
            return Err(Error::Protocol);
        }
        self.receive_bytes += HEADER + n;
        if self.receive_bytes > max_total {
            return Err(Error::Protocol);
        }
        let mut p = vec![0; n];
        self.pipe.read_exact(&mut p)?;
        self.received = seq;
        Ok((kind, p))
    }
    /// Authentication only. Owner prompt occurs solely after valid HELLO_ACK
    /// echoes operation and known held child PID; exact expected phases only.
    /// `still_authorized` rechecks cancellation/real archive grant before and
    /// after modal, immediately before sends, and before accepting readiness.
    /// `collect` must invoke trusted current foreground native modal; no input
    /// comes from renderer. Any failure terminates worker, no fallback prompt.
    pub fn authenticate(
        &mut self,
        mut still_authorized: impl FnMut() -> bool,
        mut collect: impl FnMut(Mode, OperationScope) -> Result<OwnerInput, Error>,
    ) -> Result<(), Error> {
        self.run(&mut still_authorized, |mode, scope| {
            SecretPayload::from_native(collect(mode, scope)?, scope, mode)
        })
    }
    /// One owner-approved exact-reference schedule, after authenticated live
    /// session. Return worker's numeric claim only after canonical close and
    /// actual held-child exit zero. Never publish or trust stage from result.
    pub fn prove_once(
        &mut self,
        mut authorized: impl FnMut() -> bool,
    ) -> Result<WorkerReportedProof, Error> {
        let size = match &self.grant {
            SessionGrant::Original(g) => g.size,
            _ => return Err(Error::Protocol),
        };
        if !self.authenticated || self.failed || self.proof_done {
            return Err(Error::Protocol);
        }
        self.proof_done = true;
        let result = (|| {
            if !authorized() {
                return Err(Error::Stale);
            }
            self.send(10, &[])?;
            let count = self.expect_proof_result(2, 2, 1)?;
            if count > 1_000_000 || !authorized() {
                return Err(Error::Refused);
            }
            self.send(11, &[])?;
            self.expect_proof_result(2, 3, 0)?;
            if !authorized() {
                return Err(Error::Stale);
            }
            self.send(12, &[])?;
            let bytes = self.expect_proof_result(2, 4, 2)?;
            if bytes != u64::from(size) || !authorized() {
                return Err(Error::Refused);
            }
            self.send(14, &[])?;
            self.expect_proof_result(6, 7, 0)?;
            if self.pipe.wait_exit()? != 0 || !authorized() {
                return Err(Error::Refused);
            }
            Ok(WorkerReportedProof {
                count,
                reported_bytes: bytes,
            })
        })();
        if result.is_err() {
            self.failed = true;
            self.pipe.terminate()
        }
        result
    }
    /// Count-only receipt, after clean close and actual exit. No sync claim.
    pub fn count_once(&mut self, mut authorized: impl FnMut() -> bool) -> Result<u64, Error> {
        if !matches!(self.grant.version(), 2 | 3)
            || !self.authenticated
            || self.failed
            || self.proof_done
        {
            return Err(Error::Protocol);
        }
        self.proof_done = true;
        let result = (|| {
            if !authorized() {
                return Err(Error::Stale);
            }
            self.send(10, &[])?;
            let count = self.expect_proof_result(2, 2, 1)?;
            if count > 1_000_000 {
                return Err(Error::Refused);
            }
            if !authorized() {
                return Err(Error::Stale);
            }
            self.send(14, &[])?;
            self.expect_proof_result(6, 7, 0)?;
            if self.pipe.wait_exit()? != 0 {
                return Err(Error::Refused);
            }
            if !authorized() {
                return Err(Error::Stale);
            }
            Ok(count)
        })();
        if result.is_err() {
            self.failed = true;
            self.pipe.terminate()
        }
        result
    }
    /// Worker local-stage receipt only; parent must independently rehash held bytes.
    pub fn stage_once(
        &mut self,
        mut authorized: impl FnMut() -> bool,
    ) -> Result<(u64, Option<(u32, [u8; 32])>), Error> {
        if self.grant.version() != 3 || !self.authenticated || self.failed || self.proof_done {
            return Err(Error::Protocol);
        }
        self.proof_done = true;
        let result = (|| {
            if !authorized() {
                return Err(Error::Stale);
            }
            self.send(10, &[])?;
            let count = self.expect_proof_result(2, 2, 1)?;
            if count > 1_000_000 {
                return Err(Error::Refused);
            }
            if !authorized() {
                return Err(Error::Stale);
            }
            let mut stage = None;
            if count > 0 {
                self.send(11, &[])?;
                let selected = self.stage_step(3, 0)?;
                if !authorized() {
                    return Err(Error::Stale);
                }
                if selected.is_some() {
                    self.send(12, &[])?;
                    if let Some(bytes) = self.stage_step(4, 2)? {
                        let (kind, p) = self.receive()?;
                        if kind != 8 {
                            return Err(Error::Protocol);
                        }
                        let size = u64::from_le_bytes(p[..8].try_into().unwrap());
                        let sha: [u8; 32] = p[8..40].try_into().unwrap();
                        if size != bytes
                            || size == 0
                            || size > u64::from(MAX_BYTES)
                            || sha == [0; 32]
                        {
                            return Err(Error::Protocol);
                        }
                        stage = Some((size as u32, sha));
                    }
                }
            }
            if !authorized() {
                return Err(Error::Stale);
            }
            self.send(14, &[])?;
            self.expect_proof_result(6, 7, 0)?;
            if self.pipe.wait_exit()? != 0 {
                return Err(Error::Refused);
            }
            if !authorized() {
                return Err(Error::Stale);
            }
            Ok((count, stage))
        })();
        if result.is_err() {
            self.failed = true;
            self.pipe.terminate()
        }
        result
    }
    fn stage_step(&mut self, phase: u8, flags: u8) -> Result<Option<u64>, Error> {
        let (kind, p) = self.receive()?;
        if kind != 7 || p[4..8].iter().any(|&x| x != 0) {
            return Err(Error::Protocol);
        }
        let count = u64::from_le_bytes(p[8..16].try_into().unwrap());
        let bytes = u64::from_le_bytes(p[16..24].try_into().unwrap());
        if count != 0 {
            return Err(Error::Protocol);
        }
        if p[..4] == [1, 2, phase, flags]
            && ((flags == 0 && bytes == 0)
                || (flags == 2 && bytes > 0 && bytes <= u64::from(MAX_BYTES)))
        {
            return Ok(Some(bytes));
        }
        // Known bounded provider refusal; no raw details or bytes. Wire enum
        // IDs 15..111 documented in fixed provider map; future unknowns fail closed.
        if p[0] == 3 && p[1] == 4 && (15..=111).contains(&p[2]) && p[3] == 0 && bytes == 0 {
            return Ok(None);
        }
        Err(Error::Protocol)
    }
    fn expect_proof_result(&mut self, state: u8, phase: u8, flags: u8) -> Result<u64, Error> {
        let (kind, p) = self.receive()?;
        if kind != 7 || p[..4] != [1, state, phase, flags] || p[4..8].iter().any(|&x| x != 0) {
            return Err(Error::Protocol);
        }
        let count = u64::from_le_bytes(p[8..16].try_into().unwrap());
        let bytes = u64::from_le_bytes(p[16..24].try_into().unwrap());
        match flags {
            0 if count == 0 && bytes == 0 => Ok(0),
            1 if bytes == 0 => Ok(count),
            2 if count == 0 && bytes > 0 => Ok(bytes),
            _ => Err(Error::Protocol),
        }
    }
    #[cfg(all(test, feature = "experimental-cloud-worker-factory"))]
    pub(crate) fn synthetic_authenticate(&mut self) -> Result<(), Error> {
        self.run(&mut || true, |mode, _| match mode {
            Mode::AppleAccount => SecretPayload::login(
                &"fixture@example.invalid".encode_utf16().collect::<Vec<_>>(),
                &"synthetic-only".encode_utf16().collect::<Vec<_>>(),
            ),
            Mode::VerificationCode => SecretPayload::code(&[49, 50, 51, 52, 53, 54]),
        })
    }
    fn run(
        &mut self,
        authorized: &mut impl FnMut() -> bool,
        mut collect: impl FnMut(Mode, OperationScope) -> Result<SecretPayload, Error>,
    ) -> Result<(), Error> {
        if self.sent != 0 || self.failed || self.authenticated {
            return Err(Error::Protocol);
        }
        let result = (|| {
            if !authorized() {
                return Err(Error::Stale);
            }
            let mut hello=self.grant.hello();
            let sent=self.send(1,&hello);
            // V4 HELLO contains a derived binding key. Scrub the transient
            // wire buffer immediately, even on failed private pipe write.
            #[cfg(feature="experimental-cloud-v4-wire")]
            if self.grant.version()==4{
                for x in &mut hello{unsafe{ptr::write_volatile(x,0)}}
                compiler_fence(Ordering::SeqCst);
            }
            sent?;
            let (kind, ack) = self.receive()?;
            if kind != 2
                || ack[..32] != self.grant.operation()
                || ack[32..] != self.pid.to_le_bytes()
            {
                return Err(Error::Protocol);
            }
            if !authorized() {
                return Err(Error::Stale);
            }
            self.send(3, &[])?;
            let mut login = false;
            let mut code = false;
            loop {
                let (kind, p) = self.receive()?;
                if !authorized() {
                    return Err(Error::Stale);
                }
                if kind == 7 {
                    // Authentication only accepts exact canonical successful
                    // authenticated phase; count/verified result not authority.
                    if login
                        && p[0] == 1
                        && p[1] == 2
                        && p[2] == 1
                        && p[3..].iter().all(|&x| x == 0)
                    {
                        self.authenticated = true;
                        return Ok(());
                    }
                    // Fixed enum only. Do not expose provider text, account identity,
                    // request bodies, or exception values. A canonical unavailable
                    // result with no payload values can identify the auth phase.
                    if p[0] == 3
                        && (4..=9).contains(&p[1])
                        && (1..=111).contains(&p[2])
                        && p[3..].iter().all(|&x| x == 0)
                    {
                        return Err(Error::AuthenticationPhase(p[2]));
                    }
                    return Err(Error::Refused);
                }
                let mode = match (kind, p.first().copied(), login, code) {
                    (4, Some(1), false, false) => Mode::AppleAccount,
                    (4, Some(2), true, false) => Mode::VerificationCode,
                    _ => return Err(Error::Protocol),
                };
                let input = collect(mode, self.grant.operation_scope())?;
                if input.mode != mode || !authorized() {
                    return Err(Error::Stale);
                }
                self.send(if mode == Mode::AppleAccount { 5 } else { 6 }, &input.bytes)?;
                if mode == Mode::AppleAccount {
                    login = true
                } else {
                    code = true
                }
            }
        })();
        if result.is_err() {
            self.failed = true;
            self.pipe.terminate()
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Pipe {
        in_bytes: std::io::Cursor<Vec<u8>>,
        out: Vec<u8>,
        killed: bool,
        exit: u32,
    }
    impl PrivatePipe for Pipe {
        fn read_exact(&mut self, b: &mut [u8]) -> Result<(), Error> {
            std::io::Read::read_exact(&mut self.in_bytes, b).map_err(|_| Error::Transport)
        }
        fn write_all(&mut self, b: &[u8]) -> Result<(), Error> {
            self.out.extend(b);
            Ok(())
        }
        fn wait_exit(&mut self) -> Result<u32, Error> {
            Ok(self.exit)
        }
        fn terminate(&mut self) {
            self.killed = true
        }
    }
    fn child(seq: u32, kind: u8, p: &[u8]) -> Vec<u8> {
        let mut h = vec![b'I', b'P', b'X', b'1', 1, kind, 0, 0];
        h.extend(seq.to_le_bytes());
        h.extend((p.len() as u32).to_le_bytes());
        h.extend(p);
        h
    }
    fn grant() -> Grant {
        Grant::from_reviewed_reference([1; 32], 1, 123, 1798329600000, [2; 32], "IMG_FIXTURE.HEIC")
            .unwrap()
    }
    fn pipe(inputs: Vec<u8>) -> Pipe {
        Pipe {
            in_bytes: std::io::Cursor::new(inputs),
            out: Vec::new(),
            killed: false,
            exit: 0,
        }
    }
    fn ack(pid: u32) -> Vec<u8> {
        let mut p = vec![1; 32];
        p.extend(pid.to_le_bytes());
        p
    }
    fn success() -> Vec<u8> {
        let mut p = vec![0; 24];
        p[..3].copy_from_slice(&[1, 2, 1]);
        p
    }
    fn demo(mode: Mode) -> Result<SecretPayload, Error> {
        match mode {
            Mode::AppleAccount => SecretPayload::login(&[65], &[66]),
            Mode::VerificationCode => SecretPayload::code(&[49, 50, 51, 52, 53, 54]),
        }
    }
    #[test]
    fn v2_connect_zero_count_closes_without_media_frames() {
        fn v2(seq: u32, kind: u8, p: &[u8]) -> Vec<u8> {
            let mut b = child(seq, kind, p);
            b[4] = 2;
            b
        }
        let mut input = v2(1, 2, &ack(42));
        input.extend(v2(2, 4, &[1]));
        input.extend(v2(3, 7, &success()));
        let mut zero = vec![0; 24];
        zero[..4].copy_from_slice(&[1, 2, 2, 1]);
        input.extend(v2(4, 7, &zero));
        let mut closed = vec![0; 24];
        closed[..3].copy_from_slice(&[1, 6, 7]);
        input.extend(v2(5, 7, &closed));
        let mut session = Session::connect(
            pipe(input),
            ConnectGrant {
                operation: [1; 32],
                epoch: 1,
                version: 2,
            },
            42,
        )
        .unwrap();
        session.run(&mut || true, |mode, _| demo(mode)).unwrap();
        assert!(matches!(session.prove_once(|| true), Err(Error::Protocol)));
        assert_eq!(session.count_once(|| true).unwrap(), 0);
        assert!(session.count_once(|| true).is_err());
        let mut cursor = 0;
        let mut frames = Vec::new();
        while cursor < session.pipe.out.len() {
            let bytes = &session.pipe.out[cursor..];
            assert_eq!(bytes[4], 2);
            let n = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
            frames.push((bytes[5], n));
            cursor += 16 + n;
        }
        assert_eq!(frames[0], (1, 40));
        assert_eq!(
            frames.iter().map(|x| x.0).collect::<Vec<_>>(),
            vec![1, 3, 5, 10, 14]
        );
    }
    #[test]
    fn v3_stage_schedule_requires_exact_receipt_and_closes_on_known_refusal() {
        fn v3(seq: u32, kind: u8, p: &[u8]) -> Vec<u8> {
            let mut b = child(seq, kind, p);
            b[4] = 3;
            b
        }
        fn result(state: u8, phase: u8, flags: u8, count: u64, bytes: u64) -> Vec<u8> {
            let mut p = vec![0; 24];
            p[..4].copy_from_slice(&[1, state, phase, flags]);
            p[8..16].copy_from_slice(&count.to_le_bytes());
            p[16..24].copy_from_slice(&bytes.to_le_bytes());
            p
        }
        for case in 0..4 {
            let mut input = v3(1, 2, &ack(42));
            input.extend(v3(2, 4, &[1]));
            input.extend(v3(3, 7, &success()));
            input.extend(v3(4, 7, &result(2, 2, 1, 1, 0)));
            if case == 1 {
                let mut r = result(4, 20, 0, 0, 0);
                r[0] = 3;
                input.extend(v3(5, 7, &r));
                input.extend(v3(6, 7, &result(6, 7, 0, 0, 0)));
            } else {
                input.extend(v3(5, 7, &result(2, 3, 0, 0, 0)));
                input.extend(v3(6, 7, &result(2, 4, 2, 0, 123)));
                let mut p = (if case == 2 { 124u64 } else { 123u64 })
                    .to_le_bytes()
                    .to_vec();
                p.extend([2; 32]);
                if case != 3 {
                    input.extend(v3(7, 8, &p))
                }
                input.extend(v3(if case == 3 { 7 } else { 8 }, 7, &result(6, 7, 0, 0, 0)));
            }
            let mut session =
                Session::connect(pipe(input), ConnectGrant::new([1; 32], 1).unwrap(), 42).unwrap();
            session.run(&mut || true, |mode, _| demo(mode)).unwrap();
            let out = session.stage_once(|| true);
            match case {
                0 => assert_eq!(out.unwrap(), (1, Some((123, [2; 32])))),
                1 => assert_eq!(out.unwrap(), (1, None)),
                _ => assert!(out.is_err()),
            }
        }
    }
    #[test]
    fn exact_handshake_and_expected_phases() {
        let g = grant();
        assert_eq!(g.hello().len(), 86 + "IMG_FIXTURE.HEIC".len());
        let mut input = child(1, 2, &ack(42));
        input.extend(child(2, 4, &[1]));
        input.extend(child(3, 4, &[2]));
        input.extend(child(4, 7, &success()));
        let mut s = Session::new(pipe(input), g, 42).unwrap();
        let mut prompts = 0;
        assert!(
            s.run(&mut || true, |m, _| {
                prompts += 1;
                demo(m)
            })
            .is_ok()
        );
        assert_eq!(prompts, 2);
        assert!(!s.pipe.killed);
    }
    #[test]
    fn bad_ack_or_unexpected_prompt_never_collects() {
        for input in [child(1, 2, &ack(43)), {
            let mut b = child(1, 2, &ack(42));
            b.extend(child(2, 4, &[2]));
            b
        }] {
            let mut s = Session::new(pipe(input), grant(), 42).unwrap();
            assert!(
                s.run(&mut || true, |_, _| panic!("unexpected secret request"))
                    .is_err()
            );
            assert!(s.pipe.killed);
        }
    }
    #[test]
    fn revoke_after_prompt_prevents_secret_write() {
        let mut input = child(1, 2, &ack(42));
        input.extend(child(2, 4, &[1]));
        let mut s = Session::new(pipe(input), grant(), 42).unwrap();
        let active = std::cell::Cell::new(true);
        assert_eq!(
            s.run(&mut || active.get(), |m, _| {
                active.set(false);
                demo(m)
            }),
            Err(Error::Stale)
        );
        assert!(s.pipe.killed);
        assert_eq!(s.sent, 2);
    }
    #[test]
    fn malformed_frame_and_provider_limit_fail_closed() {
        let mut input = child(1, 2, &ack(42));
        input.extend(child(9, 4, &[1]));
        let mut s = Session::new(pipe(input), grant(), 42).unwrap();
        assert!(s.run(&mut || true, |_, _| panic!("unexpected")).is_err());
        assert!(SecretPayload::login(&[65; 255], &[66]).is_err());
        assert!(SecretPayload::login(&[65], &[66; 257]).is_err());
        assert!(SecretPayload::code(&[49; 5]).is_err());
        assert!(
            Grant::from_reviewed_reference([1; 32], 1, 123, 1798329600000, [2; 32], "../bad.jpg")
                .is_err()
        );
    }
    fn result(state: u8, phase: u8, flags: u8, count: u64, bytes: u64) -> Vec<u8> {
        let mut v = vec![1, state, phase, flags, 0, 0, 0, 0];
        v.extend(count.to_le_bytes());
        v.extend(bytes.to_le_bytes());
        v
    }
    fn proof_fixture(bytes: u64) -> Session<Pipe> {
        let mut input = child(1, 2, &ack(42));
        input.extend(child(2, 4, &[1]));
        input.extend(child(3, 7, &success()));
        input.extend(child(4, 7, &result(2, 2, 1, 42, 0)));
        input.extend(child(5, 7, &result(2, 3, 0, 0, 0)));
        input.extend(child(6, 7, &result(2, 4, 2, 0, bytes)));
        input.extend(child(7, 7, &result(6, 7, 0, 0, 0)));
        let mut s = Session::new(pipe(input), grant(), 42).unwrap();
        s.run(&mut || true, |m, _| demo(m)).unwrap();
        s
    }
    #[test]
    fn exact_single_proof_schedule_requires_close_and_exit_zero() {
        let mut s = proof_fixture(123);
        let report = s.prove_once(|| true).unwrap();
        assert_eq!(report.count, 42);
        assert_eq!(report.reported_bytes, 123);
        assert!(s.prove_once(|| true).is_err());
        let mut wrong = proof_fixture(122);
        assert!(wrong.prove_once(|| true).is_err());
        assert!(wrong.pipe.killed);
        let mut exit = proof_fixture(123);
        exit.pipe.exit = 1;
        assert!(exit.prove_once(|| true).is_err());
        assert!(exit.pipe.killed);
        let mut stale = proof_fixture(123);
        assert!(stale.prove_once(|| false).is_err());
        assert!(stale.pipe.killed);
    }
}
