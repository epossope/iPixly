#requires -Version 7.0
# Read-only verifier tests. Copies only already approved dependency files
# into a fresh synthetic workspace, never opens application/install/media.
param([Parameter(Mandatory)][string]$ApprovedBundle,
      [Parameter(Mandatory)][string]$TestWorkspace)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$verify=Join-Path $PSScriptRoot 'verify-heif-public-readiness.ps1'
if(Test-Path -LiteralPath $TestWorkspace){throw 'TestWorkspace must be fresh'}
New-Item -ItemType Directory -Path $TestWorkspace|Out-Null
$test=(Resolve-Path -LiteralPath $TestWorkspace).Path
$approved=& $verify -Bundle $ApprovedBundle | ConvertFrom-Json
if($approved.public_distribution_approved -ne $false){throw 'Unexpected approval'}
function FreshCopy([string]$Name,[string]$Skip=''){
 $d=Join-Path $test $Name
 New-Item -ItemType Directory -Path $d|Out-Null
 foreach($n in $approved.resources.PSObject.Properties.Name){
  if($n-cne $Skip){[IO.File]::Copy((Join-Path $ApprovedBundle $n),(Join-Path $d $n),$false)}
 }
 return $d
}
function Refused([string]$Name,[scriptblock]$Action){
 $failed=$false;try{& $Action|Out-Null}catch{$failed=$true}
 if(!$failed){throw "FAIL $Name"}
 Write-Host "PASS $Name refused"
}
$existing=FreshCopy 'exact'
$x=& $verify -Bundle $ApprovedBundle -ExistingBundle $existing | ConvertFrom-Json
if($x.existing_bundle-cne 'exact_existing_preserve_no_overwrite'){throw 'Exact existing policy'}
Write-Host 'PASS exact existing preserve'
$x=& $verify -Bundle $ApprovedBundle -ExistingBundle (Join-Path $test 'absent') | ConvertFrom-Json
if($x.existing_bundle-cne 'absent_candidate_only'){throw 'Absent policy'}
Write-Host 'PASS absent advisory'
$partial=FreshCopy 'partial' 'heif.dll'
Refused 'partial package' {& $verify -Bundle $ApprovedBundle -ExistingBundle $partial}
$extra=FreshCopy 'extra'
[IO.File]::WriteAllText((Join-Path $extra 'unknown.txt'),'synthetic sentinel')
Refused 'unexpected member' {& $verify -Bundle $ApprovedBundle -ExistingBundle $extra}
$bad=FreshCopy 'tampered'
$f=Join-Path $bad 'heif.dll';$bytes=[IO.File]::ReadAllBytes($f);$bytes[0]=$bytes[0]-bxor 1;[IO.File]::WriteAllBytes($f,$bytes)
$before=(Get-FileHash -LiteralPath $f).Hash
Refused 'same-size changed binary' {& $verify -Bundle $ApprovedBundle -ExistingBundle $bad}
if((Get-FileHash -LiteralPath $f).Hash-cne $before){throw 'Changed binary was overwritten'}
$hard=FreshCopy 'hardlink' 'heif.dll'
$sentinel=Join-Path $test 'sentinel.dll'
[IO.File]::Copy((Join-Path $ApprovedBundle 'heif.dll'),$sentinel,$false)
New-Item -ItemType HardLink -Path (Join-Path $hard 'heif.dll') -Target $sentinel|Out-Null
$sha=(Get-FileHash -LiteralPath $sentinel).Hash
Refused 'hardlink resource' {& $verify -Bundle $ApprovedBundle -ExistingBundle $hard}
if((Get-FileHash -LiteralPath $sentinel).Hash-cne $sha){throw 'Sentinel modified'}
$junction=Join-Path $test 'junction'
New-Item -ItemType Junction -Path $junction -Target $existing|Out-Null
Refused 'junction bundle' {& $verify -Bundle $ApprovedBundle -ExistingBundle $junction}
if((Get-Content -LiteralPath (Join-Path $extra 'unknown.txt') -Raw)-cne 'synthetic sentinel'){throw 'Unknown member modified'}
$null=& $verify -Bundle $existing
Write-Host 'PASS 7 policy cases, no installer or destination writes by verifier.'
