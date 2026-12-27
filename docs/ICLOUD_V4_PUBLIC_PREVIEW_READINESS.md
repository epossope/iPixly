# Public experimental iCloud package readiness (0.3.5)

This is a packaging/disclosure candidate, not an Apple-approved integration,
not public hardware acceptance, not a release action. Runtime pin is exactly
9deeaf6: 2161 files, 206 directories, 45,795,079 bytes, tree SHA-256
981bff4c423e0acbd0bbe2809f28d6c41c4fa6d539d658156ec38ac2c280a091,
local manifest 1f42c93383e99d947a147f6eec23760af546b2d8d49e0afe10a9497b025b9e43.
Local preflight verifies every file, tree, builder and compiled pin. This local
manifest stays byte-identical and public_distribution=false. It is not
silently rewritten or used as public permission.

## Source disclosure and licenses

- [MPL-2.0 §§3.1,3.2](https://www.mozilla.org/en-US/MPL/2.0/) and [FAQ](https://www.mozilla.org/en-US/MPL/2.0/FAQ/) require covered source availability and conspicuous recipient notice. Exact source artifacts and distributed .py/data are included rather than relying on mutable upstream links alone. certifi is MPL-2.0; fido2 2.2.1 is BSD with Apache HID code and MPL public suffix data; tqdm includes MPL-2.0 and MIT. [certifi source](https://pypi.org/project/certifi/2026.10.23/#files), [fido2 source](https://pypi.org/project/fido2/2.2.1/#files), [tqdm source](https://pypi.org/project/tqdm/4.70.1/#files).
- [CPython 3.14.11 release](https://www.python.org/downloads/release/python-31411/) exact embedded AMD64 archive hash matches builder. [PSF license and incorporated software notices](https://docs.python.org/3.14/license.html) retained, exact upstream source tarball included.
- All 35 exact wheel hashes and 43 runtime notice files verified. Preserve all runtime notices including mixed BSD/Apache/PSF/MIT/ZPL and incorporated software. Audit wheel metadata for cryptography and Python native dependencies; do not classify an entire package by a misleading single label. Runtime is independently pinned; source bundle contains exact distributed source, original pinned wheel inventory/URLs, builder, all reviewed child code, actual modified MIT pyicloud_ipd base/session/authentication and jaraco/context/keyring source. No real credentials or user data.
- Official HTTPS source archive downloads and SHA-256 verified:
  certifi-2026.10.23.tar.gz a9895e6e2758b371e0545e321a3a8fd1fcfd9829ada8824a936dfb16aaaf36cd;
  fido2-2.2.1.tar.gz 85787428a94c3f8eaf72f0ff30afba983b559a1b1b795c93318c81b4ad4062c4;
  tqdm-4.70.1.tar.gz cefd0eca11b2a37a3aee776544d4f4ae913f02688135b5556b8788dfa474afc4;
  Python-3.14.11.tar.xz 700b6544c39dab58dcde2d9358e77a3408995aa1bf9fa6eb51105432fe4e6335.
- Disclose as a free matching release asset iPixly-0.3.5-iCloud-SourceDisclosure.zip,
  27,239,553 bytes, SHA-256 f50a80fd8a547cf3d83d0583af2087bd526d25d2fd370511615d3881678456cf.
  Inner disclosure manifest d21e4185f29646ad44157efd095eebc3da116fa9805314a978bc74a9c1645581.
  The installer must retain PUBLIC-SOURCE-OFFER.txt pointing to that free matching asset.
  Keep source available alongside the release; do not publish installer without it.

## Independent public candidate gate

Run (with trusted local package, wheelhouse and downloaded source directories):
  py -3.11 -B scripts/build-cloud-v4-public-disclosure.py --package PACKAGE --sources SOURCE_DIR --artifacts ARTIFACT_DIR --out iPixly-0.3.5-iCloud-SourceDisclosure.zip
  py -3.11 -B scripts/prepare-cloud-v4-public-preview.py --package PACKAGE --sources SOURCE_DIR --artifacts ARTIFACT_DIR --disclosure iPixly-0.3.5-iCloud-SourceDisclosure.zip --public-root FRESH_PUBLIC_RUNTIME_ROOT
  py -3.11 -B scripts/prepare-cloud-v4-public-preview.py --package PACKAGE --sources SOURCE_DIR --artifacts ARTIFACT_DIR --disclosure iPixly-0.3.5-iCloud-SourceDisclosure.zip --public-root FRESH_PUBLIC_RUNTIME_ROOT --verify-only

Both require complete pinned disclosure inputs, exact local package proof and reproducible
ZIP members, not merely existence of zip. The separate public-package-manifest.json
is generated only after disclosure verification, and source offer notice is copied.
Expected public manifest SHA-256 03b967753395badcfaa7605e3132c6ed9cc7e1f2b490ff93bcc300f812659052,
notice SHA-256 6245de0a854dbdf91dde541e6e646d23a93ca3fabb566696447d79e710245087.
Profile public-v4-experimental-preview; public_distribution=true describes packaging
intent, published=false and no hardware/publisher acceptance claimed. Runtime file
paths and hashes unchanged; ordinary local package gate remains fully intact.
The forged disclosure negative test must fail.

For a separate public experimental Tauri profile (not the existing decoder-free
public profile), include only current approved third-party notices, exact verified
cloud-provider-v4-session-local directory incl public manifest and notice, plus any
separately reviewed codec resources. Do not widen the existing release build script's
no-DLL gate: create explicit public preview allowlist and verify extracted NSIS
payload against full runtime manifest, notice and public manifest; compare EXE
native active pin, source commit, expected feature flags and installer hash/branding.
Retain separate exact public root verification before bundling and after extraction.
Never claim standard Apple Photos API, full originals or Apple endorsement. Do not
enable experimental rendition gallery/fallback, V3 legacy, developer labs or unreviewed
source/credential transfer by this profile. Do not include actual service data, sessions,
archive catalogs or arbitrary runtime directories.

## Security and hardware conditions

Static review: native owner login and masked 2FA are local native controls only,
V4 receives bounded operation/epoch and exact authenticated source grants, private
AppContainer/pipe and pinned worker tree; remembered session code uses constrained
credential/token profile (not full browser jar or password), CurrentUser DPAPI
(no LOCAL_MACHINE flag), expiry and exact archive/account/device/library/zone scope.
Do not promise absolute credential safety: actual installed user can revoke; native
Windows account and machine remain trust boundary. Network is necessarily an
unofficial Apple service integration, may break or require login, consent or 2FA.
Release-specific offline proof and prior single-owner hardware evidence aren't
independent general compatibility. Clean-user installation/first-login/2FA, Apple
storage-full and alternate account, session restart, cancel/retry, independent
scope isolation and protected originals need explicit owner hardware acceptance.
No account access, real provider launch, public upload or installer build in this audit.

## Complete public preview profile
	auri.public.full.conf.json enables the separate package verification before build. Set IPIXLY_PUBLIC_SOURCE_DISCLOSURE to the matching free ZIP, prepare the exact provider/HEIF roots and run scripts/build-public-full-preview.ps1. The compiled feature is experimental-cloud-sync-public-preview; no rendition fallback or gallery is enabled. The package copies the approved provider and source offer, and the installer checks existing provider resource ancestors and single-link file identity on update/uninstall. Publish the exact source ZIP and app source revision together with the installer. Do not claim complete iPad/iCloud coverage.
