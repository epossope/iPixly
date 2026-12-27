# Disabled native source consent and commit boundary

This is an isolated follow-up to the tested native ingestion writer. It is
feature-disabled and has no real constructors for authenticated source,
owner consent, coherent phone metadata or independently verified staged
original. No account, photo or external system was accessed.

## Why successful V3 does not authorize archive publication

V3 has a private operation-bound stage response: byte count and local
SHA-256, independently rehashed from the held file by the native parent.
That establishes transport consistency of one retained file. It deliberately
does not communicate opaque authenticated principal/library/zone, stable
logical CPLAsset or CPLMaster identity/generation or a proven independent
original byte checksum. The opaque Apple upload signature is not SHA-256.
A V3 response cannot create the typed authority in this module.

## Native mapped phone path

1. Existing native archive selection supplies its held guard and actual
   catalog/jobs references, not a renderer path. Registry token resolves
   exactly one enabled running enrollment, with matching physical root,
   current native scan scope and epoch. No catalog/journal writes occur at
   review or approval. The future caller must supply the catalog/jobs from
   the same active native app state (not arbitrary DB handles).
2. A reviewed authenticated worker protocol establishes stable per-binding
   HMAC commitments of exact principal, personal library, zone; the private
   worker session also carries the separate operation nonce and current
   registry scope/epoch. Owner consent covers precisely this native held
   root, principal/library/zone and operation. Initial explicit Connect
   action and authenticated account review should be a clear initial grant,
   not repeated modal prompts on every photo/poll. Renew consent only for
   changed account/archive/ambiguous ownership. Authentication alone is not
   ownership and no raw email/DSID is persisted or logged.
3. Future key ownership: generate a random native key per durable binding,
   protect it with DPAPI and the app owner's ACL. Never derive the key from
   path, password, email, serial, or transient operation ID. Reuse it across
   authorized sessions and restarts for stable provider commitments. Loss or
   rotation cannot silently reassign an archive or guess old receipts.
   Require explicit reviewed recovery. Bind the account/library/zone
   commitment once; changing it must never mutate existing grant silently.
   Current source module requires exact opaque 32-byte commitments and a
   separate session challenge; it does not create, store or distribute keys.
4. Phone roster must be independently trusted coherent source metadata,
   using exactly the same keyed, domain-separated semantic ID encoding as
   the provider's logical CPLAsset commitment, never its master ID or a
   filename. Complete bounded roster snapshot remains immutable; at commit
   its exact revision and entire supplied roster must match. Mapping proof
   is absent if the source records do not prove this. All conflicting rows
   must be included (not just candidate subset) and no arbitrary group is
   created. Existing physical bytes or count do not establish logical ID.
5. Two distinct private proof paths tie the exact authenticated session to
   the original still role, logical GUID/master/generation and exact
   size/format. The stronger independent SHA-256 path is unchanged. The
   authenticated transport path preflights metadata before GET without a
   digest, then a future reviewed factory mints a completed response proof
   only from exact authenticated visible original selection, exact signed
   URL resource grant, strict full HTTPS length/range/identity coding/MIME,
   retained file identity, and independently rehashed native local SHA.
   Native commit rehashes that held file again before opening publisher.
   The two tiers are separately stored and matched by queue/catalog
   receipts: independent_sha256 or authenticated_transport. A transport
   receipt never claims independent Apple content digest equality or
   gets promoted to the stronger tier. Prior transport receipt also
   requires actual local full SHA, not size-only. Generation commitments
   include exact reviewed resource role, provider version, size and opaque
   signature as metadata, not independent content digest evidence.
   Unknown original roles/video/Live remain refused at this seam.
   A V3 response lacks required exact resource and principal evidence;
   its locally verified SHA alone cannot mint either authority.
6. Commit rechecks active root, native enrollment/epoch/queue hold, exact
   source session, unchanged complete roster, candidate/held stage identity
   and consent before opening existing CloudWriter under the actual shared
   OS writer lease. No app's concurrent writer can be bypassed. Existing
   durable native role reservation, no-clobber publication, catalog alias,
   history settlement and prior receipt rules remain the sole publisher.
   Archive source omissions never delete originals; intentionally removed
   or unresolved historical roles are never restored automatically.
   Transport replay is tested after staging; no-download prior-receipt
   lookup with provider metadata alone is a distinct next optimization,
   not yet a bandwidth-saving claim.

The existing writer adapter must be lent the already-held importer lease
under its actual gate, or the native app must stop its own writer before
taking this experimental writer. Production should not open a second
writer or mistake a Python receipt for native publication.

## Standalone iCloud path, no iPhone required (contract only)

An already held selected physical archive produces a distinct native
standalone selection and ephemeral operation scope. Native source
authentication then creates a read-only enrollment offer with the exact
opaque account/library/zone commitments and stable physical archive binding
identity; explicit owner authorization approves that offer, not a raw path
or account string. Authenticated operation/context is independent from
stable identity. The offer refuses any archive overlapping an existing
phone binding, including disabled enrollments, and rechecks this at
approval. Phone ownership is never fabricated or erased. If a phone exists
and the owner intentionally joins it to the same account/archive, use the
mapped phone path with exact metadata proof, not an independent grant.

This is **not yet a durable standalone grant**: before writing, introduce a
single native transactional ownership ledger checked by BOTH ordinary phone
enrollment and independent cloud reservation. It must atomically bind the
physical archive to one stable principal/library/zone and vice versa,
enforce exact physical path/destination overlap (including disabled
bindings), preserve tombstones and monotonic grant epoch, and refuse
cross-kind collisions even if enrollment happens between offer and commit.
Maintain this check in default phone writer/enrollment even when experimental
cloud feature is off after any migration. If an exact existing same-owner
grant is reused, require no new manual confirmation; do not treat account
login or archive rename as reassignment. Migrations/rollback must be
separately reviewed. The current read-only standalone proposal intentionally
cannot create CloudWriter, store secrets, or claim an archive; its epoch
one is a wire-review sentinel, not a durable ownership/scan epoch.

Use actual dedicated cloud source identity (stable opaque logical CPLAsset
commitment + exact role) and native queue/catalog durable receipts. Never
manufacture a phone UUID/path or merge by photo names/time/identical bytes.
Future typed local catalog support for standalone sources is independent
of phone UUID association. Source absence is not a deletion signal, and no
remote deletion is supported. Separate accounts/libraries must have distinct
explicit physical archives; same account on distinct archives must be a
clear separate ownership decision, never surprise duplication.

## Validation

All tests are synthetic, planned command (shared Cargo slot coordinated):

`cargo test -p ipixly-core --release --offline --locked --jobs 1 --features experimental-cloud-ingestion cloud_ -- --test-threads=1`

New saved fixtures exercise no writes before consent, wrong physical
archive/changed principal/session, exact receipt/replay, stale full roster,
wrong role and malformed commitment, checksum mismatch, transport proof
tier isolation/receipt replay/local same-size corruption, paused/disabled
enrollment, standalone owned-archive exclusion and race between offer/approval.
No constructor is wired to V3, UI or real account; not safe to activate.
The feature-only schema has added proof_tier, no prior production schema
was installed. Existing old experimental schema must refuse, not silently
relabel old receipt proof; migration needs independent review.
