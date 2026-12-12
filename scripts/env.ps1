# Подключает переносимый Rust из папки .tools только для текущего окна PowerShell.
# Ничего не меняет в системе: ни PATH пользователя, ни реестр.
# Если папки .tools нет (Rust установлен обычным способом), скрипт ничего не делает.
$root = Split-Path -Parent $PSScriptRoot
if (Test-Path (Join-Path $root '.tools\cargo')) {
    $env:RUSTUP_HOME = Join-Path $root '.tools\rustup'
    $env:CARGO_HOME = Join-Path $root '.tools\cargo'
    $cargoBin = Join-Path $env:CARGO_HOME 'bin'
    # dlltool и as.exe из binutils (пакеты MSYS2 в .tools\mingw): rustc ищет dlltool в PATH,
    # а встроенный в поставку Rust dlltool не находит ассемблер. Компоновщик Rust берёт свой.
    $binutils = Join-Path $root '.tools\mingw\mingw64\bin'
    foreach ($dir in @($binutils, $cargoBin)) {
        if (-not ($env:Path -split ';' | Where-Object { $_ -eq $dir })) {
            $env:Path = $dir + ';' + $env:Path
        }
    }
}