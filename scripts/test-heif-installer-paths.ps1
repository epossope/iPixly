#requires -Version 7.0
param([string]$Compiler=(Join-Path $env:LOCALAPPDATA 'tauri\NSIS-3.13\makensis.exe'))
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$base=Join-Path $root ('target\nsis-heif-path-regression-'+[Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $base | Out-Null
$source=[IO.File]::ReadAllText((Join-Path $root 'app/src-tauri/nsis/installer.nsi'))
$checks=[regex]::Match($source,'(?ms)^!macro IPIXLY_DEFINE_PATH_CHECKS PREFIX\r?\n(.*?)^!macroend').Value
$fresh=[regex]::Match($source,'(?ms)^Function CheckFreshInstallFolder\r?\n.*?^FunctionEnd').Value
if(!$checks -or !$fresh){throw 'Actual installer checks not located'}
$nsi=Join-Path $base 'regression.nsi';$exe=Join-Path $base 'regression.exe'
$script=@'
Unicode true
Name "iPixly HEIF path regression"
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
  Call CheckHeifTargets
  SetErrorLevel 0
SectionEnd
'@
$script=$script.Replace('__EXE__',$exe).Replace('__CHECKS__',$checks).Replace('__FRESH__',$fresh).Replace('__LOG__',(Join-Path $base 'refusal.txt'))
[IO.File]::WriteAllText($nsi,$script,[Text.UTF8Encoding]::new($true))
& $Compiler /V2 $nsi
if($LASTEXITCODE -ne 0){throw 'NSIS regression harness compilation failed'}
$missing=Join-Path $base 'missing';$valid=Join-Path $base 'valid';$unknown=Join-Path $base 'unknown';$hard=Join-Path $base 'hard';$directory=Join-Path $base 'directory';$junction=Join-Path $base 'junction';$target=Join-Path $base 'junction-target';$sentinel=Join-Path $base 'sentinel.txt'
foreach($r in @($missing,$valid,$unknown,$hard,$directory,$junction,$target)){New-Item -ItemType Directory -Path $r|Out-Null}
foreach($r in @($valid,$unknown,$hard,$directory)){New-Item -ItemType Directory -Path (Join-Path $r 'native-heif')|Out-Null}
Set-Content -LiteralPath (Join-Path $valid 'native-heif/heif.dll') -Value 'fixture';Set-Content -LiteralPath (Join-Path $unknown 'native-heif/unknown.txt') -Value 'fixture'
Set-Content -LiteralPath $sentinel -Value 'unchanged';New-Item -ItemType HardLink -Path (Join-Path $hard 'native-heif/heif.dll') -Target $sentinel|Out-Null
New-Item -ItemType Directory -Path (Join-Path $directory 'native-heif/heif.dll')|Out-Null;New-Item -ItemType Junction -Path (Join-Path $junction 'native-heif') -Target $target|Out-Null
$cases=@(@{Name='missing optional bundle';Path=$missing;Expected=0},@{Name='known ordinary file';Path=$valid;Expected=0},@{Name='unknown package member';Path=$unknown;Expected=41},@{Name='hard-linked target';Path=$hard;Expected=41},@{Name='directory in file target';Path=$directory;Expected=41},@{Name='junction native-heif';Path=$junction;Expected=41})
foreach($case in $cases){$p=Start-Process -FilePath $exe -ArgumentList ('/S /D='+$case.Path) -Wait -PassThru -WindowStyle Hidden;if($p.ExitCode-ne $case.Expected){Get-Content -LiteralPath (Join-Path $base 'refusal.txt') -ErrorAction SilentlyContinue;throw "FAIL $($case.Name): $($p.ExitCode) expected $($case.Expected)"};Write-Host "PASS $($case.Name)"}
if((Get-Content -LiteralPath $sentinel)-ne 'unchanged' -or (Get-Content -LiteralPath (Join-Path $valid 'native-heif/heif.dll'))-ne 'fixture'){throw 'Sentinel modified'}
Write-Host 'PASS 6 synthetic HEIF target guards, no destination writes.'
