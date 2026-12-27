# Native cloud V4 wire and bounded stage gate (disabled)

This candidate extends the existing native private inherited pipe/owned Windows
Job mechanism, not the renderer. V3 is unchanged. Both
experimental-cloud-v4-wire and experimental-cloud-v4-factory are off by
default. The distinct V4 active package pin is deliberately None, so a V3
package, unreviewed runtime, environment flag or renderer message cannot
launch V4. No V4 app command, login, network request, archive write or
installation is included in this candidate.

## Protocol

Existing IPX1 header, version 4, fixed little-endian lengths, independent
monotonic sequence per direction. Maximum 4096-byte frame, 512 frames and
256KiB wire data per direction. HELLO carries operation nonce[32],
epoch u64, native **derived binding key**[32] (never the installation
master secret). Existing exact held-child PID ACK and owner-modal
authentication types are retained. No V4 key/secret in renderer/argv/log;
temporary HELLO buffer and retained grant key are overwritten on release.

| Type | Direction | Fixed body |
|---|---|---|
| 20 SOURCE | parent | empty |
| 21 SOURCE_SCOPE | child | account/library/zone opaque HMAC[32] each, count u64 |
| 22 PAGE | parent | empty (no caller rank/query/URL) |
| 23 PAGE_HEADER | child | start rank u32, asset rows u16, ticket count u16, finality u8 (more=1/complete=2/budget=3), 3 zero |
| 24 TICKET | child | token, asset, master, generation, signed URL grant commitments[32] each; size u64, role u8, UTI u8, 2 zero |
| 25 SKIP | parent | current token[32], native independently reverified local SHA[32] |
| 30 DEFER | parent | token[32], reason u8 (unsupported=1/not exact phone scope=2/unavailable=3), 3 zero |
| 27 FETCH | parent | current token[32] only |
| 28 FETCH_PROOF | child | token[32], size u64, worker-reported local SHA[32], same signed URL grant[32] |
| 29 COMMIT | parent | token[32], exact native verified and durably published local SHA[32] |
| 26 RECEIPT_ACK | child | token[32], decision u8 (saved skip=1/defer=2/committed=3), 3 zero |
| 14 CLOSE | parent | empty; existing exact clean-close RESULT and held child exit zero |

Roles: still=1, video=2, Live motion=3. UTI: JPEG=1, PNG=2, HEIC=3,
HEIF=4, QuickTime=5. Size 1..32GiB; role/UTI exact agreement.
Four pages max, 16 logical assets / 32 resource tickets per page,
128 resources max in one owned Job. Child advances CPLAsset rank;
parent validates exact rank, terminal count and bounded budget. Zero
count requires one empty complete page, then close. Nonterminal empty,
duplicate session token, repeated logical asset across pages, conflicting
primary/motion group, wrong role, lengths, sequence or reserved bytes
terminate the owned worker. Every current ticket must settle/ACK before
another page. A still and motion must share exact logical asset/master
and never silently group by filename. Scope commitments, tokens and media
identity never become renderer data.

Known provider refusals use exact existing RESULT enum: SOURCE 3/9/37,
PAGE 3/9/42, FETCH 3/4/10. No claim of expired authentication or a precise
network cause from generic provider refusal. Transport, stale/cancel,
protocol, source/page/fetch refusal, native verification and local disk
are distinct fixed classifications. Unknown result fails closed. FETCH
failure is terminal (no later ACK with potentially partial child output).
No signed URL refresh in this first wire; exact refreshed grant support
needs its own acceptance path.

## Native stage and writer handoff

