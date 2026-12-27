# Native Apple Wi-Fi cadence

The automatic scheduler is independent of the update checker and UI polling.
The healthy interval is ten minutes after a completed check, not ten minutes
of continuous phone access. The scheduler checks due native bindings every
five seconds. A newly enabled/started eligible binding first checks after
60 seconds (previously 120). Explicit Sync now schedules immediately
(next scheduler tick if no other archive owns the writer gate).

A completed in-memory coherent PhotoDB snapshot is scoped to the exact
device, archive, queue generation and authenticated LAN binding. Every due
check authenticates the device and compares the stat revision (size and
mtime of Photos.sqlite and optional WAL; bounded 15s). If unchanged, a
valid retained snapshot ordinarily returns without directory enumeration,
metadata transfer, catalogue rewrite, original copy or advancing last_sync.
The connection closes normally. This is a change hint, not proof original
bytes remain unchanged. A changed revision or explicit full refresh reads
a fresh coherent snapshot and immediately uses existing priority/full scan.
After process restart, there is no retained in-memory audit: perform normal
authorized fresh metadata acquisition and cursor reconciliation.

A complete DCIM full traversal still has a six-hour periodic full audit. Independently of revision stat equality, a coherent DB/WAL snapshot aged six hours is read and hashed again at the next scheduled full audit (not a separate extra scan). Short ten-minute probes never initiate this full read until the ordinary audit is due.
An incomplete bounded full traversal has a 30-minute full audit, allowing
older originals hydrated independently of metadata changes to be found. The 30-minute incomplete audit ordinarily reuses a valid stat-matching coherent snapshot until its independent six-hour age deadline; this avoids downloading a large metadata DB every 30 minutes.
Only up to 32 exact unresolved recent paths from the previous full audit
are retained in memory; an unchanged short probe can inspect at most
16 (rotating) of these via the normal list/stat and verified queue. It
does not scan a regular gallery page, wait through late retry rounds, or
declare full coverage. If none remain, only the revision stat is needed.
A fresh full pass still allows the existing bounded 5s/15s late retries.
Resumed traversal receives the existing 30s fresh-full follow-up.
Unavailable/invalid revision or unbounded snapshot cannot claim a cheap
proof and retains conservative 30-minute audit cadence.

Transient connect retry remains 5/10/20/40/60 seconds, first two attempts
shown as reconnecting. Sustained absence is capped at 60 seconds. Trust
and archive prerequisites retain a five-minute wait. Network and USB
prerequisites retry after 30 seconds. The busy or paused queue waits 15
seconds. Catalog retries depend on the typed reason (30/60/120/300s).
Normal internal continuations yield for 3 seconds; fairness checkpoints
32 processed files/groups, four pages or 180s are not forced reconnects.
AFC authenticated startup bound remains 70s, catalog stat deadline 15s.
These are deadlines and intervals, not guarantees of phone response time.
Pause, manual queue writer, exact binding, trust and cancellation remain
authoritative; no new network endpoint, port, permission or discovery.

Frontend status refresh is local every 2s; archive import progress 1s,
USB discovery 4.5s, browse progress 450ms. They do not drive Wi-Fi scans.
Application update checks remain 84h (twice weekly), separately from sync;
manual update check throttled by existing policy. No update code changed.

Synthetic tests exercise changed and unchanged revisions, manual/restart,
full/incomplete audit deadlines, bounded unresolved selection, actual
settlement semantics (no revised last_sync), and existing offline backoff.
No real device, archive or battery measurements were performed.

## Recovery on 27 December 2026

A silent Bonjour query gets retries at approximately one and three seconds within the original four-second observation window and datagram cap. A missing exact service or endpoint may use a unique enrolled Network row from the verified Apple daemon. The native binary IPv4 socket address must be a peer of the registered LAN. USB presence, ambiguous rows, conflicting locators and unexpected discovery failures cannot select a replacement. Device certificate and Lockdown identity checks still follow, before AFC. There is no LAN address probing or trust repair. A missing network or USB prerequisite retries after 30 seconds. A busy binding registry retries after 15 seconds. The normal cadence stays unchanged. Actual return from sleep, changed service names and adapter behavior still require device acceptance.
