# iCloud session continuation and technical journal

The first exact SOURCE authorization is followed immediately by the only
remembered-session SAVE attempt, before metadata roster, RESUME or media. Native
DPAPI inspection and exact durable grant recheck precede atomic ciphertext
publication. A later transport interruption cannot roll that record back. An
already-valid saved candidate is retained after a refused renewal. Only a
positive provider reauthentication result retires that exact scope; generic
refusal or absence of transport does not revoke. Every restored session still
undergoes live provider validation and exact SOURCE reauthorization. The local
reviewed profile accepts the earliest actual selected cookie expiration, not a
local arbitrary 30-day expiration. This cannot guarantee Apple session lifetime.

V4 only uses a bounded 1800-second owned Job window; the provider must ship the
matching endpoint/prepared-gate ceiling. V1–V3 unchanged. Explicit cancellation
also stops the exact Job via the 100ms native watchdog polling, and the
transport result distinguishes owner cancel and elapsed hard deadline. A
checkpoint advances only after a fully settled page; partial page receipts
remain committed and independently verify on replay. A fresh explicit login after losing the saved session audits rank zero without deleting the old checkpoint (it is replaced only after a newly settled page). The actual provider's
existing per-request network timeout and finite page/byte budget remain in force.

A best-effort diagnostic report is appended to the installation's existing
physical config/cloud-sync-journal.tsv via the checked native store. It is
bounded to 48 terminal records and 16KiB, fixed typed numeric columns only.
Invalid prior contents are not overwritten. Failure to journal never blocks an
import. No account, archive, source/scope token, path, file name, URL, cookie,
credentials, media contents or raw exception is accepted by the record API.
Only the last 48 operations across archives (unattributed) are available.

Column codes:
- phase 1: exact complete; 2: partial; 3: retry; 4: authentication/session issue;
  5: stale/cancel; 6: local/archive; 7: refusal/protocol.
- error 0: none; 1 package; 2 package pin; 3 scratch base; 4 scratch copy;
  5 scratch ACL; 6 AppContainer profile; 7 capability; 8 private pipe;
  9 child create; 10 child identity; 11 child Job; 12 child resume;
  13 worker transport; 14 worker protocol; 15 worker refused;
  16 fixed authentication phase (see separate numeric auth_phase);
  17 session required; 18 session unavailable; 19 disabled;
  20 native; 21 identity; 22 hard deadline; 23 cleanup; 24 stale; 25 refused.
- failure 0: none; 1 protocol; 2 retryable transport; 3 stale/cancel;
  4 provider count; 5 provider page; 6 provider fetch; 7 provider refused;
  8 authentication; 9 local disk; 10 native verification.
- remember_save 0: not attempted; 1: DPAPI inspected and durably persisted;
  2: declined; 3: unavailable/failed; 4: prior verified durable record retained.

Tests must use a separate ephemeral synthetic archive, fixed fixture package
and no actual Apple account/network. The wire test proves early SAVE is
returned before PAGE, then a transport EOF. The end-to-end test interrupts
exactly 24 committed originals then resumes with no second credential callback;
the blocked private-pipe watchdog test sends no HELLO or credentials.

## Local V4 changes on 27 December 2026

Only a durable saved and independently reloaded session, or a restored and rechecked prior session, can reach RESUME, PAGE or FETCH. An absent candidate or unusable local record parks the operation. A DPAPI failure cannot distinguish a transient key issue from unreadable bytes. The client preserves the record and will not prompt on that signal. Explicit disconnect retires the exact grant. Automatic authentication rejection requires provider evidence or actual expiry. A CDN refusal for an individual object never revokes the session.

The rolling journal accepts the original 16 columns and appends three new integer columns. Old rows migrate with three zeros. Zero means no captured reason. It cannot reconstruct earlier failures.

| Column | Values |
| --- | --- |
| save_reason | 1 isolation, 2 client, 3 profile, 4 missing or duplicate, 5 scope or persistence or expiry, 6 flags, 7 cookie octets, 8 validation, 9 explicit rejection, 10 challenge, 11 different source, 12 Photos index, 13 unstable rotation, 14 child protection, 15 other, 16 native inspection, 17 durable store, 18 readback |
| page_reason | 1 missing master, 2 alternate resource, 3 unsupported type, 4 unusable original, 5 incomplete motion, 6 shape, 7 overlap or changed source, 8 reference, 9 privacy, 10 metadata response, 11 budget, 12 grant, 13 other refusal, 14 transport, 15 unexpected |
| unavailable_assets | Logical objects with no issued file ticket in this window. These never count as saved. Resource-level deferrals remain in deferred. A page failure overrides the first gap reason. |

The native renderer receives aggregate progress. Debug reasons stay local. A successful resumed window alone cannot establish complete library coverage. The early-save interrupted fixture now verifies 65 objects and 66 physical resources against the synthetic manifest, including a separately verified motion companion. Prior tests with 65 files intentionally deferred that resource.

## Follow-up after the 973b811 hardware test

Two actual sign-ins reached SOURCE/count (the available library count) and stopped before the first media item with remember_save=2, save_reason=3 (profile), phase=3/error=18. The precise rejected field is not recoverable from that aggregate. The extended, cookie-free grant previously applied the legacy cookie-value limit even to values it never stored or replayed. It now checks those cookies' scope, flags and actual expiry only, validates the app-issued grant independently before DPAPI, keeps the combined 12 KiB bound and rejects unknown grants. Extended header fields accept the prior native 8192-byte bound, and an ASCII two-letter country is canonicalized. No full cookie jar, no password, no challenge bypass, no arbitrary expiry. Regression fixtures cover discarded oversized cookie values, lower-case country, longer legitimate bounded headers, DPAPI, and failure on invalid/expired material. These test results do not prove the actual Apple rejection is resolved.

The Wi-Fi and iCloud cards reuse the approved existing PhoneMark motion during active sync, including the Wi-Fi pass checkpoint; it stops on pause, failure or idle and honors reduced motion. UI smoke tests passed.
