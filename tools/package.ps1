# Builds the release and packs it as dist\EchoRing-win64.zip:
#   EchoRing.exe, README.md, LICENSE, THIRD_PARTY_NOTICES.md, THIRD_PARTY_LICENSES.txt, ICON_CREDITS.md
#
#   powershell -ExecutionPolicy Bypass -File tools\package.ps1
# Nothing is uploaded: the zip stays in the dist folder.
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
Set-Location $repo

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$name = "EchoRing-$version-win64"
Write-Host "Building Echo Ring $version..."
# Keeps the Windows user name out of the paths that Rust writes into the exe.
$home1 = $env:USERPROFILE; $home2 = $home1 -replace '\\', '/'
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$home1=~" + [char]0x1f + "--remap-path-prefix=$home2=~"
cargo build --release --locked
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

$dist = Join-Path $repo 'dist'
$stage = Join-Path $dist $name
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item target\release\EchoRing.exe, README.md, LICENSE, THIRD_PARTY_NOTICES.md, THIRD_PARTY_LICENSES.txt $stage
Copy-Item assets\ICON_CREDITS.md $stage
New-Item -ItemType Directory -Force $stage\docs | Out-Null
Copy-Item -Recurse docs\images $stage\docs
# The icon pack and the noise-reduction model travel next to the exe, not inside it: a ~18 MB exe
# that is mostly this already-compressed data looks packed to some antivirus heuristics.
New-Item -ItemType Directory -Force $stage\assets | Out-Null
Copy-Item assets\icons.pack, assets\denoise.bin $stage\assets

$zip = Join-Path $dist "EchoRing-win64.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path "$stage\*" -DestinationPath $zip
$size = (Get-Item $zip).Length / 1MB
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash
Write-Host ("{0}  {1:N1} MB" -f $zip, $size)
Write-Host "SHA-256 $hash"
