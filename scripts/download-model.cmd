<# : batch part. For PowerShell everything up to the closing mark is a comment.
@echo off
rem Downloads the llama.cpp engine and the Qwen model (about 7 GB) next to this file
rem or into the folder given as the first argument. The PowerShell code below is
rem read by PowerShell from this same file, so nothing else is needed.
chcp 65001 >nul
rem Windows PowerShell must not pick up PowerShell 7 modules.
set "PSModulePath="
set "KL_SELF=%~f0"
set "KL_DEST=%~dp0."
if not "%~1"=="" set "KL_DEST=%~1"
powershell -NoProfile -ExecutionPolicy Bypass -Command "& ([ScriptBlock]::Create([IO.File]::ReadAllText($env:KL_SELF, [Text.Encoding]::UTF8))) -Dest $env:KL_DEST"
set "KL_CODE=%ERRORLEVEL%"
if "%~1"=="" echo.
if "%~1"=="" pause
exit /b %KL_CODE%
#>

# Скачивает в папку программы то, что нужно ассистенту, и проверяет контрольные суммы SHA-256:
#  — модель Qwen3.5-9B Q6_K: 4 части со страницы релиза Ключницы на GitHub, в папку model (около 7 ГБ);
#  — движок llama.cpp (сборка Vulkan), если папки llama нет (в архиве релиза он уже есть).
# Повторный запуск докачивает оборванное и не качает заново то, что уже есть.
# Работает в Windows PowerShell 5.1: без Get-FileHash и Expand-Archive, только .NET.
# -Dest — папка программы; её передаёт часть для cmd выше.
param([string]$Dest = '.')
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$Dest = (Resolve-Path $Dest).Path

$llamaZipUrl = 'https://github.com/ggml-org/llama.cpp/releases/download/b13171/llama-b13171-bin-win-vulkan-x64.zip'
$llamaZipSha = '71436f810fce3195ce5f90603184cc14da31f5401c60d1624ef8c723ff74a0cd'

# GitHub не принимает в релиз файлы больше 2 ГБ, поэтому модель разрезана утилитой llama-gguf-split.
# Склеивать части не нужно: llama-server сам находит остальные по первой.
$partsUrl = 'https://github.com/AlexeyPronichev/kluchnitsa/releases/download/v1.0.0'
$parts = [ordered]@{
    'Qwen3.5-9B-Q6_K-00001-of-00004.gguf' = '50f8c4ad8b7fe3e95172cf8295d543d55b2bf0bef119f0404fefa7f370e8c276'
    'Qwen3.5-9B-Q6_K-00002-of-00004.gguf' = 'dacab5a81ac73f15c048ccdbfdba16351e82b4a966c31b8012cc5fa501c42740'
    'Qwen3.5-9B-Q6_K-00003-of-00004.gguf' = '96faed6c49e577e67cdf8ce9fe6ddc7b4f12040371a8626cac1087ce29444e47'
    'Qwen3.5-9B-Q6_K-00004-of-00004.gguf' = '63cb426e0c8e83ecb65dfdfc8369d6c42255cdffd7c5b008f488b93db1a72a0f'
}
# Та же модель одним файлом (так она лежит у разработчика): если она уже есть, части не нужны.
$wholeName = 'Qwen3.5-9B-Q6_K.gguf'
$wholeSha = '91898433cf5ce0a8f45516a4cc3e9343b6e01d052d01f684309098c66a326c59'

function Get-Sha256([string]$Path) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $stream = [System.IO.File]::OpenRead($Path)
    try { return (($sha.ComputeHash($stream) | ForEach-Object { $_.ToString('x2') }) -join '') }
    finally { $stream.Dispose(); $sha.Dispose() }
}

function Get-Checked([string]$Url, [string]$Out, [string]$Sha) {
    if ((Test-Path $Out) -and ((Get-Sha256 $Out) -eq $Sha)) {
        Write-Output "уже есть: $Out"
        return
    }
    New-Item -ItemType Directory -Force (Split-Path $Out) | Out-Null
    & curl.exe -L --fail --retry 5 --retry-delay 5 -C - -o $Out $Url
    if ($LASTEXITCODE -ne 0) { throw "не удалось скачать $Url (curl $LASTEXITCODE)" }
    Write-Output 'проверяю контрольную сумму…'
    $actual = Get-Sha256 $Out
    if ($actual -ne $Sha) {
        Remove-Item $Out -Force
        throw "контрольная сумма не совпала, файл удалён: $Out"
    }
    Write-Output ("ok  {0}  {1:N2} ГБ" -f $Out, ((Get-Item $Out).Length / 1GB))
}

Write-Output "Папка программы: $Dest"
$llamaDir = Join-Path $Dest 'llama'
if (Test-Path (Join-Path $llamaDir 'llama-server.exe')) {
    Write-Output "движок уже есть: $llamaDir"
} else {
    Write-Output 'Движок llama.cpp (около 40 МБ)'
    $zip = Join-Path $Dest 'llama-download.zip'
    Get-Checked $llamaZipUrl $zip $llamaZipSha
    if (Test-Path $llamaDir) { Remove-Item $llamaDir -Recurse -Force }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::ExtractToDirectory($zip, $llamaDir)
    Remove-Item $zip -Force
}

$modelDir = Join-Path $Dest 'model'
$whole = Join-Path $modelDir $wholeName
if ((Test-Path $whole) -and ((Get-Sha256 $whole) -eq $wholeSha)) {
    Write-Output "модель уже есть: $whole"
} else {
    Write-Output 'Модель Qwen3.5-9B Q6_K: 4 части, около 7 ГБ'
    foreach ($name in $parts.Keys) {
        Get-Checked "$partsUrl/$name" (Join-Path $modelDir $name) $parts[$name]
    }
}
Write-Output 'Готово: открой Ключницу, вкладка «Ассистент».'
