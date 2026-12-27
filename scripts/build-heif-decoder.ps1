#requires -Version 7.0
# Decoder-only dependency build; never installs into iPixly or publishes.
# Pick a fresh isolated output directory. Archives must already be downloaded.
param(
 [Parameter(Mandatory)][string]$ArchiveDirectory,
 [Parameter(Mandatory)][string]$WorkDirectory,
 [Parameter(Mandatory)][string]$CMake,
 [Parameter(Mandatory)][string]$Dumpbin,
 [string]$Generator='Visual Studio 16 2019'
)
$ErrorActionPreference='Stop'
$ArchiveDirectory=(Resolve-Path -LiteralPath $ArchiveDirectory).Path
$CMake=(Resolve-Path -LiteralPath $CMake).Path;$Dumpbin=(Resolve-Path -LiteralPath $Dumpbin).Path
if(Test-Path -LiteralPath $WorkDirectory){throw 'Work directory must be new'}
New-Item -ItemType Directory -Path $WorkDirectory|Out-Null
$WorkDirectory=(Resolve-Path -LiteralPath $WorkDirectory).Path
if((Get-Item -LiteralPath $WorkDirectory).Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'Unsafe work directory'}
$packages=@(
 @{Name='libde265-1.1.3';Sha='554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905';Url='https://github.com/strukturag/libde265/releases/download/v1.1.3/libde265-1.1.3.tar.gz'},
 @{Name='libheif-1.23.7';Sha='f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475';Url='https://github.com/strukturag/libheif/releases/download/v1.23.7/libheif-1.23.7.tar.gz'}
)
foreach($p in $packages){
 $archive=Join-Path $ArchiveDirectory ($p.Name+'.tar.gz')
 if((Get-Item -LiteralPath $archive).Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'Linked archive'}
 if((Get-FileHash -LiteralPath $archive).Hash.ToLowerInvariant()-cne $p.Sha){throw "Source SHA mismatch: $($p.Name)"}
 $entries=@(& tar -tf $archive);if($LASTEXITCODE-ne 0 -or !$entries.Count -or ($entries|Where-Object {$_ -notlike ($p.Name+'/*') -or $_ -match '(^|/)\.\.(/|$)|\\|:'})){throw 'Unsafe tar entry'}
 $detail=@(& tar -tvf $archive);if($LASTEXITCODE-ne 0 -or ($detail|Where-Object {$_ -match '^[lh]'})){throw 'Linked tar entry'}
 & tar -xf $archive -C $WorkDirectory;if($LASTEXITCODE-ne 0){throw 'Source extraction failed'}
}
function Run-Build([string]$Log,[string[]]$ArgsList){
 & $CMake @ArgsList *> (Join-Path $WorkDirectory $Log)
 if($LASTEXITCODE-ne 0){Get-Content -LiteralPath (Join-Path $WorkDirectory $Log) -Tail 35;throw "CMake failed: $Log"}
}
$common=@('-G',$Generator,'-A','x64','-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded','-DBUILD_SHARED_LIBS=ON','-DFETCHCONTENT_FULLY_DISCONNECTED=ON','-DCMAKE_FIND_USE_PACKAGE_REGISTRY=OFF','-DCMAKE_FIND_USE_SYSTEM_PACKAGE_REGISTRY=OFF')
$ds=Join-Path $WorkDirectory 'libde265-1.1.3';$db=Join-Path $WorkDirectory 'de265-build';$dp=Join-Path $WorkDirectory 'de265-prefix'
Run-Build 'de265-config.log' (@('-S',$ds,'-B',$db,"-DCMAKE_INSTALL_PREFIX=$dp",'-DENABLE_SDL=OFF','-DENABLE_DECODER=ON','-DENABLE_ENCODER=OFF','-DENABLE_SHERLOCK265=OFF','-DENABLE_INTERNAL_DEVELOPMENT_TOOLS=OFF','-DWITH_FUZZERS=OFF','-DENABLE_AVX512=OFF')+$common)
Run-Build 'de265-build.log' @('--build',$db,'--config','Release','--parallel','1','--target','INSTALL')
$deLibs=@(Get-ChildItem -LiteralPath (Join-Path $dp 'lib') -File -Filter '*.lib'|Where-Object Name -Match '^(lib)?de265\.lib$')
if($deLibs.Count-ne 1){throw 'Exact libde265 import library not found'}
$hs=Join-Path $WorkDirectory 'libheif-1.23.7';$hb=Join-Path $WorkDirectory 'heif-build';$hp=Join-Path $WorkDirectory 'heif-prefix'
$off=@('X265','KVAZAAR','UVG266','VVDEC','VVENC','X264','OpenH264_DECODER','DAV1D','AOM_DECODER','AOM_ENCODER','SvtEnc','RAV1E','JPEG_DECODER','JPEG_ENCODER','OpenJPEG_ENCODER','OpenJPEG_DECODER','FFMPEG_DECODER','OPENJPH_ENCODER','UNCOMPRESSED_CODEC','WEBCODECS','LIBSHARPYUV','LIBSHARPYUV_INTERNAL','HEADER_COMPRESSION','EXAMPLES','EXAMPLE_HEIF_THUMB','EXAMPLE_HEIF_VIEW','GDK_PIXBUF','FUZZERS')|ForEach-Object{"-DWITH_$_=OFF"}
Run-Build 'heif-config.log' (@('-S',$hs,'-B',$hb,"-DCMAKE_INSTALL_PREFIX=$hp","-DLIBDE265_INCLUDE_DIR=$dp/include","-DLIBDE265_LIBRARY=$($deLibs[0].FullName)",'-DWITH_LIBDE265=ON','-DWITH_LIBDE265_PLUGIN=OFF','-DENABLE_PLUGIN_LOADING=OFF','-DBUILD_TESTING=OFF','-DBUILD_DOCUMENTATION=OFF','-DBUILD_DEVELOPMENT_TOOLS=OFF')+$off+$common)
Run-Build 'heif-build.log' @('--build',$hb,'--config','Release','--parallel','1','--target','INSTALL')
$out=Join-Path $WorkDirectory 'native-heif';New-Item -ItemType Directory -Path $out|Out-Null
foreach($spec in @(@{Dir=$dp;Name='libde265.dll'},@{Dir=$hp;Name='heif.dll'})){
 $dlls=@(Get-ChildItem -LiteralPath $spec.Dir -Recurse -File -Filter $spec.Name);if($dlls.Count-ne 1){throw "Exact DLL not found: $($spec.Name)"}
 Copy-Item -LiteralPath $dlls[0].FullName -Destination (Join-Path $out $spec.Name)
}
$imports=@{}
foreach($n in @('libde265.dll','heif.dll')){
 $log=Join-Path $WorkDirectory ($n+'.imports.txt');& $Dumpbin /DEPENDENTS (Join-Path $out $n) *> $log;if($LASTEXITCODE-ne 0){throw 'Dependency inspection failed'}
 $names=@(Get-Content -LiteralPath $log|ForEach-Object {if($_ -match '^\s+([A-Za-z0-9_.-]+\.dll)\s*
# Keep the full corresponding official source archives plus license text and
# recipe. No runtime binaries are published until actual imports are reviewed.
foreach($p in $packages){Copy-Item -LiteralPath (Join-Path $ArchiveDirectory ($p.Name+'.tar.gz')) -Destination $WorkDirectory;Copy-Item -LiteralPath (Join-Path $WorkDirectory ($p.Name+'/COPYING')) -Destination (Join-Path $out ($p.Name+'-COPYING.txt'))}
$manifest=@{sources=$packages;generator=$Generator;runtime='MSVC MultiThreaded';imports=$imports;dlls=@(Get-ChildItem -LiteralPath $out -File -Filter '*.dll'|ForEach-Object {@{name=$_.Name;bytes=$_.Length;sha256=(Get-FileHash -LiteralPath $_.FullName).Hash}})}
$manifest|ConvertTo-Json -Depth 5|Set-Content -LiteralPath (Join-Path $WorkDirectory 'manifest.json') -Encoding utf8
Get-Content -LiteralPath (Join-Path $WorkDirectory 'manifest.json')
){$Matches[1].ToLowerInvariant()}}|Sort-Object -Unique)
 $expected=if($n -eq 'heif.dll'){@('kernel32.dll','libde265.dll')}else{@('kernel32.dll')}
 if(($names -join '|') -cne ($expected -join '|')){throw "Unexpected DLL dependency closure: $n"}
 $imports[$n]=$names
}
# Keep the full corresponding official source archives plus license text and
# recipe. No runtime binaries are published until actual imports are reviewed.
foreach($p in $packages){Copy-Item -LiteralPath (Join-Path $ArchiveDirectory ($p.Name+'.tar.gz')) -Destination $WorkDirectory;Copy-Item -LiteralPath (Join-Path $WorkDirectory ($p.Name+'/COPYING')) -Destination (Join-Path $out ($p.Name+'-COPYING.txt'))}
$manifest=@{sources=$packages;generator=$Generator;runtime='MSVC MultiThreaded; inspect actual imports';dlls=@(Get-ChildItem -LiteralPath $out -File -Filter '*.dll'|ForEach-Object {@{name=$_.Name;bytes=$_.Length;sha256=(Get-FileHash -LiteralPath $_.FullName).Hash}})}
$manifest|ConvertTo-Json -Depth 5|Set-Content -LiteralPath (Join-Path $WorkDirectory 'manifest.json') -Encoding utf8
Get-Content -LiteralPath (Join-Path $WorkDirectory 'manifest.json')
