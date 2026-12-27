#requires -Version 7.0
# Explicit complete public preview, never publishes or installs. First prepare
# the pinned provider and HEIF package and obtain the matching free disclosure.
param([Parameter(Mandatory)][string]$Disclosure)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
. (Join-Path $PSScriptRoot 'release-identity.ps1')
$id=Get-IPixlyReleaseIdentity $root
$commit=& git -C $root rev-parse HEAD
if($LASTEXITCODE -ne 0){throw 'Git revision unavailable'}
& git -C $root diff --quiet HEAD
if($LASTEXITCODE -ne 0){throw 'Commit reviewed source before packaging'}
$env:IPIXLY_PUBLIC_SOURCE_DISCLOSURE=(Resolve-Path -LiteralPath $Disclosure).Path
& node (Join-Path $root 'scripts/verify-public-full-package.mjs')
if($LASTEXITCODE -ne 0){throw 'Full public preview package preflight failed'}
$env:CARGO_NET_OFFLINE='true'
$env:CARGO_TARGET_DIR=Join-Path $root 'target'
$env:CARGO_BUILD_JOBS='2'
Push-Location (Join-Path $root 'app')
try{
  pnpm tauri build --bundles nsis --config src-tauri/tauri.public.full.conf.json --features 'experimental-cloud-sync-public-preview,experimental-apple-graph-verified-people'
  if($LASTEXITCODE -ne 0){throw 'Full preview build failed'}
}finally{Pop-Location}
if((& git -C $root rev-parse HEAD) -ne $commit){throw 'Source revision changed during build'}
& git -C $root diff --quiet HEAD
if($LASTEXITCODE -ne 0){throw 'Source changed during build'}
$rendered=Join-Path $env:CARGO_TARGET_DIR 'release/nsis/x64/installer.nsi'
& (Join-Path $root 'scripts/test-public-provider-rendered-path.ps1') -GeneratedInstaller $rendered -TestWorkspace (Join-Path $env:CARGO_TARGET_DIR ('rendered-path-regression-'+[Guid]::NewGuid().ToString('N')))
if($LASTEXITCODE -ne 0){throw 'Rendered installer regression failed'}
$setup=Join-Path $env:CARGO_TARGET_DIR ('release/bundle/nsis/'+$id.Setup)
$app=Join-Path $env:CARGO_TARGET_DIR ('release/'+$id.App)
& node (Join-Path $root 'scripts/verify-pe-icons.mjs') (Join-Path $root 'app/src-tauri/icons/icon.ico') $app $setup
if($LASTEXITCODE -ne 0){throw 'Executable brand verification failed'}
Write-Output ('Candidate '+$commit+' SHA256 '+(Get-FileHash -LiteralPath $setup).Hash)
Write-Output 'Extract and re-run verify-public-full-package.mjs against the installer; publish only with corresponding application and iCloud source disclosure assets and documented preview limitations.'
