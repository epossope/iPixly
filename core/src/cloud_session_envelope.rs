//! Windows CurrentUser DPAPI experiment. Fixed synthetic fixture only; no
//! account provider, cookies, passwords, codes, WebView or persistence path.
//! This feature must stay off until a legitimate provider-specific renewable
//! session format and authorization/storage contract are independently proven.
use sha2::{Digest, Sha256};
use std::{
    ffi::c_void,
    ptr,
    sync::atomic::{Ordering, compiler_fence},
};

const MAGIC: &[u8; 8] = b"IPXTEST1";
const PLAIN_LEN: usize = 88;
const MAX_ENCRYPTED: usize = 16 * 1024;
// Synthetic fixture duration bound, NOT an Apple session lifetime claim.
const MAX_LIFETIME: u64 = 30 * 24 * 60 * 60;
const CRYPTPROTECT_UI_FORBIDDEN: u32 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    InvalidBinding,
    InvalidFixture,
    Revoked,
    Expired,
    WrongScope,
    InvalidEnvelope,
    ProtectionFailed,
}

/// Protected opaque fingerprints, supplied by a future trusted identity layer.
/// None are raw account names, raw device IDs, paths or credentials.
#[derive(Clone, PartialEq, Eq)]
pub struct Binding {
    account: [u8; 32],
    device: [u8; 32],
    archive: [u8; 32],
    library: [u8; 32],
    zone: [u8; 32],
    epoch: u64,
}
impl Binding {
    pub fn new(
        account: [u8; 32],
        device: [u8; 32],
        archive: [u8; 32],
        library: [u8; 32],
        zone: [u8; 32],
        epoch: u64,
    ) -> Result<Self, Error> {
        if [account, device, archive, library, zone]
            .iter()
            .any(|x| *x == [0; 32])
            || epoch == 0
        {
            return Err(Error::InvalidBinding);
        }
        Ok(Self {
            account,
            device,
            archive,
            library,
            zone,
            epoch,
        })
    }
    fn entropy(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"iPixly synthetic session scope v1\0");
        h.update(self.account);
        h.update(self.device);
        h.update(self.archive);
        h.update(self.library);
        h.update(self.zone);
        h.update(self.epoch.to_le_bytes());
        h.finalize().into()
    }
}
/// Caller must obtain active/revoked state from a trusted durable grant; this
/// harness cannot persist revocation or contact a provider to revoke a token.
pub struct Grant {
    binding: Binding,
    active: bool,
}
impl Grant {
    /// Native verified current enrollment only. Never a renderer Boolean or
    /// stale scan epoch; caller holds authoritative durable archive grant.
    #[cfg(feature = "experimental-cloud-session-local-candidate")]
    pub fn reviewed(binding: Binding, active: bool) -> Self {
        Self { binding, active }
    }
    pub fn fixture(binding: Binding, active: bool) -> Self {
        Self { binding, active }
    }
}

/// No public constructor and no token accessor. The only constructor is the
/// synthetic test fixture below. A real provider token bundle is deliberately
/// not accepted until its exact minimal renewable fields are proven.
pub struct SyntheticSession {
    issued: u64,
    expires: u64,
    token: [u8; 32],
}
impl Drop for SyntheticSession {
    fn drop(&mut self) {
        wipe(&mut self.token)
    }
}
impl SyntheticSession {
    #[cfg(test)]
    fn fixture(issued: u64, expires: u64, token: [u8; 32]) -> Self {
        Self {
            issued,
            expires,
            token,
        }
    }
    fn validate(&self, now: u64) -> Result<(), Error> {
        if self.token == [0; 32]
            || self.issued == 0
            || self.expires <= self.issued
            || self.expires - self.issued > MAX_LIFETIME
        {
            return Err(Error::InvalidFixture);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        Ok(())
    }
}

/// Opaque DPAPI ciphertext only. No Debug or serialization of plaintext.
pub struct EncryptedEnvelope(Vec<u8>);
impl EncryptedEnvelope {
    pub fn from_ciphertext(bytes: Vec<u8>) -> Result<Self, Error> {
        if bytes.is_empty() || bytes.len() > MAX_ENCRYPTED {
            return Err(Error::InvalidEnvelope);
        }
        Ok(Self(bytes))
    }
    pub fn ciphertext(&self) -> &[u8] {
        &self.0
    }
}

struct Plain([u8; PLAIN_LEN]);
impl Drop for Plain {
    fn drop(&mut self) {
        wipe(&mut self.0)
    }
}
fn wipe(data: &mut [u8]) {
    for byte in data {
        unsafe { ptr::write_volatile(byte, 0) }
    }
    compiler_fence(Ordering::SeqCst);
}

#[repr(C)]
struct Blob {
    len: u32,
    data: *mut u8,
}
impl Blob {
    fn input(bytes: &[u8]) -> Self {
        Self {
            len: bytes.len() as u32,
            data: bytes.as_ptr().cast_mut(),
        }
    }
    fn output() -> Self {
        Self {
            len: 0,
            data: ptr::null_mut(),
        }
    }
}
#[link(name = "Crypt32")]
unsafe extern "system" {
    fn CryptProtectData(
        input: *const Blob,
        description: *const u16,
        entropy: *const Blob,
        reserved: *mut c_void,
        prompt: *mut c_void,
        flags: u32,
        output: *mut Blob,
    ) -> i32;
    fn CryptUnprotectData(
        input: *const Blob,
        description: *mut *mut u16,
        entropy: *const Blob,
        reserved: *mut c_void,
        prompt: *mut c_void,
        flags: u32,
        output: *mut Blob,
    ) -> i32;
}
#[link(name = "Kernel32")]
unsafe extern "system" {
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
}
struct DpapiOutput {
    blob: Blob,
    plaintext: bool,
}
impl DpapiOutput {
    fn new(plaintext: bool) -> Self {
        Self {
            blob: Blob::output(),
            plaintext,
        }
    }
    fn bounded(&self, max: usize) -> Result<&[u8], Error> {
        let len = self.blob.len as usize;
        if self.blob.data.is_null() || len == 0 || len > max {
            return Err(Error::InvalidEnvelope);
        }
        // DPAPI returns an allocated buffer of exactly cbData bytes. It stays
        // live until LocalFree in Drop, and borrowing cannot outlive self.
        Ok(unsafe { std::slice::from_raw_parts(self.blob.data, len) })
    }
}
impl Drop for DpapiOutput {
    fn drop(&mut self) {
        if !self.blob.data.is_null() {
            if self.plaintext && self.blob.len != 0 {
                // Trusted system API's returned allocation; no input-controlled
                // length is accepted as a plaintext slice elsewhere.
                wipe(unsafe {
                    std::slice::from_raw_parts_mut(self.blob.data, self.blob.len as usize)
                });
            }
            unsafe {
                LocalFree(self.blob.data.cast());
            }
        }
    }
}

/// CurrentUser DPAPI (no LOCAL_MACHINE flag), UI forbidden: never requests a
/// password or changes OS protection. No file write, caller receives ciphertext.
pub fn seal(
    grant: &Grant,
    session: &SyntheticSession,
    now: u64,
) -> Result<EncryptedEnvelope, Error> {
    if !grant.active {
        return Err(Error::Revoked);
    }
    session.validate(now)?;
    let scope = grant.binding.entropy();
    let mut plain = Plain([0; PLAIN_LEN]);
    plain.0[..8].copy_from_slice(MAGIC);
    plain.0[8..40].copy_from_slice(&scope);
    plain.0[40..48].copy_from_slice(&session.issued.to_le_bytes());
    plain.0[48..56].copy_from_slice(&session.expires.to_le_bytes());
    plain.0[56..88].copy_from_slice(&session.token);
    let input = Blob::input(&plain.0);
    let entropy = Blob::input(&scope);
    let mut out = DpapiOutput::new(false);
    let ok = unsafe {
        CryptProtectData(
            &input,
            ptr::null(),
            &entropy,
            ptr::null_mut(),
            ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out.blob,
        )
    };
    if ok == 0 {
        return Err(Error::ProtectionFailed);
    }
    EncryptedEnvelope::from_ciphertext(out.bounded(MAX_ENCRYPTED)?.to_vec())
}

/// A real caller must recheck provider account/session status independently on
/// every restore, and get current durable grant state and trusted UTC time.
/// This fixture cannot infer Apple refresh compatibility or actual revocation.
pub fn open(
    grant: &Grant,
    envelope: &EncryptedEnvelope,
    now: u64,
) -> Result<SyntheticSession, Error> {
    if !grant.active {
        return Err(Error::Revoked);
    }
    if envelope.0.is_empty() || envelope.0.len() > MAX_ENCRYPTED {
        return Err(Error::InvalidEnvelope);
    }
    let scope = grant.binding.entropy();
    let input = Blob::input(&envelope.0);
    let entropy = Blob::input(&scope);
    let mut out = DpapiOutput::new(true);
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            ptr::null_mut(),
            &entropy,
            ptr::null_mut(),
            ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out.blob,
        )
    };
    // Do not leak OS error details, account identifiers or token data; a wrong
    // scope or corrupted ciphertext may both cause DPAPI authentication failure.
    if ok == 0 {
        return Err(Error::ProtectionFailed);
    }
    let plain = out.bounded(PLAIN_LEN)?;
    if plain.len() != PLAIN_LEN || &plain[..8] != MAGIC {
        return Err(Error::InvalidEnvelope);
    }
    if plain[8..40] != scope {
        return Err(Error::WrongScope);
    }
    let issued = u64::from_le_bytes(
        plain[40..48]
            .try_into()
            .map_err(|_| Error::InvalidEnvelope)?,
    );
    let expires = u64::from_le_bytes(
        plain[48..56]
            .try_into()
            .map_err(|_| Error::InvalidEnvelope)?,
    );
    let mut session = SyntheticSession {
        issued,
        expires,
        token: [0; 32],
    };
    session.token.copy_from_slice(&plain[56..88]);
    session.validate(now)?;
    Ok(session)
}

/// Strict provider session material boundary. No reviewed Apple cookie schema
/// exists yet; live persistence refuses before accepting any provider data.
/// The sole material schema is non-Apple fixture profile 254, for native DPAPI
/// and parser interoperability proof only. No renderer, files or network.
pub mod provider_material {
    use super::*;
    const MATERIAL_MAGIC: &[u8; 8] = b"IPXSMT01";
    const CIPHER_MAGIC: &[u8; 8] = b"IPXSME01";
    const FIXTURE_PROFILE: u8 = 254;
    const MAX_MATERIAL: usize = 12 * 1024;
    const CIPHER_PREFIX: usize = 8 + 32 + 4;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PersistenceStatus {
        UnsupportedSessionSchema,
    }
    /// Called by a future app frontend/backend to report why Remember session
    /// is not available. No input accepted, no access to live materials.
    pub fn live_persistence_status() -> PersistenceStatus {
        PersistenceStatus::UnsupportedSessionSchema
    }

