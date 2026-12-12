# Собирает переносимую папку dist\Ключница: exe, папка data, движок llama и модель.
# Эту папку целиком копируют на флэшку. Модель копируется, только если её там ещё нет.
. (Join-Path $PSScriptRoot 'env.ps1')
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "Сборка не удалась" }
    $out = Join-Path $root 'dist\Ключница'
    New-Item -ItemType Directory -Force $out | Out-Null
    New-Item -ItemType Directory -Force (Join-Path $out 'data') | Out-Null
    $exe = Join-Path $out 'Ключница.exe'
    Copy-Item (Join-Path $root 'target\release\kluchnitsa.exe') $exe -Force
    & (Join-Path $PSScriptRoot 'set-icon.ps1') -Exe $exe -Ico (Join-Path $root 'assets\app.ico')

    foreach ($dir in @('llama', 'model')) {
        $src = Join-Path $root $dir
        if (-not (Test-Path $src)) { Write-Host "Нет папки ${dir}: ассистент в этой сборке работать не будет"; continue }
        $dst = Join-Path $out $dir
        New-Item -ItemType Directory -Force $dst | Out-Null
        foreach ($f in Get-ChildItem $src -File) {
            $target = Join-Path $dst $f.Name
            if (-not (Test-Path $target) -or (Get-Item $target).Length -ne $f.Length) {
                Copy-Item $f.FullName $target -Force
            }
        }
    }
    $size = (Get-ChildItem $out -Recurse -File | Measure-Object Length -Sum).Sum / 1GB
    Write-Host ("Готово: {0}  ({1:N2} ГБ)" -f $out, $size)
} finally {
    Pop-Location
}
