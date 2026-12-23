#requires -Version 7.0
param([string]$Compiler=(Join-Path $env:LOCALAPPDATA 'tauri\NSIS-3.13\makensis.exe'))
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$base=Join-Path $root ('target\nsis-path-regression-'+[Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $base | Out-Null
$source=[IO.File]::ReadAllText((Join-Path $root 'app/src-tauri/nsis/installer.nsi'))
$checks=[regex]::Match($source,'(?ms)^!macro IPIXLY_DEFINE_PATH_CHECKS PREFIX\r?\n(.*?)^!macroend').Value
$fresh=[regex]::Match($source,'(?ms)^Function CheckFreshInstallFolder\r?\n.*?^FunctionEnd').Value
if(!$checks -or !$fresh){throw 'Actual installer checks not located'}
$nsi=Join-Path $base 'regression.nsi';$exe=Join-Path $base 'regression.exe'
$script=@'
Unicode true
Name "iPixly path regression"
OutFile "__EXE__"
RequestExecutionLevel user
SilentInstall silent
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!macro IPIXLY_REFUSE MESSAGE
  FileOpen $9 "__LOG__" w
  FileWrite $9 "${MESSAGE} | INSTDIR=$INSTDIR | R0=$R0 | R1=$R1 | R2=$R2 | 7=$7 | 8=$8$\r$\n"
  FileClose $9
  SetErrorLevel 41
  Quit
!macroend
__CHECKS__
!insertmacro IPIXLY_DEFINE_PATH_CHECKS ""
__FRESH__
Section
  Call CheckInstallAncestors
  Call CheckFreshInstallFolder
  SetErrorLevel 0
SectionEnd
'@
$script=$script.Replace('__EXE__',$exe).Replace('__CHECKS__',$checks).Replace('__FRESH__',$fresh).Replace('__LOG__',(Join-Path $base 'refusal.txt'))
[IO.File]::WriteAllText($nsi,$script,[Text.UTF8Encoding]::new($true))
& $Compiler /V2 $nsi
if($LASTEXITCODE -ne 0){throw 'NSIS regression harness compilation failed'}
$empty=Join-Path $base 'empty';$occupied=Join-Path $base 'occupied';$linked=Join-Path $base 'linked';$file=Join-Path $base 'file.txt'
New-Item -ItemType Directory -Path $empty,$occupied|Out-Null
Set-Content -LiteralPath (Join-Path $occupied 'sentinel.txt') -Value 'unchanged'
Set-Content -LiteralPath $file -Value 'unchanged'
New-Item -ItemType Junction -Path $linked -Target $empty|Out-Null
$cases=@(
  @{Name='new nested folder (F:)';Path=(Join-Path $base 'new\deeper\iPixly');Expected=0},
  @{Name='new folder (C:)';Path=(Join-Path $env:LOCALAPPDATA ('iPixly-regression-'+[Guid]::NewGuid().ToString('N')+'\child'));Expected=0},
  @{Name='new folder with spaces and Cyrillic';Path=(Join-Path $base 'Новая папка\iPixly');Expected=0},
  @{Name='existing empty folder';Path=$empty;Expected=0},
  @{Name='existing nonempty folder';Path=$occupied;Expected=41},
  @{Name='ordinary file';Path=$file;Expected=41},
  @{Name='junction';Path=$linked;Expected=41},
  @{Name='child of junction';Path=(Join-Path $linked 'child');Expected=41},
  @{Name='drive root';Path=([IO.Path]::GetPathRoot($base));Expected=41}
)
foreach($case in $cases){
  $proc=Start-Process -FilePath $exe -ArgumentList ('/S /D='+$case.Path) -Wait -PassThru -WindowStyle Hidden
  if($proc.ExitCode -ne $case.Expected){Get-Content -LiteralPath (Join-Path $base 'refusal.txt') -ErrorAction SilentlyContinue; throw "FAIL $($case.Name): exit=$($proc.ExitCode), expected=$($case.Expected)"}
  Write-Host "PASS $($case.Name)"
}
if((Get-Content -LiteralPath (Join-Path $occupied 'sentinel.txt')) -ne 'unchanged'){throw 'Nonempty sentinel modified'}
if((Get-Content -LiteralPath $file) -ne 'unchanged'){throw 'File modified'}
foreach($case in $cases|Where-Object {$_.Name.StartsWith('new ')}){
  if(Test-Path -LiteralPath $case.Path){throw 'Path regression harness wrote a destination'}
}
Write-Host ('PASS '+$cases.Count+' checks, no installs or destination writes')
