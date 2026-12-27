# Apple People geometry: evidence boundary and controlled acceptance

The V11 native JPEG crop route was verified synthetically, but the authorized local snapshot produced no valid exact derivatives. That result does not prove geometry unavailable or that any other
face/image can safely be substituted.

## Evidence
- iLEAPP Ph016 source:
  https://github.com/abrignoni/iLEAPP/blob/main/scripts/artifacts/Ph016AssetPeopleandDetFaces.py
  identifies key face, asset/person FK, center X/Y, size, source width/height,
  adjustment version and asset face-adjustment-version fields. It does not
  document whether the source coordinate basis is before/after EXIF transform,
  edited-render geometry or raw original, or the Y axis and size unit.
- iOS runtime declarations:
  https://github.com/nst/iOS-Runtime-Headers/blob/master/PrivateFrameworks/PhotoLibraryServices.framework/PLDetectedFace.h
  confirm those source properties and the representation accessors, but no
  transform implementation or coordinate semantics.
  iOS 26.1 runtime headers list the same Photos/PhotoLibraryServices classes:
  https://developer.limneos.net/?framework=PhotoLibraryServices.framework&ios=26.1
  https://developer.limneos.net/?framework=Photos.framework&ios=26.1
  exact class header detail not accessible in this research session.
- osxphotos reference implementation:
  https://github.com/RhetTbull/osxphotos/blob/main/osxphotos/personinfo.py
  documents its macOS Photos convention: normalized face center with inverted
  Y for upright input, size diameter relative to longest side, orientation
  transforms for all 8 tags; importantly the face rectangle may refer to
  the current edited image, not the original. That is not a proven
  cross-version mapping for our actual iOS source or its imported HEIF.
- Apple Vision observation coordinate docs describe that API's boxes only,
  not the private Photos.sqlite fields:
  https://developer.apple.com/documentation/vision/vnfacelandmarks2d

Therefore no geometry-generated cover is enabled. The added opt-in diagnostic
returns only fixed aggregate counters: exact visible same-person still key
relationship, normalized numeric ranges, same/swapped dimensions or aspect,
orientation buckets, version equality, DCIM path hints, and direct derivative
rejection reason. No face coordinates, file paths, UUIDs, BLOBs, names or
personal pixels are emitted. A DCIM hint is not a full local original proof.
A blob shape candidate is not a validated JPEG. Numeric plausibility and
version equality never imply a coordinate basis: render_basis_proven=0.

## Controlled physical validation (future opt-in, no private faces)
1. Create a public synthetic test board with distinct non-real portrait
   graphics at known asymmetric pixel locations (e.g. upper left, lower
   right) and visible orientation corner markers. Prefer a generated
   non-personal portrait if iPhone Photos does not detect a drawing.
   Record expected face rectangles and SHA of each test original locally.
2. Prepare independent landscape and portrait files, plus distinct EXIF
   orientations 1, 2, 3, 4, 5, 6, 7, 8 (including mirrored and transposed);
   verify original file dimensions and actual displayed orientation using
   existing synthetic decoder regression. Ensure each imported test asset
   has a separate exact SHA; do not assume iPhone preserves metadata.
3. With the user's consent import ONLY these test files into the phone,
   wait for Apple's own People analysis, select a known test person/key
   image in Photos. The user verifies the selected synthetic face; no
   extra local recognition and no personal photo reads.
4. Obtain a coherent authorized native snapshot, limit probe to exact
   identified test asset UUIDs and verified original byte identity. Compare
   candidate coordinate transforms to ground-truth synthetic rectangle and
   orientation markers. Log only aggregate pass/fail per transform and
   orientation, never source identities or photo content.
5. Repeat with an explicitly rotated/cropped edited test image. Unless the
   matching source rendering and adjustment version can be proven identical
   to the archived resource, reject that case. An unedited-looking file
   or matching dimensions alone cannot prove that.
6. Require one unambiguous basis that correctly covers every accepted
   orientation/aspect and the intended key face, with out-of-range and
   ambiguous cases refused. Only then enable a versioned source adapter
   and a bounded cached photo-only decode/crop path. Unsupported versions
   remain neutral. A synthetic test of a guessed equation alone is not
   evidence about real Apple database semantics.

No personal media was accessed for this work. No UI crop, schema migration,
image decoder or production import path was changed.
