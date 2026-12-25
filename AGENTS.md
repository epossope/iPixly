# iPixly — project engineering guidance

These instructions apply to the iPixly repository and its subdirectories. Keep the app a local, Windows-first archive of iPhone photos and videos. This is project guidance, not a release approval.

## Product and source of truth

- Prefer the established Rust/Tauri/Svelte implementation and Apple-native workflows over new stacks. Keep the interface compact, consistent, Russian-localized, accessible, and responsive at the supported minimum window size.
- Apple Photos is the source of truth for imported Apple metadata. Preserve confirmed source IDs, album/folder hierarchy, membership, dates/time zones, favorite state, and exact Live Photo resources. Keep logical objects separate from physical file counts.
- People & Pets parity means importing Apple's actual identities, group membership, cover and visibility/order **only when established by the applicable iOS schema**. Do not manufacture people, faces, names, pets, places, Memories, albums, or membership using AI, file-name guesses, inferred clusters, or metadata from another device. Unverified groups may be retained separately with truthful labeling, never presented as the device's visible People list. GPS coordinates and recorded place names are distinct from Apple's Places collections; Moments are not Memories.
- The supported iPhone wireless direction is native Apple Wi-Fi, alongside USB. Do not introduce or resurrect LocalSend as the user-facing import route or require a separate sender app. Any retained legacy code/data must not silently enable another receiver or migrate/delete user data.

## Archive and transfer safety

- Originals remain in the user-selected archive, independently of installation and catalog data. One device/registration has one explicitly chosen archive; do not mingle separate archives, nested Imported trees, service data, trash, or unrelated media on a drive.
- Normalize an Imported folder to its verified parent archive only when existing metadata proves the relationship; preserve demonstrably independent nested archives. Never infer identities from path spelling, file name, size or timestamp alone. Respect canonical paths, reparse/hard-link checks, exact resource grants and current browse/session tokens.
- Browsing is read-only and progressive; do not hash or copy a whole library merely to show it. Transfer/restore uses verified size and SHA-256, durable no-clobber publication, persistent queue and restart-safe cancellation. Preserve existing catalog IDs, albums and flags; do not overwrite or delete originals, source iPhone data, catalog history, or unrelated folders.
- Manual removal requires the existing explicit, scoped confirmation and reversible archive trash workflow; do not bypass identity validation, active transfer guards, Live pair consistency, or restore support.
- Apple-native Wi-Fi must use the exact previously trusted device, authenticated encrypted session, and explicitly registered archive. No silent pairing, background credential export, external network access, firewall/VPN changes, or cloud account login. A verified paired transport/AFC/DCIM access proves connectivity only. It does **not** prove successful physical media import, incremental deduplication, or complete metadata. Report each separately; physical transfer and byte-for-byte verification remain acceptance checks until actually demonstrated.
- Only official Apple Devices setup guidance may be offered where necessary; opening a setup link requires the user's action. Never change system settings automatically for convenience.

## Metadata, performance, tests and releases

- Treat Photos.sqlite/Core Data as an undocumented versioned source: coherent read-only DB/WAL snapshot, bounded I/O, schema and capability checks, exact joins and explicit null/unsupported states. Fail closed on ambiguous privacy flags, missing membership, cloud-only originals, or unknown identifiers. Preserve source provenance; do not equate an inferred quality score with an Apple quality value. Do not add independent face-recognition models or generated semantic categories without a new explicit product decision; Apple-only grouping is the current approved direction.
- Keep preview/thumbnail and decoder work bounded, cancel stale requests, and preserve original bytes/orientation. Use visible-range prioritization and incremental pagination; avoid large blocking UI updates.
- Tests use synthetic media and temporary SQLite fixtures, never the user's archive, real phone database, photos, pairing records, or private identifiers. Run targeted Rust tests offline and relevant frontend/headless IPC smoke, then integrated regressions. Check USB/Wi-Fi trust failure, pauses/restarts, archive isolation, exact metadata/Live mappings, and explicit destructive confirmation. State what was tested versus not physically verified. Do not run installed application or take over the desktop unless the user explicitly requests it.
- Keep MIT notices and pinned third-party licenses/versions; document any reused code and LGPL decoder obligations. Proprietary products are reference documentation only. Do not add paid or cloud services without separate approval.
- Before packaging: clean reviewed diff, version consistency, green owned tests, verified artifacts and release notes with honest limitations. Do not publish, push, install, or replace an installed build without the user's approval for that release. Keep experimental improvements in a separate branch or clearly scoped candidate; avoid unrelated redesigns during a release.

## Follow-up priorities (separate changes)

1. Compare actual People & Pets visibility/order/cover against supported Apple schema using consented, non-sensitive acceptance fixtures; keep unknown states explicit.
2. Physically verify native Wi-Fi incremental import and reconnect for two independently registered archives; verify bytes, queue durability and no duplicate writes.
3. Extend only schema-proven original Apple place/Moment/Memory membership, media subtypes and quality metadata. Keep unavailable fields unclassified.
4. Improve performance, viewer fidelity and UX through measured, reversible changes; preserve the archive and all existing working features.