The factory is the same exact held native process/Job/read-write pipe and
AppContainer with 300s hard total lifetime, not a new launcher or IPC.
V4 has its own fixed future entry multi_original_wire_v4.py and distinct
reviewed package pin. No live pin is present here. Only one fixed output
one-original.stage at a time: held output directory identity, no reparse,
ordinary file, single hardlink, same volume, READ+DELETE handle with
share-read only, no extra output. Scratch free space >= requested size +
64MiB checked before GET; native writer independently reserves target
archive. Parent streams independent SHA/size/EOF in 64KiB chunks with
cancel/deadline, not RAM allocation proportional to file, up to 32GiB
wire cap. Actual synthetic test above V3 size (17MiB), not a real 32GiB
transfer or speed proof. Provider role/MIME/container proof is separate.

Internal crate-only writer contract authorizes exact source and current
ticket before GET, independently reverifies any prior local receipt, or
defers; only after independently held verified stage does writer durably
publish under authenticated-transport provenance. It returns exact local
SHA. Then parent retires only that exact held stage (handle-based,
no path reopen) and verifies empty output before sending COMMIT. If ACK
is lost, durable archive history is authoritative on next session.
No automatic delete of interrupted/unverified output; failed real stage
requires separate safe retirement/recovery. Successful clean close may
remove only exact empty output and existing reviewed runtime scratch.
V3 retains its previous local proof behavior.

Counters: logical scanned assets, planned resources, skipped_saved
(native verified prior receipt), deferred (unsupported/scope/unavailable),
reported_staged (worker claim), staged (independently held SHA verified),
committed (durable writer commit followed by ACK), failed, bytes per
reported/staged/committed level. Enumeration complete only after terminal
count and clean close; not the same as full archive success.

## Required gates before user activation

* Separately reviewed immutable V4 runtime tree, corresponding provider
  broker and native factory pin; verify real child entry without credentials (test-only proof below passed).
* Real durable native writer adapter: exact account/library/zone,
  device/physical archive/grant/epoch, complete phone roster or explicit
  cloud-only owner binding, exact role/identity, no fabricated UUID.
  The private crate-only trait supplied here has no live implementation.
  A provider-reported SHA is not independent Apple-original equality;
  use authenticated transport proof tier only.
* Native session key persistence separate; no cookie extraction, renderer
  credentials, or claim permanent login. 2FA remains actual owner flow.
* Durable skip reverify, idempotent per-file publication, resume/pagination
  beyond one bounded 4-page/300s Job, disk/cancel/network recovery and
  real acceptance on still/video/Live. Existing V3 one-original proof remains
  the only actual user-confirmed transfer; V4 resource transfer remains synthetic.

## Verified native test-only acceptance

Exact reviewed candidate package tree 80d7121305f70b45c568366474b4c7cfb001b9c3e3d03c0d013e4c1b62320144, directories eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b, 2160 files / 206 directories / 45,745,165 bytes. Test-only pin launches the exact V4 entry in the existing native Job/AppContainer with **zero network capabilities**, performs only private HELLO+PID and waits for the first native credential prompt, cancels without sending any input. Exact temporary profile, runtime and empty output cleanup asserted. Actual test passed 1/1 in 2.72s. No Apple account/network/download was opened; production V4 pin remains None.

Focused core test command: cargo test --release --offline --locked -p ipixly-core --features experimental-cloud-v4-factory cloud_ (26 passed, 8 intentionally ignored). Explicit zero-cap test: cargo test --release --offline --locked -p ipixly-core --features experimental-cloud-v4-factory --lib -- --ignored --exact cloud_worker_factory::native::v4_zero_cap_first_prompt_only (reviewed exact runtime and ordinary owner temp base required). Independent held 17MiB synthetic stage hash/hardlink/write denial/retirement passed; actual multi-file child staging not yet proved, no separate pinned V4 synthetic stage child package.

