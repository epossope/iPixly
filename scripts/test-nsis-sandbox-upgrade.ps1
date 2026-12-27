# Run inside a fresh Windows Sandbox with the two approved installers mapped read-only.
param(
    [Parameter(Mandatory)][string]$PreviousSetup,
    [Parameter(Mandatory)][string]$CandidateSetup,
    [Parameter(Mandatory)][ValidatePattern('^[A-Fa-f0-9]{64}$')][string]$CandidateSetupSha256,
    [Parameter(Mandatory)][ValidatePattern('^[A-Fa-f0-9]{64}$')][string]$CandidateAppSha256
)
$ErrorActionPreference = 'Stop'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
if (($identity.Name -split '\\')[-1] -cne 'WDAGUtilityAccount') {
    throw 'Run this test inside disposable Windows Sandbox.'
}
foreach ($hive in 'HKCU:', 'HKLM:') {
    foreach ($product in 'iFoto', 'iPixly') {
        $key = "$hive\Software\Microsoft\Windows\CurrentVersion\Uninstall\$product"
        if (Test-Path -LiteralPath $key) { throw 'Use a fresh sandbox with no prior registration.' }
    }
}
function Assert-Sha256([string]$File, [string]$Expected) {
    $item = Get-Item -LiteralPath $File
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Expected an ordinary file.'
    }
    if ((Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash -ne $Expected) {
        throw "Hash mismatch for $($item.Name)"
    }
}
function Invoke-VerifiedSetup([string]$Setup, [string]$Destination, [bool]$Update) {
    $flags = if ($Update) { '/S /UPDATE /IPIXLYEXISTING' } else { '/S' }
    # NSIS /D is the final argument and consumes literal spaces without quotes.
    $p = Start-Process -FilePath $Setup -ArgumentList "$flags /D=$Destination" -Wait -PassThru -WindowStyle Hidden
    if ($p.ExitCode -ne 0) { throw "Installer exit code $($p.ExitCode)" }
}
$previous = (Resolve-Path -LiteralPath $PreviousSetup).Path
$candidate = (Resolve-Path -LiteralPath $CandidateSetup).Path
Assert-Sha256 $previous '855b11c8dce6b98a83df13d74c969484b757c1c0f6d1f909bc05985a3fdee7a2'
Assert-Sha256 $candidate $CandidateSetupSha256
$dest = Join-Path $env:LOCALAPPDATA ('iPixly NSIS regression ' + [Guid]::NewGuid().ToString('N'))
$exe = Join-Path $dest 'ipixly.exe'
Invoke-VerifiedSetup $previous $dest $false
Assert-Sha256 $exe '9364ca8c0a2765e15bf4f2f2429cbf4c25e96cf51b3b66be7671d9673ce9a3d4'
$sentinels = @{}
foreach ($name in 'data\config\regression.marker', 'data\archives\regression.marker', 'Media fixture\imported\regression.marker') {
    $file = Join-Path $dest $name
    New-Item -ItemType Directory -Path (Split-Path -Parent $file) -Force | Out-Null
    [IO.File]::WriteAllBytes($file, [Text.Encoding]::UTF8.GetBytes('fixture-' + $name))
    $sentinels[$file] = (Get-FileHash -LiteralPath $file).Hash
}
Invoke-VerifiedSetup $candidate $dest $true
Assert-Sha256 $exe $CandidateAppSha256
foreach ($file in $sentinels.Keys) { Assert-Sha256 $file $sentinels[$file] }
if (Get-Process -Name ipixly -ErrorAction SilentlyContinue) { throw 'Unexpected installer auto-launch' }
Write-Output 'PASS exact public 0.3.6 clean install and exact candidate in-place upgrade. Synthetic files intact.'
