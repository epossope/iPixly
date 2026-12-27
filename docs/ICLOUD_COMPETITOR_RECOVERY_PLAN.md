# iCloud: product workflow and failure/recovery checklist

2026-12-27 — local development notes. User goal: Connect iCloud → enter Apple Account/password → 2FA only when Apple requests it → use the selected archive → begin import; plain status and recoverable failures. No manual original/date, no extra app dependency in normal iPixly UX. No password logging or plaintext storage; no automatic deletion in iCloud or on PC. Private Apple Photos web protocol is not an official public Photos API and may change.

## Competitor evidence (primary sources)

- iMazing prompts for an Apple Account when device originals were offloaded by Optimize Storage; credentials protected in Windows Credential Manager/macOS Keychain: https://imazing.com/guides/how-to-manage-and-transfer-photos-between-iphone-ipad-and-computer?category=photos and https://downloads.imazing.com/windows/iMazing/3.6.5/release-notes.html.
- CopyTrans Cloudly documents selected-folder original downloads, incremental updates, album structure, and limitations for shared libraries: https://www.copytrans.net/copytranscloudly/. Its support documents interrupted downloads, connection problems, duplicates and playback problems: https://www.copytrans.net/support/troubleshooting-steps/. Do not copy proprietary internals. User-facing one-click flow is a reference, not evidence of flawless operation.
- icloudpd documents stable asset-ID tracking, independent archive/download operation, temporary download suffix and resumption, periodic runs, and session verification: https://github.com/icloud-photos-downloader/icloud_photos_downloader/blob/v1.36.2/README.md and https://github.com/icloud-photos-downloader/icloud_photos_downloader/blob/master/docs/reference.md. Its issue tracker documents expired signed CDN URLs (410): https://github.com/icloud-photos-downloader/icloud_photos_downloader/issues/1025. Treat that as reported failure mode, not universal proof. Refresh metadata for the same authorized asset/role, never blindly reuse the stale URL.
- Apple's CloudKit asset dictionary calls fileChecksum an upload signature, not a plain SHA-256: https://developer.apple.com/library/archive/documentation/DataManagement/Conceptual/CloudKitWebServicesReference/Types.html. Use it as opaque provider identity; independently hash local staged bytes. Complete HTTPS body/range and type checks are not proof that every object was returned. iCloud for Windows also documents edited-photo duplicates, different Live representations and deletions propagating: https://support.apple.com/en-ca/118445. iPixly is an append-only archive, not a bidirectional mirror.

## Acceptance and implementation targets

| Condition | Required behavior |
|---|---|
| First login, no phone/reference file needed | explicit selected archive + owner consent; native same-style sign-in and optional 2FA; bind actual account/library/zone; no renderer credentials, no password storage |
| Temporary network failure, timeout, 429, 5xx | bounded backoff, respect Retry-After, keep queue and partial bytes, continue unrelated files, report retry status |
| Expired signed URL 403/410 | independently refresh exact asset/role metadata in current authenticated scope, repeat only according to bounded budget; no stale cross-asset reuse |
| Session expired/challenged/revoked | pause affected cloud lane, one clear reauthentication action; no automatic password retries or bypass, no impact on USB/Wi-Fi lanes |
| Interrupted large file | durable per-role checkpoint, compare authenticated resource identity and full Content-Range start/end/total; independently verify prefix or safely restart; no incomplete file in gallery |
| Complete file | expected size, full range/HTTP, type validation; local SHA-256 independently verified before no-clobber atomic publication; opaque provider signature separately tracked |
| Duplicates/Live/RAW/edited | exact account/library/zone + asset ID + resource role, preserve distinct logical records, never use filename/size alone; same bytes only alias under independently established source role; preserve Live still/motion pair and unmodified original |
| Missing or changed album visibility | report incomplete counts and unavailable reason, no fabricated records; shared libraries separately authorized; never delete originals based on missing scan |
| Disk full/removed archive/lock conflicts | pause that archive, preserve queue/stage, no hidden overwrite or cross-device leakage; resume after verified same physical archive |
| User cancels or exits | close only owned provider/worker, stop future operations, preserve validated checkpoints; no indefinite modal or forced restart |
| Per-file permanent refusal | distinguish no original, unsupported format, auth, access policy, mismatched identity/size/type/bytes and local I/O; show readable count and retry action; log bounded typed phase/error/time only (no URLs, tokens, account names, file contents) |

First local V3 candidate is a no-reference native login and bounded automatic staging of one ordinary original with verified local SHA and exact source-role gate. Real provider authentication/transfer, persistent session, archive publication and mass import still require actual proof. Do not display connected/synced status for unverified stages; do not claim complete library on count alone. No data deletion modes, no broad access or fallback outside explicit owner intent.

## Local acceptance: 2026-12-27

- Build 3a1f9b7: native dependency bootstrap corrected; exact isolated pre-prompt/cancel test passed in 4.77 s without credentials or network. Installed and verified; real native login dialog appeared.
- Owner completed sign-in and reported the available library count objects and a received, verified temporary original. The actual app summary showed `Access verified`, the available library count objects, and `Session ended; originals not transferred`. First ordinary-original staging is therefore owner-confirmed; no claim of archive publication, complete import, durable session, or all media types.
- Keep first successful acceptance as a regression case. Preserve app-native secret entry, but match iPixly light/dark theme for login and verification; no passwords in renderer or telemetry.
- Next: bounded paginated resource plan, authoritative source identity and per-archive idempotent receipts, append-only publication (never remove PC media if source is absent), clear retry statuses; separate durable session work only with proven minimal credential scope and Windows encryption. Unit/synthetic tests are not proof of actual full sync.
