# Preview-only Apple recovery (disabled experiment)

Apple documents that Optimize Storage keeps smaller copies on-device while
full-resolution originals are stored in iCloud:
https://support.apple.com/en-us/105061 .
Neither this statement nor a cloud GUID names a retrievable local resource.
The existing media AFC interface is not a PhotoKit asset request API.

A concrete prior-art cache path is already used by our USB gallery:
`/PhotoData/Thumbnails/V2/DCIM/<folder>/<filename>/5005.JPG`.
Rollport uses this exact path and ios_transfer reports cached JPEG dimensions
around 360x480 on iOS 26.1:
https://github.com/artificiadrian/rollport
https://github.com/AlexBeesley/ios_transfer/blob/main/README.md
These are cache previews, not proof of an optimized high-resolution photo;
for a video or Live Photo they could be only a still poster. There is no
evidence this cache exists for every missing object on iOS 27.3.1. The current
app requires a matching original stat before reading this path. The present
experiment deliberately does not change normal thumbnail or original imports.

## Candidate

Feature `experimental-apple-preview-only` is off by default. The existing sync
command accepts an explicit optional `previewCheck:true` only in a feature-enabled
candidate; the card displays a button only following idle complete bounded
coverage with unobserved DCIM primaries. A one-shot process-memory grant binds
the exact device/archive epoch and queue generation, expires in ten minutes,
and performs the stat sample only after a fresh full pass, with current
source revision checked before/after. Pause/cancel/disable, failure, changed
binding or expired grant denies the sample. It never resumes a paused device.
No automatic probe or new file storage is enabled. Ordinary user-requested
full sync may naturally import originals as usual.

* Core `apple_preview_only::plan`: exact visible DCIM primary, stable UUID,
  narrow single-folder path. Requires independently authenticated device,
  canonical archive and source revision, unique identity across the complete
  source, current missing-original evidence and current eligible disposition.
  Already-saved, trash, unknown and busy cases are denied.
* App `LanConnection::preview_cache_available`: an explicit single-plan
  stat-only operation over the existing pinned authenticated AFC+heartbeat,
  exact six parent directories and final 5005.JPG, no alternative paths,
  regular non-link candidate 4..512 KiB. 10s overall, no file open or read,
  no private output. True is only a candidate cache entry observed; false
  includes absent, unsafe shape or size. A connection/protocol failure is an
  error, not evidence the preview is absent. It drops the interrupted stream.
* Core `read_one` synthetic contract: exact no-follow open, before/after
  identity/mtime/size for every component, bounded chunks, exact EOF,
  cancellation and scope checks, JPEG header/dimensions, local derivative
  SHA256. No bytes enter the original catalog. It intentionally requires a
  stronger no-follow open/identity primitive than demonstrated native AFC.
  A real read adapter is NOT supplied. The JPEG header check isn't a decoder;
  a future sandboxed bounded image decoder must validate the stream.

## Actual acceptance, then storage

1. User explicitly requests checking small copies. The new app-owned opt-in
   availability scan uses the current **fresh completed traversal**
   unobserved-visible set, exact source snapshot and native archive/device
   lease; no new arbitrary path interface. These stat-only checks need no
   original data. Use 16 candidates/10 seconds per bounded step and report
   checked / regular cache candidate / unavailable or denied / unchecked.
   No filenames, IDs or pixels leave the app. For aggregate stats, use a
   distinct stat grant, not claim that an unobserved object is proved missing.
   Retry only under the same source revision; do not block ordinary sync.
2. If actual iOS supports cache presence, establish source mapping and
   no-follow read authority. An exact path may still name a stale cache;
   preserve the explicit distinction of a candidate preview, not verified
   original. If no authority, retain availability-only diagnostic.
3. Preview-only files belong in an independent metadata area scoped to the
   chosen archive and device, one record per exact Apple UUID + derivative
   role (still preview). Record source revision/path version, derivative
   SHA256, dimensions and provenance; use atomic no-clobber staging with
   on-disk integrity, current disposition and directory guards. Never
   overwrite or remove originals, never add an original-ready observation,
   never increment original verification/coverage. No filename or size
   matching. A video still must not masquerade as a recovered video.
4. The gallery may present a separate preview-only placeholder/card and
   explicit quality label. When the exact missing original arrives later,
   use normal SHA256 original publication and the same logical resource
   identity to promote one card; keep derivative outside original dedup and
   mark superseded. Trash and explicit removal must remain authoritative.
   This requires separate migration/UI tests; no such persistence currently.
5. An iCloud full original is still the route to full fidelity. Do not
   disable Optimize Storage, change phone settings, attempt private app
   paths, or perform any cloud/download action silently.

Synthetic tests use only a generated database, fake JPEG header/opaque
bytes and fake AFC wire replies. No actual phone or personal archives.
