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
$s.Description = 'Tus basiliyken touchpad kontrol paneli'
$s.Save()
"Eklendi: $lnk"
# Exe'yi baska hesaplar degistirebiliyorsa, senin oturumunda kendi programlarini calistirabilirler.
$herkes = 'S-1-1-0', 'S-1-5-11', 'S-1-5-32-545' # Everyone, Authenticated Users, Users
$yazma = [Security.AccessControl.FileSystemRights]'WriteData, Delete'
$izinler = (Get-Acl -LiteralPath $exe).GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])
if ($izinler | Where-Object { $_.AccessControlType -eq 'Allow' -and $_.IdentityReference.Value -in $herkes -and ($_.FileSystemRights -band $yazma) }) {
    Write-Warning "Bu klasoru bilgisayardaki diger hesaplar da degistirebilir. Bilgisayari baskalari da kullaniyorsa klasoru $env:LOCALAPPDATA\Programs altina tasi ve betigi oradan yeniden calistir."
}
