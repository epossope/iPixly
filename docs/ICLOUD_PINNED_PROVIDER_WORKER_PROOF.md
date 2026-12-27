# Actual pinned provider worker (feature-disabled, offline mock proof)

Isolated base: range proof 3f5fca1. New provider_worker.py uses the existing
reviewed owner_authenticated callback and actual pinned icloudpd 1.36.2
memory-only PyiCloudService, not a replacement provider. Existing auth
normal SRP, trusted-device verification, account DSID validation, prepared
request policy and exact one-original parser remain. No live invocation,
native dialog, actual IPC, install, archive write, or account credentials.

One explicit fixture worker start creates one authenticated context.
After normal authentication, derive exact same-client account/zone plan,
grant only exact index/count/list requests once, then wait for fixed typed
commands COUNT -> VALIDATE_SELECTED -> FETCH_SELECTED -> CLOSE. Each
request has matching immutable fixture slot+epoch, no URL/body/rank/account/
path/token supplied through the queue, duplicate/wrong-order and stale
grant refused. Index/count/list use same original client's Session; the
single exact original GET uses independent sterile HTTPS session, no auth/
cookie/proxy/redirect. Existing range parser accepts exact full HTTP 200/206
response and validates independent size/SHA. Only fixed stage aggregate
returns to caller. Actual worker mock validated stage invocation; existing
native-stage and synthetic exact stage tests cover disk separately.
Owner fixture secret prompt occurs once each for account, password, code.
The exact same authenticated client serves all metadata requests;
on close existing owner_authenticated clears cookies and session_data.

PreparedGate never reopens auth or reissues a consumed identical grant.
If one request or response fails, schedule is blocked; remaining or repeat
operations refused, no silent password retry, no fallback or broader
scope. New schedule/retry and actual account/session expiry classification
remain blocked pending review of provider status semantics + Rust grant
epoch policy. Explicit close/cancel and finite lifetime/operation/caller
wait; cooperative Python loop cannot terminate uncooperative network or
native prompt, real AppContainer one-process Job must enforce deadline
and native parent confirm child exit. No wrapper can promise always-login.

## Password retention correction (actual pinned source patch)

Original pinned base.py creates PyiCloudPasswordFilter(password) and
registers it on LOGGER for every normal password authentication. The filter
stores the password in logging.Filter.name; session.request attaches it to
child loggers. Merely disabling logging prevents emission but does NOT
release the retained password. Memory-only branch already requires logging
disabled; prepared_patch.py now only constructs/registers the filter in
non-memory mode. Stock non-memory behavior unchanged. Regenerated exact
pinned wheel source and verified session.py/authentication.py bytes did
not change. Patched base.py SHA256:
abaafde56ea15f34ef31c0d31b789e8f3ce2a02e84e97ff2cfd81827e4babd03.

owner_authenticated now drops local account reference after constructor
(service necessarily retains account identity privately), deletes one-time
2FA code local immediately after validation even on refusal, verifies
service.password_filter is None before long-lived action, and replaces
password_provider with fixed refusal for new explicit sign-in. The original
one-shot callback already refused repeated entry. SRP password objects and
temporary immutable Python strings necessarily exist during auth; no claim
of guaranteed memory erasure, only removal of known durable filter reference
and one-shot local references. Provider-owned session_data/cookies remain
private in process until close, never serialized or passed to UI. Worker
must be a fresh owned isolated process (no preexisting global client loggers).
Existing no-plaintext-write / no-observer / verified-TLS prepared gate
unchanged. Real modal/anonymous-pipe native handoff pending independently.

## Tests

78 offline tests passed: eight new worker tests incl actual pinned SRP/2FA
with fully mocked HTTP, same Session identity, exactly one of each owner
prompt, range-ready full-response original proof, no new GET on selection
mismatch, no regrant/password retry on count failure, cancel after count,
default fixture entry no prompt, live start hard-refused; regression filter
constructor would raise if called in memory-only mode and assert no call,
filter None, post-auth password callback refuses, AST confirms stock
non-memory filter branch preserved. Plus 70 prior focused regression
tests. No network/process attempted; fixtures only. Prepared-test-import
base.py rebuilt from exact 2aedf3bd pinned source wheel, other two patched
files verified byte-identical. Native parent manifest pin updated for
modified child; no activation or new one-shot candidate.

Next actual acceptance: native parent-owned password/2FA modal and bounded
anonymous private pipe worker transport with explicit inherited handle list;
zero-capability synthetic child Job/cleanup/IPC proof first, then review
real provider source gate/typed scope and user approval. Rust 15677da
continuity model owns binding/epoch/physical archive and writer lease.
A successful provider count/authentication is not a media-import grant.