    struct SecretBytes(Vec<u8>);
    impl Drop for SecretBytes {
        fn drop(&mut self) {
            wipe(&mut self.0)
        }
    }
    struct FixtureMaterial {
        bytes: SecretBytes,
        issued: u64,
        expires: u64,
    }
    struct Cursor<'a> {
        rest: &'a [u8],
    }
    impl<'a> Cursor<'a> {
        fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
            if n > self.rest.len() {
                return Err(Error::InvalidFixture);
            }
            let (head, tail) = self.rest.split_at(n);
            self.rest = tail;
            Ok(head)
        }
        fn byte(&mut self) -> Result<u8, Error> {
            Ok(self.take(1)?[0])
        }
        fn u16(&mut self) -> Result<u16, Error> {
            Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
        }
        fn u64(&mut self) -> Result<u64, Error> {
            Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
        }
    }
    fn visible(bytes: &[u8], max: usize, cookie: bool) -> bool {
        !bytes.is_empty()
            && bytes.len() <= max
            && bytes
                .iter()
                .all(|b| (33..=126).contains(b) && (!cookie || !b"\",;\\".contains(b)))
    }
    fn client_id(s: &[u8]) -> bool {
        s.len() == 41
            && s.starts_with(b"auth-")
            && s[5..].iter().enumerate().all(|(i, b)| {
                if [8, 13, 18, 23].contains(&i) {
                    *b == b'-'
                } else {
                    b.is_ascii_digit() || (b'a'..=b'f').contains(b)
                }
            })
            && s[5..].iter().any(|b| *b != b'0' && *b != b'-')
    }
    impl FixtureMaterial {
        fn parse(bytes: SecretBytes, now: u64) -> Result<Self, Error> {
            if bytes.0.len() > MAX_MATERIAL {
                return Err(Error::InvalidFixture);
            }
            let mut c = Cursor { rest: &bytes.0 };
            if c.take(8)? != MATERIAL_MAGIC || c.byte()? != FIXTURE_PROFILE {
                return Err(Error::InvalidFixture);
            }
            let issued = c.u64()?;
            let expires = c.u64()?;
            if issued == 0 || expires <= issued || expires - issued > MAX_LIFETIME {
                return Err(Error::InvalidFixture);
            }
            if now < issued || now >= expires {
                return Err(Error::Expired);
            }
            let client_len = usize::from(c.u16()?);
            let token_len = usize::from(c.u16()?);
            if c.byte()? != 1 {
                return Err(Error::InvalidFixture);
            }
            if !client_id(c.take(client_len)?) || !visible(c.take(token_len)?, 8192, false) {
                return Err(Error::InvalidFixture);
            }
            // Exact fixture rule ID 1. No raw cookie name/domain/path is
            // accepted; those are fixed by the separately specified schema.
            if c.byte()? != 1 {
                return Err(Error::InvalidFixture);
            }
            let cookie_expiry = c.u64()?;
            let value_len = usize::from(c.u16()?);
            if cookie_expiry < expires
                || cookie_expiry <= now
                || !visible(c.take(value_len)?, 2048, true)
                || !c.rest.is_empty()
            {
                return Err(Error::InvalidFixture);
            }
            Ok(Self {
                bytes,
                issued,
                expires,
            })
        }
    }
    /// Ciphertext type separate from installation key and original toy token.
    /// No real material is currently sealable via public API.
    pub struct ProviderSessionCiphertext(Vec<u8>);
    impl ProviderSessionCiphertext {
        pub fn from_ciphertext(bytes: Vec<u8>) -> Result<Self, Error> {
            if bytes.is_empty() || bytes.len() > MAX_ENCRYPTED {
                return Err(Error::InvalidEnvelope);
            }
            Ok(Self(bytes))
        }
        pub fn ciphertext(&self) -> &[u8] {
            &self.0
        }
    }
    fn scope(grant: &Grant) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"iPixly provider material envelope v1\0");
        h.update(grant.binding.entropy());
        h.finalize().into()
    }
    fn seal_fixture(
        grant: &Grant,
        material: &FixtureMaterial,
        now: u64,
    ) -> Result<ProviderSessionCiphertext, Error> {
        if !grant.active {
            return Err(Error::Revoked);
        }
        if now < material.issued || now >= material.expires {
            return Err(Error::Expired);
        }
        let scope = scope(grant);
        let mut plain = SecretBytes(Vec::with_capacity(CIPHER_PREFIX + material.bytes.0.len()));
        plain.0.extend(CIPHER_MAGIC);
        plain.0.extend(scope);
        plain
            .0
            .extend((material.bytes.0.len() as u32).to_le_bytes());
        plain.0.extend(&material.bytes.0);
        let input = Blob::input(&plain.0);
        let entropy = Blob::input(&scope);
        let mut out = DpapiOutput::new(false);
        let rc = unsafe {
            CryptProtectData(
                &input,
                ptr::null(),
                &entropy,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out.blob,
            )
        };
        if rc == 0 {
            return Err(Error::ProtectionFailed);
        }
        ProviderSessionCiphertext::from_ciphertext(out.bounded(MAX_ENCRYPTED)?.to_vec())
    }
    fn open_fixture(
        grant: &Grant,
        cipher: &ProviderSessionCiphertext,
        now: u64,
    ) -> Result<FixtureMaterial, Error> {
        if !grant.active {
            return Err(Error::Revoked);
        }
        if cipher.0.is_empty() || cipher.0.len() > MAX_ENCRYPTED {
            return Err(Error::InvalidEnvelope);
        }
        let scope = scope(grant);
        let entropy = Blob::input(&scope);
        let input = Blob::input(&cipher.0);
        let mut out = DpapiOutput::new(true);
        let rc = unsafe {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                &entropy,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out.blob,
            )
        };
        if rc == 0 {
            return Err(Error::ProtectionFailed);
        }
        let plain = out.bounded(CIPHER_PREFIX + MAX_MATERIAL)?;
        if plain.len() < CIPHER_PREFIX || &plain[..8] != CIPHER_MAGIC {
            return Err(Error::InvalidEnvelope);
        }
        if plain[8..40] != scope {
            return Err(Error::WrongScope);
        }
        let len = u32::from_le_bytes(plain[40..44].try_into().unwrap()) as usize;
        if len != plain.len() - CIPHER_PREFIX || len > MAX_MATERIAL {
            return Err(Error::InvalidEnvelope);
        }
        FixtureMaterial::parse(SecretBytes(plain[CIPHER_PREFIX..].to_vec()), now)
    }

    /// Local-only candidate profile. Not enabled by general session-envelope
    /// feature; actual Apple acceptance must be established by the owner-run
    /// pinned provider before any ciphertext is persisted. Native inspection
    /// confirms strict shape, active scope, expiry and DPAPI authenticity;
    /// it does not by itself prove server acceptance.
    #[cfg(feature = "experimental-cloud-session-local-candidate")]
    pub mod local_candidate {
        use super::*;
        const LOCAL_MAGIC: &[u8; 8] = b"IPXSMT02";
        const LOCAL_PROFILE: u8 = 1;
        const EXTENDED_PROFILE: u8 = 2;
        const EXTENDED_ALPHA3_PROFILE: u8 = 3;
        const MIN_UTC: u64 = 946684800;
        const MAX_UTC: u64 = 4102444800;
        /// Stable native physical enrollment entropy, never operation nonce.
        pub fn entropy(grant: &Grant) -> Result<[u8; 32], Error> {
            if !grant.active {
                return Err(Error::Revoked);
            }
            let mut h = Sha256::new();
            h.update(b"iPixly local remembered material v1\0");
            let b = &grant.binding;
            h.update(b.account);
            h.update(b.device);
            h.update(b.archive);
            h.update(b.library);
            h.update(b.zone);
            h.update(b.epoch.to_le_bytes());
            Ok(h.finalize().into())
        }
        /// Opaque source commitments only, gated by active durable grant.
        pub fn scope(grant: &Grant) -> Result<([u8; 32], [u8; 32], [u8; 32]), Error> {
            if !grant.active {
                return Err(Error::Revoked);
            }
            Ok((
                grant.binding.account,
                grant.binding.library,
                grant.binding.zone,
            ))
        }
        fn parse(data: &[u8], grant: &Grant, now: u64) -> Result<u64, Error> {
            if !grant.active {
                return Err(Error::Revoked);
            }
            if data.len() > MAX_MATERIAL || !(MIN_UTC..MAX_UTC).contains(&now) {
                return Err(Error::InvalidFixture);
            }
            let mut c = Cursor { rest: data };
            if c.take(8)? != LOCAL_MAGIC {
                return Err(Error::InvalidFixture);
            }
            let profile = c.byte()?;
            if !matches!(profile, LOCAL_PROFILE | EXTENDED_PROFILE | EXTENDED_ALPHA3_PROFILE) {
                return Err(Error::InvalidFixture);
            }
            let issued = c.u64()?;
            let expires = c.u64()?;
            if issued < MIN_UTC
                || expires > MAX_UTC
                || expires <= issued
            {
                return Err(Error::InvalidFixture);
            }
            if now < issued || now >= expires {
                return Err(Error::Expired);
            }
            if c.take(32)? != grant.binding.account
                || c.take(32)? != grant.binding.library
                || c.take(32)? != grant.binding.zone
            {
                return Err(Error::WrongScope);
            }
            let client_len = usize::from(c.u16()?);
            let token_len = usize::from(c.u16()?);
            let count = c.byte()?;
            if !matches!((profile, count), (LOCAL_PROFILE, 3) | (EXTENDED_PROFILE, 0) | (EXTENDED_ALPHA3_PROFILE, 0))
                || !client_id(c.take(client_len)?)
                || !visible(c.take(token_len)?, if matches!(profile, EXTENDED_PROFILE | EXTENDED_ALPHA3_PROFILE) { 8192 } else { 4096 }, false)
            {
                return Err(Error::InvalidFixture);
            }
            if matches!(profile, EXTENDED_PROFILE | EXTENDED_ALPHA3_PROFILE) {
                // The app's own completed setup grant carries no cookie jar.
                // Cap it at the earliest of the three server-issued lifetimes.
                let country_len = if profile == EXTENDED_ALPHA3_PROFILE { 3 } else { 2 };
                if !c.take(country_len)?.iter().all(u8::is_ascii_uppercase) {
                    return Err(Error::InvalidFixture);
                }
                let n = usize::from(c.u16()?);
                let limits = [c.u64()?, c.u64()?, c.u64()?];
                if limits.iter().min() != Some(&expires)
                    || limits.iter().any(|&v| v >= MAX_UTC)
                    || !visible(c.take(n)?, 8192, false)
                    || !c.rest.is_empty()
                {
                    return Err(Error::InvalidFixture);
                }
                return Ok(expires);
            }
            // IDs fixed: web auth token, web auth user, PCS sharing. Cookie
            // issuer/path/secure/domain/persistent semantics implied by this
            // exact profile, checked by reviewed child extractor before seal.
            let mut earliest = MAX_UTC;
            for id in 1..=3u8 {
                if c.byte()? != id {
                    return Err(Error::InvalidFixture);
                }
                let expiry = c.u64()?;
                earliest = earliest.min(expiry);
                let flags = c.byte()?;
                let same_site = c.byte()?;
                let len = usize::from(c.u16()?);
                if expiry < expires
                    || expiry > MAX_UTC
                    || flags > 7
                    || same_site > 3
                    || !valid_cookie_octets(c.take(len)?)
                {
                    return Err(Error::InvalidFixture);
                }
            }
            if !c.rest.is_empty() || expires != earliest {
                return Err(Error::InvalidFixture);
            }
            Ok(expires)
        }
        fn valid_cookie_octets(value: &[u8]) -> bool {
            if value.len() > 2048 { return false; }
            let inner = match value {
                [b'"', body @ .., b'"'] => body,
                raw => raw,
            };
            visible(inner, 2048, true)
        }
        #[test]
        fn quoted_cookie_is_lossless_and_cannot_contain_separators() {
            assert!(valid_cookie_octets(br#""v=1:fixture""#));
            for invalid in [b"\"\"".as_slice(), b"\"bad", b"bad\"", b"a\"b", b"\"a;b\"", b"\"a,b\"", b"\"a\\b\""] {
                assert!(!valid_cookie_octets(invalid));
            }
        }
        /// Opaque inspected ciphertext, no raw value accessor or Debug/serde.
        /// Native caller must also check exact authenticated worker status and
        /// explicit remember permission before durable publication.
        pub struct VerifiedCandidate {
            cipher: ProviderSessionCiphertext,
            expires: u64,
            digest: [u8; 32],
            scope_digest: [u8; 32],
        }
        impl VerifiedCandidate {
            pub fn ciphertext(&self) -> &[u8] {
                self.cipher.ciphertext()
            }
            pub fn expires(&self) -> u64 {
                self.expires
            }
            pub fn ciphertext_sha256(&self) -> [u8; 32] {
                self.digest
            }
            /// This is the inspected native binding, not a provider state
            /// proof. Restore caller still re-inspects current expiry and
            /// current durable grant immediately before private handoff.
            pub fn matches_grant(&self, grant: &Grant) -> Result<bool, Error> {
                Ok(self.scope_digest == entropy(grant)?)
            }
        }
        pub fn inspect(
            grant: &Grant,
            cipher: ProviderSessionCiphertext,
            now: u64,
            claimed_expiry: u64,
        ) -> Result<VerifiedCandidate, Error> {
            inspect_internal(grant, cipher, Some(now), Some(claimed_expiry))
        }
        /// Expiry is derived inside authenticated DPAPI plaintext, not an
        /// untrusted outer file header or renderer timestamp.
        pub fn inspect_stored(
            grant: &Grant,
            cipher: ProviderSessionCiphertext,
            now: u64,
        ) -> Result<VerifiedCandidate, Error> {
            inspect_internal(grant, cipher, Some(now), None)
        }
        /// Ownership only, never usable for restore: accepts expired time
        /// after authenticating exact scope and schema at issued timestamp.
        pub(crate) fn inspect_retired(
            grant: &Grant,
            cipher: ProviderSessionCiphertext,
        ) -> Result<(), Error> {
            inspect_internal(grant, cipher, None, None).map(|_| ())
        }
        fn inspect_internal(
            grant: &Grant,
            cipher: ProviderSessionCiphertext,
            now: Option<u64>,
            claimed: Option<u64>,
        ) -> Result<VerifiedCandidate, Error> {
            let scope = entropy(grant)?;
            let input = Blob::input(&cipher.0);
            let ent = Blob::input(&scope);
            let mut out = DpapiOutput::new(true);
            let rc = unsafe {
                CryptUnprotectData(
                    &input,
                    ptr::null_mut(),
                    &ent,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out.blob,
                )
            };
            if rc == 0 {
                return Err(Error::ProtectionFailed);
            }
            let plain = out.bounded(CIPHER_PREFIX + MAX_MATERIAL)?;
            if plain.len() < CIPHER_PREFIX || &plain[..8] != CIPHER_MAGIC {
                return Err(Error::InvalidEnvelope);
            }
            if plain[8..40] != scope {
                return Err(Error::WrongScope);
            }
            let len = u32::from_le_bytes(plain[40..44].try_into().unwrap()) as usize;
            if len != plain.len() - CIPHER_PREFIX || len > MAX_MATERIAL {
                return Err(Error::InvalidEnvelope);
            }
            let material = &plain[CIPHER_PREFIX..];
            let verify_time = match now {
                Some(v) => v,
                None => {
                    if material.len() < 17 {
                        return Err(Error::InvalidEnvelope);
                    }
                    u64::from_le_bytes(material[9..17].try_into().unwrap())
                }
            };
            let expires = parse(material, grant, verify_time)?;
            if claimed.is_some_and(|value| value != expires) {
                return Err(Error::InvalidEnvelope);
            }
            let digest = Sha256::digest(&cipher.0).into();
            Ok(VerifiedCandidate {
                cipher,
                expires,
                digest,
                scope_digest: scope,
            })
        }
        #[cfg(test)]
        mod tests {
            use super::*;
            const NOW: u64 = 1_800_000_000;
            fn scope_words() -> ([u8; 32], [u8; 32], [u8; 32]) {
                fn from_hex(s: &str) -> [u8; 32] {
                    let mut out = [0; 32];
                    for (i, v) in out.iter_mut().enumerate() {
                        *v = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap()
                    }
                    out
                }
                (
                    from_hex("81c25a408663b9b54a5c571491e0d6dfa5548ef56d12625a9b6ed0662d4fbbf8"),
                    from_hex("5814eb3a3f76e9a495e24cc01e220c5596d98c5c359bde7b57b109bcac5979c0"),
                    from_hex("32cf5eaa17d2b94b0629fc3e0ba5b23c9e6d61d9b4b1e7f5145cdf2bf21cfe44"),
                )
            }
            fn grant(epoch: u64, active: bool) -> Grant {
                let (a, l, z) = scope_words();
                Grant::reviewed(
                    Binding::new(a, [2; 32], [3; 32], l, z, epoch).unwrap(),
                    active,
                )
            }
            fn material() -> SecretBytes { material_until(NOW+90000) }
            fn material_until(expires:u64) -> SecretBytes {
                let (a, l, z) = scope_words();
                let client = b"auth-11111111-1111-1111-1111-111111111111";
                let token = b"fixture-header-token";
                let mut v = Vec::new();
                v.extend(LOCAL_MAGIC);
                v.push(LOCAL_PROFILE);
                v.extend(NOW.to_le_bytes());
                v.extend(expires.to_le_bytes());
                v.extend(a);
                v.extend(l);
                v.extend(z);
                v.extend((client.len() as u16).to_le_bytes());
                v.extend((token.len() as u16).to_le_bytes());
                v.push(3);
                v.extend(client);
                v.extend(token);
                for i in 1..=3u8 {
                    let value = format!("fixture-cookie-{i}");
                    v.push(i);
                    v.extend(expires.to_le_bytes());
                    v.push(7);
                    v.push(0);
                    v.extend((value.len() as u16).to_le_bytes());
                    v.extend(value.as_bytes());
                }
                SecretBytes(v)
            }
            #[test]
            fn reviewed_candidate_uses_actual_cookie_lifetime_not_arbitrary_month(){
                let m=material_until(NOW+60*86400);
                assert_eq!(parse(&m.0,&grant(1,true),NOW+45*86400),Ok(NOW+60*86400));
                assert_eq!(parse(&m.0,&grant(1,true),NOW+60*86400),Err(Error::Expired));
            }
            #[test]
            fn extended_grant_rejects_shape_scope_and_lifetime_changes() {
                let g = grant(1, true);
                let mut m = material();
                let count = 8+1+8+8+96+2+2;
                m.0[8] = EXTENDED_PROFILE;
                m.0[count] = 0;
                m.0.truncate(count+1+41+b"fixture-header-token".len());
                let country = m.0.len();
                m.0.extend(b"US");
                m.0.extend(16u16.to_le_bytes());
                for extra in [90000, 90100, 90200] {
                    m.0.extend((NOW+extra).to_le_bytes());
                }
                m.0.extend(b"fixture-extended");
                assert_eq!(parse(&m.0, &g, NOW+1), Ok(NOW+90000));
                assert_eq!(parse(&m.0, &g, NOW+90000), Err(Error::Expired));
                for pos in [8,25,count,country,country+2,country+4,m.0.len()-1] {
                    let mut invalid = m.0.clone();
                    invalid[pos] ^= 0x80;
                    assert!(parse(&invalid, &g, NOW+1).is_err());
                }
                let v = inspect(&g, seal_fixture(&g,m), NOW+1, NOW+90000).unwrap();
                assert_eq!(v.expires(), NOW+90000);
            }
            #[test]
            fn extended_grant_bounded_large_header_is_accepted_by_native() {
                let g=grant(1,true);
                let mut m=material();
                let count=8+1+8+8+96+2+2;
                m.0[8]=EXTENDED_PROFILE;
                m.0[count]=0;
                m.0[count-2..count].copy_from_slice(&5000u16.to_le_bytes());
                m.0.truncate(count+1+41);
                m.0.extend(std::iter::repeat_n(b'v',5000));
                m.0.extend(b"GB");
                m.0.extend(3000u16.to_le_bytes());
                for extra in [90000,90100,90200] {m.0.extend((NOW+extra).to_le_bytes());}
                m.0.extend(std::iter::repeat_n(b't',3000));
                assert_eq!(parse(&m.0,&g,NOW+1),Ok(NOW+90000));
                let v=inspect(&g,seal_fixture(&g,m),NOW+1,NOW+90000).unwrap();
                assert_eq!(v.expires(),NOW+90000);
            }
            #[test]
            fn alpha3_grant_preserves_exact_country_and_rejects_invalid_shape() {
                let g=grant(1,true);
                let mut m=material();
                let count=8+1+8+8+96+2+2;
                m.0[8]=EXTENDED_ALPHA3_PROFILE;
                m.0[count]=0;
                m.0.truncate(count+1+41+b"fixture-header-token".len());
                let country=m.0.len();
                m.0.extend(b"DEU");
                m.0.extend(16u16.to_le_bytes());
                for extra in [90000,90100,90200] {m.0.extend((NOW+extra).to_le_bytes());}
                m.0.extend(b"fixture-extended");
                assert_eq!(parse(&m.0,&g,NOW+1),Ok(NOW+90000));
                for invalid_byte in [b'0',b'u',0xff] {
                    let mut invalid=m.0.clone();invalid[country+2]=invalid_byte;
                    assert!(parse(&invalid,&g,NOW+1).is_err());
                }
                let mut wrong_profile=m.0.clone();wrong_profile[8]=EXTENDED_PROFILE;
                assert!(parse(&wrong_profile,&g,NOW+1).is_err());
                let mut truncated=m.0.clone();truncated.remove(country+2);
                assert!(parse(&truncated,&g,NOW+1).is_err());
                assert_eq!(parse(&m.0,&g,NOW+90000),Err(Error::Expired));
                let v=inspect(&g,seal_fixture(&g,m),NOW+1,NOW+90000).unwrap();
                assert_eq!(v.expires(),NOW+90000);
            }
            fn fixture_cipher(g: &Grant) -> ProviderSessionCiphertext {
                seal_fixture(g,material())
            }
            fn seal_fixture(g: &Grant, m: SecretBytes) -> ProviderSessionCiphertext {
                let scope = entropy(g).unwrap();
                let mut plain = SecretBytes(Vec::new());
                plain.0.extend(CIPHER_MAGIC);
                plain.0.extend(scope);
                plain.0.extend((m.0.len() as u32).to_le_bytes());
                plain.0.extend(&m.0);
                let mut out = DpapiOutput::new(false);
                assert_ne!(
                    unsafe {
                        CryptProtectData(
                            &Blob::input(&plain.0),
                            ptr::null(),
                            &Blob::input(&scope),
                            ptr::null_mut(),
                            ptr::null_mut(),
                            CRYPTPROTECT_UI_FORBIDDEN,
                            &mut out.blob,
                        )
                    },
                    0
                );
                ProviderSessionCiphertext::from_ciphertext(
                    out.bounded(MAX_ENCRYPTED).unwrap().to_vec(),
                )
                .unwrap()
            }
            #[test]
            fn durable_scoped_ciphertext_replacement_expiry_and_explicit_revoke() {
                use super::super::super::identity::storage::{
                    InstallationKeyStore, OwnershipState, StorageError,
                };
                let d = tempfile::tempdir().unwrap();
                let data = d.path().join("installation");
                std::fs::create_dir_all(data.join("config")).unwrap();
                let store = InstallationKeyStore::open_install_data(&data).unwrap();
                store
                    .create_initial(|| Ok(OwnershipState::NoPriorCloudOwnership))
                    .unwrap();
                let g = grant(1, true);
                assert!(store.load_local_candidate(&g, NOW + 1).unwrap().is_none());
                let first = inspect(&g, fixture_cipher(&g), NOW + 1, NOW + 90000).unwrap();
                assert!(matches!(
                    store.persist_local_candidate(&g, &first, NOW + 1, || false),
                    Err(StorageError::OwnershipUnconfirmed)
                ));
                store
                    .persist_local_candidate(&g, &first, NOW + 1, || true)
                    .unwrap();
                let loaded = store.load_local_candidate(&g, NOW + 2).unwrap().unwrap();
                assert_eq!(loaded.ciphertext_sha256(), first.ciphertext_sha256());
                assert!(matches!(
                    store.load_local_candidate(&g, NOW + 90000),
                    Err(StorageError::Expired)
                ));
                let wrong = grant(2, true);
                assert!(
                    store
                        .load_local_candidate(&wrong, NOW + 1)
                        .unwrap()
                        .is_none()
                );
                assert!(
                    store
                        .persist_local_candidate(&wrong, &first, NOW + 1, || true)
                        .is_err()
                );
                let second = inspect(&g, fixture_cipher(&g), NOW + 1, NOW + 90000).unwrap();
                store
                    .persist_local_candidate(&g, &second, NOW + 1, || true)
                    .unwrap();
                assert_eq!(
                    store
                        .load_local_candidate(&g, NOW + 2)
                        .unwrap()
                        .unwrap()
                        .ciphertext_sha256(),
                    second.ciphertext_sha256()
                );
                assert!(matches!(
                    store.revoke_local_candidate(&g, || false),
                    Err(StorageError::OwnershipUnconfirmed)
                ));
                store.revoke_local_candidate(&g, || true).unwrap();
                assert!(store.load_local_candidate(&g, NOW + 1).unwrap().is_none());
                assert!(store.load().is_ok());
            }

            #[test]
            fn local_profile_exact_python_binary_and_native_dpapi_inspect() {
                let m = material();
                let actual = Sha256::digest(&m.0);
                assert_eq!(
                    actual.as_slice(),
                    &[
                        174, 244, 50, 213, 57, 235, 179, 238, 244, 158, 5, 119, 219, 90, 165, 48,
                        136, 143, 70, 45, 49, 235, 82, 212, 209, 115, 139, 210, 219, 248, 139, 252
                    ]
                );
                let g = grant(1, true);
                assert_eq!(parse(&m.0, &g, NOW + 1).unwrap(), NOW + 90000);
                let scope = entropy(&g).unwrap();
                let mut plain = SecretBytes(Vec::new());
                plain.0.extend(CIPHER_MAGIC);
                plain.0.extend(scope);
                plain.0.extend((m.0.len() as u32).to_le_bytes());
                plain.0.extend(&m.0);
                let mut out = DpapiOutput::new(false);
                assert_ne!(
                    unsafe {
                        CryptProtectData(
                            &Blob::input(&plain.0),
                            ptr::null(),
                            &Blob::input(&scope),
                            ptr::null_mut(),
                            ptr::null_mut(),
                            CRYPTPROTECT_UI_FORBIDDEN,
                            &mut out.blob,
                        )
                    },
                    0
                );
                let cipher = out.bounded(MAX_ENCRYPTED).unwrap().to_vec();
                let c = || ProviderSessionCiphertext::from_ciphertext(cipher.clone()).unwrap();
                let verified = inspect(&g, c(), NOW + 1, NOW + 90000).unwrap();
                assert_eq!(verified.expires(), NOW + 90000);
                assert_ne!(verified.ciphertext_sha256(), [0; 32]);
                assert!(inspect(&grant(2, true), c(), NOW + 1, NOW + 90000).is_err());
                assert!(matches!(
                    inspect(&grant(1, false), c(), NOW + 1, NOW + 90000),
                    Err(Error::Revoked)
                ));
                assert!(matches!(
                    inspect(&g, c(), NOW + 90000, NOW + 90000),
                    Err(Error::Expired)
                ));
                assert!(inspect(&g, c(), NOW + 1, NOW + 90001).is_err());
                for len in 0..m.0.len() {
                    assert!(parse(&m.0[..len], &g, NOW + 1).is_err())
                }
                let mut bad = m.0.clone();
                bad[25] ^= 1;
                assert!(parse(&bad, &g, NOW + 1).is_err())
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        fn fixture() -> SecretBytes {
            let client = b"auth-11111111-1111-1111-1111-111111111111";
            let token = b"fixture-token";
            let cookie = b"fixture-cookie";
            let mut v = Vec::new();
            v.extend(MATERIAL_MAGIC);
            v.push(FIXTURE_PROFILE);
            v.extend(90u64.to_le_bytes());
            v.extend(200u64.to_le_bytes());
            v.extend((client.len() as u16).to_le_bytes());
            v.extend((token.len() as u16).to_le_bytes());
            v.push(1);
            v.extend(client);
            v.extend(token);
            v.push(1);
            v.extend(250u64.to_le_bytes());
            v.extend((cookie.len() as u16).to_le_bytes());
            v.extend(cookie);
            SecretBytes(v)
        }
        fn fixture_grant(epoch: u64, active: bool) -> Grant {
            Grant::fixture(
                Binding::new([1; 32], [2; 32], [3; 32], [4; 32], [5; 32], epoch).unwrap(),
                active,
            )
        }
        #[test]
        fn exact_python_fixture_material_current_user_dpapi_roundtrip() {
            let bytes = fixture();
            let expected = [
                198, 137, 45, 236, 88, 199, 211, 168, 13, 22, 64, 80, 72, 104, 165, 93, 154, 192,
                87, 38, 5, 144, 10, 120, 56, 106, 130, 188, 115, 34, 52, 45,
            ];
            let actual: [u8; 32] = Sha256::digest(&bytes.0).into();
            assert_eq!(actual, expected);
            let material = FixtureMaterial::parse(bytes, 100).unwrap();
            let grant = fixture_grant(1, true);
            assert!(matches!(
                seal_fixture(&grant, &material, 89),
                Err(Error::Expired)
            ));
            let cipher = seal_fixture(&grant, &material, 100).unwrap();
            assert!(
                !cipher
                    .ciphertext()
                    .windows(13)
                    .any(|w| w == b"fixture-token")
            );
            let scratch = tempfile::tempdir().unwrap();
            let file = scratch.path().join("session.dpapi");
            // Fixture-only atomic ciphertext write; no material temp or raw
            // session/token file. A production path still needs native ACL,
            // identity, generation and crash recovery proof.
            use std::io::Write;
            let mut tmp = tempfile::NamedTempFile::new_in(scratch.path()).unwrap();
            tmp.write_all(cipher.ciphertext()).unwrap();
            tmp.as_file().sync_all().unwrap();
            tmp.persist_noclobber(&file).unwrap();
            let reopened =
                ProviderSessionCiphertext::from_ciphertext(std::fs::read(file).unwrap()).unwrap();
            let restored = open_fixture(&grant, &reopened, 110).unwrap();
            assert_eq!(
                Sha256::digest(&restored.bytes.0).as_slice(),
                expected.as_slice()
            );
            assert!(open_fixture(&fixture_grant(2, true), &reopened, 110).is_err());
            assert!(matches!(
                open_fixture(&fixture_grant(1, false), &reopened, 110),
                Err(Error::Revoked)
            ));
            assert!(matches!(
                open_fixture(&grant, &reopened, 200),
                Err(Error::Expired)
            ));
            let mut corrupted = reopened.0.clone();
            let n = corrupted.len() / 2;
            corrupted[n] ^= 1;
            assert!(
                open_fixture(
                    &grant,
                    &ProviderSessionCiphertext::from_ciphertext(corrupted).unwrap(),
                    110
                )
                .is_err()
            );
        }
        #[test]
        fn material_schema_rejects_truncation_extra_values_and_nonfixture_profile() {
            let original = fixture();
            for n in 0..original.0.len() {
                assert!(
                    FixtureMaterial::parse(SecretBytes(original.0[..n].to_vec()), 100).is_err()
                );
            }
            for (idx, val) in [(8, 1), (29, 2), (30, b'0'), (84, b';')] {
                let mut v = original.0.clone();
                v[idx] = val;
                assert!(FixtureMaterial::parse(SecretBytes(v), 100).is_err());
            }
            let mut v = original.0.clone();
            v.push(0);
            assert!(FixtureMaterial::parse(SecretBytes(v), 100).is_err());
            assert!(matches!(
                FixtureMaterial::parse(fixture(), 200),
                Err(Error::Expired)
            ));
            assert_eq!(
                live_persistence_status(),
                PersistenceStatus::UnsupportedSessionSchema
            );
        }
    }
}

/// Feature-off installation identity key, independent of expiring provider
/// sessions. The native backend must supply verified durable owner grants;
/// this module has no file paths, renderer commands or provider credentials.
pub mod identity {
    use super::*;

    const KEY_MAGIC: &[u8; 8] = b"IPXKEY01";
    const KEY_PLAIN_LEN: usize = 72;
    const BINDING_DOMAIN: &[u8] = b"iPixly cloud binding key v1\0";
    const RNG_SYSTEM: u32 = 2;

    #[link(name = "Bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(algorithm: *mut c_void, buffer: *mut u8, length: u32, flags: u32)
        -> i32;
    }

    /// Distinct opaque installation identity and durable key generation, not
    /// Apple account, archive pathname, or the transient scan epoch.
    #[derive(Clone, PartialEq, Eq)]
    pub struct InstallationScope {
        id: [u8; 32],
        generation: u64,
    }
    impl InstallationScope {
        pub fn new(id: [u8; 32], generation: u64) -> Result<Self, Error> {
            if id == [0; 32] || generation == 0 {
                return Err(Error::InvalidBinding);
            }
            Ok(Self { id, generation })
        }
        fn entropy(&self) -> [u8; 32] {
            let mut h = Sha256::new();
            h.update(b"iPixly installation identity DPAPI v1\0");
            h.update(self.id);
            h.update(self.generation.to_le_bytes());
            h.finalize().into()
        }
    }

    /// Current active native installation authority. No durable state is
    /// stored here; trusted caller must verify current owner/install identity.
    pub struct InstallationGrant {
        scope: InstallationScope,
        active: bool,
    }
    impl InstallationGrant {
        pub fn reviewed(scope: InstallationScope, active: bool) -> Self {
            Self { scope, active }
        }
    }

    /// Durable enrollment identity and epoch, stable across scan, cancellation,
    /// and provider session refresh. Revocation or explicit re-enrollment must
    /// advance the durable epoch. The opaque id is native-generated.
    pub struct EnrollmentGrant {
        installation: InstallationScope,
        id: [u8; 32],
        epoch: u64,
        active: bool,
    }
    impl EnrollmentGrant {
        pub fn reviewed(
            installation: InstallationScope,
            id: [u8; 32],
            epoch: u64,
            active: bool,
        ) -> Result<Self, Error> {
            if id == [0; 32] || epoch == 0 {
                return Err(Error::InvalidBinding);
            }
            Ok(Self {
                installation,
                id,
                epoch,
                active,
            })
        }
    }

    pub struct InstallationKey {
        scope: InstallationScope,
        key: [u8; 32],
    }
    impl Drop for InstallationKey {
        fn drop(&mut self) {
            wipe(&mut self.key)
        }
    }

    /// Distinct typed ciphertext, not a provider session envelope. No debug.
    pub struct KeyCiphertext(Vec<u8>);
    impl KeyCiphertext {
        pub fn from_ciphertext(bytes: Vec<u8>) -> Result<Self, Error> {
            if bytes.is_empty() || bytes.len() > MAX_ENCRYPTED {
                return Err(Error::InvalidEnvelope);
            }
            Ok(Self(bytes))
        }
        pub fn ciphertext(&self) -> &[u8] {
            &self.0
        }
    }

    struct KeyPlain([u8; KEY_PLAIN_LEN]);
    impl Drop for KeyPlain {
        fn drop(&mut self) {
            wipe(&mut self.0)
        }
    }

    /// Only the derived enrollment key can cross a reviewed private native
    /// handoff. No master-key accessor. Caller controls its IPC lifetime;
    /// callback borrow cannot outlive the key. No renderer/serde/debug.
    pub struct BindingKey([u8; 32]);
    impl Drop for BindingKey {
        fn drop(&mut self) {
            wipe(&mut self.0)
        }
    }
    impl BindingKey {
        pub fn with_key<T>(&self, f: impl FnOnce(&[u8; 32]) -> T) -> T {
            f(&self.0)
        }
    }

    fn binding_hmac(key: &[u8; 32], enrollment: &EnrollmentGrant) -> [u8; 32] {
        // Standard HMAC-SHA256, fixed 32-byte key, 64-byte SHA-256 block.
        // No arbitrary input or variable domains are accepted by this helper.
        let mut ipad = [0x36u8; 64];
        let mut opad = [0x5cu8; 64];
        for i in 0..32 {
            ipad[i] ^= key[i];
            opad[i] ^= key[i]
        }
        let mut inner = Sha256::new();
        inner.update(&ipad);
        inner.update(BINDING_DOMAIN);
        inner.update(enrollment.id);
        inner.update(enrollment.epoch.to_le_bytes());
        let mut digest = inner.finalize();
        let mut outer = Sha256::new();
        outer.update(&opad);
        outer.update(&digest);
        let result = outer.finalize().into();
        wipe(&mut ipad);
        wipe(&mut opad);
        wipe(&mut digest);
        result
    }

    impl InstallationKey {
        /// Native system RNG, not provider session token or renderer identity.
        /// Caller must check it is creating a new key intentionally, never
        /// auto-generate if an existing encrypted record cannot be opened.
        pub fn generate(grant: &InstallationGrant) -> Result<Self, Error> {
            if !grant.active {
                return Err(Error::Revoked);
            }
            let mut key = Self {
                scope: grant.scope.clone(),
                key: [0; 32],
            };
            let rc =
                unsafe { BCryptGenRandom(ptr::null_mut(), key.key.as_mut_ptr(), 32, RNG_SYSTEM) };
            if rc != 0 || key.key == [0; 32] {
                return Err(Error::ProtectionFailed);
            }
            Ok(key)
        }
        fn current(&self, grant: &InstallationGrant) -> Result<(), Error> {
            if !grant.active {
                return Err(Error::Revoked);
            }
            if self.scope != grant.scope {
                return Err(Error::WrongScope);
            }
            Ok(())
        }
        /// No durable write; caller receives CurrentUser ciphertext only.
        pub fn seal(&self, grant: &InstallationGrant) -> Result<KeyCiphertext, Error> {
            self.current(grant)?;
            let scope = grant.scope.entropy();
            let mut plain = KeyPlain([0; KEY_PLAIN_LEN]);
            plain.0[..8].copy_from_slice(KEY_MAGIC);
            plain.0[8..40].copy_from_slice(&scope);
            plain.0[40..].copy_from_slice(&self.key);
            let input = Blob::input(&plain.0);
            let entropy = Blob::input(&scope);
            let mut out = DpapiOutput::new(false);
            let rc = unsafe {
                CryptProtectData(
                    &input,
                    ptr::null(),
                    &entropy,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out.blob,
                )
            };
            if rc == 0 {
                return Err(Error::ProtectionFailed);
            }
            KeyCiphertext::from_ciphertext(out.bounded(MAX_ENCRYPTED)?.to_vec())
        }
        pub fn open(grant: &InstallationGrant, cipher: &KeyCiphertext) -> Result<Self, Error> {
            if !grant.active {
                return Err(Error::Revoked);
            }
            if cipher.0.is_empty() || cipher.0.len() > MAX_ENCRYPTED {
                return Err(Error::InvalidEnvelope);
            }
            let scope = grant.scope.entropy();
            let input = Blob::input(&cipher.0);
            let entropy = Blob::input(&scope);
            let mut out = DpapiOutput::new(true);
            let rc = unsafe {
                CryptUnprotectData(
                    &input,
                    ptr::null_mut(),
                    &entropy,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out.blob,
                )
            };
            if rc == 0 {
                return Err(Error::ProtectionFailed);
            }
            let plain = out.bounded(KEY_PLAIN_LEN)?;
            if plain.len() != KEY_PLAIN_LEN || &plain[..8] != KEY_MAGIC {
                return Err(Error::InvalidEnvelope);
            }
            if plain[8..40] != scope {
                return Err(Error::WrongScope);
            }
            let mut key = Self {
                scope: grant.scope.clone(),
                key: [0; 32],
            };
            key.key.copy_from_slice(&plain[40..]);
            if key.key == [0; 32] {
                return Err(Error::InvalidEnvelope);
            }
            Ok(key)
        }
        /// Internal native selected-archive identity, never a renderer
        /// account/path. Stable durable epoch is independent of scan epoch.
        #[cfg(feature="experimental-cloud-v4-archive")]
        pub(crate) fn derive_archive_binding(&self,grant:&InstallationGrant,id:[u8;32],epoch:u64)->Result<BindingKey,Error>{
            let enrollment=EnrollmentGrant::reviewed(grant.scope.clone(),id,epoch,true)?;
            self.derive_binding(grant,&enrollment)
        }
        pub fn derive_binding(
            &self,
            grant: &InstallationGrant,
            enrollment: &EnrollmentGrant,
        ) -> Result<BindingKey, Error> {
            self.current(grant)?;
            if !enrollment.active {
                return Err(Error::Revoked);
            }
            if enrollment.installation != grant.scope {
                return Err(Error::WrongScope);
            }
            Ok(BindingKey(binding_hmac(&self.key, enrollment)))
        }
    }

    /// Default-off fixed native storage. Only ciphertext and non-secret
    /// initialization marker ever reach disk. Native caller must hold a
    /// coordinated durable cloud-ownership ledger lock when creating.
    pub mod storage {
        use super::*;
        use crate::apple_archive_bindings::ArchiveGuard;
        use std::{
            fs::{self, File, OpenOptions},
            io::{Read, Write},
            os::windows::{
                fs::{MetadataExt, OpenOptionsExt},
                io::AsRawHandle,
            },
            path::{Component, Path, PathBuf, Prefix},
        };
        const KEY_NAME: &str = "cloud-installation-key.bin";
        const MARKER_NAME: &str = "cloud-installation-key.created";
        const LOCK_NAME: &str = "cloud-installation-key.lock";
        const MARKER: &[u8] = b"IPXKEY-INITIALIZED-V1";
        const REPARSE: u32 = 0x400;
        const OPEN_REPARSE: u32 = 0x00200000;
        const BACKUP_SEMANTICS: u32 = 0x02000000;
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum StorageError {
            UnsafePath,
            Busy,
            Missing,
            Expired,
            RecoveryRequired,
            OwnershipUnconfirmed,
            Protection,
            Io,
        }
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum OwnershipState {
            NoPriorCloudOwnership,
            PriorCloudOwnership,
            Unverified,
        }
        type SResult<T> = Result<T, StorageError>;
        #[repr(C)]
        struct FileId {
            volume: u64,
            id: [u8; 16],
        }
        #[repr(C)]
        struct StandardInfo {
            allocation: i64,
            end: i64,
            links: u32,
            delete_pending: u8,
            directory: u8,
        }
        #[link(name = "Kernel32")]
        unsafe extern "system" {
            fn GetFileInformationByHandleEx(
                h: *mut c_void,
                class: i32,
                info: *mut c_void,
                bytes: u32,
            ) -> i32;
            #[cfg(feature = "experimental-cloud-session-local-candidate")]
            fn SetFileInformationByHandle(
                h: *mut c_void,
                class: i32,
                info: *const c_void,
                bytes: u32,
            ) -> i32;
        }
        fn identity(f: &File) -> SResult<[u8; 24]> {
            let mut i = FileId {
                volume: 0,
                id: [0; 16],
            };
            if unsafe {
                GetFileInformationByHandleEx(
                    f.as_raw_handle(),
                    18,
                    (&mut i as *mut FileId).cast(),
                    std::mem::size_of::<FileId>() as u32,
                )
            } == 0
                || i.volume == 0
                || i.id == [0; 16]
            {
                return Err(StorageError::UnsafePath);
            }
            let mut out = [0; 24];
            out[..8].copy_from_slice(&i.volume.to_le_bytes());
            out[8..].copy_from_slice(&i.id);
            Ok(out)
        }
        fn ordinary_file(f: &File) -> SResult<()> {
            let m = f.metadata().map_err(|_| StorageError::UnsafePath)?;
            if !m.is_file() || m.file_attributes() & REPARSE != 0 {
                return Err(StorageError::UnsafePath);
            }
            let mut i = StandardInfo {
                allocation: 0,
                end: 0,
                links: 0,
                delete_pending: 0,
                directory: 0,
            };
            if unsafe {
                GetFileInformationByHandleEx(
                    f.as_raw_handle(),
                    1,
                    (&mut i as *mut StandardInfo).cast(),
                    std::mem::size_of::<StandardInfo>() as u32,
                )
            } == 0
                || i.links != 1
                || i.delete_pending != 0
                || i.directory != 0
            {
                return Err(StorageError::UnsafePath);
            }
            Ok(())
        }
        fn ordinary_dir(path: &Path) -> SResult<File> {
            let f = OpenOptions::new()
                .access_mode(0x80)
                .share_mode(3)
                .custom_flags(OPEN_REPARSE | BACKUP_SEMANTICS)
                .open(path)
                .map_err(|_| StorageError::UnsafePath)?;
            let m = f.metadata().map_err(|_| StorageError::UnsafePath)?;
            if !m.is_dir() || m.file_attributes() & REPARSE != 0 {
                return Err(StorageError::UnsafePath);
            }
            Ok(f)
        }
        fn ordinary_path(path: &Path) -> bool {
            if !path.is_absolute() {
                return false;
            }
            let mut c = path.components();
            matches!(c.next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
                && matches!(c.next(), Some(Component::RootDir))
                && c.all(|p| matches!(p, Component::Normal(_)))
        }
        fn hold_path(path: &Path) -> SResult<Vec<(PathBuf, File, [u8; 24])>> {
            if !ordinary_path(path) {
                return Err(StorageError::UnsafePath);
            }
            let mut names: Vec<_> = path.ancestors().filter(|p| p.has_root()).collect();
            names.reverse();
            let mut out = Vec::with_capacity(names.len());
            for name in names {
                let f = ordinary_dir(name)?;
                let id = identity(&f)?;
                out.push((name.to_owned(), f, id));
            }
            if out.last().map(|(p, _, _)| p.as_path()) != Some(path) {
                return Err(StorageError::UnsafePath);
            }
            Ok(out)
        }
        fn existing(path: &Path) -> SResult<bool> {
            match fs::symlink_metadata(path) {
                Ok(_) => Ok(true),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(_) => Err(StorageError::UnsafePath),
            }
        }
        fn read_bounded(path: &Path, max: usize) -> SResult<(Vec<u8>, [u8; 24])> {
            let f = OpenOptions::new()
                .read(true)
                .share_mode(1)
                .custom_flags(OPEN_REPARSE)
                .open(path)
                .map_err(|_| StorageError::RecoveryRequired)?;
            ordinary_file(&f)?;
            let id = identity(&f)?;
            let size = f.metadata().map_err(|_| StorageError::Io)?.len();
            if size == 0 || size > max as u64 {
                return Err(StorageError::RecoveryRequired);
            }
            let mut bytes = Vec::with_capacity(size as usize);
            (&f).take((max + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(|_| StorageError::Io)?;
            if bytes.len() as u64 != size || bytes.len() > max || identity(&f)? != id {
                return Err(StorageError::RecoveryRequired);
            }
            ordinary_file(&f)?;
            Ok((bytes, id))
        }
        #[cfg(feature = "experimental-cloud-session-local-candidate")]
        fn read_open_file(f: &File, max: usize) -> SResult<Vec<u8>> {
            ordinary_file(f)?;
            let size = f.metadata().map_err(|_| StorageError::Io)?.len();
            if size == 0 || size > max as u64 {
                return Err(StorageError::RecoveryRequired);
            }
            let mut bytes = Vec::with_capacity(size as usize);
            f.take((max + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(|_| StorageError::Io)?;
            if bytes.len() as u64 != size || bytes.len() > max {
                return Err(StorageError::RecoveryRequired);
            }
            ordinary_file(f)?;
            Ok(bytes)
        }
        fn scoped_name(prefix: &str, id: [u8; 32], suffix: &str) -> SResult<String> {
            if id == [0; 32]
                || !matches!(
                    (prefix, suffix),
                    ("cloud-session-", ".dpapi") | ("cloud-checkpoint-", ".bin")
                )
            {
                return Err(StorageError::UnsafePath);
            }
            Ok(format!(
                "{prefix}{}{suffix}",
                id.iter().map(|b| format!("{b:02x}")).collect::<String>()
            ))
        }
        pub struct InstallationKeyStore {
            config: PathBuf,
            _dirs: Vec<(PathBuf, File, [u8; 24])>,
            guard: ArchiveGuard,
            _instance: File,
            grant: InstallationGrant,
        }
        impl InstallationKeyStore {
            /// Exact trusted native physical installation-data path; config
            /// must already exist, no directory creation or renderer path.
            /// Noncooperating same-user malware/admin remains outside DPAPI's
            /// protection. Complete directory handles prevent ordinary rename/
            /// reparse substitution and the fixed lock serializes instances.
            pub fn open_install_data(data: &Path) -> SResult<Self> {
                let config = data.join("config");
                let dirs = hold_path(&config)?;
                let data_id = dirs
                    .iter()
                    .find(|(p, _, _)| p == data)
                    .map(|(_, _, id)| *id)
                    .ok_or(StorageError::UnsafePath)?;
                let config_id = dirs.last().ok_or(StorageError::UnsafePath)?.2;
                let guard = ArchiveGuard::open(data).map_err(|_| StorageError::UnsafePath)?;
                // Parent directory IDs are verified before deriving purpose.
                let mut h = Sha256::new();
                h.update(b"iPixly physical installation data v1\0");
                h.update(data_id);
                h.update(config_id);
                let scope = InstallationScope::new(h.finalize().into(), 1)
                    .map_err(|_| StorageError::UnsafePath)?;
                let lock = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .share_mode(0)
                    .custom_flags(OPEN_REPARSE)
                    .open(config.join(LOCK_NAME))
                    .map_err(|_| StorageError::Busy)?;
                ordinary_file(&lock)?;
                lock.try_lock().map_err(|_| StorageError::Busy)?;
                let store = Self {
                    config,
                    _dirs: dirs,
                    guard,
                    _instance: lock,
                    grant: InstallationGrant::reviewed(scope, true),
                };
                store.current()?;
                Ok(store)
            }
            pub fn scope(&self) -> InstallationScope {
                self.grant.scope.clone()
            }
            pub fn grant(&self) -> &InstallationGrant {
                &self.grant
            }
            fn current(&self) -> SResult<()> {
                for (p, held, id) in &self._dirs {
                    if identity(held)? != *id || identity(&ordinary_dir(p)?)? != *id {
                        return Err(StorageError::UnsafePath);
                    }
                }
                let guard =
                    ArchiveGuard::open(self.config.parent().ok_or(StorageError::UnsafePath)?)
                        .map_err(|_| StorageError::UnsafePath)?;
                if !self.guard.same_physical_root(&guard) {
                    return Err(StorageError::UnsafePath);
                }
                ordinary_file(&self._instance)?;
                Ok(())
            }
            fn marker_valid(&self) -> SResult<bool> {
                let p = self.config.join(MARKER_NAME);
                if !existing(&p)? {
                    return Ok(false);
                }
                let (bytes, _) = read_bounded(&p, MARKER.len())?;
                if bytes != MARKER {
                    return Err(StorageError::RecoveryRequired);
                }
                Ok(true)
            }
            /// Never creates or regenerates a key. Missing/corrupt marker or
            /// existing key is a recovery blocker, not a new identity.
            pub fn load(&self) -> SResult<InstallationKey> {
                self.current()?;
                let path = self.config.join(KEY_NAME);
                let marker = self.marker_valid()?;
                if !existing(&path)? {
                    return Err(if marker {
                        StorageError::RecoveryRequired
                    } else {
                        StorageError::Missing
                    });
                }
                if !marker {
                    return Err(StorageError::RecoveryRequired);
                }
                let (bytes, _) = read_bounded(&path, MAX_ENCRYPTED)?;
                let cipher = KeyCiphertext::from_ciphertext(bytes)
                    .map_err(|_| StorageError::RecoveryRequired)?;
                let key = InstallationKey::open(&self.grant, &cipher)
                    .map_err(|_| StorageError::RecoveryRequired)?;
                self.current()?;
                Ok(key)
            }
            fn publish_new(&self, name: &str, bytes: &[u8]) -> SResult<()> {
                if !matches!(name, KEY_NAME | MARKER_NAME)
                    || bytes.is_empty()
                    || bytes.len() > MAX_ENCRYPTED
                {
                    return Err(StorageError::UnsafePath);
                }
                self.current()?;
                let target = self.config.join(name);
                if existing(&target)? {
                    return Err(StorageError::RecoveryRequired);
                }
                let mut stage = tempfile::Builder::new()
                    .prefix("cloud-key-")
                    .tempfile_in(&self.config)
                    .map_err(|_| StorageError::Io)?;
                ordinary_file(stage.as_file())?;
                let wanted = identity(stage.as_file())?;
                stage.write_all(bytes).map_err(|_| StorageError::Io)?;
                stage.as_file().sync_all().map_err(|_| StorageError::Io)?;
                self.current()?;
                let file = stage
                    .persist_noclobber(&target)
                    .map_err(|_| StorageError::RecoveryRequired)?;
                if identity(&file)? != wanted {
                    return Err(StorageError::RecoveryRequired);
                }
                ordinary_file(&file)?;
                drop(file);
                let (got, id) = read_bounded(&target, bytes.len())?;
                if id != wanted || got != bytes {
                    return Err(StorageError::RecoveryRequired);
                }
                self.current()?;
                Ok(())
            }
            /// Scoped native ciphertext/cursor replacement only. Caller holds
            /// store instance and authoritative binding ledger lock. Existing
            /// target must be the same ordinary identity verified immediately
            /// before atomic replace; no path from renderer.
            fn publish_scoped(
                &self,
                name: &str,
                bytes: &[u8],
                prior: Option<[u8; 24]>,
            ) -> SResult<()> {
                if bytes.is_empty()
                    || bytes.len() > MAX_ENCRYPTED
                    || name.contains(['/', '\\', ':'])
                {
                    return Err(StorageError::UnsafePath);
                }
                self.current()?;
                let target = self.config.join(name);
                if existing(&target)? != prior.is_some() {
                    return Err(StorageError::RecoveryRequired);
                }
                let mut stage = tempfile::Builder::new()
                    .prefix("cloud-record-")
                    .tempfile_in(&self.config)
                    .map_err(|_| StorageError::Io)?;
                ordinary_file(stage.as_file())?;
                let wanted = identity(stage.as_file())?;
                stage.write_all(bytes).map_err(|_| StorageError::Io)?;
                stage.as_file().sync_all().map_err(|_| StorageError::Io)?;
                self.current()?;
                let file = if let Some(prior_id) = prior {
                    let previous = OpenOptions::new()
                        .read(true)
                        .share_mode(1)
                        .custom_flags(OPEN_REPARSE)
                        .open(&target)
                        .map_err(|_| StorageError::RecoveryRequired)?;
                    ordinary_file(&previous)?;
                    if identity(&previous)? != prior_id {
                        return Err(StorageError::RecoveryRequired);
                    }
                    drop(previous);
                    stage
                        .persist(&target)
                        .map_err(|_| StorageError::RecoveryRequired)?
                } else {
                    stage
                        .persist_noclobber(&target)
                        .map_err(|_| StorageError::RecoveryRequired)?
                };
                ordinary_file(&file)?;
                if identity(&file)? != wanted {
                    return Err(StorageError::RecoveryRequired);
                }
                drop(file);
                let (got, id) = read_bounded(&target, bytes.len())?;
                if got != bytes || id != wanted {
                    return Err(StorageError::RecoveryRequired);
                }
                self.current()
            }
            #[cfg(feature = "experimental-cloud-session-local-candidate")]
            fn session_name(&self, grant: &Grant) -> SResult<String> {
                use super::super::provider_material::local_candidate;
                let id = local_candidate::entropy(grant)
                    .map_err(|_| StorageError::OwnershipUnconfirmed)?;
                scoped_name("cloud-session-", id, ".dpapi")
            }
            /// Grant epoch is the separate durable remembered-session epoch
            /// (not scan epoch or stable V4 enrollment-key epoch). Caller
            /// verifies current account/device/archive/library/zone authority.
            #[cfg(feature = "experimental-cloud-session-local-candidate")]
            pub fn load_local_candidate(
                &self,
                grant: &Grant,
                now: u64,
            ) -> SResult<Option<super::super::provider_material::local_candidate::VerifiedCandidate>>
            {
                use super::super::provider_material::{ProviderSessionCiphertext, local_candidate};
                self.current()?;
                drop(self.load()?);
                let path = self.config.join(self.session_name(grant)?);
                if !existing(&path)? {
                    return Ok(None);
                }
                let (bytes, _) = read_bounded(&path, MAX_ENCRYPTED)?;
                let cipher = ProviderSessionCiphertext::from_ciphertext(bytes)
                    .map_err(|_| StorageError::RecoveryRequired)?;
                let verified =
                    local_candidate::inspect_stored(grant, cipher, now).map_err(|e| {
                        if e == Error::ProtectionFailed {
                            StorageError::Protection
                        } else if e == Error::Expired {
                            StorageError::Expired
                        } else {
                            StorageError::RecoveryRequired
                        }
                    })?;
                self.current()?;
                Ok(Some(verified))
            }
            /// Caller already verified exact child SAVE_RESULT and explicit
            /// remember permission under current native ledger lock. Verify
            /// DPAPI scope/expiry again before ciphertext-only atomic replace.
            #[cfg(feature = "experimental-cloud-session-local-candidate")]
            pub fn persist_local_candidate(
                &self,
                grant: &Grant,
                verified: &super::super::provider_material::local_candidate::VerifiedCandidate,
                now: u64,
                owner_authorized: impl FnOnce() -> bool,
            ) -> SResult<()> {
                use super::super::provider_material::{ProviderSessionCiphertext, local_candidate};
                if !owner_authorized() {
                    return Err(StorageError::OwnershipUnconfirmed);
                }
                self.current()?;
                drop(self.load()?);
                let name = self.session_name(grant)?;
                let path = self.config.join(&name);
                let copy = || {
                    ProviderSessionCiphertext::from_ciphertext(verified.ciphertext().to_vec())
                        .map_err(|_| StorageError::RecoveryRequired)
                };
                let checked = local_candidate::inspect(grant, copy()?, now, verified.expires())
                    .map_err(|e| {
                        if e == Error::ProtectionFailed {
                            StorageError::Protection
                        } else if e == Error::Expired {
                            StorageError::Expired
                        } else {
                            StorageError::RecoveryRequired
                        }
                    })?;
                if checked.ciphertext_sha256() != verified.ciphertext_sha256() {
                    return Err(StorageError::RecoveryRequired);
                }
                let prior = if existing(&path)? {
                    let (bytes, id) = read_bounded(&path, MAX_ENCRYPTED)?;
                    let old = ProviderSessionCiphertext::from_ciphertext(bytes)
                        .map_err(|_| StorageError::RecoveryRequired)?;
                    // Never overwrite an unverified/corrupt foreign file.
                    local_candidate::inspect_retired(grant, old)
                        .map_err(|_| StorageError::RecoveryRequired)?;
                    Some(id)
                } else {
                    None
                };
                self.publish_scoped(&name, checked.ciphertext(), prior)?;
                let reread = self
                    .load_local_candidate(grant, now)?
                    .ok_or(StorageError::RecoveryRequired)?;
                if reread.ciphertext_sha256() != checked.ciphertext_sha256() {
                    return Err(StorageError::RecoveryRequired);
                }
                Ok(())
            }
            /// Explicit owner disconnect only, exact old scoped ciphertext.
            /// Caller advances durable session epoch under ledger lock after
            /// this step; stable enrollment key remains unchanged. Unverified
            /// corruption is retained and old epoch still revoked by caller.
            #[cfg(feature = "experimental-cloud-session-local-candidate")]
            pub fn revoke_local_candidate(
                &self,
                grant: &Grant,
                owner_authorized: impl FnOnce() -> bool,
            ) -> SResult<()> {
                use super::super::provider_material::{ProviderSessionCiphertext, local_candidate};
                if !owner_authorized() {
                    return Err(StorageError::OwnershipUnconfirmed);
                }
                self.current()?;
                drop(self.load()?);
                let path = self.config.join(self.session_name(grant)?);
                if !existing(&path)? {
                    return Ok(());
                }
                let file = OpenOptions::new()
                    .access_mode(0x80000000 | 0x00010000)
                    .share_mode(1)
                    .custom_flags(OPEN_REPARSE)
                    .open(&path)
                    .map_err(|_| StorageError::RecoveryRequired)?;
                let id = identity(&file)?;
                let bytes = read_open_file(&file, MAX_ENCRYPTED)?;
                let cipher = ProviderSessionCiphertext::from_ciphertext(bytes)
                    .map_err(|_| StorageError::RecoveryRequired)?;
                local_candidate::inspect_retired(grant, cipher)
                    .map_err(|_| StorageError::RecoveryRequired)?;
                self.current()?;
                if identity(&file)? != id {
                    return Err(StorageError::RecoveryRequired);
                }
                // FileDispositionInfo: delete the exact held ordinary file,
                // not a path that could be replaced after verification.
                let delete: u8 = 1;
                if unsafe {
                    SetFileInformationByHandle(
                        file.as_raw_handle(),
                        4,
                        (&delete as *const u8).cast(),
                        1,
                    )
                } == 0
                {
                    return Err(StorageError::RecoveryRequired);
                }
                drop(file);
                if existing(&path)? {
                    return Err(StorageError::RecoveryRequired);
                }
                self.current()
            }
            /// Fixed owner-only technical journal; bounded typed records only.
            /// Reuse the exact physical configuration guard and atomic file
            /// publication. Invalid prior data is preserved, not overwritten.
            #[cfg(all(target_pointer_width="64",feature="experimental-cloud-v4-archive"))]
            pub fn append_cloud_journal(&self, entry:crate::cloud_journal::Entry)->SResult<()>{
                use crate::cloud_journal;
                self.current()?;
                let name="cloud-sync-journal.tsv";
                let path=self.config.join(name);
                let prior=if existing(&path)?{Some(read_bounded(&path,cloud_journal::MAX_BYTES)?)}else{None};
                let bytes=cloud_journal::append(prior.as_ref().map(|(b,_)|b.as_slice()),entry)
                    .ok_or(StorageError::RecoveryRequired)?;
                self.publish_scoped(name,&bytes,prior.map(|(_,id)|id))
            }
            /// Checkpoint file scope is a native-selected opaque stable binding
            /// commitment (not session epoch); caller verifies current source
            /// lease. Shape only; factory always revalidates exact HMAC/source and
            /// safe boundary before using rank. Corruption becomes rank zero.
            #[cfg(feature = "experimental-cloud-v4-wire")]
            pub fn load_checkpoint(
                &self,
                scope: [u8; 32],
            ) -> SResult<Option<crate::cloud_owner_wire::v4::Checkpoint>> {
                use crate::cloud_owner_wire::v4::Checkpoint;
                self.current()?;
                drop(self.load()?);
                let path = self
                    .config
                    .join(scoped_name("cloud-checkpoint-", scope, ".bin")?);
                if !existing(&path)? {
                    return Ok(None);
                }
                let bytes = match read_bounded(&path, 172) {
                    Ok((v, _)) => v,
                    Err(StorageError::RecoveryRequired) => return Ok(None),
                    Err(e) => return Err(e),
                };
                let raw: [u8; 172] = match bytes.try_into() {
                    Ok(v) => v,
                    Err(_) => return Ok(None),
                };
                Ok(Checkpoint::from_storage(raw))
            }
            /// Only native factory-settled checkpoint; never renderer bytes.
            /// A new exact checkpoint can replace an ordinary corrupt previous
            /// checkpoint under the same trusted scope lock (nonsecret).
            #[cfg(feature = "experimental-cloud-v4-wire")]
            pub fn persist_checkpoint(
                &self,
                scope: [u8; 32],
                checkpoint: &crate::cloud_owner_wire::v4::Checkpoint,
            ) -> SResult<()> {
                self.current()?;
                drop(self.load()?);
                let name = scoped_name("cloud-checkpoint-", scope, ".bin")?;
                let path = self.config.join(&name);
                let prior = if existing(&path)? {
                    let f = OpenOptions::new()
                        .read(true)
                        .share_mode(1)
                        .custom_flags(OPEN_REPARSE)
                        .open(&path)
                        .map_err(|_| StorageError::UnsafePath)?;
                    ordinary_file(&f)?;
                    Some(identity(&f)?)
                } else {
                    None
                };
                self.publish_scoped(&name, checkpoint.as_bytes(), prior)
            }
            /// Explicit initial-create only. Caller callback must inspect
            /// independently authoritative ledger/registry *under its own
            /// writer lock* while this store lock is held. Unknown/prior
            /// ownership refuses. Marker is durable before key, so a crash
            /// in between demands recovery rather than silent regeneration.
            pub fn create_initial(
                &self,
                ownership: impl FnOnce() -> SResult<OwnershipState>,
            ) -> SResult<InstallationKey> {
                self.current()?;
                if existing(&self.config.join(KEY_NAME))?
                    || existing(&self.config.join(MARKER_NAME))?
                {
                    return Err(StorageError::RecoveryRequired);
                }
                if ownership()? != OwnershipState::NoPriorCloudOwnership {
                    return Err(StorageError::OwnershipUnconfirmed);
                }
                let key =
                    InstallationKey::generate(&self.grant).map_err(|_| StorageError::Protection)?;
                let cipher = key
                    .seal(&self.grant)
                    .map_err(|_| StorageError::Protection)?;
                self.publish_new(MARKER_NAME, MARKER)?;
                self.publish_new(KEY_NAME, cipher.ciphertext())?;
                // Verify actual published ciphertext decrypts under current
                // physical scope; never surface unverified generated key.
                self.load()
            }
        }

        #[cfg(test)]
        mod tests {
            use super::*;
            fn setup() -> (tempfile::TempDir, PathBuf) {
                let dir = tempfile::tempdir().unwrap();
                let data = dir.path().join("installation-data");
                fs::create_dir_all(data.join("config")).unwrap();
                (dir, data)
            }
            #[cfg(feature = "experimental-cloud-v4-wire")]
            #[test]
            fn scoped_checkpoint_atomic_replace_and_corruption_restarts_zero() {
                use crate::cloud_owner_wire::v4::Checkpoint;
                let (_dir, data) = setup();
                let store = InstallationKeyStore::open_install_data(&data).unwrap();
                store
                    .create_initial(|| Ok(OwnershipState::NoPriorCloudOwnership))
                    .unwrap();
                let id = [7; 32];
                let mut raw = [5; 172];
                raw[96..104].copy_from_slice(&65u64.to_le_bytes());
                raw[104..108].copy_from_slice(&64u32.to_le_bytes());
                let c = Checkpoint::from_storage(raw).unwrap();
                assert!(store.load_checkpoint(id).unwrap().is_none());
                store.persist_checkpoint(id, &c).unwrap();
                assert_eq!(store.load_checkpoint(id).unwrap().unwrap().rank(), 64);
                assert!(store.load_checkpoint([8; 32]).unwrap().is_none());
                raw[104..108].copy_from_slice(&65u32.to_le_bytes());
                let c = Checkpoint::from_storage(raw).unwrap();
                store.persist_checkpoint(id, &c).unwrap();
                assert_eq!(store.load_checkpoint(id).unwrap().unwrap().rank(), 65);
                let path = data
                    .join("config")
                    .join(scoped_name("cloud-checkpoint-", id, ".bin").unwrap());
                fs::write(path, b"corrupt").unwrap();
                assert!(store.load_checkpoint(id).unwrap().is_none());
                store.persist_checkpoint(id, &c).unwrap();
                assert_eq!(store.load_checkpoint(id).unwrap().unwrap().rank(), 65);
            }

            #[test]
            fn initial_create_reopen_and_no_silent_regeneration() {
                let (_dir, data) = setup();
                let store = InstallationKeyStore::open_install_data(&data).unwrap();
                assert!(matches!(store.load(), Err(StorageError::Missing)));
                assert!(matches!(
                    store.create_initial(|| Ok(OwnershipState::PriorCloudOwnership)),
                    Err(StorageError::OwnershipUnconfirmed)
                ));
                assert!(matches!(
                    store.create_initial(|| Ok(OwnershipState::Unverified)),
                    Err(StorageError::OwnershipUnconfirmed)
                ));
                assert!(matches!(
                    InstallationKeyStore::open_install_data(&data),
                    Err(StorageError::Busy)
                ));
                let first = store
                    .create_initial(|| Ok(OwnershipState::NoPriorCloudOwnership))
                    .unwrap();
                let enrollment =
                    EnrollmentGrant::reviewed(store.scope(), [2; 32], 1, true).unwrap();
                let before = first.derive_binding(store.grant(), &enrollment).unwrap();
                let raw = fs::read(data.join("config").join(KEY_NAME)).unwrap();
                assert!(!raw.windows(32).any(|w| before.with_key(|v| w == v)));
                assert!(matches!(
                    store.create_initial(|| Ok(OwnershipState::NoPriorCloudOwnership)),
                    Err(StorageError::RecoveryRequired)
                ));
                drop(store);
                let reopen = InstallationKeyStore::open_install_data(&data).unwrap();
                let after = reopen
                    .load()
                    .unwrap()
                    .derive_binding(reopen.grant(), &enrollment)
                    .unwrap();
                before.with_key(|v| after.with_key(|w| assert_eq!(v, w)));
                drop(reopen);
                fs::remove_file(data.join("config").join(KEY_NAME)).unwrap();
                let missing = InstallationKeyStore::open_install_data(&data).unwrap();
                assert!(matches!(
                    missing.load(),
                    Err(StorageError::RecoveryRequired)
                ));
                assert!(matches!(
                    missing.create_initial(|| Ok(OwnershipState::NoPriorCloudOwnership)),
                    Err(StorageError::RecoveryRequired)
                ));
            }
            #[test]
            fn corrupt_key_hardlink_and_other_physical_root_fail_closed() {
                let (_dir, data) = setup();
                let store = InstallationKeyStore::open_install_data(&data).unwrap();
                drop(
                    store
                        .create_initial(|| Ok(OwnershipState::NoPriorCloudOwnership))
                        .unwrap(),
                );
                drop(store);
                let file = data.join("config").join(KEY_NAME);
                let (_other, other) = setup();
                fs::copy(&file, other.join("config").join(KEY_NAME)).unwrap();
                fs::copy(
                    data.join("config").join(MARKER_NAME),
                    other.join("config").join(MARKER_NAME),
                )
                .unwrap();
                let copied = InstallationKeyStore::open_install_data(&other).unwrap();
                assert!(matches!(copied.load(), Err(StorageError::RecoveryRequired)));
                drop(copied);
                let alias = data.join("config").join("key-link");
                fs::hard_link(&file, &alias).unwrap();
                let linked = InstallationKeyStore::open_install_data(&data).unwrap();
                assert!(matches!(linked.load(), Err(StorageError::UnsafePath)));
                drop(linked);
                fs::remove_file(alias).unwrap();
                fs::write(&file, b"corrupt-ciphertext").unwrap();
                let corrupt = InstallationKeyStore::open_install_data(&data).unwrap();
                assert!(matches!(
                    corrupt.load(),
                    Err(StorageError::RecoveryRequired)
                ));
                assert!(matches!(
                    corrupt.create_initial(|| Ok(OwnershipState::NoPriorCloudOwnership)),
                    Err(StorageError::RecoveryRequired)
                ));
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn fixed_hmac_domain_vector_and_distinct_epoch() {
            let s = InstallationScope::new([1; 32], 1).unwrap();
            let g = InstallationGrant::reviewed(s.clone(), true);
            let k = InstallationKey {
                scope: s,
                key: [0x6b; 32],
            };
            let e = EnrollmentGrant::reviewed(g.scope.clone(), [0x62; 32], 7, true).unwrap();
            let actual = k.derive_binding(&g, &e).unwrap();
            let expected = [
                105, 38, 187, 52, 244, 87, 196, 11, 4, 245, 112, 9, 52, 58, 75, 111, 7, 163, 39,
                113, 17, 100, 61, 124, 38, 176, 243, 127, 98, 33, 246, 38,
            ];
            actual.with_key(|v| assert_eq!(*v, expected));
            let later = k
                .derive_binding(
                    &g,
                    &EnrollmentGrant::reviewed(g.scope.clone(), [0x62; 32], 8, true).unwrap(),
                )
                .unwrap();
            actual.with_key(|v| later.with_key(|w| assert_ne!(v, w)));
            let other = k
                .derive_binding(
                    &g,
                    &EnrollmentGrant::reviewed(g.scope.clone(), [0x63; 32], 7, true).unwrap(),
                )
                .unwrap();
            actual.with_key(|v| other.with_key(|w| assert_ne!(v, w)));
            assert!(matches!(
                k.derive_binding(
                    &g,
                    &EnrollmentGrant::reviewed(g.scope.clone(), [0x62; 32], 7, false).unwrap()
                ),
                Err(Error::Revoked)
            ));
        }
        #[test]
        fn actual_current_user_dpapi_key_stays_stable_across_reopen() {
            let scope = InstallationScope::new([1; 32], 1).unwrap();
            let grant = InstallationGrant::reviewed(scope.clone(), true);
            let key = InstallationKey::generate(&grant).unwrap();
            let enrollment =
                EnrollmentGrant::reviewed(grant.scope.clone(), [2; 32], 1, true).unwrap();
            let before = key.derive_binding(&grant, &enrollment).unwrap();
            let wrong_enrollment = EnrollmentGrant::reviewed(
                InstallationScope::new([9; 32], 1).unwrap(),
                [2; 32],
                1,
                true,
            )
            .unwrap();
            assert!(matches!(
                key.derive_binding(&grant, &wrong_enrollment),
                Err(Error::WrongScope)
            ));
            let ciphertext = key.seal(&grant).unwrap();
            assert!(
                !ciphertext
                    .ciphertext()
                    .windows(32)
                    .any(|w| before.with_key(|v| w == v))
            );
            let reopen = InstallationKey::open(
                &grant,
                &KeyCiphertext::from_ciphertext(ciphertext.ciphertext().to_vec()).unwrap(),
            )
            .unwrap();
            let after = reopen.derive_binding(&grant, &enrollment).unwrap();
            before.with_key(|v| after.with_key(|w| assert_eq!(v, w)));
            let wrong =
                InstallationGrant::reviewed(InstallationScope::new([1; 32], 2).unwrap(), true);
            assert!(InstallationKey::open(&wrong, &ciphertext).is_err());
            assert!(matches!(key.seal(&wrong), Err(Error::WrongScope)));
            let revoked = InstallationGrant::reviewed(scope, false);
            assert!(matches!(
                InstallationKey::open(&revoked, &ciphertext),
                Err(Error::Revoked)
            ));
            assert!(matches!(
                key.derive_binding(&revoked, &enrollment),
                Err(Error::Revoked)
            ));
            let mut tampered = ciphertext.ciphertext().to_vec();
            let n = tampered.len() / 2;
            tampered[n] ^= 1;
            assert!(
                InstallationKey::open(&grant, &KeyCiphertext::from_ciphertext(tampered).unwrap())
                    .is_err()
            );
            // Distinct typed ciphertext and DPAPI purpose cannot be confused
            // with the expiring provider session envelope.
            let fixture_grant = super::super::Grant::fixture(
                super::super::Binding::new([3; 32], [4; 32], [5; 32], [6; 32], [7; 32], 1).unwrap(),
                true,
            );
            let session = super::super::SyntheticSession::fixture(90, 200, [8; 32]);
            let session_cipher = super::super::seal(&fixture_grant, &session, 100).unwrap();
            let mistaken =
                KeyCiphertext::from_ciphertext(session_cipher.ciphertext().to_vec()).unwrap();
            assert!(InstallationKey::open(&grant, &mistaken).is_err());
            let mistaken =
                super::super::EncryptedEnvelope::from_ciphertext(ciphertext.ciphertext().to_vec())
                    .unwrap();
            assert!(super::super::open(&fixture_grant, &mistaken, 100).is_err());
            let another = InstallationKey::generate(&grant)
                .unwrap()
                .derive_binding(&grant, &enrollment)
                .unwrap();
            before.with_key(|v| another.with_key(|w| assert_ne!(v, w)));
        }
    }
}

/// Offline-only continuity model. The actual Apple cookie schema and trusted
/// provider-owned handoff are not established. This module cannot sign in,
/// refresh a provider token, persist a real grant, or authorize media access.
/// `Trusted` is a synthetic result, not permission from UI or user input.
pub mod continuity {
    use super::*;
    use std::sync::Arc;

    const RETRY_DELAY: u64 = 60;
    const ATTEMPT_TIMEOUT: u64 = 90;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Status {
        Remembered,
        Validated,
        InFlight,
        RetryAt(u64),
        SignInRequired,
        Revoked,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Outcome {
        Ready,
        Busy,
        RetryAt(u64),
        RequestSignIn,
        SignInAlreadyRequired,
        Revoked,
        WrongGrant,
        Stale,
    }

    /// Result from the *same* trusted app-owned provider session. A production
    /// adapter must obtain these facts from a fresh provider response and exact
    /// library authorization; callers must not manufacture a successful proof.
    pub enum ProviderResult {
        Trusted {
            account: [u8; 32],
            library: [u8; 32],
            zone: [u8; 32],
        },
        ChallengeRequired,
        Rejected,
        Transient,
    }

    /// Owns a decrypted fixed fixture while a validation is in flight. No token
    /// accessor or production provider bridge exists. Dropping releases the
    /// fixture and wipes its token through SyntheticSession::drop.
    pub struct Attempt {
        owner: Arc<()>,
        generation: u64,
        started: u64,
        session: Arc<SyntheticSession>,
    }

    pub enum Begin {
        Validate(Attempt),
        Outcome(Outcome),
    }

    /// A per-binding *in-memory* model. This does not supply real native durable
    /// grant state, storage, rollback protection or cross-process coordination.
    /// A real adapter must apply retirement to its trusted durable state before
    /// reporting it, and recheck actual archive lease/grant before publication.
    pub struct Slot {
        owner: Arc<()>,
        binding: Binding,
        envelope: Option<EncryptedEnvelope>,
        memory: Option<Arc<SyntheticSession>>,
        generation: u64,
        status: Status,
        started: Option<u64>,
    }

    impl Slot {
        pub fn remembered(grant: &Grant, envelope: EncryptedEnvelope) -> Result<Self, Error> {
            if !grant.active {
                return Err(Error::Revoked);
            }
            Ok(Self {
                owner: Arc::new(()),
                binding: grant.binding.clone(),
                envelope: Some(envelope),
                memory: None,
                generation: 0,
                status: Status::Remembered,
                started: None,
            })
        }
        /// Phase-one fixture: a completed app-owned interactive login creates
        /// one in-memory context, never a plaintext file or encrypted restart
        /// record. No real provider context can be passed to this fixture API.
        pub fn in_memory_after_sign_in(
            grant: &Grant,
            session: SyntheticSession,
            now: u64,
            result: ProviderResult,
        ) -> Result<Self, Outcome> {
            if !grant.active {
                return Err(Outcome::Revoked);
            }
            if session.validate(now).is_err() {
                return Err(Outcome::RequestSignIn);
            }
            match result {
                ProviderResult::Trusted {
                    account,
                    library,
                    zone,
                } if account == grant.binding.account
                    && library == grant.binding.library
                    && zone == grant.binding.zone => {}
                _ => return Err(Outcome::RequestSignIn),
            }
            Ok(Self {
                owner: Arc::new(()),
                binding: grant.binding.clone(),
                envelope: None,
                memory: Some(Arc::new(session)),
                generation: 0,
                status: Status::Validated,
                started: None,
            })
        }
        pub fn status(&self) -> Status {
            self.status
        }
        fn stop(&mut self, status: Status) {
            self.envelope = None;
            self.memory = None;
            self.started = None;
            self.status = status;
        }
        fn checked_grant(&mut self, grant: &Grant) -> Result<(), Outcome> {
            // A mismatched grant must not retire another archive's envelope.
            if self.binding != grant.binding {
                return Err(Outcome::WrongGrant);
            }
            if !grant.active || self.status == Status::Revoked {
                self.stop(Status::Revoked);
                return Err(Outcome::Revoked);
            }
            Ok(())
        }
        fn require_sign_in(&mut self) -> Outcome {
            if self.status == Status::SignInRequired {
                return Outcome::SignInAlreadyRequired;
            }
            self.stop(Status::SignInRequired);
            Outcome::RequestSignIn
        }
        pub fn begin(&mut self, grant: &Grant, now: u64) -> Begin {
            if let Err(outcome) = self.checked_grant(grant) {
                return Begin::Outcome(outcome);
            }
            match self.status {
                Status::SignInRequired => return Begin::Outcome(Outcome::SignInAlreadyRequired),
                Status::RetryAt(at) if now < at => return Begin::Outcome(Outcome::RetryAt(at)),
                Status::InFlight
                    if self
                        .started
                        .is_some_and(|start| now < start || now - start < ATTEMPT_TIMEOUT) =>
                {
                    return Begin::Outcome(Outcome::Busy);
                }
                _ => {}
            }
            let session = if let Some(memory) = self.memory.as_ref() {
                if memory.validate(now).is_err() {
                    return Begin::Outcome(self.require_sign_in());
                }
                memory.clone()
            } else if let Some(envelope) = self.envelope.as_ref() {
                match open(grant, envelope, now) {
                    Ok(session) => Arc::new(session),
                    Err(_) => return Begin::Outcome(self.require_sign_in()),
                }
            } else {
                return Begin::Outcome(self.require_sign_in());
            };
            let Some(next) = self.generation.checked_add(1) else {
                return Begin::Outcome(self.require_sign_in());
            };
            self.generation = next;
            self.started = Some(now);
            self.status = Status::InFlight;
            Begin::Validate(Attempt {
                owner: self.owner.clone(),
                generation: next,
                started: now,
                session,
            })
        }
        /// Call after provider validation completes, using freshly trusted grant
        /// and time. A callback from an older/replaced slot or epoch is stale.
        pub fn complete(
            &mut self,
            grant: &Grant,
            now: u64,
            attempt: Attempt,
            result: ProviderResult,
        ) -> Outcome {
            if let Err(outcome) = self.checked_grant(grant) {
                return outcome;
            }
            if !Arc::ptr_eq(&attempt.owner, &self.owner)
                || self.generation != attempt.generation
                || self.status != Status::InFlight
                || self.started != Some(attempt.started)
                || now < attempt.started
                || now - attempt.started >= ATTEMPT_TIMEOUT
            {
                return Outcome::Stale;
            }
            self.started = None;
            if attempt.session.validate(now).is_err() {
                return self.require_sign_in();
            }
            match result {
                ProviderResult::Trusted {
                    account,
                    library,
                    zone,
                } if account == self.binding.account
                    && library == self.binding.library
                    && zone == self.binding.zone =>
                {
                    self.status = Status::Validated;
                    Outcome::Ready
                }
                ProviderResult::Transient => {
                    let at = now.saturating_add(RETRY_DELAY);
                    self.status = Status::RetryAt(at);
                    Outcome::RetryAt(at)
                }
                // Provider rejection, challenge, or identity mismatch never
                // loops through passwords or silently grants another archive.
                _ => self.require_sign_in(),
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn binding() -> Binding {
        Binding::new([1; 32], [2; 32], [3; 32], [4; 32], [5; 32], 1).unwrap()
    }
    fn grant() -> Grant {
        Grant::fixture(binding(), true)
    }
    fn session() -> SyntheticSession {
        SyntheticSession::fixture(100, 200, [0x71; 32])
    }
    #[test]
    fn current_user_encrypted_file_round_trip_only_ciphertext() {
        let envelope = seal(&grant(), &session(), 110).unwrap();
        // Only a synthetic temp file, no app data path or credential store.
        let dir = tempfile::tempdir().unwrap();
        let mut tmp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        tmp.write_all(envelope.ciphertext()).unwrap();
        tmp.as_file().sync_all().unwrap();
        let target = dir.path().join("fixture.enc");
        tmp.persist_noclobber(&target).unwrap();
        let data = std::fs::read(&target).unwrap();
        for marker in [[0x71; 32], [1; 32], [2; 32], [3; 32], [4; 32], [5; 32]] {
            assert!(!data.windows(marker.len()).any(|x| x == marker));
        }
        assert!(!data.windows(MAGIC.len()).any(|x| x == MAGIC));
        let reopened = EncryptedEnvelope::from_ciphertext(data).unwrap();
        let restored = open(&grant(), &reopened, 120).unwrap();
        assert!(restored.token == [0x71; 32]);
        assert_eq!((restored.issued, restored.expires), (100, 200));
    }
    #[test]
    fn wrong_scope_epoch_revocation_and_expiry_fail_closed() {
        let envelope = seal(&grant(), &session(), 110).unwrap();
        for b in [
            Binding::new([9; 32], [2; 32], [3; 32], [4; 32], [5; 32], 1).unwrap(),
            Binding::new([1; 32], [9; 32], [3; 32], [4; 32], [5; 32], 1).unwrap(),
            Binding::new([1; 32], [2; 32], [9; 32], [4; 32], [5; 32], 1).unwrap(),
            Binding::new([1; 32], [2; 32], [3; 32], [9; 32], [5; 32], 1).unwrap(),
            Binding::new([1; 32], [2; 32], [3; 32], [4; 32], [9; 32], 1).unwrap(),
            Binding::new([1; 32], [2; 32], [3; 32], [4; 32], [5; 32], 2).unwrap(),
        ] {
            assert!(open(&Grant::fixture(b, true), &envelope, 120).is_err());
        }
        assert!(matches!(
            open(&Grant::fixture(binding(), false), &envelope, 120),
            Err(Error::Revoked)
        ));
        assert!(matches!(
            seal(&Grant::fixture(binding(), false), &session(), 120),
            Err(Error::Revoked)
        ));
        assert!(matches!(
            open(&grant(), &envelope, 200),
            Err(Error::Expired)
        ));
        assert!(matches!(open(&grant(), &envelope, 99), Err(Error::Expired)));
        assert!(matches!(
            seal(&grant(), &session(), 200),
            Err(Error::Expired)
        ));
    }
    #[test]
    fn invalid_fixture_and_tampering_fail_closed() {
        assert!(Binding::new([0; 32], [2; 32], [3; 32], [4; 32], [5; 32], 1).is_err());
        assert!(Binding::new([1; 32], [2; 32], [3; 32], [4; 32], [5; 32], 0).is_err());
        assert!(
            seal(
                &grant(),
                &SyntheticSession::fixture(100, 100, [0x71; 32]),
                100
            )
            .is_err()
        );
        assert!(seal(&grant(), &SyntheticSession::fixture(100, 200, [0; 32]), 110).is_err());
        assert!(EncryptedEnvelope::from_ciphertext(vec![]).is_err());
        assert!(EncryptedEnvelope::from_ciphertext(vec![0; MAX_ENCRYPTED + 1]).is_err());
        let envelope = seal(&grant(), &session(), 110).unwrap();
        let mut changed = envelope.ciphertext().to_vec();
        let mid = changed.len() / 2;
        changed[mid] ^= 0x80;
        assert!(
            open(
                &grant(),
                &EncryptedEnvelope::from_ciphertext(changed).unwrap(),
                120
            )
            .is_err()
        );
        let short = envelope.ciphertext()[..8].to_vec();
        assert!(
            open(
                &grant(),
                &EncryptedEnvelope::from_ciphertext(short).unwrap(),
                120
            )
            .is_err()
        );
    }
    use continuity::{Begin, Outcome, ProviderResult, Slot, Status};
    fn trusted_fixture() -> ProviderResult {
        ProviderResult::Trusted {
            account: [1; 32],
            library: [4; 32],
            zone: [5; 32],
        }
    }
    fn remembered_fixture() -> Slot {
        let g = grant();
        Slot::remembered(&g, seal(&g, &session(), 110).unwrap()).unwrap()
    }
    fn attempt(slot: &mut Slot, now: u64) -> continuity::Attempt {
        match slot.begin(&grant(), now) {
            Begin::Validate(a) => a,
            _ => panic!("expected synthetic validation"),
        }
    }
    #[test]
    fn continuity_reopens_encrypted_session_and_validates_without_new_login() {
        let g = grant();
        let envelope = seal(&g, &session(), 110).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut tmp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        tmp.write_all(envelope.ciphertext()).unwrap();
        tmp.as_file().sync_all().unwrap();
        let path = dir.path().join("fixture.enc");
        tmp.persist_noclobber(&path).unwrap();
        drop(envelope);
        for now in [120, 140] {
            let encrypted =
                EncryptedEnvelope::from_ciphertext(std::fs::read(&path).unwrap()).unwrap();
            let mut slot = Slot::remembered(&g, encrypted).unwrap();
            let a = attempt(&mut slot, now);
            assert_eq!(
                slot.complete(&g, now + 1, a, trusted_fixture()),
                Outcome::Ready
            );
            assert_eq!(slot.status(), Status::Validated);
        }
    }
    #[test]
    fn continuity_transient_keeps_envelope_retries_then_recovers() {
        let mut slot = remembered_fixture();
        let a = attempt(&mut slot, 120);
        assert!(matches!(
            slot.begin(&grant(), 121),
            Begin::Outcome(Outcome::Busy)
        ));
        assert_eq!(
            slot.complete(&grant(), 121, a, ProviderResult::Transient),
            Outcome::RetryAt(181)
        );
        assert!(matches!(
            slot.begin(&grant(), 150),
            Begin::Outcome(Outcome::RetryAt(181))
        ));
        let a = attempt(&mut slot, 181);
        assert_eq!(
            slot.complete(&grant(), 182, a, trusted_fixture()),
            Outcome::Ready
        );
    }
    #[test]
    fn continuity_rejected_challenge_wrong_provider_and_expiry_prompt_once() {
        for result in [
            ProviderResult::Rejected,
            ProviderResult::ChallengeRequired,
            ProviderResult::Trusted {
                account: [9; 32],
                library: [4; 32],
                zone: [5; 32],
            },
            ProviderResult::Trusted {
                account: [1; 32],
                library: [9; 32],
                zone: [5; 32],
            },
            ProviderResult::Trusted {
                account: [1; 32],
                library: [4; 32],
                zone: [9; 32],
            },
        ] {
            let mut slot = remembered_fixture();
            let a = attempt(&mut slot, 120);
            assert_eq!(
                slot.complete(&grant(), 121, a, result),
                Outcome::RequestSignIn
            );
            assert_eq!(slot.status(), Status::SignInRequired);
            assert!(matches!(
                slot.begin(&grant(), 122),
                Begin::Outcome(Outcome::SignInAlreadyRequired)
            ));
        }
        let mut expired = remembered_fixture();
        assert!(matches!(
            expired.begin(&grant(), 200),
            Begin::Outcome(Outcome::RequestSignIn)
        ));
        assert!(matches!(
            expired.begin(&grant(), 201),
            Begin::Outcome(Outcome::SignInAlreadyRequired)
        ));
    }
    #[test]
    fn continuity_wrong_grant_old_slot_and_revocation_fail_closed() {
        let mut first = remembered_fixture();
        let mut second = remembered_fixture();
        let a = attempt(&mut first, 120);
        let b = attempt(&mut second, 120);
        let wrong = Grant::fixture(
            Binding::new([1; 32], [2; 32], [9; 32], [4; 32], [5; 32], 1).unwrap(),
            true,
        );
        assert!(matches!(
            second.begin(&wrong, 121),
            Begin::Outcome(Outcome::WrongGrant)
        ));
        assert_eq!(
            second.complete(&grant(), 121, a, trusted_fixture()),
            Outcome::Stale
        );
        assert_eq!(
            second.complete(&grant(), 121, b, trusted_fixture()),
            Outcome::Ready
        );
        let revoked = Grant::fixture(binding(), false);
        let mut slot = remembered_fixture();
        let a = attempt(&mut slot, 120);
        assert_eq!(
            slot.complete(&revoked, 121, a, trusted_fixture()),
            Outcome::Revoked
        );
        assert!(matches!(
            slot.begin(&grant(), 122),
            Begin::Outcome(Outcome::Revoked)
        ));
    }
    #[test]
    fn continuity_expiry_or_timeout_while_validation_is_in_flight() {
        let mut slot = remembered_fixture();
        let a = attempt(&mut slot, 190);
        assert_eq!(
            slot.complete(&grant(), 200, a, trusted_fixture()),
            Outcome::RequestSignIn
        );
        let g = grant();
        let long = SyntheticSession::fixture(100, 1000, [0x71; 32]);
        let mut slot = Slot::remembered(&g, seal(&g, &long, 110).unwrap()).unwrap();
        let old = attempt(&mut slot, 120);
        let new = attempt(&mut slot, 210);
        assert_eq!(
            slot.complete(&g, 211, old, trusted_fixture()),
            Outcome::Stale
        );
        assert_eq!(
            slot.complete(&g, 211, new, trusted_fixture()),
            Outcome::Ready
        );
    }
    #[test]
    fn same_process_fixture_one_sign_in_multiple_operations_without_disk_or_token_handoff() {
        let g = grant();
        let mut slot =
            Slot::in_memory_after_sign_in(&g, session(), 110, trusted_fixture()).unwrap();
        for now in [120, 130, 140] {
            let a = attempt(&mut slot, now);
            assert_eq!(
                slot.complete(&g, now + 1, a, trusted_fixture()),
                Outcome::Ready
            );
        }
        let a = attempt(&mut slot, 150);
        assert_eq!(
            slot.complete(&g, 151, a, ProviderResult::ChallengeRequired),
            Outcome::RequestSignIn
        );
        assert!(matches!(
            slot.begin(&g, 152),
            Begin::Outcome(Outcome::SignInAlreadyRequired)
        ));
        assert!(matches!(
            Slot::in_memory_after_sign_in(
                &g,
                session(),
                110,
                ProviderResult::Trusted {
                    account: [9; 32],
                    library: [4; 32],
                    zone: [5; 32]
                }
            ),
            Err(Outcome::RequestSignIn)
        ));
    }
}
