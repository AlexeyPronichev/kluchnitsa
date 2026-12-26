<# : batch part. For PowerShell everything up to the closing mark is a comment.
@echo off
rem Downloads the llama.cpp engine and the Gemma model (about 7 GB) next to this file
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
#  — модель Gemma 4 12B (QAT, Q4_0): 4 части со страницы релиза Ключницы на GitHub, в папку model (около 7 ГБ);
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
$partsUrl = 'https://github.com/AlexeyPronichev/kluchnitsa/releases/download/v1.2.0'
$parts = [ordered]@{
    'gemma-4-12b-it-qat-q4_0-00001-of-00004.gguf' = 'b73a8058dc4d0720d94b447919f833f2fe473f43c65076e060bb3f4d570b24c6'
    'gemma-4-12b-it-qat-q4_0-00002-of-00004.gguf' = '9904dc85217331da39b3babdcb39f39e630f8ee121c0033c81c82939a968ecd2'
    'gemma-4-12b-it-qat-q4_0-00003-of-00004.gguf' = '50e0eeb85edf3fbb68013750aabb3c8f9a2ad829b201a81caf6a6d7a5d515a69'
    'gemma-4-12b-it-qat-q4_0-00004-of-00004.gguf' = '1db95ab578f63fa60bbe4aa3449de999398f482f9f281c6f2dff788e1dfbe53f'
}
# Та же модель одним файлом (так она лежит у разработчика): если она уже есть, части не нужны.
$wholeName = 'gemma-4-12b-it-qat-q4_0.gguf'
$wholeSha = '93567e57a8fe10b23569b9d9ec38cd005deedf71e29477c421a4b83f418a538b'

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
    Write-Output 'Модель Gemma 4 12B: 4 части, около 7 ГБ'
    foreach ($name in $parts.Keys) {
        Get-Checked "$partsUrl/$name" (Join-Path $modelDir $name) $parts[$name]
    }
}
$old = @(Get-ChildItem $modelDir -Filter 'Qwen3.5-9B-*.gguf' -ErrorAction SilentlyContinue)
if ($old.Count) {
    Write-Output ("Прежняя модель больше не нужна, её файлы можно удалить из папки model: {0}" -f (($old | ForEach-Object { $_.Name }) -join ', '))
}
Write-Output 'Готово: открой Ключницу, вкладка «Ассистент».'
