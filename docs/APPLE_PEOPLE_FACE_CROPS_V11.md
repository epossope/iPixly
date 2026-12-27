# Apple-authored People face covers, local candidate V11

The source is the already-cropped Apple JPEG derivative, not a guessed crop
of the key photo, local face detection, or a new recognition model. The
[iLEAPP Ph016 source](https://github.com/abrignoni/iLEAPP/blob/main/scripts/artifacts/Ph016AssetPeopleandDetFaces.py)
documents `ZPERSON.ZKEYFACE -> ZDETECTEDFACE.Z_PK`, `ZDETECTEDFACE.ZFACECROP
-> ZFACECROP.Z_PK`, reciprocal face/person/asset relation and the JPEG
`ZRESOURCEDATA` field. It identifies state 5 as validated, type 1 active
and cloud-delete state 0 not deleted. Existing old/new detected-face FK
pairs are reused, and every reciprocal relation, visible/hidden/trash and
person-delete/merge guard must agree. Unsupported schemas, unavailable
source crop, mismatched or ambiguous tags give neutral placeholder.

One crop per observed group, shared immutable bytes within the native
metadata snapshot. JPEG marker/length scan limits input 128 KiB, decoded
dimensions 16..1024, aspect ratio within 2:1, no non-JPEG or trailing content.
The Apple-authored EXIF transform is preserved for the browser's normal
image orientation. No original image is decoded, hashed, moved or altered
for this cover. No faceprints/contact blobs, no external transmission,
no raw photo or crop logs. Maximum 128 crop observations per snapshot.

V11 adds a separate service catalog table, one derivative per existing
per-device People album, exact source key asset UUID and crop content hash.
A new coherent normal Wi-Fi snapshot reconciles only that device's prior
groups under the existing writer gate; USB uses current coherent scan only
when its gate is immediately available. Stale/unavailable/hidden/deleted
source key derivatives are removed from the local metadata table, never
from originals. Exact visible source-only key crops may render for a group
with previously verified local members; a local key that is hidden, missing,
quarantined or unsafe is suppressed. Older incompatible builds must not
open schema 11; preserve service data backup for downgrade.

The UI requests only exact current visible crop revisions, in batches of
at most eight, via a separate read-only command; no original-path grant or
thumbnail decoder lane is used. All returned People cards are circular and
nameless in the overview; missing derivatives use a neutral icon. Local
crop cache preserves same archive+album UUID+crop revision and invalidates
on change. Other collections retain the existing cover workflow.

Synthetic proof uses a 64x64 generated FFmpeg test pattern, not human
media. Tests verify reciprocal source checks and mismatches, hidden/trashed/
state handling, bounded JPEG and orientation-preservation, V10->V11 migration,
local hidden suppression, device-scoped stale reconciliation. Actual iPhone
crop availability remains unverified until normal authorized acquisition;
aggregate diagnostics report exact_valid/unavailable counts only. This
does not establish all Apple People UI ordering or Memories parity.
