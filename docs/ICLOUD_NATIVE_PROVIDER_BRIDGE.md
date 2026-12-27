# Native private IPC and exact pinned provider bridge (feature OFF)

Isolated base IPC proof 81b1c8a + actual pinned provider worker 891367a.
No real account, credentials, media, network, installation, production
launcher, or application activation in this work. All source gates OFF.
Actual integrated mock tests use the audited memory-only PyiCloudService
normal SRP/trusted-device 2FA, patched prepared send, same authenticated
Session throughout bounded metadata schedule, one exact selected still,
sterile CDN GET and full range/length/SHA checks. Existing password filter
retention fix retained.

## Concrete bridge

provider_ipc_child.py receives private HELLO grant from reviewed parent,
ACK exact op32+PID, requires typed SIGN_IN. NativePromptReader exclusively
owns prompt frames during authentication: one combined LOGIN modal frame
(account/password) and at most one Apple-required code frame. Existing
stricter account <=254/password<=256 UTF16 units enforced, no truncation.
Uses same owner_authenticated pipeline with internal exact reader instead
of legacy console; reader closes before authenticated task loop starts;
password reference dropped immediately after one handoff, 2FA code local
deleted, post-auth password provider hard-refused, no password filter
constructed. No arbitrary credentials from renderer/CLI/env, no browser
cookies or persistent token export. Python immutable memory cannot be
guaranteed erased.

Wire Grant exact op32/epoch/filename/size/UTC minute/SHA binds native
worker and reference; no endpoint/rank/path credentials from commands.
COUNT -> VALIDATE -> FETCH -> CLOSE once; same provider session for
exact index/count/list prepared grants, one sterile approved CDN GET
for verified selected original. No regrant, broad enumeration, repeat
auth or automatic retry. Wrong order, stale grant and failures refuse;
blocked one-shot schedule can only close. Cancel before login or code
aborts auth; cancel after auth closes session; native parent independent
Job watchdog must stop unresponsive child. Actual provider worker loop
clears cookies/session_data before close result; parent waits exact
process exit before declaring completion.

IPC V1 wire unchanged: 16-byte header <4sBBHII>,
IPX1/version1/type/reserved0/seq/length<=4096, per-direction max64
frames/65536 bytes. HELLO <32sQIQ32sH> + ASCII filename;
ACK <32sI> op ID + actual PID; LOGIN_SECRET <HH> UTF16 unit counts
+ exact UTF16LE; CODE_SECRET 12 bytes six ASCII digit UTF16LE; prompt
1=LOGIN,2=CODE. RESULT <BBBBIQQ> 24 bytes with finite enums/flags,
no raw data. Phase IDs 1..14 unchanged; 15..111 appended exact
provider finite details. ICLOUD_NATIVE_PROVIDER_WIRE_ENUMS.json is
machine-readable stable map. Parent refuses unknown types/IDs.

## Parent output proof

Actual worker writes only one-original.stage to fresh parent-held output
dir, not archive; wire VERIFIED reports expected numeric bytes, not data.
Parent verifies exact close result + child exit0, WireRetainedProof
requires exactly the one stage file, opens held exact file, checks
length + independent owner SHA, retains handle to prevent replacement.
No child aggregate.json required. Parent may retain first proof in
controlled scratch, and only separately rechecked binding/epoch/physical
archive/writer lease + Store no-clobber can authorize publication.
Unknown extra files, wrong close/exit/hash refused and preserved.
Synthetic actual held-file test passed; integrated provider mock validated
stage invocation, no actual owner media saved.

## Minimal reviewed packaging and first actual acceptance (not executed)

1. Exact audit/native-provider-bridge-manifest.json pins 15 child files
   and 4 parent build source files; native_provider_bridge_package.py
   verifies exact pinned list and can construct a DISABLED review runtime
   only under isolated BASE/provider-ipc-review-<random32>/runtime,
   held ancestors, no overwrite. Requires exact audited PSF ZIP SHA
   52b9775f... and all 35 wheelhouse items from prior audited artifact
   inventory; large artifacts deliberately not copied here (only exact
   pinned Python and prepared test imports). Reconstruct from authorized
   known artifacts, verify every hash; no network or pip execution.
   Source manifest test passed; full package build not run.
2. Real parent launcher must combine already-proven exact inherited
   anonymous handles + one-process Job/identity/cleanup with existing
   AppContainer sole internetClient capability and exact verified runtime
   (separate combined review); native Win32 owner-only modal from
   Rust/Tauri feature-OFF code supplies borrowed UTF16 buffers.
   Parent checks current binding, selected owner reference, epoch and
   physical archive, explicit consent, confirms exact child PID/image/
   SID/Job before resume. Child main contract: provider_ipc_child.py
   --reviewed-native-child <readhandle> <writehandle> <fixed-output>;
   output exact sibling of runtime under own provider-ipc-live-...
   scratch. Handle numbers and parent-owned path only; no credentials
   argv/env. No actual app launcher provided by this patch.
3. Separate approved activation of named source gates after native
   package/integration review: LIVE_NATIVE_PROVIDER_IPC_ENABLED
   (provider_ipc_child), LIVE_PROVIDER_WORKER_ENABLED (provider_worker),
   LIVE_NATIVE_INPUT_ENABLED (worker_native_input), LIVE_METADATA_ENABLED
   (metadata_probe), ONE_ORIGINAL_ENABLED (one_original). Re-pin exact
   manifests/build/runtime; keep old TRIAL_ACTIVATED and
   ONE_ORIGINAL_RUNNER_ENABLED false and synthetic LIVE_IPC_ENABLED /
   LIVE_PROVIDER_CHILD_ENABLED false. No general cloud import, password
   persistence, reconnect or profile-wide photo access.
4. Owner explicitly selects one visible ordinary original and provides
   exact official unmodified reference (name/size/minute with proven
   zone/SHA), confirms one scoped native app trial. Native modal owns
   login/2FA; one auth, count, exact rank0 only, independent SHA/size,
   verified stage retained. Stop upon mismatch, unknown CDN/partial,
   failed auth/revocation. No broader listing or retry. Actual physical
   acceptance unproven; no launch tonight or changes to installed app.

## Evidence

95 offline tests passed: 8 new actual-provider native bridge tests
including fully mocked SRP/2FA private prompt flow with zero console
inputs, same metadata Session and independent sterile GET, exact
range/SHA stage invocation, duplicate/order refusal, cancel at login
before HTTP and code before metadata, strict provider lengths, name
mismatch finite phase/no GET, default gates no input, exact source
manifest; 2 new parent-held wire-stage tests; 85 prior provider/range/
IPC regressions. Network/process audit guard; no real auth/network/media.
Existing zero-cap native pipe/Job actual synthetic proof 81b1c8a separate;
appended wire phase IDs compatible and pure IPC tests pass, no new
native child execution in this change.