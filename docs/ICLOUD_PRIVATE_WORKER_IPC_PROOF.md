# Private worker IPC V1 (feature OFF, native synthetic proof)

Isolated base provider worker 891367a. No live provider entry, no actual
account, media, network, application install, visible UI or console.
The child contains only synthetic fixture protocol, no provider import.
Do not run it as a production helper. LIVE_IPC_ENABLED and
LIVE_PROVIDER_CHILD_ENABLED remain false; actual provider start is disabled.

## Wire format

Every frame little-endian header <4sBBHII> (16 bytes):
magic IPX1, version 1, type u8, reserved u16=0, sequence u32 starting
1 and increasing by exactly one independently each direction, payload
length u32 <=4096. Per direction max64 frames and 65536 aggregate
bytes incl headers. EOF, wrong magic/version/direction/reserved/sequence,
malformed length/payload/budget poison channel; no resynchronization.

Parent -> child: HELLO=1, SIGN_IN=3, LOGIN_SECRET=5, CODE_SECRET=6,
COUNT=10, VALIDATE=11, FETCH=12, CANCEL=13, CLOSE=14.
Child -> parent: HELLO_ACK=2, PROMPT=4, RESULT=7.
All commands except HELLO/secret frames have empty payload; no paths,
URLs, account strings or dynamic commands. HELLO binds exact immutable
reference and operation scope: <32sQIQ32sH> (86 bytes) op ID 32 bytes
(nonzero CSPRNG from trusted parent), epoch u64>0, expected original
size u32 <=16MiB, exact UTC minute start u64, independent SHA256 32 bytes,
ASCII filename length u16 then exact filename. Child ACK <32sI> echoes
operation ID and exact OS child PID. Parent crosschecks process handle
PID/image, fresh AppContainer SID and Job membership before resume,
then exact ACK. HELLO reference is never renderer-supplied arbitrary path:
real backend must derive it from explicitly verified selected owner
reference and current Rust binding/epoch, recheck before each dispatch/
publication. Synthetic child only accepts fixed fixture filename, size,
minute and hash; no actual media.

PROMPT payload one byte 1=LOGIN, 2=CODE. Native owner modal supplies
LOGIN_SECRET <HH> account/password UTF16 unit counts + exact UTF16LE
buffers; each nonempty, <=320/1024 units, strict no control/unpaired.
CODE_SECRET exactly 6 ASCII digits encoded UTF16LE (12 bytes).
Structural bounds before decode; accept text only at expected prompt;
unsolicited secret or HELLO poisons child. No credential in result,
logs, argv, env or renderer. Existing real provider stricter account
254/password256 input policy must still be enforced at future adapter;
never truncate. Fixture uses only static fake strings. Python immutable
copies in this proof are not guaranteed zeroized; actual Rust native
implementation should send borrowed buffers once and best-effort clear
temporary encoding/controls, no promise against process dumps.

RESULT <BBBBIQQ> (24 bytes): u8 status (1 OK,2 REFUSED,3 UNAVAILABLE),
state (1 AUTHENTICATING,2 READY,3 BUSY,4 BLOCKED,5 CLOSING,6 CLOSED,
7 CANCELLED,8 EXPIRED,9 FAILED); u8 phase (1 AUTHENTICATED,2 COUNT,
3 SELECTED,4 VERIFIED,5 WRONG_ORDER,6 BLOCKED,7 CLOSE_ACCEPTED,
8 CANCELLED,9 DEADLINE,10 PROVIDER_REFUSED,11 NOT_READY,12 WRONG_GRANT,
13 BOOTSTRAP,14 AUTH_FAILED); flags u8 0 none/1 count/2 verified;
reserved u32=0, count u64 (<=1M) or zero, verified bytes u64 (<=16MiB)
or zero. Successful COUNT/VERIFIED requires exact corresponding flag,
no extra fields or raw error strings. Full detailed provider phases from
prior worker remain internal finite codes until separately versioned
wire extension; do not leak provider payloads. CLOSE result acceptance
does not by itself prove actual process exit; parent verifies child exit
and cleanup before claiming closed.

## Native synthetic launcher

Extract exact pinned PSF 3.14.11 ZIP and four child source hash pins;
hold ordinary runtime/output directory ancestors, ACL runtime RX to
fresh unique AppContainer SID (no network capabilities, no output write
grant), no system proxy/firewall change. Two anonymous pipes (8192-byte
buffers); parent ends non-inheritable, only two child ends passed in
PROC_THREAD_ATTRIBUTE_HANDLE_LIST alongside SECURITY_CAPABILITIES, child
handle numbers only argv (no secret). No console, CreateProcessW
suspended, exact image/PID and zero-cap token checked, exact 1-process
512MiB kill-on-close Job membership verified before resume. One small
sequential frame <=4112 bytes, independent native Job watchdog terminates
that owned child on deadline; parent PeekNamedPipe reads bounded available
bytes, no network listener. No arbitrary child launch. After exact child
exit verify runtime unchanged/output empty, delete only held known files
and empty directories, confirm own AppContainer profile/mapping removed.

Actual native tests (parent-authorized, zero capabilities, synthetic only):
--synthetic-offline-proof: exit0, private handles, exact PID/image, Job,
typed handshake+synthetic login/code/count/validate/fetch/duplicate-refusal/
close, runtime unchanged, own profile/scratch cleanup all true.
--synthetic-cancel-proof: exit0, Cancel at first prompt before secret,
same native identity/containment/cleanup all true.
--synthetic-deadline-proof: exit0, no HELLO sent, exact child blocked on
private pipe and independent watchdog called TerminateJobObject after
1s; verified exit and same cleanup. No live app, real file or login.
7 pure protocol tests passed (fragmentation, replay, direction/size,
strict secret and result, wrong grant, cancel, budget). No raw secrets
or media written; synthetic original bytes represented by verification
count only. No actual provider/network integration in this build.

## Integration gates

Rust native owner dialog agent provides OperationScope [u8;32]+epoch and
one-shot borrowed account/password/code u16 slices; renderer only typed
begin/cancel/status, no values. Actual provider worker 891367a has one
auth callback and exact fixed schedule but still console-only input.
Next separate work: reviewed feature-disabled native input adapter for
the actual provider, map finite worker state/results to wire, exact
same-client grant scope + existing held stage, per-op deadline/cancel/
signout and provider expiry handling. Actual internetClient capability
needs separate reviewed consent and full prepared transport checks,
not this zero-cap fixture launcher. No reusable token export or durable
session. Do not turn on cloud login until actual end-to-end native
provider child/IPC/owned modal/scope and controlled original acceptance.