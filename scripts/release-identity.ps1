# Shared exact release allowlist. Read source metadata only; no build or deployment.
function Get-IPixlyReleaseIdentity([string]$Root) {
    $config=Get-Content -LiteralPath (Join-Path $Root 'app/src-tauri/tauri.conf.json') -Raw | ConvertFrom-Json
    $package=Get-Content -LiteralPath (Join-Path $Root 'app/package.json') -Raw | ConvertFrom-Json
    $cargo=Get-Content -LiteralPath (Join-Path $Root 'app/src-tauri/Cargo.toml') -Raw
    $version=[string]$config.version
    $nsis=Get-Content -LiteralPath (Join-Path $Root "app/src-tauri/nsis/installer.nsi") -Raw
    if($config.bundle.windows.nsis.installMode -cne 'currentUser' -or
        !$nsis.Contains('!define UNINSTKEY "${WINDOWSUNINSTKEY}\iPixly"') -or
        !$nsis.Contains('!define MANUKEY "Software\iPixly"') -or
        $config.productName -cne 'iPixly' -or $config.identifier -cne 'com.ifoto.app' -or
        $version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$' -or $package.name -cne 'ipixly' -or $package.version -cne $version -or
        $cargo -notmatch '(?m)^name\s*=\s*"ipixly-app"\s*$' -or $cargo -notmatch ('(?m)^version\s*=\s*"'+[regex]::Escape($version)+'"\s*$') -or
        $cargo -notmatch '(?m)^default-run\s*=\s*"ipixly"\s*$' -or $cargo -notmatch '(?m)^\[\[bin\]\]\s*\r?\nname\s*=\s*"ipixly"\s*$'){
        throw 'Unexpected release identity or inconsistent source versions'
    }
    [pscustomobject]@{
        Product='iPixly'; Version=$version; App='ipixly.exe';
        Setup="iPixly_$($version)_x64-setup.exe"; Portable="iPixly_$($version)_x64-portable.zip"
    }
}