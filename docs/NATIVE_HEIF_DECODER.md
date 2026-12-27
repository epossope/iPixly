# Local primary HEIF decoder candidate

## Why a dedicated decoder

The previous isolated libmpv renderer was intentionally blocked on HEIF metadata with EXIF or transforms, but a single coded stream is not necessarily the primary image. FFmpeg's HEIF demuxer exposes coded tiles plus tile-grid presentation metadata, not a composed primary photograph. Mapping the first video stream is therefore not a valid photo preview. See the [FFmpeg tile-grid implementation](https://ffmpeg.org/pipermail/ffmpeg-cvslog/2024-February/141015.html) and [AVStreamGroupTileGrid](https://ffmpeg.org/doxygen/trunk/structAVStreamGroupTileGrid.html).

The `native-heif` child-only decoder selects the actual primary image with `heif_context_get_primary_image_handle`, decodes to RGB with normal HEIF transforms enabled, validates dimensions/stride, and scales an in-memory preview PNG. No EXIF or XMP is copied to the preview; HEIF orientation is defined by its item transforms, not by applying the informational EXIF rotation again (see [official libheif API](https://github.com/strukturag/libheif) and [libvips HEIF transform rationale](https://github.com/libvips/libvips/blob/master/libvips/foreign/heifload.c)). Direct single-coded, metadata-safe AVIF/HEIF may still use the old mpv fallback; derived grids cannot. Original media is not changed. The image is a bounded display preview, not a lossless full-resolution export or guaranteed HDR color match.

## Reproducible native source build

Official release assets (source only; no official Windows binaries in release asset lists):

- [libheif v1.23.7 security release](https://github.com/strukturag/libheif/releases/tag/v1.23.7), `libheif-1.23.7.tar.gz`, SHA-256 `f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475`.
- [libde265 v1.1.3](https://github.com/strukturag/libde265/releases/tag/v1.1.3), `libde265-1.1.3.tar.gz`, SHA-256 `554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905`.

Save those exact two files; run `pwsh -File scripts/build-heif-decoder.ps1 -ArchiveDirectory <directory> -WorkDirectory <new-isolated-directory> -CMake <cmake.exe> -Dumpbin <dumpbin.exe>` (default generator Visual Studio 16 2019 x64). The script checks source hashes before extraction, rejects unsafe entries, configures offline and builds one job using MSVC MultiThreaded runtime. All optional codec backends except built-in libde265, encoders, plugin loading, examples and unrelated dependencies are disabled. Actual tested compiler: MSVC 14.29.30133, bundled CMake 3.20.21032501. The build creates matching source tarballs, license texts, logs, import report and manifest, not an installation or public release.

Exact tested library closure:

| DLL | Bytes | SHA-256 | Imports |
|---|---:|---|---|
| heif.dll | 1759744 | `e0d7202d09b69e71ad76cb3ef3edc2a706258b1c245ec2539bd979e17ba24171` | `libde265.dll`, `KERNEL32.dll` |
| libde265.dll | 556544 | `b8a6cba21235650f7f2400f35c5e49c2d8eef4942ae3b7c44656079016b1006c` | `KERNEL32.dll` |

The build recipe is reproducible from the pinned source versions, but PE bytes can differ with toolchain/environment/timestamps; independently inspect and update exact Rust pins after each rebuilt package and rerun tests. The worker searches solely the dedicated `native-heif` directory next to its canonical executable, verifies ordinary non-reparse locked DLL handles and exact hashes, prevents arbitrary plugin/extra DLL load, and uses DLL-directory/System32-only loading. Missing or altered packages fail closed. The decoder uses an inherited already-authorized file handle only, ≤32 MiB compressed input, ≤67,108,864 pixels, one decode thread per worker, bounded child lifetime and PNG wire size; the 256px grid and 1600px viewer have independent single-child slots. No package is automatically fetched or installed by this change.

## Distribution obligations

Both libraries are LGPL v3 ([libheif COPYING](https://github.com/strukturag/libheif/blob/v1.23.7/COPYING), [libde265 COPYING](https://github.com/strukturag/libde265/blob/v1.1.3/COPYING)); do not copy older third-party runtime binaries. Any future distribution must include the actual notices/license texts and exact corresponding source archives plus build recipe, and provide app source and build instructions sufficient for users to rebuild/relink with interface-compatible modified libraries (replace pins in locally rebuilt app); confirm LGPL compliance before publication. Do not claim the normal decoder-free public installer contains this optional bundle. The local bundle is not a separate installer and does not contain any original media.

## Acceptance

Run the normal `cargo test --release --offline --locked -p ipixly-app native_heif::tests`, then with `IPIXLY_HEIF_TEST_DIR` set only in the test environment to the verified generated `native-heif` directory, `cargo test --release --offline --locked -p ipixly-app native_heif::tests::approved_primary_grid_and_transforms -- --ignored`. Synthetic 2x2 grid, orthogonal rotation and both mirror axes compare actual RGB pixels. No runtime directory override is exposed in production. Test original files only with owner authorization; no original or decoded pixel data is logged or retained.

## Local installer handoff only

After building and reviewing the exact native package, `pwsh -File scripts/provision-heif-local.ps1 -VerifiedBuildDirectory <MSVC-build-work-directory>` copies the two approved DLLs, matching license texts, source archives, recipe, manifest and this document into the ignored `app/src-tauri/native-heif/`. It verifies every pinned byte resource, refuses unknown/mismatched existing copies and verifies the public profile is unchanged. Then a separately authorized **local** installer build uses `pnpm tauri build --bundles nsis --config src-tauri/tauri.heif.local.conf.json` from `app`. Never use this profile for the public decoder-free release script. Check the exact installer/executable/embedded DLL hashes and local source manifest before any install. No public update is changed.

The local installer validates the dedicated directory, exact flat target names, regular files and single-link count before replacing anything. The local uninstaller intentionally preserves the optional `native-heif` bundle (about 5 MB including source and notices), including any user replacement; it remains outside archives and application data, and public updates do not touch it. A later public distribution requires a separately reviewed exact-hash removal/replacement flow. See `scripts/test-heif-installer-paths.ps1` for the path-only synthetic harness.
