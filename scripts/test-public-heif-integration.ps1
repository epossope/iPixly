#requires -Version 7.0
param([Parameter(Mandatory)][string]$Bundle,[string]$Compiler=(Join-Path $env:LOCALAPPDATA 'tauri\NSIS-3.13\makensis.exe'))
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$base=Join-Path $root ('target\public-heif-integration-'+[Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $base|Out-Null
$source=[IO.File]::ReadAllText((Join-Path $root 'app/src-tauri/nsis/installer.nsi'))
$checks=[regex]::Match($source,'(?ms)^!macro IPIXLY_DEFINE_PATH_CHECKS PREFIX\r?\n.*?^!macroend').Value
$exact=[regex]::Match($source,'(?ms)^Function IPixlyHeifPublicExactFile\r?\n.*?^FunctionEnd').Value
$preflight=[regex]::Match($source,'(?ms)^Function CheckPublicHeifExact\r?\n.*?^FunctionEnd').Value
if(!$checks -or !$exact -or !$preflight){throw 'Actual public checks unavailable'}
$primitive=[IO.File]::ReadAllText((Join-Path $root 'app/src-tauri/nsis/heif-public-exact-check.nsh'))
if(!$primitive.Replace("`r`n","`n").Contains($exact.Replace("`r`n","`n"))){throw 'Integrated exact checker differs from standalone tested primitive'}
$names=@('heif.dll','libde265.dll','libheif-1.23.7-COPYING.txt','libde265-1.1.3-COPYING.txt','libheif-1.23.7.tar.gz','libde265-1.1.3.tar.gz','build-heif-decoder.ps1','manifest.json','NATIVE_HEIF_DECODER.md')
$b=(Resolve-Path -LiteralPath $Bundle).Path
$fileLines=($names|ForEach-Object {'    File /a "/oname='+$_+'" "'+(Join-Path $b $_)+'"'})-join "`n"
$legacy=Join-Path $root 'app/src-tauri/public-notices/HEIF_LEGACY_RECIPE.txt'
$fileLines+="`n"+'    File /a /oname=legacy-recipe.bin "'+$legacy+'"'
$preflight=[regex]::Replace($preflight,'(?ms)^  \{\{#each resources\}\}\r?\n.*?^  \{\{/each\}\}',$fileLines)
if($preflight.Contains('{{')){throw 'Unexpected unresolved template directive'}
$exe=Join-Path $base 'regression.exe';$nsi=Join-Path $base 'regression.nsi'
$body=@"
Unicode true
Name "iPixly HEIF integration regression"
OutFile "$exe"
RequestExecutionLevel user
SilentInstall silent
!include "LogicLib.nsh"
!include "FileFunc.nsh"
"@
$body+="`n"+@'
!macro IPIXLY_REFUSE MESSAGE
  SetErrorLevel 41
  Quit
!macroend
'@
$body+="`n"+$checks+"`n"+@'
!insertmacro IPIXLY_DEFINE_PATH_CHECKS ""
'@+"`n"+$exact+"`n"+$preflight+"`n"+@'
Section
  Call CheckInstallAncestors
  Call CheckPublicHeifExact
  SetErrorLevel 0
SectionEnd
'@
[IO.File]::WriteAllText($nsi,$body,[Text.UTF8Encoding]::new($true));& $Compiler /V2 $nsi
if($LASTEXITCODE -ne 0){throw 'Integrated synthetic NSIS compile failed'}
foreach($case in @('absent','exact','legacy','partial','changed','extra')){
  $dir=Join-Path $base $case;New-Item -ItemType Directory -Path $dir|Out-Null
  $dst=Join-Path $dir 'native-heif';$wanted=41
  if($case -eq 'absent'){$wanted=0}else{
    New-Item -ItemType Directory -Path $dst|Out-Null
    foreach($n in $names){if($case -eq 'partial' -and $n -eq 'manifest.json'){continue};Copy-Item -LiteralPath (Join-Path $b $n) -Destination (Join-Path $dst $n)}
    if($case -eq 'exact'){$wanted=0}
    if($case -eq 'legacy'){Copy-Item -LiteralPath $legacy -Destination (Join-Path $dst 'build-heif-decoder.ps1') -Force;$wanted=0}
    if($case -eq 'changed'){[IO.File]::AppendAllText((Join-Path $dst 'build-heif-decoder.ps1'),'synthetic customized source')}
    if($case -eq 'extra'){[IO.File]::WriteAllText((Join-Path $dst 'user.txt'),'preserve')}
  }
  $before=@(Get-ChildItem -LiteralPath $dir -File -Recurse | ForEach-Object {(Get-FileHash -LiteralPath $_.FullName).Hash})
  $r=Start-Process -FilePath $exe -ArgumentList ('/S /D='+$dir) -WindowStyle Hidden -Wait -PassThru
  if($r.ExitCode -ne $wanted){throw "FAIL $case exit=$($r.ExitCode) expected=$wanted"}
  $after=@(Get-ChildItem -LiteralPath $dir -File -Recurse | ForEach-Object {(Get-FileHash -LiteralPath $_.FullName).Hash})
  if(Compare-Object $before $after){throw 'HEIF target changed'}
  Write-Output ('PASS '+$case)
}
