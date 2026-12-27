# Apple album source state (catalog V9 candidate)

This candidate adds real, typed source metadata to the existing verified album
import pipeline, not a new UI order, pinned collection or reconstructed Apple
group. [iOS Ph21](https://github.com/ScottKjr3347/Current_Photos.sqlite_Queries_and_Parsers/blob/main/Ph21AlbumsNonSharedNAD.py)
observes ZCUSTOMSORTKEY, ZCUSTOMSORTASCENDING and ZISPINNED in ZGENERICALBUM.
It documents known raw codes (0/1/5 for sort key, 0/1 for the other fields).
Apple's [album sort guide](https://support.apple.com/en-gb/guide/iphone/iph9463b0c24/27/ios/27)
and [collection guide](https://support.apple.com/guide/iphone/browse-your-photo-collections-iph4f36c4148/27/ios/27)
describe user-facing controls, not their private database implementation.
The rank direction, complete member/album order, Pinned Collections membership
and current iPhone UI semantics have not been established on a controlled device.

## Preservation contract

- During read-only acquisition of the coherent Apple PhotoDB scratch copy, the
  existing source album adapter accepts the three columns only if the source
  ZGENERICALBUM is an ordinary table with single INTEGER Z_PK primary key,
  each candidate column is declared INTEGER, and each actual value has
  SQLite storage class INTEGER or NULL. Text, real, blob, absent, or malformed
  fields are unavailable, not coerced. Unknown integer codes are preserved
  as raw observations instead of assigned meaning.
- V9 adds one table, `apple_album_source_fields`, keyed by the already
  verified source-scoped local album ID and exact allowlisted source
  column. A persisted NULL row means the source stored SQL NULL; no row
  means no accepted observation. Different device scopes stay isolated.
  An absent/unsupported field does not overwrite the last accepted value.
  `changed_at` is the local first/change time, not the source timestamp or
  last successful check; conditional upsert avoids writes for the same
  value across thousands of album-member transfers. No private source
  values are logged or displayed.
- The write is in the same existing verified album-membership transaction
  after matching original SHA-256 and size and passing scope, visibility,
  UUID, folder and album checks. Both USB and Wi-Fi already call this
  shared publication/metadata path. Unverified resources cannot grant
  new source state. Empty albums not represented by eligible originals and
  already imported items not revisited by the verified dedup path remain
  outside this enhancement. No source photos/metadata are changed.
- Catalog IDs, original resources, favorites, local album names, exact
  hierarchy and memberships remain unchanged. No new app/decoder/runtime
  dependency or UI action. The reader is developer-facing core only;
  no IPC or frontend uses the fields for display order or pins.

## Migration and acceptance

V8→V9 is an additive migration in the existing immediate transaction;
no existing table is rewritten. A conflicting table or other migration error
must fail closed and roll back without version advance. Older V8 applications
deliberately reject V9. Before any future owner-approved installation, back
up the full service data including all catalog databases and sidecars after
graceful app exit; rollback requires restoring that service-data snapshot as
well as the old app binary, not just replacing the executable. Do not roll
back or edit the user's current catalog merely to inspect this candidate.

Synthetic tests cover source missing/NULL/unknown/malformed types and
non-table schema, guarded verified source link, V8 migration success and
collision rollback, repeated unchanged observations, per-device scope,
wrong size, hidden assets, invalid folder grant, cascaded album deletion,
existing original bytes and IDs/flags unaffected. The coherent synthetic
PhotoDB→PhotoIndex→catalog path is exercised. Real device parity, manual
ordering direction/FOK, exact pinned screen, People visibility/ranking and
Memories remain unproven; refer to APPLE_COLLECTION_PARITY_PROBE.md for
the controlled acceptance protocol. No physical device or personal archive
was accessed for this candidate.
