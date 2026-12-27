# Local-only iCloud provider package (selected original experiment)

This source package integrates exact reviewed native private-provider bridge
502fa6f. Default/public builds remain disabled and do not contain provider
runtime resources; public profile is unchanged. No actual iCloud login,
network, media, install, publication or UI launch was performed.

## Reproducible build

Run from repository root with exact previously audited PSF CPython 3.14.11
and 35 wheel artifacts. The builder accepts only the exact pinned archive,
inventory and source hashes; never invokes pip, network or install hooks.
It refuses existing output, reparse inputs, unexpected members or tree
mismatch. Example (substitute known audited artifacts directory):

    & "<audited-artifacts-dir>/python314-audit/python.exe" -I -B scripts/build-cloud-provider-package.py --artifacts "<audited-artifacts-dir>" --profile local-owner-selected-original --acknowledge-local-only

Default profile review-disabled builds the exact disabled tree in
target/cloud-provider-review-disabled and does NOT execute/import it.
The explicit local-owner-selected-original profile builds the disabled
baseline first, verifies its exact known Rust pin, flips only five flags
in the newly generated runtime copy (tracked source remains OFF), then
applies two separately reviewed Windows-only import corrections:
jaraco.context robust_remover platform detection and keyring.util.platform_
root selector equivalents using sys.platform. Preserve existing non-Windows
selector behavior and licenses. No other source flags activated. Runtime
import proof runs only fixed import/flag checks, no provider construction or
entry, with audit refusal of network, process, writes and ambient reads;
all approved imports complete without even attempted denied action. Tree
must remain exact before and after import and test. Legacy console runner,
synthetic child launcher and arbitrary diagnostics are not packaged.

Output: ignored app/src-tauri/cloud-provider-local/runtime plus
package-manifest.json sibling containing every file hash/size, directory
list, source/build/profile hashes and 43 verified bundled PSF/wheel license
files. No wheelhouse or archive inputs copied into output. Exact active tree
pin (Rust factory must independently enforce, manifest is not authority):

    files=2156
    directories=206
    bytes=45693300
    tree=3253eaa7c968a5da5828d941cd71b4af99fd7d066d492e7036afebaa9bf4241d
    dirs=eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b
    manifest_sha256=16cd3dbf4674a4b811e70419fe63ec59074d544314ba642e9f74baf19c210dfa

Tree algorithm identical to core cloud_worker_factory: sorted ASCII
relative file name u16 little-endian length + name + u64 little-endian byte
length + binary SHA256; directory hash sorted u16 length/name. No manifest
or test fixture inside runtime.

Local packaging overlay app/src-tauri/tauri.cloud.local.conf.json preserves
all previous native HEIF decoder and third-party notice resources and adds
cloud-provider-local/ (Tauri array resource directories preserve nesting).
Native backend resolves only BaseDirectory::Resource cloud-provider-local/
runtime, verifies exact binary tree pin, copies into own guarded scratch,
checks current owner grant/Job and operates native modal only. No path,
credential, arbitrary endpoint, command or token from renderer. Public
tauri.conf.json/tauri.public.conf.json unchanged. The local build is only
valid with separate explicit experimental-cloud-provider-local Rust feature
and reviewed native launcher; no default Cargo feature or auto-launch.
After those changes are integrated, example local build from app directory:

    pnpm tauri build --bundles nsis --config src-tauri/tauri.cloud.local.conf.json --features experimental-cloud-provider-local

Before build, provision exact previous HEIF local resources and verify
package tree; do not bypass native installer safety or public profile.
Do not install/publish this experimental build until owner approves exact
artifact and separately initiates selected-original test.

## Evidence / remaining real acceptance

95 prior offline provider/IPC tests from 502fa6f, plus 14 tests under
the exact active resource package: pinned actual provider SRP/2FA mocked,
native private prompt path zero console and zero keyring API/credential
helper calls (all get/set/delete/get_credential/get_keyring and internal
keyring functions hard-refused in test), same Session, count/one selected
original/range/SHA stage invocation, cancel login/code, mismatch, strict
provider lengths, 7 IPC frame tests and 2 actual synthetic held stage tests.
Network/process audit guard, package tree unchanged; no real credentials.
Actual first owner test still requires integrated native launcher and
explicit owner-selected official unmodified reference (filename/size/UTC
minute/SHA), native modal Apple trust/2FA, one exact rank0 original only.
No broad listing, background sync, durable session persistence, repeat
login or automatic retry in this profile. Parent-held stage proof then
separate grant/writer/no-clobber publication; no actual archive modified.