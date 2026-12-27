#requires -Version 7.0
# Read-only verification of the exact reviewed optional HEIF bundle. This is
# redistribution readiness evidence, not approval, installation, or packaging.
param(
 [Parameter(Mandatory)][string]$Bundle,
 [string]$ExistingBundle
)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$expected=[ordered]@{
 'heif.dll'=@(1759744,'e0d7202d09b69e71ad76cb3ef3edc2a706258b1c245ec2539bd979e17ba24171')
 'libde265.dll'=@(556544,'b8a6cba21235650f7f2400f35c5e49c2d8eef4942ae3b7c44656079016b1006c')
 'libheif-1.23.7-COPYING.txt'=@(44366,'fa81ce652315b013359d6e8e4744335f31a50c7c192907176d3632f78a3b4596')
 'libde265-1.1.3-COPYING.txt'=@(44339,'02cc1585a20677992e0ba578fa692635dc193735f2691dc81de924b51c4e8020')
 'libheif-1.23.7.tar.gz'=@(2439383,'f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475')
 'libde265-1.1.3.tar.gz'=@(324452,'554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905')
 'manifest.json'=@(1036,'beff0acd6fa800fd2bc3ffa87017c235948c02b6a66a0971de02710fd64dfdad')
 'build-heif-decoder.ps1'=@(6070,'4be18b9aec8bd81609839a70838be6ecb919e35525f5dc6da034976aa497a99c')
 'NATIVE_HEIF_DECODER.md'=@(6598,'0fa31b30fbcf05bd21df3aa597be77d34ebb64c7f9190b22913b044e8c2396a7')
}
function OrdinaryDirectory([string]$Path){
 $d=Get-Item -LiteralPath $Path -Force
 if(!$d.PSIsContainer -or ($d.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Unsafe HEIF directory'}
 for($q=$d;$null-ne $q;$q=$q.Parent){
  if($q -isnot [IO.DirectoryInfo] -or ($q.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Unsafe HEIF directory ancestor'}
 }
 return $d.FullName
}
function CheckBundle([string]$Path){
 $dir=OrdinaryDirectory $Path
 $items=@(Get-ChildItem -LiteralPath $dir -Force)
 if($items.Count-ne $expected.Count){throw 'Unexpected, incomplete or extra HEIF bundle; preserve existing directory'}
 $result=[ordered]@{}
 foreach($n in $expected.Keys){
  $file=Get-Item -LiteralPath (Join-Path $dir $n) -Force
  $pin=$expected[$n]
  if($file.Name-cne $n -or $file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $file.LinkType -or $file.Length-ne $pin[0]){throw "Unsafe/mismatched HEIF resource: $n"}
  $sha=(Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
  if($sha-cne $pin[1]){throw "HEIF resource SHA mismatch: $n"}
  $result[$n]=[ordered]@{bytes=$pin[0];sha256=$sha}
 }
 return $result
}
$files=CheckBundle $Bundle
# Cross-check source and recipe identities. Exact binary/source hashes alone
# do not authorize distribution or imply a legal conclusion.
foreach($pair in @(@('build-heif-decoder.ps1','scripts/build-heif-decoder.ps1'),@('NATIVE_HEIF_DECODER.md','docs/NATIVE_HEIF_DECODER.md'))){
 if((Get-FileHash -LiteralPath (Join-Path $root $pair[1])).Hash.ToLowerInvariant()-cne $files[$pair[0]].sha256){throw 'Application source recipe/docs mismatch'}
}
$native=Get-Content -LiteralPath (Join-Path $root 'app/src-tauri/src/native_heif.rs') -Raw
if($native-notmatch ('(?m)^const HEIF_SHA:&str="'+$files['heif.dll'].sha256+'";') -or $native-notmatch ('(?m)^const DE265_SHA:&str="'+$files['libde265.dll'].sha256+'";')){throw 'Native decoder pin mismatch'}
$local=Get-Content -LiteralPath (Join-Path $root 'app/src-tauri/tauri.heif.local.conf.json') -Raw|ConvertFrom-Json
$wanted=@('public-notices/THIRD_PARTY_LICENSES.txt')+@($expected.Keys|ForEach-Object {'native-heif/'+$_})
if((@($local.bundle.resources|Sort-Object)-join '|')-cne (@($wanted|Sort-Object)-join '|')){throw 'Exact resource list mismatch'}
$public=Get-Content -LiteralPath (Join-Path $root 'app/src-tauri/tauri.public.conf.json') -Raw|ConvertFrom-Json
if(@($public.bundle.resources).Count-ne 1 -or $public.bundle.resources[0]-cne 'public-notices/THIRD_PARTY_LICENSES.txt'){throw 'Existing public gate was changed'}
$existing='not_checked'
if($ExistingBundle){
 $parent=Split-Path -Parent ([IO.Path]::GetFullPath($ExistingBundle))
 $null=OrdinaryDirectory $parent
 if(Test-Path -LiteralPath $ExistingBundle){
  $null=CheckBundle $ExistingBundle
  $existing='exact_existing_preserve_no_overwrite'
 }else{
  # Absence is an advisory snapshot only; later installer must recheck.
  $existing='absent_candidate_only'
 }
}
$commit=& git -C $root rev-parse HEAD
if($LASTEXITCODE-ne 0 -or $commit-notmatch '^[0-9a-f]{40}$'){throw 'Exact application source revision unavailable'}
[ordered]@{
 profile='public-heif-readiness-only'
 application_source_commit=$commit
 public_distribution_approved=$false
 installed_update_policy='not_yet_wired'
 existing_bundle=$existing
 resources=$files
 corresponding_application_source_required=$true
 modified_library_rebuild_proof_required=$true
}|ConvertTo-Json -Depth 6