## Restart-safe continuation (feature off)
Frames 31/32/33 extend only V4; V3 is unchanged. A checkpoint is exactly
172 bytes: three account/library/zone HMAC commitments, observed count u64 LE,
next rank u32 LE, last-asset boundary HMAC and checkpoint HMAC. The native
API accepts only typed checkpoint storage under the same reviewed device,
physical archive, grant/epoch and derived binding key. Prior complete or
wrong count/scope/MAC starts a new rank-0 audit; a valid incomplete checkpoint
is offered once after authorized SOURCE and before PAGE. The provider must
re-read/revalidate the last asset at rank-1, including exact master,
generation, all ordered roles/size/UTI. A stale boundary returns explicit
rank-0 restart; transport failure aborts, not silently skips. The native
independently recomputes the HMAC of the final contiguous group from tickets
and verifies frame 33 only after the last valid ACK. No checkpoint is created
for an empty page or a torn/incomplete page. The storage owner may copy the
last verified checkpoint atomically with its own binding and sweep receipts,
before asking for another page/job. It must not accept renderer bytes or
persist transient provider plans/tickets. A failed write replays the old
checkpoint; native durable receipt SHA checking makes replay idempotent.

Progress next_rank is the last completely settled checkpoint rank;
scanned_assets, committed and other resource counters are local to this
operation. resumed_from and restarted explicitly distinguish sessions.
reached_provider_end is an enumeration end observation, not an Apple global
snapshot guarantee. A resumed operation does not set enumeration_complete:
same count plus one boundary cannot prove all other ranks remained stable.
The scheduler must aggregate unique opaque asset/role receipts across the
sweep, then schedule another audit after reaching end; no claim that deferred
or never-enumerated originals are archived. A complete checkpoint is not
resumed at count (the next audit starts at rank zero). Storage/CAS and
cross-operation sweep ledger are not wired here. No actual account or
physical archive access.

Provider checkpoint package (review-only replacement for earlier V4):
2160 files, 206 directories, 45750155 bytes; tree
dbb3d250cbd6dd74f73a44bac68e249746732bff52af5344e6cab3c1f4b0541a;
directories eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b;
manifest 9ade33e0f16bfc30f3477cd6bee66cfeeada7ca42bdbc9de58ed788649c9577a.
The production native V4 pin stays None; only test-only exact prompt fixture
pin is updated. No download/install/login. Previous V3 pin unchanged.


## Remembered-session extension (separate feature off)
The private V4 session-wire feature accepts only fixed frames 34--39. SAVE
(34) supplies native remembered-binding DPAPI entropy after a fully settled
terminal page/window and explicit owner authorization. SAVE_RESULT (35) is
48 bytes (status 1 ready, 2 refused, 3 reauthentication required, 4 unavailable;
three zero reserved bytes, u32 LE length, u64 LE UTC expiry, 32-byte SHA).
Refusal statuses carry zero metadata and no chunks; a successful result
carries 1--16384 opaque DPAPI bytes, expiry later than native current time
and before 2100, nonzero SHA, via exactly ordered SESSION_CHUNK (36) frames
(index/count u16 LE; 4092 bytes except final 1--4092). Worker result is a
claim only; inspect exact DPAPI scope/plaintext schema/expiry with native
current grant before storing it; a malformed claim cannot advance/archive.

RESTORE_BEGIN (37) follows private HELLO/held-child ACK instead of normal
SIGN_IN: exact expected account/library/zone commitments, native remembered
binding entropy, same length/expiry/SHA; RESTORE_CHUNK (38) same canonical
bounded chunks. RESTORE_RESULT (39) is four bytes, status + three zeros.
Refusal, expired/revoked/invalid storage or malformed result never prompts
for a password or falls back to SIGN_IN on this worker: terminate it and
require a separate explicit owner action if reauthentication is necessary.
Ready is not authority until the next SOURCE is exactly the expected scope
and the native archive writer approves it; page requests cannot bypass
this gate. Ciphertext checksum is not server-auth proof. No raw cookie,
password, token, path, account ID or ciphertext is a renderer DTO.
Default V3/V4 wire behavior unchanged when extension is disabled; production
V4 pin remains None. Native DPAPI storage and minimized profile are separate
reviewed components; this wire is not a real-account persistence claim.
