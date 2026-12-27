# iPixly — project engineering guidance

These instructions apply to the iPixly repository and its subdirectories. Keep the app a local, Windows-first archive of iPhone photos and videos. This is project guidance, not a release approval.

## Product and source of truth

- Prefer the established Rust/Tauri/Svelte implementation and Apple-native workflows over new stacks. Keep the interface compact, consistent, Russian-localized, accessible, and responsive at the supported minimum window size.
- No device-specific special cases: production behavior must derive from verified device, schema, account and archive identity and current capability checks. Never hardcode a customer device, archive path, source identity, dates, group counts, file counts or observed status. Real acceptance from one phone is evidence for that phone only, not a guarantee for all models or iOS releases.
- Apple Photos is the source of truth for imported Apple metadata. Preserve confirmed source IDs, album/folder hierarchy, membership, dates/time zones, favorite state, and exact Live Photo resources. Keep logical objects separate from physical file counts.
- People & Pets parity means importing Apple's actual identities, group membership, cover and visibility/order **only when established by the applicable iOS schema**. Do not manufacture people, faces, names, pets, places, Memories, albums, or membership using AI, file-name guesses, inferred clusters, or metadata from another device. Unverified groups may be retained separately with truthful labeling, never presented as the device's visible People list. GPS coordinates and recorded place names are distinct from Apple's Places collections; Moments are not Memories.
- The supported iPhone wireless direction is native Apple Wi-Fi, alongside USB. Do not introduce or resurrect LocalSend as the user-facing import route or require a separate sender app. Any retained legacy code/data must not silently enable another receiver or migrate/delete user data.

## Archive and transfer safety

- Originals remain in the user-selected archive, independently of installation and catalog data. One device/registration has one explicitly chosen archive; do not mingle separate archives, nested Imported trees, service data, trash, or unrelated media on a drive.
- iCloud account, library and zone must be explicitly verified against the native registry's trusted device and held physical archive; never auto-reassign accounts or archives, and revalidate current grant/revision and intentional-trash/queue evidence before every operation. Real iCloud access remains disabled until separately approved and verified.
- Normalize an Imported folder to its verified parent archive only when existing metadata proves the relationship; preserve demonstrably independent nested archives. Never infer identities from path spelling, file name, size or timestamp alone. Respect canonical paths, reparse/hard-link checks, exact resource grants and current browse/session tokens.
- Browsing is read-only and progressive; do not hash or copy a whole library merely to show it. Transfer/restore uses verified size and SHA-256, durable no-clobber publication, persistent queue and restart-safe cancellation. Preserve existing catalog IDs, albums and flags; do not overwrite or delete originals, source iPhone data, catalog history, or unrelated folders.
- Manual removal requires the existing explicit, scoped confirmation and reversible archive trash workflow; do not bypass identity validation, active transfer guards, Live pair consistency, or restore support.
- Apple-native Wi-Fi must use the exact previously trusted device, authenticated encrypted session, and explicitly registered archive. No silent pairing, background credential export, external network access, firewall/VPN changes, or cloud account login. A verified paired transport/AFC/DCIM access proves connectivity only. It does **not** prove successful physical media import, incremental deduplication, or complete metadata. Report each separately; physical transfer and byte-for-byte verification remain acceptance checks until actually demonstrated.
- Only official Apple Devices setup guidance may be offered where necessary; opening a setup link requires the user's action. Never change system settings automatically for convenience.

- iPixly Mini shares the main process and the existing import engine. Windows startup is opt-in per user. Keep gallery work deferred until the window opens and keep background queue actions bound to the authorized archive. Reserve Windows logon, sleep and paired hardware claims for separately recorded acceptance.

## Metadata, performance, tests and releases

