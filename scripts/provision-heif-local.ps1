#requires -Version 7.0
# Provision reviewed generated resources for local candidate packaging only.
# Does not launch an installer or write the installed application.
param([Parameter(Mandatory)][string]$VerifiedBuildDirectory)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$src=(Resolve-Path -LiteralPath $VerifiedBuildDirectory).Path
$bundle=Join-Path $src 'native-heif';$dest=Join-Path $root 'app/src-tauri/native-heif'
foreach($d in @($src,$bundle,(Split-Path $dest -Parent))){$m=Get-Item -LiteralPath $d -Force;if(!$m.PSIsContainer -or ($m.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Unsafe source or destination directory'}}
$pins=[ordered]@{
 'heif.dll'='e0d7202d09b69e71ad76cb3ef3edc2a706258b1c245ec2539bd979e17ba24171';
 'libde265.dll'='b8a6cba21235650f7f2400f35c5e49c2d8eef4942ae3b7c44656079016b1006c';
 'libheif-1.23.7-COPYING.txt'='fa81ce652315b013359d6e8e4744335f31a50c7c192907176d3632f78a3b4596';
 'libde265-1.1.3-COPYING.txt'='02cc1585a20677992e0ba578fa692635dc193735f2691dc81de924b51c4e8020';
 'libheif-1.23.7.tar.gz'='f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475';
 'libde265-1.1.3.tar.gz'='554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905'
}
$files=[ordered]@{}
foreach($n in $pins.Keys){$p=Join-Path $(if($n.EndsWith('.tar.gz')){$src}else{$bundle}) $n;if(!(Test-Path -LiteralPath $p -PathType Leaf) -or ((Get-Item -LiteralPath $p).Attributes -band [IO.FileAttributes]::ReparsePoint)){throw "Unsafe resource $n"};if((Get-FileHash -LiteralPath $p).Hash.ToLowerInvariant()-cne $pins[$n]){throw "SHA mismatch $n"};$files[$n]=$p}
$manifest=Join-Path $src 'manifest.json';$m=Get-Content -LiteralPath $manifest -Raw|ConvertFrom-Json
if(@($m.dlls).Count-ne 2 -or @($m.sources).Count-ne 2 -or ($m.imports.'heif.dll' -join '|') -cne 'kernel32.dll|libde265.dll' -or ($m.imports.'libde265.dll' -join '|') -cne 'kernel32.dll'){throw 'Unexpected native package manifest'}
foreach($dll in $m.dlls){if(!$pins.Contains($dll.name) -or $dll.sha256.ToLowerInvariant()-cne $pins[$dll.name] -or $dll.bytes-ne (Get-Item -LiteralPath $files[$dll.name]).Length){throw 'DLL manifest mismatch'}}
foreach($s in $m.sources){$n=$s.Name+'.tar.gz';if(!$pins.Contains($n) -or $s.Sha.ToLowerInvariant()-cne $pins[$n]){throw 'Source manifest mismatch'}}
$files['manifest.json']=$manifest;$files['build-heif-decoder.ps1']=Join-Path $PSScriptRoot 'build-heif-decoder.ps1';$files['NATIVE_HEIF_DECODER.md']=Join-Path $root 'docs/NATIVE_HEIF_DECODER.md'
foreach($p in $files.Values){$i=Get-Item -LiteralPath $p -Force;if($i.PSIsContainer -or ($i.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Linked or invalid local resource'}}
$expected=@('public-notices/THIRD_PARTY_LICENSES.txt')+@($files.Keys|ForEach-Object {'native-heif/'+$_})
$config=Get-Content -LiteralPath (Join-Path $root 'app/src-tauri/tauri.heif.local.conf.json') -Raw|ConvertFrom-Json
if((@($config.bundle.resources|Sort-Object) -join '|')-cne (@($expected|Sort-Object) -join '|')){throw 'Local exact resource allowlist mismatch'}
$public=Get-Content -LiteralPath (Join-Path $root 'app/src-tauri/tauri.public.conf.json') -Raw|ConvertFrom-Json
if(@($public.bundle.resources).Count-ne 1 -or $public.bundle.resources[0]-cne 'public-notices/THIRD_PARTY_LICENSES.txt'){throw 'Public profile must remain decoder-free'}
if(Test-Path -LiteralPath $dest){
 $d=Get-Item -LiteralPath $dest -Force;if(!$d.PSIsContainer -or ($d.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Unsafe existing generated directory'}
 $existing=@(Get-ChildItem -LiteralPath $dest -Force);if($existing.Count-ne $files.Count){throw 'Existing incomplete/unknown generated directory; preserve and review it'}
 foreach($n in $files.Keys){$p=Join-Path $dest $n;if(!(Test-Path -LiteralPath $p -PathType Leaf) -or ((Get-Item -LiteralPath $p).Attributes -band [IO.FileAttributes]::ReparsePoint) -or (Get-FileHash -LiteralPath $p).Hash-ne (Get-FileHash -LiteralPath $files[$n]).Hash){throw 'Existing resource mismatch; no overwrite'}}
}else{
 New-Item -ItemType Directory -Path $dest|Out-Null
 foreach($n in $files.Keys){$p=Join-Path $dest $n;Copy-Item -LiteralPath $files[$n] -Destination $p;if((Get-FileHash -LiteralPath $p).Hash-ne (Get-FileHash -LiteralPath $files[$n]).Hash){throw 'Copied resource mismatch'}}
}
Write-Host "PASS exact local HEIF resources ($($files.Count)); public profile unchanged; no installation."
