# Native durable cloud owner V7 status and independent lane

Additive V6->V7 migration only: active flag, persisted cloud auto_enabled
and paused preferences, opaque account/library/zone commitments (nullable
only for old prototype V6 same-owner row), independent remembered-session
epoch. No existing photo, phone row, cloud durable owner, queue or path
is rewritten/deleted. V5->V6->V7 can migrate in the reviewed writable
native registry open; read-only V5/V6/V7 status checks do not create or
migrate, report V5 unbound, V6 active with default preferences. V6 prototype
owner with no separately stored commitments cannot restore a session until
fresh authenticated proof of the exact existing durable owner fills them.
UI token is a domain-separated hash of actual held physical archive identity,
never raw path/device/account or a user-entered string. Unbound epoch 1.

Current native registry must be backed up together with all service metadata,
WAL/SHM, catalogs, queues and encrypted session keys before first migration.
Old V5/V6 app refuses V7. After durable claims, disconnect or media writes,
do not downgrade or restore an old ownership registry over the newer state:
it would forget ownership/revocation. Preserve all originals and service
state for separately reviewed reconciliation. No migration performed on user
registry by this isolated change.

Exact owner disconnected is inactive tombstone, not deletion. Disconnect
increments owner authority epoch and separate remembered-session epoch;
stale operations cannot revive it. Same exact authenticated owner may
reactivate only under fresh one-shot native owner intent capturing the
expected inactive epoch; different account/zone/archive refuses. Owner key
and local receipt identity remain stable, so exact durable prior receipts
can be recognized after same-owner reconnect. Session revocation can
advance remembered-session epoch separately from ownership; no archive
changes. Auto toggle and cloud pause are per-owner durable preferences;
they do not invalidate remembered session or change physical ownership.
Cloud pause blocks native writer authority; auto off stops schedule, not
explicit manual read/import. UI/worker authorizations still cancel active
job on requested stop/pause; don't rely on a momentary pause/resume as
sole cancellation detection.

Cloud linked scope validates exact native identity/pin/service/held
archive and existing native source ownership, independent of Wi-Fi enabled
flag, pause/queue control or transient phone scan epoch. A fresh verified
phone PhotoDB roster retains its independent exact native acquisition
scope and freshness; do not confuse cloud authority with proof of current
phone metadata. A missing/ambiguous roster cannot authorize new linked
cloud-only/mapped publication. Actual source/account/selected scope pinned
through native factory and separate cloud owner epoch.

Public native UI API:
- ArchiveGuard::cloud_selection_token(), Registry::cloud_ui_scope()
- cloud_ownership_status, cloud_preferences, set_cloud_auto_enabled(guard,
  epoch, enabled), set_cloud_paused(guard, epoch, paused)
- deactivate_cloud_owner_at(guard, epoch), has_any_cloud_ownership,
  with_empty_cloud_ownership(closure) (native immediate transaction locks
  first key initialization against competing ownership claims)
- cloud_linked_scope(device,held archive,catalog,jobs)
- cloud_session_grant(guard) under session-local-candidate feature; exact
  active opaque Binding from persisted principal/library/zone, distinct
  standalone or linked source scope, selected archive commitment, separate
  session epoch. revoke_cloud_session_at(guard,owner_epoch) advances only
  remembered auth. No renderer session identity or code is accepted.

Synthetic V7 status/owner/reconnect/independent lane tests prepared;
combined integration test pending shared build slot. No real account,
archive, installation or release.
