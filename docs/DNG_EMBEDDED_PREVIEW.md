# Embedded DNG preview fallback (candidate, not wired into the application)

**This product includes DNG technology under license by Adobe.**

This is a narrow read-only extractor for a primary rendered JPEG embedded in
a classic TIFF-based DNG / ProRAW file. It is not a camera RAW developer,
does not render sensor data, and does not convert or alter the original.

## Scope and security

- Accepts the classic TIFF 42 header in little or big endian with a supported
  DNGVersion tag in IFD0. Traversal is restricted to bounded image IFD /
  SubIFD trees. No MakerNotes/private offsets, arbitrary signature scanning,
  BigTIFF, lossless RAW JPEG, alternate renders, masks, JPEG XL, or assembling
  multistrip/multitile data.
- Selects a primary preview explicitly marked NewSubFileType=1, with JPEG
  Compression=7, 8-bit YCbCr or grayscale, and exact width/height, sample count,
  single strip or exact single tile offset and length. Standalone baseline JPEG
  marker and table structure must agree with the TIFF declaration. No
  abbreviated JPEGTables streams, progressive JPEG, or guessed RAW streams.
- Preview orientation must be explicitly present in its own IFD and valid
  1–8. A conflicting or malformed internal EXIF orientation is rejected, as
  is duplicate EXIF. The returned JPEG keeps the encoded pixels unchanged,
  strips previous APP1 metadata and inserts exactly one authoritative EXIF
  Orientation. Display dimensions account for transposition. The consumer
  must honor the orientation once (e.g. the browser's normal image behavior);
  it must not rotate again. Nondefault/unknown preview color-space declarations
  are rejected instead of guessing color conversion.
- Grid request limits: 2 MiB per JPEG, maximum edge 2048 pixels, ≤2,100,000
  pixels, ≤8 MiB cumulative JPEG reads. The optional 1600-size request has an
  8 MiB / 8192 edge / 16 MP bound, but should not be connected to the full RAW
  viewer initially. Metadata reads ≤512 KiB, at most 64 IFDs, 512 entries per
  IFD, 32 SubIFDs, depth 16 and eight candidate JPEG attempts. No full-file
  loading or scanning. Choosing the smallest sufficiently sized declared
  preview limits unnecessarily large grid images.
- Entry point: `extract_dng_preview(&mut authorized_held_file, 256)` returns an
  `EmbeddedPreview` with JPEG bytes, encoded/display dimensions, orientation,
  and explicit `PreviewQuality::EmbeddedJpeg`. It accepts Read+Seek and does
  not open a path, write anything or confer access. Archive authorization,
  current session/cancellation, identity checks and size/IPC budgeting must
  stay in the caller. Use the existing decoder/Shell first; fallback only
  for DNG grid requests under the same held file. No dependency or DLL.
- The JPEG marker parser validates structure but does not entropy-decode the
  image; browser/decoder errors must remain recoverable. An uncommon DNG
  without the supported preview should display an honest unavailable marker,
  not a raw frame or a misleading full-resolution image.

## Evidence

Standalone tests use existing synthetic 80×40 JPEG and a generated 320×160
JPEG of flat rectangles (not personal media). The synthetic TIFF containers
are preview-parser fixtures, not fully developed camera RAW DNG samples.

```powershell
rustc --edition=2024 --test app/src-tauri/src/dng_preview.rs -C opt-level=1 -o target/dng-preview-tests.exe
.\target\dng-preview-tests.exe --nocapture --test-threads=1
```

6/6 tests passed: both byte orders, all eight EXIF orientations with unchanged
encoded pixels, declared preview selection / exact single tile, malformed
and unsupported structures, conflicting EXIF, and less than 4 KiB read from
a fixture exceeding 3 MiB. Real Apple ProRAW files, WebView rendering of
returned bytes, archive integration and full RAW rendering are not verified.
Do not advertise universal RAW or DNG support from these tests.

## Primary references (used for format behavior, no implementation copied)

- [Adobe DNG 1.7.1.0 specification](https://helpx.adobe.com/content/dam/help/en/camera-raw/digital-negative/jcr_content/root/content/flex/items/position/position-par/download_section_733958301/download-1/DNG_Spec_1_7_1_0.pdf),
  sections DNG Format Overview, TIFF tag restrictions, DNGVersion and PreviewColorSpace.
- [Adobe TIFF technical notes](https://helpx.adobe.com/content/dam/help/en/camera-raw/digital-negative/jcr_content/root/content/flex/items/position/position-par/download_section_1690056821/download-2/TIFFphotoshop.pdf),
  JPEG compression and complete versus abbreviated streams.
- [Adobe DNG format and patent license](https://helpx.adobe.com/camera-raw/desktop/dng-and-file-formats/digital-negative.html).
- [Adobe TIFF Orientation values](https://developer.adobe.com/xmp/docs/xmp-namespaces/tiff/).
- [LibRaw C++ API](https://www.libraw.org/docs/API-CXX.html) and
  [thumbnail orientation data](https://www.libraw.org/docs/API-datastruct-eng.html):
  the reference for extracting existing JPEG preview bytes rather than
  demosaicing RAW. LibRaw is not linked or distributed by this change.
