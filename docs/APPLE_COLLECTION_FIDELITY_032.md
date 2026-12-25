# Apple collection fidelity, 0.3.2 candidate

## Supported by the read-only local PhotoDB adapter

- Ordinary user albums: the Core Data entity-number relationship is resolved from `Z_PRIMARYKEY`; only `ZKIND=2`, non-trashed albums are linked to visible, transferable primary assets. If `ZCLOUDDELETESTATE` exists, only `0` is accepted. A legacy schema without that column retains its older trash-state guard.
- Folders: `ZPARENTFOLDER` links the exact typed user folder (`4000`) to the library root (`3999`). Cycles, missing parents, unknown or deleted parents are not converted into guessed hierarchies. Empty albums and folders without an imported asset are not currently materialized by the importer.
- People: existing names and stable person UUIDs from the exact stored face relationship; named non-contact-matched and contact-matched groups are allowed. Unnamed groups require a visible, non-hidden, non-trashed same-person key face. That representative can be outside accessible DCIM or iCloud-optimized; only eligible member assets already matched to importable originals are returned. This never imports the external representative or face biometrics. The iPhone's People screen may additionally apply private visibility/ranking rules; exact UI parity is not proven.
- Places: exact finite stored source latitude/longitude only, with missing sentinel excluded. No invented place names, geocoding or Apple geographic grouping claim.
- Smart media: existing explicit Apple subtype adapter remains unchanged. Hidden, deleted and unsupported rows stay excluded.

## Not established

- Memories: the published iOS simulator migration schema has `ZMEMORY.ZKEYASSET`, `ZASSETLISTPREDICATE` and opaque graph/movie fields. A key asset alone is not membership; no verified complete, portable iOS membership relation found. Do not execute arbitrary archived predicates or infer groups by time/location. Capability remains false.
- Sort order: observed iOS schema includes `ZCUSTOMSORTKEY`, `ZCUSTOMSORTASCENDING`, `Z_FOK_PARENTFOLDER`; an iPhone album-export investigation reports `Z_FOK_3ASSETS`. iLEAPP reports `ZPERSON.ZMANUALORDER` and `ZSUGGESTEDFORCLIENTTYPE`, but no verified mapping from these values to current iPhone/iPad Photos screens. macOS Photos sort mappings are not proof for iOS. The app must not claim source order parity or treat these fields as a validated UI ranking.
- Content unavailable on the device is not recovered by metadata alone. Neither an exact person nor an album membership guarantees the original is locally transferable.

## Source evidence

- [iLEAPP Ph016AssetPeopleandDetFaces.py](https://github.com/abrignoni/iLEAPP/blob/main/scripts/artifacts/Ph016AssetPeopleandDetFaces.py): exact legacy/modern relationships and key face; manual order and suggested client fields without demonstrated UI mapping.
- [iLEAPP album parser](https://github.com/ScottKjr3347/Current_Photos.sqlite_Queries_and_Parsers/blob/main/Ph21AlbumsNonSharedNAD.py): local album/folder metadata; existing adapter guards retained.
- [iOS backup album export implementation](https://github.com/Superguppi/ios-backup-album-export): source user album kind/parent relationships.
- [iPhone album-export investigation](https://trevcan.github.io/archiving-ios-pictures.html): ordered relationship column observed, not demonstrated exact sort semantics.
- [iOS simulator migration log](https://gist.github.com/appiumtest00003/52146a0a54edd4f834a88530ce9ee165): schema-level evidence (not production-device parity) of Memory and sort fields.

## Acceptance on a real device (owner opt-in, not performed here)

1. On a test iPhone/iPad, use a small non-personal set: two named albums with duplicated membership, nested user folder plus top-level album, hidden and deleted test photo, named and saved unnamed People groups, two locations, one Memory, manual album reorder. Include a group with a cloud-only representative if already available.
2. Compare app's USB scan/import with device-visible counts and group membership locally. Transfer only chosen test originals, confirm byte hashes and that hidden/deleted remain excluded. Rerunning the import must deduplicate exact bytes and link existing source metadata; do not identify old media by filename alone.
3. For unknown sort/Memory schemas, inspect only table/column/type/relationship shape and aggregate counts inside the app's authorized coherent snapshot. Compare controlled before/after reordering and memory membership; only implement mappings supported by those tests. Do not upload any personal database, photo, face crop, names or coordinates.