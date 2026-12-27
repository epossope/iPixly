# Apple collections: member thumbnail recovery

The previous collection grid used the numeric UI asset_id as its thumbnail
cache key. A final null could survive reload, resource availability changes
and collection navigation; a response from an earlier view could publish
against a new resource with the same row ID. That did not prove an original
was absent. In addition, the library and USB grid received decoder bootstrap
state, but the collection page did not.

The collection grid now caches by active archive plus exact asset UUID/ID,
resource path, SHA, size, type, browse session and availability. A callback
must match the captured archive, request sequence, decoder generation and
current resource token before updating current thumbnails. Unavailable
resources stay unavailable until the resource state changes. Failed previews
are cleared on an explicit reload or successful decoder readiness event;
a viewport revisit may retry a terminal failure after a bounded cooldown,
not continuously on every render. Existing two lanes, bounded small batches,
three transient attempts, 160 visible IDs and 192 cached entries remain.
Broken image events include the exact source so an older DOM event cannot
poison a newer thumbnail with the same ID.

People still prefer exact stored Apple JPEG face crop; the only alternative
is the exact Apple-selected verified local key photo (not a face crop).
When decoder becomes ready, existing missing cover requests can try again.
No arbitrary first member, face detection, geometry inference or new source
access. Album membership and Live motion/still separation are unchanged.

The already-existing backend validates archive, active browse scope, exact
regular original and source file version; it prefers cached exact Apple
thumbnail for grid, then Windows and the held-handle isolated decoder.
Its orientation/HEIF/Live validation is not replaced by this frontend fix.
A truly inaccessible or unsupported original remains neutral; a cloud-only
member cannot produce a local preview without authorized verified import.
No claim is made that a specific user's missing image will decode.

Acceptance: use an actual Apple People collection with verified local
originals; confirm member JPEG/HEIC/Live still tiles render, leave and return,
and confirm new imports/reloads do not show stale images. If a decoder
becomes available, failed local previews should retry in-place. If a source
original or exact Apple key remains missing, the UI must stay truthful.
No personal photos or album database accessed in development/testing.

Verified synthetic regressions:
- Node identity/stale-reply test PASS, including different archive,
  source asset/path/hash/availability and decoder/request generation.
- Vite production build PASS.
- Full isolated mock collections browser smoke PASS, including three
  terminal HEIC thumbnail misses followed by decoder-ready recovery
  without leaving the People collection; a delayed old thumbnail reply
  discarded after collection rescan/new resource at the same asset ID.
- Exact Apple crop/key fallback, eight JPEG EXIF orientations, Live
  separation, quick JPEG lane while complex decode blocked, and zero
  JavaScript errors remained green.
