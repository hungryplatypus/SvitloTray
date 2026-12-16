# Збирає обидва файли для публікації: svitlo-tray.exe та SvitloTray-Setup.exe.
#
#   powershell -ExecutionPolicy Bypass -File tools\build-release.ps1

$ErrorActionPreference = 'Stop'
$project = Split-Path $PSScriptRoot -Parent
$release = Join-Path $project 'target\release'
$app = Join-Path $release 'svitlo-tray.exe'
$setup = Join-Path $release 'SvitloTray-Setup.exe'

function Invoke-Cargo {
    cargo build --release --locked @args
    if ($LASTEXITCODE -ne 0) { throw "Збірка не вдалася (код $LASTEXITCODE)" }
}

# Чи є у файлі шлях до профілю користувача, у будь-якому поширеному кодуванні.
function Test-LocalPath($file) {
    $bytes = [IO.File]::ReadAllBytes($file)
    # UTF-16 може починатися і з непарного байта.
    $texts = @(
        [Text.Encoding]::GetEncoding(28591).GetString($bytes)
        [Text.Encoding]::UTF8.GetString($bytes)
        [Text.Encoding]::Unicode.GetString($bytes)
        [Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1)
    )
    foreach ($path in $env:USERPROFILE, $env:USERPROFILE.Replace('\', '/')) {
        foreach ($text in $texts) {
            if ($text.IndexOf($path, [StringComparison]::OrdinalIgnoreCase) -ge 0) { return $true }
        }
    }
    $false
}

& (Join-Path $PSScriptRoot 'clean-paths.ps1')
Push-Location $project
$previous = $env:SVITLO_TRAY_EXE
try {
    Invoke-Cargo
    # Установщик містить у собі щойно зібрану програму.
    $env:SVITLO_TRAY_EXE = $app
    Invoke-Cargo --features installer --bin SvitloTray-Setup
} finally {
    $env:SVITLO_TRAY_EXE = $previous
    Pop-Location
}

foreach ($file in $app, $setup) {
    if (Test-LocalPath $file) { throw "У $file лишилися шляхи цього комп'ютера" }
    Write-Host ('{0}  {1:N2} МБ' -f $file, ((Get-Item $file).Length / 1MB))
}
