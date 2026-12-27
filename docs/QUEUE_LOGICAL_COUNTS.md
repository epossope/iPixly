# Queue media-object counters

The queue uses a durable **file** journal. Its existing claims, states, bytes,
retry, cancellation and acknowledgement semantics are unchanged.

The additive `queue_media_identity` table is a read-only presentation proof:
jobs.db stores only scoped opaque role/logical commitments, never raw Apple
IDs in the UI. New authenticated native cloud reservations are written in the
same transaction as the job. A standalone role is its own logical key; motion
uses the exact still role key only if the retained same-scope still receipt and
its completed job agree. The native V4 planner already proves that relation
from the same provider page/master. A newly proved pair can identify its old
settled still row, but absent/conflicting evidence stays unknown. No basename,
time, extension or content similarity is used. A content alias is still the
source logical role, not proof of a second archive object.

A single SQLite statement gives both file totals and grouped object progress
for the same current, unacknowledged, non-cancelled source-filtered rows.
An object is done only when **all its currently queued roles** are done. This
is not source-library completeness: a still can finish before a motion role is
ever queued. The UI displays an exact object total only if every current row
has identity evidence; otherwise it shows the confirmed group count, unknown
files, and exact file/byte progress. History remains file events; legacy jobs
are not rewritten.

USB and paired Wi-Fi enqueue AFC resource paths before independently verifying
embedded Live pairing. Their persisted asset_uuid is a path (not Apple asset
UUID); source observations after transfer alone do not prove the role graph.
A complete exact queued object total requires a future durable, native
snapshot-bound source identity for both roles at enqueue (and revalidation
on transfer). The archive can continue to display its already proven logical
cards. Do not manufacture pending object totals from archive counts, Apple
coverage, filenames, or mixing device and cloud scopes.

Tests: synthetic JobManager reservation/settlement, reopening old schema,
same-pair/standalone, unknown/mixed/paused/retry/source filters; frontend
queueStatus validation and exact queue UI through mocked Tauri IPC. No real
archive, account, phone, or installation used.