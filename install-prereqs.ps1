<#
  Echo Ring - prerequisites installer for Windows 10/11
  Installs: Git, Visual Studio 2022 Build Tools (C++ workload), Rust (MSVC toolchain)
  Checks:   VB-Audio Virtual Cable (opens the official download page if missing)
            NVIDIA Broadcast (optional, opens the page if missing)

  Run from an elevated PowerShell (Run as administrator):
    powershell -ExecutionPolicy Bypass -File .\install-prereqs.ps1
#>

$ErrorActionPreference = 'Stop'

function Write-Step($msg) { Write-Host "`n==> $msg" -ForegroundColor Cyan }
function Write-Ok($msg)   { Write-Host "    [OK] $msg" -ForegroundColor Green }
function Write-Warn2($msg){ Write-Host "    [!]  $msg" -ForegroundColor Yellow }

# --- Admin check ------------------------------------------------------------
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    Write-Host "Please run this script as Administrator (right-click PowerShell > Run as administrator)." -ForegroundColor Red
    exit 1
}

# --- winget check -----------------------------------------------------------
if (-not (Get-Command winget -ErrorAction SilentlyContinue)) {
    Write-Host "winget not found. Install 'App Installer' from the Microsoft Store, then re-run." -ForegroundColor Red
    exit 1
}

function Install-WingetPackage($id, $name, $extraArgs = @()) {
    Write-Step "Checking $name"
    $null = winget list --id $id --exact --accept-source-agreements 2>$null
    if ($LASTEXITCODE -eq 0) {
        Write-Ok "$name is already installed"
        return
    }
    Write-Host "    Installing $name ..."
    $wingetArgs = @('install', '--id', $id, '--exact', '--silent',
                    '--accept-package-agreements', '--accept-source-agreements') + $extraArgs
    & winget @wingetArgs
    if ($LASTEXITCODE -ne 0) { throw "Failed to install $name (winget exit code $LASTEXITCODE)" }
    Write-Ok "$name installed"
}

function Update-SessionPath {
    $machine = [Environment]::GetEnvironmentVariable('Path', 'Machine')
    $user    = [Environment]::GetEnvironmentVariable('Path', 'User')
    $env:Path = "$machine;$user;$env:USERPROFILE\.cargo\bin"
}

# --- 1. Git -----------------------------------------------------------------
Install-WingetPackage 'Git.Git' 'Git'

# --- 2. Visual Studio Build Tools (MSVC linker + Windows SDK) ----------------
Install-WingetPackage 'Microsoft.VisualStudio.2022.BuildTools' 'Visual Studio 2022 Build Tools' @(
    '--override',
    '--wait --passive --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended'
)

# --- 3. Rust ----------------------------------------------------------------
Install-WingetPackage 'Rustlang.Rustup' 'Rustup (Rust toolchain installer)'
Update-SessionPath

Write-Step "Configuring Rust stable (MSVC)"
rustup default stable-x86_64-pc-windows-msvc
rustup update stable
rustup component add clippy rustfmt
Write-Ok ("Rust ready: " + (rustc --version))

# --- 4. VB-Audio Virtual Cable (not on winget; driver install) --------------
Write-Step "Checking VB-Audio Virtual Cable"
$vbCable = Get-CimInstance Win32_SoundDevice | Where-Object { $_.Name -like '*VB-Audio Virtual Cable*' }
if ($vbCable) {
    Write-Ok "VB-Cable is installed"
} else {
    Write-Warn2 "VB-Cable not found. Opening the official download page."
    Write-Warn2 "Unzip it, run VBCABLE_Setup_x64.exe as administrator, then reboot."
    Start-Process 'https://vb-audio.com/Cable/'
}

# --- 5. NVIDIA Broadcast (optional) -----------------------------------------
Write-Step "Checking NVIDIA Broadcast (optional)"
$nvb = Get-CimInstance Win32_SoundDevice | Where-Object { $_.Name -like '*NVIDIA Broadcast*' }
if ($nvb) {
    Write-Ok "NVIDIA Broadcast is installed"
} else {
    $gpu = Get-CimInstance Win32_VideoController | Where-Object { $_.Name -like '*NVIDIA*RTX*' }
    if ($gpu) {
        $answer = Read-Host "    NVIDIA RTX GPU found but no NVIDIA Broadcast. Open its download page? (y/N)"
        if ($answer -match '^[yY]') { Start-Process 'https://www.nvidia.com/en-us/geforce/broadcasting/broadcast-app/' }
    } else {
        Write-Ok "No RTX GPU detected - skipping (the app works with any mic)"
    }
}

# --- Summary ----------------------------------------------------------------
Write-Step "Done"
Write-Host "    git   : $(git --version)"
Write-Host "    rustc : $(rustc --version)"
Write-Host "    cargo : $(cargo --version)"
Write-Host "`nOpen a NEW terminal so the updated PATH is picked up." -ForegroundColor Cyan
if (-not $vbCable) { Write-Host "Remember to install VB-Cable and reboot before testing the virtual mic." -ForegroundColor Yellow }
