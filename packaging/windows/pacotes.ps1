# Gera o instalador e o .zip em dist\. Rode depois de `cargo build --release`.
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..\..')
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"').Matches[0].Groups[1].Value
$folder = "dist\enxame-$version-windows-x64"
New-Item -ItemType Directory -Force $folder | Out-Null
Copy-Item target\release\enxame.exe, target\release\enxame-app.exe, LICENSE $folder
Copy-Item assets\fonts\LICENSE-*.txt $folder
Compress-Archive -Path $folder -DestinationPath "$folder.zip" -Force

$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
if (-not (Test-Path $iscc)) { choco install innosetup --yes --no-progress | Out-Host }
& $iscc "/DVersion=$version" packaging\windows\enxame.iss
if ($LASTEXITCODE) { throw 'o instalador não foi gerado' }
Remove-Item -Recurse $folder
Get-ChildItem dist
