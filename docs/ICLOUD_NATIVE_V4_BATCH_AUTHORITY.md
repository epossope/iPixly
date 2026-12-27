# Disabled native V4 BatchAuthority adapter

Native V4 wire and native append-only archive writer are joined by public
BatchAuthority (feature experimental-cloud-v4-archive, default OFF).
Verified native provider package pin remains None; the public wrapper
hard-refuses launch in the tested build. No alternate provider, network
fallback, real account, installation, or personal media use.

- for_linked_archive resolves exact existing native registry token,
  selected physical ArchiveGuard, existing catalog and jobs and current
  scan epoch. A complete trusted native phone snapshot is required for
  linked imports. With none, provider resources defer instead of guessing
  identity or building fake Apple rows.
- for_standalone_archive resolves explicit held physical selection without
  phone. The unbound root must not overlap any existing phone ownership.
- run derives its binding-stable HMAC from the opaque DPAPI-protected
  InstallationKey/InstallationGrant, with a stable native physical+phone
  enrollment identity (not temporary operation nonce or scan epoch).
  Actual successful native Apple Account OwnerInput yields one-shot
  ArchiveConnectIntent bound to the exact operation. A verification-code
  prompt cannot mint it. This is the initial native Connect action, not
  a second modal. Native factory SOURCE is the only provider account/zone
  source; same existing durable owner may reuse, different owner refuses.
- Factory trait gets exact typed SOURCE and Ticket, no arbitrary renderer
  authority or supplied raw email. Decide validates exact role/UTI, current
  operation, selected scope, complete native roster, mapped vs cloud-only
  route and existing exact receipt before FETCH. Older native history
  alone is not provider source identity/receipt. Live motion defers until
  pair proof. Unknown source roles defer.
- V4 factory independently holds and hashes exact validated private
  stage. Adapter duplicates the same held handle, never reopens a caller
  path, and writer checks held bytes, actual archive ownership/shared OS
  lease, no-clobber publication and durable catalog/queue receipt.
  Commit ACK returns local verified SHA only after exact publication or
  receipt settlement; progress committed is not necessarily new bytes.
  Prior verified transport receipt can skip a provider download if actual
  local full SHA, exact logical/source generation/archive and history agree.
  Cancellable held no-write/no-delete local verification prevents path
  races and observes native operation deadline. No independent Apple
  source digest is claimed. Source omissions never delete local archives.
- run_with_checkpoint accepts optional typed prior checkpoint and
  persistence callback, passes it through native authenticated MAC/boundary
  verification, persists only fully settled page checkpoints; incomplete
  bounded batches are not a globally coherent cloud snapshot.
- provider_available checks exact reviewed V4 package pin/tree, false
  when pin absent. Test-only drive_worker is internal, not a public way to
  replace real provider or mint arbitrary wire authority.

Combined offline Windows release tests:
cargo test -p ipixly-core --release --offline --locked --jobs 1
 --features experimental-cloud-v4-archive cloud_ -- --test-threads=1
73 passed, 0 failed, 8 existing explicit real-runtime/synthetic fixture
tests ignored. Four new tests include direct frozen factory trait callbacks,
standalone durable write and exact no-download replay on a later session,
same-account/physical identity refusal, mapped route and linked no-roster
defer, wrong/cancelled/live/corrupt ticket behavior, and actual public
pin-off launch refusal. This does NOT prove full Windows Job→real provider
session restore or full original sync; zero-network Job fixture and
trusted device roster acquisition remain separate integration work.

App must supply actual exact selected native archive handles, native prompt
and operation-authorized callback; no renderer constructs input, source or
archive write proofs. Active ordinary importer must relinquish or safely
lend its same real writer lease; never open a parallel writer. Session
restore-only protocol, durable provider key storage, trusted fresh
phone roster loading, efficient held local publication fingerprint,
content-dedup receipt for identical legacy bytes without logical merge,
and explicit durable owner disconnect/reactivate still require separate
integration review before production activation.
