#requires -Version 7.0
param([string]$Compiler=(Join-Path $env:LOCALAPPDATA 'tauri\NSIS-3.13\makensis.exe'))
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$base=Join-Path $root ('target\public-resource-regression-'+[Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $base | Out-Null
$source=[IO.File]::ReadAllText((Join-Path $root 'app/src-tauri/nsis/installer.nsi'))
$checks=[regex]::Match($source,'(?ms)^!macro IPIXLY_DEFINE_PATH_CHECKS PREFIX\r?\n(.*?)^!macroend').Value
if(!$checks){throw 'Actual installer checks unavailable'}
$fixture=Join-Path $base 'expected.dll'; [IO.File]::WriteAllText($fixture,'synthetic official bytes')
$nsi=Join-Path $base 'regression.nsi'; $exe=Join-Path $base 'regression.exe'
$body=@"
Unicode true
Name "iPixly resource regression"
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
Section
  Call CheckInstallAncestors
  Push "$INSTDIR\cloud-provider-v4-session-local\runtime\sample.bin"
  Call CheckProviderResource
  SetOutPath "$INSTDIR\native-heif"
  SetOverwrite off
  File /oname=heif.dll "__FIXTURE__"
  SetOverwrite on
  SetErrorLevel 0
SectionEnd
'@
$body=$body.Replace('__FIXTURE__',$fixture)
[IO.File]::WriteAllText($nsi,$body,[Text.UTF8Encoding]::new($true))
& $Compiler /V2 $nsi
if($LASTEXITCODE -ne 0){throw 'Synthetic NSIS compile failed'}
$external=Join-Path $base 'external';New-Item -ItemType Directory -Path $external|Out-Null
$protected=Join-Path $external 'sample.bin';[IO.File]::WriteAllText($protected,'protected sentinel')
$cases=@('ordinary','missing','linked-root','linked-nested','hardlinked','directory-target')
foreach($name in $cases){
    $dir=Join-Path $base $name;New-Item -ItemType Directory -Path $dir|Out-Null
    $provider=Join-Path $dir 'cloud-provider-v4-session-local';$runtime=Join-Path $provider 'runtime';$item=Join-Path $runtime 'sample.bin'
    $heif=Join-Path $dir 'native-heif';New-Item -ItemType Directory -Path $heif|Out-Null
    $dll=Join-Path $heif 'heif.dll';[IO.File]::WriteAllText($dll,'user rebuilt copy')
    $expected=41
    switch($name){
      ordinary {New-Item -ItemType Directory -Path $runtime -Force|Out-Null;[IO.File]::WriteAllText($item,'ordinary');$expected=0}
      missing {$expected=0}
      linked-root {New-Item -ItemType Junction -Path $provider -Target $external|Out-Null}
      linked-nested {New-Item -ItemType Directory -Path $provider|Out-Null;New-Item -ItemType Junction -Path $runtime -Target $external|Out-Null}
      hardlinked {New-Item -ItemType Directory -Path $runtime -Force|Out-Null;New-Item -ItemType HardLink -Path $item -Target $protected|Out-Null}
      directory-target {New-Item -ItemType Directory -Path $runtime -Force|Out-Null;New-Item -ItemType Directory -Path $item|Out-Null}
    }
    $r=Start-Process -FilePath $exe -ArgumentList ('/S /D='+$dir) -WindowStyle Hidden -Wait -PassThru
    if($r.ExitCode -ne $expected){throw "FAIL $name exit=$($r.ExitCode) expected=$expected"}
    if([IO.File]::ReadAllText($dll) -ne 'user rebuilt copy' -or [IO.File]::ReadAllText($protected) -ne 'protected sentinel'){throw 'Existing bytes changed'}
    Write-Output ('PASS '+$name)
}
