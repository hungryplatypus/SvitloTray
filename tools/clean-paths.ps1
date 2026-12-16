# Створює .cargo/local.toml, з яким у svitlo-tray.exe не потрапляють шляхи цього комп'ютера
# (а з ними й ім'я користувача). Досить запустити один раз перед `cargo build --release`:
#
#   powershell -ExecutionPolicy Bypass -File tools\clean-paths.ps1

$ErrorActionPreference = 'Stop'

function Get-Folder($value, $default) {
    if ($value) { $value.TrimEnd('\') } else { Join-Path $env:USERPROFILE $default }
}

$project = Split-Path $PSScriptRoot -Parent
$cargo = Get-Folder $env:CARGO_HOME '.cargo'
$rustup = Get-Folder $env:RUSTUP_HOME '.rustup'

# Код на Rust: повідомлення panic! містять шляхи до файлів залежностей.
$remap = [ordered]@{ $project = 'svitlo-tray'; $cargo = 'cargo'; $rustup = 'rustup' }
$flags = $remap.GetEnumerator() | ForEach-Object { "    '--remap-path-prefix=$($_.Key)=$($_.Value)'," }

# Код на C (криптографія aws-lc): макрос __FILE__. Довгі шляхи збірка скорочує до формату 8.3,
# тому вилучаємо обидва варіанти. Змінну CL компілятор MSVC читає сам.
$short = (New-Object -ComObject Scripting.FileSystemObject).GetFolder($cargo).ShortPath
$trim = @($cargo, $short) | Select-Object -Unique | ForEach-Object { "`"/d1trimfile:$_\\`"" }

$lines = @(
    '# Створено tools/clean-paths.ps1. Містить шляхи цього комп''ютера, не публікуйте.'
    '[target.x86_64-pc-windows-msvc]'
    'rustflags = ['
    $flags
    ']'
    ''
    '[env]'
    "CL = '$($trim -join ' ')'"
)
$target = Join-Path $project '.cargo\local.toml'
# Без BOM, бо cargo його не приймає.
[IO.File]::WriteAllLines($target, [string[]]$lines)
Write-Host "Створено $target"
