# Separate V4 remembered-session provider package (local candidate only)

Existing V3 and prior V4 packages remain intact. V4 continuation-aware provider broker implements private frames34вЂ“39 matching native typed session wire. Only explicit owner-authorized native save at fully settled terminal page/window before CLOSE, at most one attempt. Save failures report typed refused/reauth/unavailable and do not invalidate a completed archive import. Restore alternative to native sign-in on fresh HELLO; no password fallback, no credential prompt after failure. Source account/library/zone checked by candidate restore and independently by subsequent authenticated index/count broker. Scope mismatch, invalid/expired digest or decrypted expiry mismatch refuses. Session data stays within reviewed provider client, no browser/cookie jar extraction, no raw material/passwords/email/2FA/tokens/cookie values on wire or renderer.

Wire SAVE34 entropy32. SAVE_RESULT35 status byte + reserved3 + ciphertext size u32 + expiry u64 + SHA25632; only status1 includes bounded opaque DPAPI ciphertext, chunks36 canonical zero-based index/count u16 each plus 1..4092 payload; non-success statuses2/3/4 zero metadata/no chunks. RESTORE_BEGIN37 exact scope commitments3Г—32 + entropy32 + size u32 + expiry u64 + SHA32 =172; chunks38 exact order/count/length/digest. RESTORE_RESULT39 status1 ready,2 refused,3 reauth,4 unavailable, zero3; then SOURCE only on ready. No repeated restore or auto signin in same worker. Native independently validates owner scope/epoch/DPAPI plaintext schema and atomically persists ciphertext; no renderer access. On restored subclasses, current strict save reducer refuses a second saved candidate unless separately reviewed; native may retain prior still-valid encrypted candidate. Minimal session candidate remains experimental: fresh /validate and exact primary index/count must succeed, material rotation refused; no real session sufficiency or AppContainer DPAPI test yet.

Separate reproducible package builder scripts/build-cloud-provider-v4-package.py --local-v4 --acknowledge-local-only --artifacts <reviewed local pinned artifacts>. Output app/src-tauri/cloud-provider-v4-session-local/runtime; local Tauri overlay tauri.cloud.v4.session.local.conf.json. Only metadata auth, V4 native entry and remembered candidate flags activated in generated local copy. Source gates and public/default build remain off, previous V3/V4 package unchanged. Exact source manifest SHA 0e89bc7142c28f3e88d6a7d11ca000012d196216febe786fb8930254237b9586. Exact active tree 2161 files,206 directories,45,773,350 bytes SHA 5da91231991967209a1fd1930988cbeb107cd9dce5220188e418158b4abf07c7, dirs eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b, package manifest 65defb6c84f0f96f9bcf034897600acaf2075de3dde014254145eb08066b52f4, 43 license files.

Actual embedded import proof no forbidden external actions, exact active packaged 28 wire/continuation/stream/planner/session tests + 3 minimized remembered-material tests PASS. Synthetic actual DPAPI multi-chunk save then passwordless restored pinned constructor, no sign-in requests; exact source count; wrong scope/digest/expiry, explicit invalid session, rotation refusal. No real account or actual V4 owner launch, no canonical/installed edit. Native writer/Job/owner consent gate must still be independently reviewed before use.


## Early-save and provider-validity correction
The first remembered-session save is allowed exactly once immediately after
the authenticated SOURCE response and native exact archive/account grant, before
any PAGE/RESUME/FETCH. The native parent must DPAPI-inspect and atomically
persist it before transfer begins. A subsequent transfer failure, Job deadline
or cancellation cannot undo that receipt. Existing terminal save remains
compatible only if no early save was attempted. Save refusal does not invalidate
a previously valid stored candidate; native retry remains passwordless.

The real minimized profile expiry is the least actual expiration of the
three reviewed persistent provider cookies, bounded below year 2100, not a
fabricated 30-day local timeout. Every restore still performs a fresh exact
HTTPS /validate and source proof; no promise of indefinite Apple authorization.
A concrete first rotation may be checked once more using a narrowed fresh
client and exact source proof; only stable accepted material is sealed.
Continuously rotating, missing, unsupported or untrusted material is refused,
never guessed. An exact internally restored service can renew using the same
proof; no browser/full-cookie/credential extraction. Explicit logout/revoke
remains authoritative. Only actual /validate 401 or the provider's exact
AUTHENTICATION_FAILED code is a session rejection; temporary HTTP 403/429/500/
503 or inconclusive validation remains unavailable, not password fallback.

V4's fixed native Job/pipe and prepared metadata deadline are extended
together to 1800 seconds only in its reviewed child process. Request count,
byte/role bounds, individual HTTP idle limits, source/receipt checks and
cancellation remain. V3 and synthetic fixture deadlines remain unchanged.
The actual maximum successful real session lifetime is not proven; provider
cookie and token acceptance, ADP and owner revocation decide it.


### Exact rebuilt package (early SAVE + capture date)
Active 2161 files/206 directories, 45,777,720 bytes, tree
c036bce04fecd227aabac4c56d155a379a1fd204f103eacee3da458a13fcc2f4,
directory commitment eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b,
manifest d175bea6481836379bf083083ed468fd6840516b536027ffc890f44bff376030.
Source manifest f17dea7ffe4df53060621305e8ced171c7ca8afe07372f08cad1d9427a5439cc.
Same topology as prior reviewed package: no runtime path added or removed.
Only multi_original_iteration.py, multi_original_wire_v4.py and
remembered_session_candidate.py changed; 43 notices remain. Original
audited Python/wheel inputs unchanged and exact offline bootstrap passed.
Actual account/network access was not tested in this worktree.

Native V4 accepts a legacy 172-byte ticket as unknown date and the new
184-byte exact shape: previous ticket plus i64 LE Unix UTC milliseconds,
known byte (0 requires zero value, 1 requires valid Gregorian range), three
zero reserved bytes. Source is same authenticated CPLAsset assetDate.
No invented time zone, upload/added-date fallback or filename association.
The exact primary and Live complement carry the same capture value; mismatch
is refused. Receipt generation and checkpoint identity unchanged so an
existing verified original need not be downloaded again merely for metadata.
