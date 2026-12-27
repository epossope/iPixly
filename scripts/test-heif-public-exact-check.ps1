#requires -Version 7.0
param([string]$Compiler=(Join-Path $env:LOCALAPPDATA 'tauri\NSIS-3.13\makensis.exe'),
      [Parameter(Mandatory)][string]$TestWorkspace)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
if(Test-Path -LiteralPath $TestWorkspace){throw 'TestWorkspace must be fresh'}
New-Item -ItemType Directory -Path $TestWorkspace|Out-Null
$base=(Resolve-Path -LiteralPath $TestWorkspace).Path
$checks=Join-Path $root 'app/src-tauri/nsis/heif-public-exact-check.nsh'
$exe=Join-Path $base 'compare.exe';$nsi=Join-Path $base 'compare.nsi'
$script=@'
Unicode true
Name "Synthetic HEIF exact file test"
OutFile "__EXE__"
RequestExecutionLevel user
SilentInstall silent
!include "FileFunc.nsh"
!include "__CHECKS__"
Section
  ${GetParameters} $0
  ${GetOptions} $0 "/A=" $R0
  ${GetOptions} $0 "/B=" $R1
  Push $R0
  Push $R1
  Call IPixlyHeifPublicExactFile
  Pop $0
  StrCmp $0 1 exact refuse
exact:
  SetErrorLevel 0
  Quit
refuse:
  SetErrorLevel 41
  Quit
SectionEnd
'@
$script=$script.Replace('__EXE__',$exe).Replace('__CHECKS__',$checks)
[IO.File]::WriteAllText($nsi,$script,[Text.UTF8Encoding]::new($true))
& $Compiler /V2 $nsi
if($LASTEXITCODE-ne 0){throw 'Synthetic NSIS compare compile failed'}
function TestPair([string]$Name,[string]$A,[string]$B,[int]$Expected){
 $beforeA=if(Test-Path -LiteralPath $A -PathType Leaf){(Get-FileHash -LiteralPath $A).Hash}
 $beforeB=if(Test-Path -LiteralPath $B -PathType Leaf){(Get-FileHash -LiteralPath $B).Hash}
 $p=Start-Process -FilePath $exe -ArgumentList ('/S /A="'+$A+'" /B="'+$B+'"') -Wait -PassThru -WindowStyle Hidden
 if($p.ExitCode-ne $Expected){throw "FAIL $Name exit=$($p.ExitCode) expected=$Expected"}
 if($beforeA -and (Get-FileHash -LiteralPath $A).Hash-cne $beforeA){throw 'First input changed'}
 if($beforeB -and (Get-FileHash -LiteralPath $B).Hash-cne $beforeB){throw 'Second input changed'}
 Write-Host "PASS $Name"
}
$a=Join-Path $base 'a';$b=Join-Path $base 'b';$c=Join-Path $base 'c';$short=Join-Path $base 'short';$zero=Join-Path $base 'zero';$hard=Join-Path $base 'hard'
$bytes=[byte[]]::new(131073);for($i=0;$i-lt $bytes.Length;$i++){$bytes[$i]=$i%251}
[IO.File]::WriteAllBytes($a,$bytes);[IO.File]::WriteAllBytes($b,$bytes)
$bytes[-1]=$bytes[-1]-bxor 1;[IO.File]::WriteAllBytes($c,$bytes)
[IO.File]::WriteAllBytes($short,$bytes[0..65535]);[IO.File]::WriteAllBytes($zero,[byte[]]::new(0))
TestPair 'exact nonaligned multichunk' $a $b 0
TestPair 'same size last byte changed' $a $c 41
TestPair 'truncated' $a $short 41
TestPair 'zero bytes' $zero $zero 41
TestPair 'missing existing' (Join-Path $base 'missing') $b 41
New-Item -ItemType HardLink -Path $hard -Target $a|Out-Null
TestPair 'hard linked existing' $hard $b 41
Write-Host 'PASS 6 readonly exact-byte NSIS comparison cases.'
