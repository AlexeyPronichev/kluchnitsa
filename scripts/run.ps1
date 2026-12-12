# Запускает приложение в режиме разработки на выдуманных данных из папки dev-data.
. (Join-Path $PSScriptRoot 'env.ps1')
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    cargo run -- --data (Join-Path $root 'dev-data') --demo
} finally {
    Pop-Location
}
