# Disabled native iCloud ingestion boundary

Feature experimental-cloud-ingestion is OFF by default and forwards only
experimental-cloud-reconciliation in the core. No production app feature,
network, login, media endpoint or owner command is connected. ApprovedCloudScope
and VerifiedOriginal have private fields: only synthetic test fixtures
construct them. Future trusted provider integration must independently
establish account scope, original variant/format and visible logical role,
exact local UUID-to-CPLAsset mapping, and a verified stream digest; real
provider checksum semantics and scope mapping have not been proven.

## Native archive route

The local boundary is no longer merely the Python planner. CloudWriter
resolves only already-created installation metadata for the selected
physical ArchiveGuard, acquires the exact ordinary import-worker.lock,
opens native Catalog, JobManager and Store, and rechecks the Registry's
current device, physical archive, grant/trust epoch before work and at
publication. It cannot run concurrently with the app importer holding
that OS lease. Integration must lend the existing same typed lease under
ImporterHandle.gate rather than launch a competing writer. No path
provided by the provider becomes a native AFC path or archive path.

A persistent per-archive queue grant stores only scope commitment,
monotonic native epoch, and exact role/evidence commitments (not raw
account/library/zone IDs). Foreign scope or reassignment is refused.
New epoch for the same binding requires a new explicit approved grant and
no incomplete old reservation. The role key persists across revisions and
epochs, so stale/changed evidence cannot silently restore an old role.
Exact prior native Apple UUID observations (including removed/refused)
block automatic cloud publication; old UUID-null native history remains
unproven and provider-to-phone current-state evidence must be established
before real enablement. Existing catalog SHA or path collision also
blocks publication, never inferred membership from hash/name/size/date.

The native queue DB has a separate typed cloud role journal and an ordinary
job receipt tagged icloud_native (non-runnable by folder/USB worker, parked
until done). For each eligible role it reserves one unique identity and
generated imported/icloud/<opaque commitment>.<verified extension> path.
Only a held verified original is accepted; read full EOF/size/SHA with
cooperative cancellation, then Store independently repeats bounded read/
SHA, fsyncs and checks current Registry/queue/cancellation before atomic
strict no-replace by exclusive verified Windows stage handle and held source/
destination ancestors. Unsupported exclusive handle or rename means refusal,
not a weaker path fallback. A pre-existing equal target is refused, not adopted.
Only after publication, a durable journal marks published and native
catalog transaction inserts the exact source device asset, original
resource and separate role alias. No duplicate content alias merging:
a separate logical role with equal bytes is unresolved until native
logical alias semantics are established. Final native queue receipt
settles only after successful catalog transaction. No source or user
original is deleted or overwritten; Store cleans only its own stage.

Recovery: same exact role/evidence/scope with catalog alias already
committed, current visible original and reverified file bytes can settle
an interrupted queue receipt or return already-present. A missing source record is not a deletion signal and never changes an
already saved original or completed receipt. Removed/hidden/
missing/corrupt local original, unknown native history, or prior unproven target
does not get re-created. A crash after physical publication but before
complete catalog proof leaves unresolved reserved/published role and
original at its reserved path; it is not inferred by matching file hash,
deleted or adopted. This intentionally conservative crash state requires
further explicit recovery proof. Old pending epoch is not silently
retargeted. No migration or downgrade policy has been approved for real
use: the additive feature tables are created only by this isolated
adapter when called, not by default Catalog/JobManager open.

The first fixture supports independently proven still JPEG/HEIC/PNG or
ordinary MOV/MP4 video format. Live motion is refused until exact compatible
still/motion pair and native logical attachment proof; still can exist
independently but is not asserted complete Live. Dates, albums, names,
People and memories are not inferred. Later exact native source metadata
can attach only after verified asset-role identity and publication.

## Standalone iCloud archive without a phone

That is a separate explicit ownership grant, not inferred from a signed-in
account, active archive, phone label, cloud count or local dates. Require
authenticated opaque account ID + separate Personal/Shared library/zone,
selected held physical archive and owner confirmation. Reserve that
physical destination against conflicting phone/account scopes and refuse
reassignment; persistent role key uses exact cloud logical asset ID/role
in that separate scope, not a fabricated local Apple UUID. A current
phone-linked archive cannot automatically become standalone-cloud.
Need deliberate design/test for coexistence and native cross-source
identity, alias dedup, deletion and Live pairing. No standalone write
implementation or authority is added by this candidate.

Verified on Windows synthetic local archives: all six targeted native
ingestion tests passed. Tests cover exclusive shared lock, independently
verified held-stage strict no-clobber, invalid bytes/format/cancel,
historical native refused UUID, two distinct physical archives in one
Registry with equal logical IDs and bytes, unowned equal destination,
same-hash distinct logical roles, catalog-committed receipt recovery
without a new provider stage, source absence preserving original and
receipt, and local removed original never restored. No production app,
real provider or actual archive was accessed.

Follow-up: a separate stable source-version commitment (exact mapped logical
GUID, master, resource generation, role, format, independently proven size
and SHA) is distinct from the whole-library revision and grant epoch. A
completed native journal plus matching visible catalog alias and present
same-size file can be classified as historically verified on a later scan
or a fresh explicitly approved same-scope epoch, without a new download or
archive hash pass. It is not a fresh integrity proof. Changed source version,
removed/hidden/missing local original or any uncertain identity remains
unresolved, not a new import or deletion. This lookup requires a provider
to actually supply independently proven stable version/checksum evidence
before transfer; current real provider checksum semantics are still
unverified, so no real delta/bandwidth guarantee is made.

This follow-up source change and its seventh regression fixture are pending
the next shared Cargo slot. The earlier six tests passed on c2ad6cb;
they are not evidence that the follow-up has compiled or passed yet.
Keep both the feature and all real provider constructors disabled.
