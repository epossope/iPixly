# Provision only the pinned official LGPL libmpv release from an already
# downloaded archive. No third-party setup scripts or executable downloads.
param([Parameter(Mandatory=$true)][string]$Archive)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$expectedZip='8E5F77430EFC53EF175804BA6618527E3AF0448A0DCABF04D3CC72659D1A6FCE'
$source=(Resolve-Path -LiteralPath $Archive).Path
if((Get-Item -LiteralPath $source -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'Linked archive not accepted'}
if((Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash -ne $expectedZip){throw 'Unexpected libmpv archive SHA256'}
$code=Get-Content -LiteralPath (Join-Path $root 'app/src-tauri/src/native_player.rs') -Raw
if($code -notmatch '(?m)const DLL_SHA256:\s*&str\s*=\s*"([0-9a-f]{64})"'){throw 'Exact native decoder DLL hash is not pinned in application'}
$expectedDll=$Matches[1].ToUpperInvariant()
$dst=Join-Path $root 'app/src-tauri/native-decoder'
if(!(Test-Path -LiteralPath $dst)){New-Item -ItemType Directory -Path $dst|Out-Null}
if((Get-Item -LiteralPath $dst -Force).Attributes -band [IO.FileAttributes]::ReparsePoint -or !(Resolve-Path -LiteralPath $dst).Path.StartsWith($root+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Unexpected decoder directory'}
$final=Join-Path $dst 'libmpv-2.dll'
if(Test-Path -LiteralPath $final){
 if((Get-Item -LiteralPath $final -Force).Attributes -band [IO.FileAttributes]::ReparsePoint -or (Get-FileHash -LiteralPath $final).Hash -ne $expectedDll){throw 'Existing DLL mismatch; do not silently overwrite'}
 Get-Item -LiteralPath $final | Select-Object Name,Length
 return
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip=[IO.Compression.ZipFile]::OpenRead($source)
try{
 $entries=@($zip.Entries|Where-Object {$_.Name -eq 'libmpv-2.dll' -and $_.FullName -notmatch '(^/|^\\|:|(?:^|/|\\)\.\.(?:/|\\|$))'})
 if($entries.Count -ne 1){throw 'Expected exactly one decoder DLL in archive'}
 if($entries[0].Length -gt 250MB -or $entries[0].Length -lt 1MB){throw 'Unexpected DLL size'}
 $stage=Join-Path $dst 'libmpv-2.dll.new'
 if(Test-Path -LiteralPath $stage){throw 'Previous staging file exists'}
 [IO.Compression.ZipFileExtensions]::ExtractToFile($entries[0],$stage,$false)
 if((Get-FileHash -LiteralPath $stage).Hash -ne $expectedDll){throw 'DLL SHA mismatch; existing release untouched'}
 [IO.File]::Move($stage,$final)
 Get-Item -LiteralPath $final | Select-Object Name,Length
}finally{$zip.Dispose()}
