#requires -Version 7.0
# Synthetic NSIS update regression: unique fixture path and unique HKCU branch.
# Never launches the installed application or changes its actual registration.
param([string]$Compiler=(Join-Path $env:LOCALAPPDATA 'tauri\NSIS-3.13\makensis.exe'))
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$id=[Guid]::NewGuid().ToString('N')
$base=Join-Path $root ('target\nsis-update-regression-'+$id)
$regRelative='Software\iPixlyUpdateRegression-'+$id
$regRoot='HKCU:\'+$regRelative
$reg=Join-Path $regRoot 'iFoto'
$canonical=Join-Path $regRoot 'iPixly'
if(Test-Path -LiteralPath $regRoot){throw 'Unique test branch already exists'}
New-Item -ItemType Directory -Path $base | Out-Null
$source=[IO.File]::ReadAllText((Join-Path $root 'app/src-tauri/nsis/installer.nsi'))
$checks=[regex]::Match($source,'(?ms)^!macro IPIXLY_DEFINE_PATH_CHECKS PREFIX\r?\n(.*?)^!macroend').Value
$fresh=[regex]::Match($source,'(?ms)^Function CheckFreshInstallFolder\r?\n.*?^FunctionEnd').Value
$keyExists=[regex]::Match($source,'(?ms)^!macro IPIXLY_KEY_EXISTS ROOT KEY VIEW OUT\r?\n.*?^!macroend').Value
$selector=[regex]::Match($source,'(?ms)^!macro IPIXLY_DEFINE_REGISTRY_SELECT PREFIX\r?\n.*?^!macroend').Value
$registered=[regex]::Match($source,'(?ms)^Function ValidateRegisteredDestination\r?\n.*?^FunctionEnd').Value
$flag=[regex]::Match($source,'(?ms)^  \$\{GetOptions\} \$InstallerArgs "/IPIXLYEXISTING" \$ExistingOnly\r?\n.*?^  ClearErrors').Value
if(!$checks -or !$fresh -or !$keyExists -or !$selector -or !$registered -or !$flag){throw 'Actual updater checks not located'}
# Public config excludes the optional decoder target.
$registered=[regex]::Replace($registered,'(?ms)^  \{\{#each resources\}\}\r?\n.*?^  \{\{/each\}\}\r?\n','')
if($registered.Contains('{{')){throw 'Unexpected installer directive'}
$nsi=Join-Path $base 'regression.nsi';$exe=Join-Path $base 'regression.exe'
$script=@'
Unicode true
Name "iPixly one-click update regression"
OutFile "__EXE__"
RequestExecutionLevel user
SilentInstall silent
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!define WINDOWSUNINSTKEY "__REG__"
!define UNINSTKEY "__REG__\iPixly"
!define LEGACYUNINSTKEY "__REG__\iFoto"
!define MANUPRODUCTKEY "__REG__\iPixly-manu"
!define LEGACYMANUPRODUCTKEY "__REG__\iFoto-manu"
Var InstallerArgs
Var ExistingOnly
Var LegacyInstallDir
Var UpdateMode
Var SelectedUninstKey
Var SelectedManuKey
Var ExpectedRegistrationPresent
Var ExpectedInstallLocation
Var ExpectedUninstaller
Var ExpectedMain
Var ExpectedDisplay
!macro IPIXLY_REFUSE MESSAGE
  FileOpen $9 "__LOG__" w
  FileWrite $9 "${MESSAGE} | INSTDIR=$INSTDIR$\r$\n"
  FileClose $9
  SetErrorLevel 41
  Quit
!macroend
__CHECKS__
!insertmacro IPIXLY_DEFINE_PATH_CHECKS ""
__FRESH__
__KEYEXISTS__
__SELECTOR__
!insertmacro IPIXLY_DEFINE_REGISTRY_SELECT ""
__REGISTERED__
Function .onInit
  SetShellVarContext current
  Call SelectRegistryIdentity
  ${GetParameters} $InstallerArgs
__FLAG__
FunctionEnd
Section
  Call ValidateRegisteredDestination
  FileOpen $0 "$INSTDIR\synthetic-update.marker" w
  FileWrite $0 "verified synthetic update|$SelectedUninstKey|$SelectedManuKey"
  FileClose $0
  SetErrorLevel 0
