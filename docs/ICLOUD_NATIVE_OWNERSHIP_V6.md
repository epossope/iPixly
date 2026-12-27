# Native cloud archive ownership and cloud-only writer (disabled)

## Migration, authority, rollback

Registry user_version 6 adds one table in a BEGIN IMMEDIATE transaction:
physical archive identity, canonical native root/destination, opaque exact
stable owner commitment, optional existing phone device key, durable epoch.
No existing phone row, label, network key, enabled flag, queue state or
media changes. Ordinary/default phone enrollment and authorization check the
ledger even when experimental cloud features are disabled. A standalone
claim blocks overlapping phone enrollment; a linked claim is allowed only
with the same exact phone and physical archive. Disabled phone records
remain reserved; the ledger has no deletion/reassignment/downgrade method.
A different Apple account/zone is not silently authorized. Different
explicit physical archives remain independent. The provider commitments are
scoped by DPAPI-protected native key, not email or renderer identity. No
credentials, raw provider IDs or source URLs are persisted in this ledger.

Native owner approval is bound to the exact held selected archive and
authenticated account/library/zone; exact existing ownership can reuse on
later sessions without repeat dialog. The durable owner is separate from
operation nonce or transient phone scan epoch. Cloud ownership transaction
checks actual catalog/jobs DB paths associated with the held archive under
native installation metadata, verifies no existing conflicting source
namespace, rechecks physical path/device overlap transactionally and is
append-only. Wrong native metadata handles fail. Existing typed app state
must establish identity before consent, no renderer path/email authority.

**Migration deployment is not approved by this change.** Before any install,
pause archive writers and back up all local service metadata (registry and
SQLite WAL/SHM, catalogs, queues, grants/session envelopes and related
keys as a consistent snapshot). Verify backup manifest and hashes. Old V5
software rejects the V6 registry instead of bypassing ownership. Do not
downgrade after ownership or native cloud receipts are introduced: restoring
pre-migration metadata then risks forgetting later source/archive reservations.
If a rollback is required after cloud writes, preserve all originals and
V6 service state for a dedicated migration/reconciliation; do not restore an
older registry over active ownership. No archive originals were touched in
migration tests. Standalone claim's version epoch is nonzero and immutable
until a separately reviewed explicit revoke/migrate protocol exists.

## Cloud-only writer and real source namespaces

Standalone iCloud source does not require any phone UUID or pairing.
Linked account may also contain cloud-only items absent from a trusted
coherent complete native phone roster; exact matching logical GUID (including
ambiguous, removed, unknown-role or unproven rows) always routes to the mapped
path or defers. A missing phone roster cannot authorize linked fallback.
Never decide from filenames, counts, date or matching bytes. Later proven
phone mapping of a prior cloud-only asset is not silently attached: both
routes share exact cloud role key (stable source scope + logical CPLAsset
commitment + role), and differing mapping provenance/evidence refuses
another copy. A dedicated exact alias/reconciliation improvement is needed
to associate already imported cloud-only assets with Apple collections;
existing cloud-only namespace must not pretend to be phone metadata.

Cloud-only catalog/device source is icloud_native and source identity is the
stable opaque owner, with exact logical role alias. No fake AFC paths, UUIDs
or device ownership. Transport tier is explicitly authenticated_transport,
not independent Apple SHA. Source resource identity and generation must
come from reviewed V4 authenticated metadata (opaque provider signature
remains generation evidence, not a plain hash). The private factory must
verify exact signed URL grant, ticket, full HTTPS expected length/range,
identity coding and MIME/original role, retain and rehash exact file before
creating a sealed stage. Real provider factory constructors are still
not wired here. Ordinary original still/video roles can pass the native
format contract only when provider verifies them; Live motion is refused
until exact pair and atomic role mapping is independently proven.

Writer acquires the exact existing import-worker.lock OS lease; no
competing archive writer. It rechecks owner, physical archive, exact
current native scan epoch/queue hold for linked source, local catalog and
queue scope, stage integrity, cancellation and no target conflict. Uses
same checked Windows Store no-replace publication and durable journal:
reserved -> published -> catalog/resource exact role alias -> done.
No provider source deletion or local deletion. If original disappears from
source, no operation is scheduled. Missing or intentionally removed local
role is unresolved and never automatically recreated. Unknown existing
target or different identity same bytes is conflict, not adoption.
No synthetic photo date or People group is inferred.

Before transfer, classify_cloud_only accepts only complete prepared
metadata and exact current source roster. It finds durable prior same
owner+logical role receipt; stored SHA is local transport history, not
provider digest. Exact provider generation/size/format and both native
catalog+journal identities must match and actual local file is fully
rehash-verified before returning local SHA for V4 Saved. No provider
download. Changed version, missing file, stale session, foreign or
uncertain history is deferred; no overwrite. A crash after catalog commit
but before durable queue receipt can recover exact published state only
after full local byte verification; a crash with mere physical target and
no complete durable catalog evidence is unresolved.

## Integration still required before enabling

Native V4 factory contract carries only authenticated source commitments
and operation-bound exact resource ticket + signed grant, and independently
holds/rehashes the exact full stage. Future factory must mint sealed
AuthenticatedSource, source roster, NativeSourceConsent, TransportCandidate
and TransportStage solely from trusted native inputs, then call this
writer under the existing real archive worker gate/lease. It must lend or
stop that writer safely (never acquire second parallel lock) and ACK
provider completion only after durable commit. No direct conversion from
V3 local proof or unchecked wire frame, no raw renderer constructor.
Initial connect/selected archive action is explicit consent; subsequent
exact validated account+archive uses reuse_owner. Source key persistence
and restore-only auth are separate disabled components. Standalone
namespace does not imply Apple People/Memories cloud parity.

Cloud-only plan decisions are safe for bounded V4 pages, not proof of
global cloud enumeration completeness. Larger media, Live pairing,
phone UUID↔cloud mapping provenance and full native product UI/worker
handoff are still prerequisites for complete sync. No release/install or
actual personal media/account access occurred in this isolated work.
