#requires -Version 7.0
param([Parameter(Mandatory)][string]$GeneratedInstaller,
      [Parameter(Mandatory)][string]$TestWorkspace,
      [string]$Compiler=(Join-Path $env:LOCALAPPDATA 'tauri\NSIS-3.13\makensis.exe'),
      [switch]$ExpectBrokenRendered)
$ErrorActionPreference='Stop'
$generated=(Resolve-Path -LiteralPath $GeneratedInstaller).Path
$s=[IO.File]::ReadAllText($generated)
$macro=[regex]::Match($s,'(?ms)^!macro IPIXLY_DEFINE_PATH_CHECKS PREFIX\r?\n(.*?)^!macroend').Value
if(!$macro){throw 'Generated path macro missing'}
$rows=@([regex]::Matches($s,'StrCpy \$R0 "(cloud-provider-v4-session-local[\\/][^"]+)" 32')|ForEach-Object {$_.Groups[1].Value}|Sort-Object -Unique)
if($rows.Count-lt 2000){throw 'Unexpected generated paths'}
 if(!$ExpectBrokenRendered){
 if($s.Contains('{{this.[1]}}')){throw 'Unresolved resource template interpolation'}
 foreach($relative in $rows){
  if([regex]::Matches($s,[regex]::Escape('Push "$INSTDIR\'+$relative+'"')).Count -ne 2){throw 'Rendered provider target missing exact install/uninstall paths'}
 }
}
$base=$TestWorkspace;if(Test-Path -LiteralPath $base){throw 'fresh path required'};New-Item -ItemType Directory -Path $base|Out-Null
$exe=Join-Path $base 'compare.exe';$nsi=Join-Path $base 'compare.nsi';$log=Join-Path $base 'refusal.txt'
$checks=($rows|ForEach-Object {'  Push "$INSTDIR\'+$_+'"' + [Environment]::NewLine+'  Call CheckProviderResource'})-join [Environment]::NewLine
$template=@'
Unicode true
Name "Synthetic public upgrade path"
OutFile "__EXE__"
RequestExecutionLevel user
SilentInstall silent
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!macro IPIXLY_REFUSE MESSAGE
  FileOpen $9 "__LOG__" w
  FileWrite $9 "$\r$\n${MESSAGE}$\r$\n"
  FileClose $9
  SetErrorLevel 2
  Quit
!macroend
__MACRO__
!insertmacro IPIXLY_DEFINE_PATH_CHECKS ""
Section
  ${GetParameters} $0
  ${GetOptions} $0 "/BAD" $1
  IfErrors good
  Push "$INSTDIR{{this.[1]}}"
  Call CheckProviderResource
  Goto done
good:
__CHECKS__
done:
  SetErrorLevel 0
SectionEnd
'@
$template=$template.Replace('__EXE__',$exe).Replace('__LOG__',$log).Replace('__MACRO__',$macro).Replace('__CHECKS__',$checks)
[IO.File]::WriteAllText($nsi,$template,[Text.UTF8Encoding]::new($true))
& $compiler /V2 $nsi
if($LASTEXITCODE-ne 0){throw 'NSIS synthetic compile failed'}
$install=Join-Path $base 'synthetic old installation';New-Item -ItemType Directory -Path $install|Out-Null
$b=Start-Process -FilePath $exe -ArgumentList ('/S /BAD /D='+$install) -Wait -PassThru -WindowStyle Hidden
"BAD exit=$($b.ExitCode), message=$((Get-Content -LiteralPath $log -Raw).Trim())"
if($b.ExitCode-ne 2){throw 'Expected actual public abort code 2'}
$g=Start-Process -FilePath $exe -ArgumentList ('/S /D='+$install) -Wait -PassThru -WindowStyle Hidden
"GOOD exit=$($g.ExitCode), tested $($rows.Count) exact rendered provider paths"
if($g.ExitCode-ne 0){Get-Content -LiteralPath $log;throw 'Corrected path failure'}
if(@(Get-ChildItem -LiteralPath $install -Force).Count){throw 'Synthetic destination changed'}
