# Paylasilacak exe'yi derler. Duz 'cargo build --release' exe'nin icine kullanici klasorunun yolunu yazar.
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    cargo build --release --config "target.x86_64-pc-windows-msvc.rustflags=['--remap-path-prefix', '$env:USERPROFILE=~']"
    if ($LASTEXITCODE -ne 0) { throw "Derlenemedi. pad-kontrol aciksa once tepsi simgesinden Cikis'i sec." }
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    $exe = Convert-Path (Join-Path $target 'release\pad-kontrol.exe')
    $text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
    if ($text.Contains($env:USERPROFILE)) { throw "Exe'nin icinde hala kullanici klasoru var: $exe" }
    "Hazir: $exe"
} finally {
    Pop-Location
}
