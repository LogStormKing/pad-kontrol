# pad-kontrol'u oturum acilisinda baslatir. Kaldirmak icin: .\otomatik-baslat.ps1 -Kaldir
param([switch]$Kaldir)
$ErrorActionPreference = 'Stop'
$exe = Join-Path $PSScriptRoot 'pad-kontrol.exe'
if (-not (Test-Path $exe)) { $exe = Join-Path $PSScriptRoot 'target\release\pad-kontrol.exe' }
$lnk = Join-Path ([Environment]::GetFolderPath('Startup')) 'pad-kontrol.lnk'
if ($Kaldir) {
    if (Test-Path $lnk) { Remove-Item $lnk }
    "Kaldirildi: $lnk"
    return
}
if (-not (Test-Path $exe)) { throw "pad-kontrol.exe bulunamadi. Betigi exe ile ayni klasorde tut veya once derle: cargo build --release" }
$s = (New-Object -ComObject WScript.Shell).CreateShortcut($lnk)
$s.TargetPath = $exe
$s.WorkingDirectory = $PSScriptRoot
$s.Description = 'Caps Lock basiliyken touchpad kontrol paneli'
$s.Save()
"Eklendi: $lnk"