- Treat Photos.sqlite/Core Data as an undocumented versioned source: coherent read-only DB/WAL snapshot, bounded I/O, schema and capability checks, exact joins and explicit null/unsupported states. Fail closed on ambiguous privacy flags, missing membership, or unknown logical matches. For explicitly authorized iCloud account/library/archive scope, preserve authenticated original cloud resources with independent cloud provenance if no exact iPhone match exists; never guess a logical merge, restore a known tombstone or claim a derivative is an original. Preserve source provenance; do not equate an inferred quality score with an Apple quality value. Do not add independent face-recognition models or generated semantic categories without a new explicit product decision; Apple-only grouping is the current approved direction.
- A reviewed local iCloud connection must persist only scope-bound, independently validated Windows-encrypted session material **before** the first media transfer, renew only to real provider expiry, and distinguish transient refusal, unavailable storage, cancellation and definitive authentication rejection. Never store a password or expose session material; technical logs contain only bounded typed counters/status. Preserve provider UTC creation claims independently of embedded capture times; never invent a time zone or conflate upload time with capture date.
- When originals are unavailable, keep verified Apple-provided derivatives strictly separate from full originals. Never count a miniature or optimized rendition as a completed original, and never use it to suppress a later verified original import. Cloud linkage is not proof of local or remote file availability. A video poster is not a video or Live motion resource.
- Keep preview/thumbnail and decoder work bounded, cancel stale requests, and preserve original bytes/orientation. Use visible-range prioritization and incremental pagination; avoid large blocking UI updates.
- Tests use synthetic media and temporary SQLite fixtures, never the user's archive, real phone database, photos, pairing records, or private identifiers. Run targeted Rust tests offline and relevant frontend/headless IPC smoke, then integrated regressions. Check USB/Wi-Fi trust failure, pauses/restarts, archive isolation, exact metadata/Live mappings, and explicit destructive confirmation. State what was tested versus not physically verified. Do not run installed application or take over the desktop unless the user explicitly requests it.
- Keep MIT notices and pinned third-party licenses/versions; document any reused code and LGPL decoder obligations. Proprietary products are reference documentation only. Do not add paid or cloud services without separate approval.
- Before packaging: clean reviewed diff, version consistency, green owned tests, verified artifacts and release notes with honest limitations. Do not publish, push, install, or replace an installed build without the user's approval for that release. Keep experimental improvements in a separate branch or clearly scoped candidate; avoid unrelated redesigns during a release.

## Active local acceptance

- Track current priorities in [docs/PRODUCT_PLAN.md](docs/PRODUCT_PLAN.md) and real versus synthetic evidence in [docs/LOCAL_ACCEPTANCE_20261227.md](docs/LOCAL_ACCEPTANCE_20261227.md). Track changes after the public 0.3.7 baseline and outstanding dual-device acceptance in [HANDOFF.md](HANDOFF.md). Follow the [V4 release gate](docs/ICLOUD_V4_ONLY_RELEASE_GATE.md) before preparing a local package.
- Never request another sign-in to diagnose an unresolved SAVE. Inspect numeric save and page reasons first. A fresh refusal stops before media. Independently recheck retained sessions and exact archive authority. Do not reset checkpoints, installations or queues to make an acceptance test pass.
- Test the exact Windows package separately from simulated Apple responses. Confirm the released local executable hash against the extracted payload, including the active provider pin. Keep the public release and untracked design assets untouched.

## Development after public 0.3.6

- Base the new local branch on 2504358. Follow [the integration plan](docs/IMPORT_AFTER_036.md). Preserve the released provider pin, working DPAPI sessions, archive IDs and NSIS resource guards during queue and UI changes.
- Keep the queue view read-only across source projections. Route controls only to the matching archive and the existing action for the exact source or trusted device. Verify cancellation preserves committed files. Keep legacy import receipts readable.
- Keep direct iCloud rendition features disabled until exact provider grants, native receipts, generation checks and promotion into a single library item are integrated. Never use preview availability as original availability.
- Use [the Apple-components and cloud-cover notes](docs/APPLE_COMPONENT_SETUP_AND_CLOUD_COVERS.md) for the current candidate. The setup helper must keep official Store consent and must leave working Apple components alone.
- Verify an extracted, freshly generated NSIS and run the actual previous-to-candidate upgrade in a disposable Windows environment before release. Test Apple prerequisites separately. Use the official Store workflow with owner consent. Do not redistribute proprietary drivers or force installation.

## Follow-up priorities (separate changes)

1. Compare actual People & Pets visibility/order/cover against supported Apple schema using consented, non-sensitive acceptance fixtures; keep unknown states explicit.
2. Physically verify native Wi-Fi incremental import and reconnect for two independently registered archives; verify bytes, queue durability and no duplicate writes.
3. Extend only schema-proven original Apple place/Moment/Memory membership, media subtypes and quality metadata. Keep unavailable fields unclassified.
4. Improve performance, viewer fidelity and UX through measured, reversible changes; preserve the archive and all existing working features.
