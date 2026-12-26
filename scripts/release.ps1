# Собирает релиз для GitHub в dist\release-<версия>:
#  Kluchnitsa-<версия>-windows-x64.zip — готовая папка «Ключница» для флэшки: Ключница.exe, пустая data,
#    движок в llama, папка model (без весов), «скачать-модель.cmd» и лицензии;
#  с параметром -ModelParts ещё и части модели gemma-4-12b-it-qat-q4_0-0000N-of-00004.gguf в dist\model-parts
#    (GitHub не берёт файлы больше 2 ГБ). Они нужны, только если модель сменилась: текущая лежит в релизе 1.2.0.
param([switch]$ModelParts)
. (Join-Path $PSScriptRoot 'env.ps1')
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw 'Сборка не удалась' }
    $version = (Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"(.+)"').Matches[0].Groups[1].Value
    $outDir = Join-Path $root "dist\release-$version"
    if (Test-Path $outDir) { Remove-Item $outDir -Recurse -Force }
    $stage = Join-Path $outDir 'stage'
    $app = Join-Path $stage 'Ключница'
    foreach ($d in @('data', 'llama', 'model')) { New-Item -ItemType Directory -Force (Join-Path $app $d) | Out-Null }

    $exe = Join-Path $app 'Ключница.exe'
    Copy-Item (Join-Path $root 'target\release\kluchnitsa.exe') $exe
    & (Join-Path $PSScriptRoot 'set-icon.ps1') -Exe $exe -Ico (Join-Path $root 'assets\app.ico')
    # один файл: команды cmd и внутри код PowerShell для загрузки модели
    Copy-Item (Join-Path $PSScriptRoot 'download-model.cmd') (Join-Path $app 'скачать-модель.cmd')
    Copy-Item (Join-Path $root 'LICENSE') (Join-Path $app 'LICENSE.txt')

    $llama = Join-Path $root 'llama'
    if (-not (Test-Path (Join-Path $llama 'llama-server.exe'))) { throw 'Нет движка в llama: сначала .\scripts\download-model.cmd .' }
    Copy-Item (Join-Path $llama '*') (Join-Path $app 'llama') -Recurse
    Copy-Item (Join-Path $root 'assets\licenses\llama.cpp-LICENSE.txt') (Join-Path $app 'llama\LICENSE-llama.cpp.txt')
    Copy-Item (Join-Path $root 'assets\model-readme.txt') (Join-Path $app 'model\ПРОЧТИ.txt')
    Copy-Item (Join-Path $root 'assets\licenses\Gemma-4-LICENSE.txt') (Join-Path $app 'model\LICENSE-Gemma-4.txt')

    # ZipFile сохраняет и пустую папку data.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = Join-Path $outDir "Kluchnitsa-$version-windows-x64.zip"
    [System.IO.Compression.ZipFile]::CreateFromDirectory($stage, $zip, [System.IO.Compression.CompressionLevel]::Optimal, $false)
    Remove-Item $stage -Recurse -Force

    $parts = Join-Path $root 'dist\model-parts'
    if ($ModelParts -and -not (Get-ChildItem $parts -Filter '*-of-*.gguf' -ErrorAction SilentlyContinue)) {
        New-Item -ItemType Directory -Force $parts | Out-Null
        & (Join-Path $llama 'llama-gguf-split.exe') --split --split-max-size 1950M (Join-Path $root 'model\gemma-4-12b-it-qat-q4_0.gguf') (Join-Path $parts 'gemma-4-12b-it-qat-q4_0')
        if ($LASTEXITCODE -ne 0) { throw 'Не удалось разрезать модель' }
    }
    Write-Host ("Архив: {0}  ({1:N1} МБ)" -f $zip, ((Get-Item $zip).Length / 1MB))
    if ($ModelParts) { Get-ChildItem $parts -Filter '*.gguf' | ForEach-Object { Write-Host ("Часть: {0}  ({1:N2} ГиБ)" -f $_.FullName, ($_.Length / 1GB)) } }
} finally {
    Pop-Location
}