$ErrorActionPreference = 'Stop'
$setupLock = [System.Threading.Mutex]::new($false, 'Local\iPixly.AppleComponents')
try {
    if (!$setupLock.WaitOne(0)) { exit 21 }
    Import-Module (Join-Path $PSHOME 'Modules\Appx\Appx.psd1')
    if (@(Get-AppxPackage -Name 'AppleInc.AppleDevices').Count -gt 0) { exit 21 }
    if (Get-Service -Name 'Apple Mobile Device Service' -ErrorAction SilentlyContinue) { exit 21 }
    # An ambiguous or unexpected listener is a diagnostic case, not permission to install.
    Import-Module (Join-Path $PSHOME 'Modules\NetTCPIP\NetTCPIP.psd1')
    if (Get-NetTCPConnection -State Listen -ErrorAction Stop | Where-Object LocalPort -eq 27015) { exit 21 }
    $packages = @(Get-AppxPackage -Name 'Microsoft.DesktopAppInstaller')
    if ($packages.Count -ne 1) { exit 20 }
    $app = $packages[0]
    if ($app.PackageFamilyName -cne 'Microsoft.DesktopAppInstaller_8wekyb3d8bbwe' -or
        $app.SignatureKind -notin @('Store','System') -or $app.Status -ne 'Ok') { exit 20 }
    $winget = Join-Path $app.InstallLocation 'winget.exe'
    $signature = Get-AuthenticodeSignature -LiteralPath $winget
    if ($signature.Status -ne 'Valid' -or
        $signature.SignerCertificate.GetNameInfo('SimpleName',$false) -cne 'Microsoft Corporation') { exit 20 }
    $exported = (& $winget source export --name msstore | Out-String)
    if ($LASTEXITCODE -ne 0) { exit 20 }
    $sources = @($exported | ConvertFrom-Json)
    if ($sources.Count -ne 1 -or $sources[0].Name -cne 'msstore' -or
        $sources[0].Type -cne 'Microsoft.Rest' -or
        $sources[0].Arg -cne 'https://storeedgefd.dsx.mp.microsoft.com/v9.0') { exit 20 }
    # Exact Store product. No silent, agreement-acceptance, force or upgrade switches.
    & $winget install --id 9NP83LWLPZ9K --exact --source msstore --interactive --no-upgrade
    if ($LASTEXITCODE -ne 0) { exit 20 }
    $installed = @(Get-AppxPackage -Name 'AppleInc.AppleDevices')
    if ($installed.Count -ne 1 -or $installed[0].PackageFamilyName -cne 'AppleInc.AppleDevices_nzyj5cx40ttqa' -or
        $installed[0].SignatureKind -ne 'Store' -or $installed[0].Status -ne 'Ok') { exit 21 }
    exit 0
} catch { exit 20 }
