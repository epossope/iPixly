#requires -Version 7.0
# Decoder-free public Windows installer. No external upload or install.
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
. (Join-Path $PSScriptRoot 'release-identity.ps1')
$id=Get-IPixlyReleaseIdentity $root
$commit=& git -C $root rev-parse HEAD
if($LASTEXITCODE -ne 0){throw 'Git revision unavailable'}
& git -C $root diff --quiet HEAD
if($LASTEXITCODE -ne 0){throw 'Commit tracked source changes before public build'}
$config=Join-Path $root 'app/src-tauri/tauri.public.conf.json'
$override=Get-Content -LiteralPath $config -Raw|ConvertFrom-Json
if(@($override.bundle.resources).Count -ne 1 -or $override.bundle.resources[0] -cne 'public-notices/THIRD_PARTY_LICENSES.txt'){throw 'Public profile may bundle only third-party license notices'}
$notice=Join-Path $root 'app/src-tauri/public-notices/THIRD_PARTY_LICENSES.txt'
if(!(Test-Path -LiteralPath $notice -PathType Leaf) -or ((Get-Item -LiteralPath $notice).Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Third-party license inventory missing/linked'}
$target=Join-Path $root 'target'
$release=Join-Path $root 'release'
$out=Join-Path $release 'public'
$tmp=Join-Path $target 'tmp'
foreach($dir in @($target,$release,$out,$tmp)){
 if(!(Test-Path -LiteralPath $dir)){New-Item -ItemType Directory -Path $dir|Out-Null}
 $m=Get-Item -LiteralPath $dir -Force
 if(!$m.PSIsContainer -or ($m.Attributes -band [IO.FileAttributes]::ReparsePoint) -or !(Resolve-Path -LiteralPath $dir).Path.StartsWith($root+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Unsafe public build path'}
}
$env:TEMP=$tmp;$env:TMP=$tmp;$env:CARGO_TARGET_DIR=$target;$env:CARGO_NET_OFFLINE='true';$env:CARGO_BUILD_JOBS='2'
Push-Location -LiteralPath (Join-Path $root 'app')
try{
 pnpm tauri build --bundles nsis --config src-tauri/tauri.public.conf.json *> (Join-Path $out 'build.log')
 if($LASTEXITCODE -ne 0){throw 'Public Tauri build failed; see public/build.log'}
}finally{Pop-Location}
if((& git -C $root rev-parse HEAD) -ne $commit){throw 'Source changed during build'}
& git -C $root diff --quiet HEAD
if($LASTEXITCODE -ne 0){throw 'Tracked source changed during build'}
$nsi=Join-Path $target 'release/nsis/x64/installer.nsi'
if(!(Test-Path -LiteralPath $nsi -PathType Leaf)){throw 'Rendered installer missing'}
$files=@(Get-Content -LiteralPath $nsi -Encoding UTF8|Where-Object {$_ -match '^\s*File\s+'})
if($files|Where-Object {$_ -match '(?i)libmpv|ffmpeg|ffplay|native-decoder|\.dll["\s]'}){
 # This project intentionally has no bundled DLLs in the public installation.
 throw 'Unexpected native decoder or DLL in rendered public installer File commands'
}
if(!($files|Where-Object {$_ -match 'THIRD_PARTY_LICENSES\.txt'})){throw 'Public installer does not include third-party notices'}
$app=Join-Path $target ('release/'+$id.App)
$setup=Join-Path $target ('release/bundle/nsis/'+$id.Setup)
foreach($f in @($app,$setup)){if(!(Test-Path -LiteralPath $f -PathType Leaf) -or ((Get-Item -LiteralPath $f).Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Missing/linked build artifact'}}
& node (Join-Path $root 'scripts/verify-pe-icons.mjs') (Join-Path $root 'app/src-tauri/icons/icon.ico') $app $setup
if($LASTEXITCODE -ne 0){throw 'Public branded PE verification failed'}
$dest=Join-Path $out $id.Setup
if(Test-Path -LiteralPath $dest){throw 'Public artifact already exists; avoid silently overwriting a version'}
$hash=(Get-FileHash -LiteralPath $setup).Hash
Copy-Item -LiteralPath $setup -Destination $dest
if((Get-FileHash -LiteralPath $dest).Hash -ne $hash){throw 'Public artifact hash mismatch'}
@{commit=$commit;version=$id.Version;file=$id.Setup;bytes=(Get-Item -LiteralPath $dest).Length;sha256=$hash;status='decoder-free-public-candidate';native_decoder_included=$false;purpose='Source distribution and owner acceptance only until public verification';rendered_installer_sha256=(Get-FileHash -LiteralPath $nsi).Hash;embedded_brand='verified';notice_sha256=(Get-FileHash -LiteralPath $notice).Hash}|ConvertTo-Json|Set-Content -LiteralPath (Join-Path $out 'public-manifest.json') -Encoding UTF8
Get-Content -LiteralPath (Join-Path $out 'public-manifest.json') -Encoding UTF8
