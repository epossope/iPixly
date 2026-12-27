# People covers: explicit exact source-key photo fallback

The native V11 Apple-provided JPEG crop remains the first and preferred
source. A prior actual authorized snapshot yielded zero accepted derivatives.
The old Collections UI excluded all People from the ordinary album cover
loader; missing crops therefore stayed neutral even when a proven Apple key
photo was already in the archive.

The separate fallback requests only a bounded 256px thumbnail of the exact
backend apple_key_photo_asset_id. The catalog derives that ID from a proven
People key link and a visible photo member in the same group with an original
resource; the UI additionally requires one available verified catalog still
original and refuses hidden, unavailable, unverified, motion and browse-only
resources. No arbitrary first/matched-looking group member. No face model,
geometry inference, private content inspection, source phone access, or
new permission. Existing thumbnail command remains the sole read path.
Groups with missing or ambiguous key originals stay neutral.

Exact source crop wins over fallback; thumbnail object-fit contain deliberately
avoids guessing a face crop. The fallback tooltip says it is the Apple key
photo, with no face crop. The existing archive/group/face revision guards
remain; fallback cache additionally requires same archive, album UUID, exact
asset ID, resource path/hash/size. Stale responses are discarded. Requests are
bounded in groups of eight and retries for transient absence; missing or
failed direct crop does not cause repeated arbitrary file requests.

Synthetic validation: 11 exact Apple JPEG derivatives (64px decoded) plus
one distinct synthetic Apple-selected key photo (32px decoded, object-fit
contain), two missing/hidden key placeholders, no person names, circular.
The synthetic direct-crop corruption case falls back to the same exact key
thumbnail; restoring the original crop revision takes precedence again.
Full collections UI smoke, Vite build and pure selector/validation test pass.

This is not a face close-up if the actual Apple derivative is absent.
Current docs/APPLE_FACE_GEOMETRY_PROBE.md records render_basis_proven=0.
Before attempting an exact geometry-derived cover, controlled synthetic
same-version iPhone tests must establish the coordinate basis, Y-axis,
size convention, orientation/mirror transforms and exact matching
adjustment/render rendition for every accepted case. Until then, no
geometry crop is produced and no new grouping is inferred.