SectionEnd
'@
$script=$script.Replace('__EXE__',$exe).Replace('__REG__',$regRelative).Replace('__CHECKS__',$checks).Replace('__FRESH__',$fresh).Replace('__KEYEXISTS__',$keyExists).Replace('__SELECTOR__',$selector).Replace('__REGISTERED__',$registered).Replace('__FLAG__',$flag).Replace('__LOG__',(Join-Path $base 'refusal.txt'))
[IO.File]::WriteAllText($nsi,$script,[Text.UTF8Encoding]::new($true))
& $Compiler /V2 $nsi
if($LASTEXITCODE -ne 0){throw 'NSIS update regression harness compilation failed'}
$install=Join-Path $base 'Мои программы\iPixly';$other=Join-Path $base 'other';$archive=Join-Path $base 'synthetic-archive'
New-Item -ItemType Directory -Path (Join-Path $install 'data'),$other,$archive|Out-Null
$protected=@((Join-Path $install 'ipixly.exe'),(Join-Path $install 'uninstall.exe'),(Join-Path $install 'data\queue.db'),(Join-Path $archive 'original.jpg'))
$hashes=@{};foreach($p in $protected){[IO.File]::WriteAllText($p,'synthetic fixture '+[IO.Path]::GetFileName($p));$hashes[$p]=(Get-FileHash -LiteralPath $p).Hash}
function Run-Case([string]$name,[string]$dir,[int]$expect,[bool]$fresh=$false){
  $flags=if($fresh){'/S /NS /D='}else{'/S /UPDATE /NS /IPIXLYEXISTING /D='}
  $proc=Start-Process -FilePath $exe -ArgumentList ($flags+$dir) -Wait -PassThru -WindowStyle Hidden
  if($proc.ExitCode -ne $expect){Get-Content -LiteralPath (Join-Path $base 'refusal.txt') -ErrorAction SilentlyContinue;throw "FAIL $name exit=$($proc.ExitCode), expected=$expect"}
  Write-Host "PASS $name"
}
try {
  Run-Case 'existing-only refuses fresh destination' $other 41
  if(Test-Path -LiteralPath (Join-Path $other 'synthetic-update.marker')){throw 'Missing registration wrote destination'}
  $fresh=Join-Path $base 'fresh';New-Item -ItemType Directory -Path $fresh|Out-Null
  Run-Case 'fresh canonical identity' $fresh 0 $true
  if((Get-Content -LiteralPath (Join-Path $fresh 'synthetic-update.marker') -Raw) -ne ('verified synthetic update|'+$regRelative+'\iPixly|'+$regRelative+'\iPixly-manu')){throw 'Fresh target not canonical'}
  # Registry keys below exist ONLY in the GUID-specific synthetic namespace.
  New-Item -Path $canonical -Force|Out-Null
  Run-Case 'empty canonical registration refused' $fresh 41
  Remove-Item -LiteralPath $canonical
  New-Item -Path $reg -Force|Out-Null
  $values=@{InstallLocation=('"'+$install+'"');DisplayName='iPixly';MainBinaryName='ipixly.exe';UninstallString=('"'+(Join-Path $install 'uninstall.exe')+'"')}
  foreach($name in $values.Keys){New-ItemProperty -LiteralPath $reg -Name $name -Value $values[$name] -PropertyType String|Out-Null}
  Run-Case 'refuses a different install path' $other 41
  Run-Case 'quiet existing path with spaces and Cyrillic' $install 0
  if((Get-Content -LiteralPath (Join-Path $install 'synthetic-update.marker') -Raw) -ne ('verified synthetic update|'+$regRelative+'\iFoto|'+$regRelative+'\iFoto-manu')){throw 'Verified quiet installation did not reach synthetic install section'}
  Set-ItemProperty -LiteralPath $reg -Name MainBinaryName -Value 'foreign.exe'
  Run-Case 'unknown registered image refused' $install 41
  Set-ItemProperty -LiteralPath $reg -Name MainBinaryName -Value 'ipixly.exe'
  Set-ItemProperty -LiteralPath $reg -Name UninstallString -Value ('"'+(Join-Path $other 'uninstall.exe')+'"')
  Run-Case 'inconsistent uninstall path refused' $install 41
  Set-ItemProperty -LiteralPath $reg -Name UninstallString -Value $values.UninstallString
  New-Item -Path $canonical -Force|Out-Null
  Run-Case 'two registrations refuse without choosing an alias' $install 41
  Remove-Item -LiteralPath $reg
  foreach($name in $values.Keys){New-ItemProperty -LiteralPath $canonical -Name $name -Value $values[$name] -PropertyType String|Out-Null}
  Run-Case 'canonical existing update' $install 0
  if((Get-Content -LiteralPath (Join-Path $install 'synthetic-update.marker') -Raw) -ne ('verified synthetic update|'+$regRelative+'\iPixly|'+$regRelative+'\iPixly-manu')){throw 'Canonical path lost'}
  $linked=Join-Path $base 'linked';New-Item -ItemType Junction -Path $linked -Target $install|Out-Null
  Run-Case 'linked destination refused' $linked 41
  if(Test-Path -LiteralPath (Join-Path $other 'synthetic-update.marker')){throw 'Unregistered destination modified'}
  foreach($p in $protected){if((Get-FileHash -LiteralPath $p).Hash -ne $hashes[$p]){throw 'Synthetic protected fixture changed'}}
  Write-Host 'PASS 10 updater cases; exact previous image, queue and archive fixtures untouched; no production installation'
} finally {
  if(Test-Path -LiteralPath $regRoot){
    if($regRoot -cne ('HKCU:\Software\iPixlyUpdateRegression-'+$id) -or $id -notmatch '^[0-9a-f]{32}$'){throw 'Refusing unexpected test registry cleanup'}
    Remove-Item -LiteralPath $regRoot -Recurse -Force
  }
}
