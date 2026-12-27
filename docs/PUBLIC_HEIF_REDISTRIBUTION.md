# Public HEIF redistribution readiness / Сборка с HEIF

**Review packet only. Not a statement that public distribution has been
approved.** The existing public profile stays decoder-free. A separately
reviewed decoder-bearing public profile, installer and release must satisfy
the following checklist before publishing.

## Exact library and corresponding-source evidence

- libheif 1.23.7 and libde265 1.1.3 are shared libraries under GNU LGPLv3.
- Both full official source archives and matching LGPL/GPL COPYING texts
  are supplied by the existing reviewed native-heif bundle. The build
  recipe checks pinned archive SHA-256, extracts safe ordinary paths,
  builds shared libraries offline, disables unrelated codec/plugin
  dependencies, then records the exact DLL/import closure.
- The exact 9 resource names, byte lengths and SHA-256 are cross-checked
  with the native application pins, build recipe, local Tauri resource
  list and current public gate by scripts/verify-heif-public-readiness.ps1.
- Read the actual license terms: [GNU LGPLv3](https://www.gnu.org/licenses/lgpl-3.0.html)
  section 4 and incorporated [GPLv3](https://www.gnu.org/licenses/gpl-3.0.html).
  The provided sources and shared DLLs are necessary but not sufficient
  evidence that the full combined-work redistribution obligations are
  satisfied. This is technical preparation, not legal certification.

The public notice app/src-tauri/public-notices/HEIF_REDISTRIBUTION.txt
must be readily visible and bundled only in the reviewed decoder-bearing
profile. It identifies the libraries, licenses, corresponding source and
the recipient's ability to rebuild with modified libraries. Preserve
all third-party notices and license terms, including permission to
reverse engineer for debugging the user's modifications.

## Exact application source and reproducible build route

For the actual public setup, freeze an exact reviewed source revision and
matching version; publish the corresponding application source archive
alongside the setup and SHA-256 manifest. GitHub's matching tag/source
archive is useful only when it actually contains the same complete
revision used to build the executable (including this guide, the build/
provision scripts, lockfiles, installer and native decoder integration).
Do not substitute a later branch, partial source snapshot, or source
without the needed generated/supplier dependencies and instructions.
Review the archive for private or unrelated content before publishing.

A source-only export can be prepared from the clean, reviewed revision:
```powershell
git status --porcelain
git rev-parse HEAD
git archive --format=zip --output=<new-output>/iPixly-corresponding-source.zip HEAD
Get-FileHash <new-output>/iPixly-corresponding-source.zip -Algorithm SHA256
```

Do not run the release export from a dirty tree or distribute a local
workspace containing archives, account data, credentials, or ignored
provider packages. The approved native-heif bundle is generated and
ignored, so it must accompany the source artifact separately in the
reviewed installer/packet.

For a user wishing to rebuild the application using official exact DLLs:

1. Obtain the corresponding application source and the two exact upstream
   tarballs from the release's source packet. Install the required Windows
   desktop Rust/MSVC x64, CMake/dumpbin, Node/pnpm and Tauri prerequisites
   as documented in the repository. Restore dependency lockfiles as-is.
2. Use a new isolated source checkout and output directory. Verify the
   archive hashes in docs/NATIVE_HEIF_DECODER.md.
3. Run the supplied recipe (paths are placeholders):
   ```powershell
   pwsh -File scripts/build-heif-decoder.ps1 -ArchiveDirectory <tarball-dir> -WorkDirectory <new-build-dir> -CMake <cmake.exe> -Dumpbin <dumpbin.exe>
   ```
   Inspect its exact manifest, DLL sizes, SHA-256 and exported/imported
   interface. Compiler or environment changes can change binary bytes;
   the official runtime pin accepts only the official exact binaries.
4. If the newly built hashes match the official approved ones, provision
   them using scripts/provision-heif-local.ps1. If hashes differ, follow
   the personal-rebuild route below rather than bypassing verification.
5. Restore locked app dependencies, run the native HEIF synthetic tests
   described in docs/NATIVE_HEIF_DECODER.md, then build a **personal**
   isolated application using the explicit local HEIF config:
   ```powershell
   Push-Location app
   pnpm install --frozen-lockfile
   pnpm tauri build --bundles nsis --config src-tauri/tauri.heif.local.conf.json
   Pop-Location
   ```
   This is not the public build or an instruction to overwrite an
   installed application.

## Personal rebuild with interface-compatible modified libraries

The official executable loads only compiled-in exact DLL hashes; it does
not accept arbitrary replacement DLLs. That is a security property, not
a prohibition on recipient modifications. The LGPL combined-work route
must provide complete corresponding application source and sufficient
information for a recipient to rebuild/recombine a compatible modified
library. A validated reproducible user-rebuild route is preferred over
weakening the official runtime verification.

1. In a **personal** source/build directory, extract the exact library
   sources, make the desired modifications and keep the corresponding
   modified source archives, license notices and diff/build recipe.
   The stock build recipe refuses modified source SHA, deliberately.
   Adapt your personal copy of the build recipe to apply your reviewed
   modifications after verified extraction, or update its source SHA
   and archive name to your explicitly modified source archives. Do
   not claim that these are the official release's source hashes.
2. Rebuild the compatible shared library interfaces with the same
   architecture, permitted imports, existing ABI and version API.
   Inspect actual DLL hashes, file sizes and imports. Keep the new
   corresponding source and logs. A changed ABI is not automatically
   compatible and must be validated separately.
3. In your **personal application source**, update HEIF_SHA and DE265_SHA
   in app/src-tauri/src/native_heif.rs to the SHA-256 of your actual two
   locally built DLLs. Retain the hash verification and DLL loader's
   safety checks. Keep the expected library version/ABI consistent.
   Update your local provisioning script's pin list and manifest for
   the exact modified source and DLLs; preserve all source/notice files.
   Do not use changes to your personal source to change the official
   public release pins, update feed or installer's official identity.
4. Run the native synthetic decoder, orientation and transform tests
   against your exact rebuilt DLLs, then rebuild the personal app from
   that source with the local config. To debug an LGPL library
   modification, recipients may reverse engineer as allowed by the
   license. Use this matching app+library pair in a separate directory
   or explicitly managed personal installation. The official pinned
   application will refuse those modified DLLs; that is expected.
5. A public distributor should actually prove this modified-library
   build/relink path on a controlled synthetic sample with the exact
   distributed corresponding source and document the result. That
   proof is still outstanding in this packet. Do not describe the
   strict pinned loader as a user-replaceable shared-library mechanism
   by itself.

## No-clobber install/update policy

The current NSIS CheckHeifTargets verifies ordinary files, single link
count and exact names, but it does not compare contents. Merely allowing
known filenames is not permission to overwrite user-rebuilt DLLs.

Required public decoder-bearing path:
- validate registered installation destination, ancestors, dedicated
  native-heif directory and allowed files before any installation writes;
- Stage the exact expected embedded HEIF resources in a private installer
  temporary directory and compare all nine before writing installed files.
  The review-only NSIS function below takes existing path and expected path
  on the stack and returns `1` exact, `0` refusal. Path/ancestor validation
  remains mandatory. An absent bundle allows fresh install; a complete
  byte-identical existing bundle allows update without touching those files.
  Partial, changed, extra or linked bundle refuses before main executable
  copy. Preserve user modifications and explain how to build/use the matching
  personal application or explicitly manage a separate official repair.
- Set overwrite OFF for every native-heif resource even after successful
  preflight; a preflight check is not permission to overwrite and cannot
  promise a hostile same-user race is impossible. Fresh copy installs only
  exact approved bytes. The official loader independently rechecks exact DLL
  SHA-256 and refuses nonmatching libraries. No silent delete or overwrite.
  Future incompatible official version needs explicit managed migration.
- Uninstall preserves the optional native-heif bundle including user
  replacements and source. Never touch application archive/media.
- `app/src-tauri/nsis/heif-public-exact-check.nsh` is a review-only native
  exact-byte comparison function. Stack order: push existing full path,
  push expected full path, call `IPixlyHeifPublicExactFile`, pop result (1/0).
  It checks read-only ordinary single-link file handles, bounded nonzero
  length up to 16MiB, and complete chunk equality. It clobbers registers
  R0..R9 and 0..8; save any needed caller registers. It performs no writes.
  Caller validates all ancestors and exact complete name set, stages expected
  bytes securely, checks every file before main copy and preserves paths.
  This module is not yet wired to current installer templates; integration
  and actual public-bearing installer tests are still required. Never alter
  the current decoder-free public profile simply to bypass its gate.

## Acceptance gates

Before a release can be considered ready: inspect actual packaged source
and licenses (including LGPL/GPL notices); verify exact installer contents
and embedded bytes; confirm no overwrite/path policy on fresh install,
same-version update, changed/user-rebuilt decoder, hardlink/junction and
uninstall using synthetic targets; verify official runtime exact-pin
rejection and actual personal modified-library rebuild path; review
dependency/security/license compliance including all license obligations.
Generate release identity, exact setup/source SHA-256, source revision and
explicitly reviewed public manifest. Signoff must be separate from the
existing local-only gate; do not publish the local HEIF overlay as if that
were a reviewed public bundle. iCloud provider redistribution is a
separate gate and not enabled by this HEIF packet.

## Read-only verification commands

```powershell
pwsh -File scripts/verify-heif-public-readiness.ps1 -Bundle <approved-native-heif-directory>
pwsh -File scripts/test-heif-public-readiness.ps1 -ApprovedBundle <approved-native-heif-directory> -TestWorkspace <fresh-synthetic-dir>
pwsh -File scripts/test-heif-public-exact-check.ps1 -TestWorkspace <fresh-synthetic-dir>
```

This packet does not install, launch any decoder, modify a real archive,
change the public profile, or publish anything.

## Integrated full-public-preview policy
The separate 	auri.public.full.conf.json profile includes the HEIF notices and the exact nine resources. The original decoder-free public profile is unchanged. Before writing the main executable, the installer rejects a linked, partial or nonmatching existing HEIF bundle and compares each of the nine held ordinary files against the exact embedded payload staged inside its private plugins directory. Copying HEIF resources also uses SetOverwrite off; the uninstaller retains the HEIF directory. The official app never loads altered DLL bytes; a recipient may build a personal application with interface-compatible modified libraries using the above source route. No replacement of user-rebuilt files is performed. This is an implementation check rather than legal certification.

The corrected build recipe is SHA-256 4be18b9aec8bd81609839a70838be6ecb919e35525f5dc6da034976aa497a99c (6070 bytes; PowerShell parser clean). Older private local candidates contained an invalid recipe. The public installer accepts that exact 6932-byte legacy recipe only after byte-for-byte comparison to the embedded historical reference (HEIF_LEGACY_RECIPE.txt, SHA-256 c7876af671c63d12b43acf16f318e42df0432d9082c591d979f412ef6babdac5). It never executes that reference; it replaces only the verified obsolete recipe with the corrected one. All other altered/partial bundles are refused and preserved. The exact official DLLs and corresponding upstream source hashes are unchanged.

## Corresponding source acceptance
A separate offline rebuild of the approved libheif/libde265 source archives added one benign extra libheif export; original behavior and import closure remained unchanged (466→467 libheif exports; libde265 91→91). The personal build produced different DLL hashes 37ac43bd72d2f449f317ff721943e82af9c3c5dbe94fb67118cd1b42a90cab62 and 07c9dbecfe17189b8fa889312a1b0c42228b09e7456f677a14facd3d472d1493. Rebuilding the application with only the two personal SHA constants changed successfully passed the actual native synthetic HEIF grid, rotation, mirror and invalid-file decoder tests. Official package pins unchanged. This confirms a technical source rebuild/recombination path, not legal certification. No user photos or installed app were used.
