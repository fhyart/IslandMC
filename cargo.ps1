# Запускает cargo. Если рядом с проектом лежит папка _rust, берёт Rust оттуда, иначе установленный в системе
$r = Join-Path (Split-Path $PSScriptRoot) '_rust'
if (Test-Path "$r\cargo\bin") {
  $env:RUSTUP_HOME = "$r\rustup"; $env:CARGO_HOME = "$r\cargo"
  $bin = "$r\rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained"
  $env:PATH = "$r\cargo\bin;$bin;$env:PATH"
}
Push-Location $PSScriptRoot
try { cmd /c "cargo $args 2>&1" } finally { Pop-Location }
exit $LASTEXITCODE