# Native Apple Wi-Fi cadence

## Device registration and parallel transfers

Apple Wi-Fi registration has no fixed product limit. Each trusted device retains
its own archive and queue. The scheduler admits at most two simultaneous Wi-Fi
passes. It chooses the oldest due eligible device and yields at a settled file
boundary when another device is waiting. An unavailable device retries on its
own schedule. Seven distinct archives are exercised in the registry and
scheduler regression. Hardware acceptance currently covers three bindings.

The automatic scheduler is independent of the update checker and UI polling.
The healthy interval is ten minutes after a completed check, not ten minutes
of continuous phone access. The scheduler checks due native bindings every
five seconds. A newly enabled/started eligible binding first checks after
60 seconds (previously 120). Explicit Sync now schedules immediately
(wake the scheduler immediately, subject to the bound archive's writer gate
and the limit of two active checks).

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
Normal internal continuations yield for 3 seconds. Checkpoints every 32
processed files/groups, four pages or 180s revalidate the binding without
forcing a reconnect.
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


## Independent archive checks after 0.3.7

Two due bindings may check their own LAN connection, catalog and archive at
the same time. The oldest eligible deadline wins a free slot. When both slots
are occupied and another binding becomes due, yield only at a safe boundary.
An unavailable
device goes through the existing per-binding backoff. Slots remain bound to
their own cancellation signal, registered device, physical archive and OS
writer lease. A single FIFO permit covers claim, transfer and publication of
a Wi-Fi original. The next archive can wait with its authenticated connection
open and with no original claimed; pause/cancel stops that waiting request.
The explicit experimental dual-original feature is separate and disabled in
the full local candidate. The cadence and transport trust rules are unchanged.

Real acceptance still needs two physical phones and two archives. Verify an
available phone continues importing while the other is unavailable, then
return the second to the same approved network, import a new original and
repeat without duplicate publication. Compare queue SHA-256 and archive bytes
for both. Record discovery and completed file publication as separate results.

## USB setup and shared writers

The next candidate keeps the two-binding scheduler limit and allows one
original per binding to copy at the same time in separate archives. The
previous build's single global Wi-Fi-original permit has been replaced by
the existing concrete archive locks and a device lease also held by USB
original transfer and USB gallery reads. A manual or iCloud writer requests
a turn only for the exact archive. The active file is settled before a
cooperative yield.

Cable discovery does not open the USB gallery. If a gallery read is in
progress, explicit Wi-Fi setup can interrupt that read, release its AFC, and
then retry from the same in-memory cursor. Durable USB jobs and already
published originals remain separate from the gallery read.
