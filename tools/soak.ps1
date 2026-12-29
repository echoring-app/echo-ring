# Long-run test ("soak") of Echo Ring: samples CPU, memory, handles, threads and GDI / USER
# objects of the running tray app every minute, and keeps a silent second copy busy playing
# sounds, for hours. Results go to a CSV.
#
#   powershell -ExecutionPolicy Bypass -File tools\soak.ps1 [-Hours 8] [-IntervalSec 60] [-PlayEverySec 30]
#
# The second copy ("Soak" instance) runs from its own copy of the settings with every volume at 0,
# the mic muted, push-to-talk off and no hotkeys, so it is silent and never reacts to your keys.
# The PC is kept awake while the test runs (only for this script; nothing in Windows is changed).
param(
    [double]$Hours = 8,
    [int]$IntervalSec = 60,
    [int]$PlayEverySec = 30,
    [string]$Exe = "$PSScriptRoot\..\target\release\EchoRing.exe",
    [string]$IpcPlay = "",
    [string]$OutDir = "$env:TEMP\EchoRingSoak"
)
$ErrorActionPreference = "Stop"
# Dots, not commas, in the CSV whatever the Windows language.
[Threading.Thread]::CurrentThread.CurrentCulture = [Globalization.CultureInfo]::InvariantCulture
$Exe = (Resolve-Path $Exe).Path
New-Item -ItemType Directory -Force $OutDir | Out-Null
$stamp = Get-Date -Format "yyyyMMdd-HHmm"
$csv = Join-Path $OutDir "soak-$stamp.csv"
$runLog = Join-Path $OutDir "soak-$stamp.log"
function Say($t) { $line = "[{0}] {1}" -f (Get-Date -Format "HH:mm:ss"), $t; Add-Content $runLog $line; Write-Host $line }

Add-Type @'
using System; using System.Runtime.InteropServices;
public static class SoakNative {
    [DllImport("user32.dll")] public static extern uint GetGuiResources(IntPtr h, uint flags);
    [DllImport("kernel32.dll")] public static extern uint SetThreadExecutionState(uint flags);
}
'@
# ES_CONTINUOUS | ES_SYSTEM_REQUIRED: no sleep while this script runs.
[void][SoakNative]::SetThreadExecutionState([uint32]2147483649)

# ---- the silent second copy
$soakAppData = Join-Path $OutDir "appdata"
$soakDir = Join-Path $soakAppData "Echo Ring"
$realDir = Join-Path $env:APPDATA "Echo Ring"
if (Test-Path $soakDir) { Remove-Item -Recurse -Force $soakDir }
New-Item -ItemType Directory -Force $soakDir | Out-Null
Copy-Item (Join-Path $realDir "config.toml") $soakDir
if (Test-Path (Join-Path $realDir "sounds")) { Copy-Item -Recurse (Join-Path $realDir "sounds") $soakDir }
if (Test-Path (Join-Path $realDir "Replays")) { Copy-Item -Recurse (Join-Path $realDir "Replays") $soakDir }
if (Test-Path (Join-Path $realDir "play-stats.toml")) { Copy-Item (Join-Path $realDir "play-stats.toml") $soakDir }
$cfgPath = Join-Path $soakDir "config.toml"
$cfg = Get-Content -Raw -Encoding UTF8 $cfgPath
$cfg = $cfg -replace '(?m)^mic_muted = .*$', 'mic_muted = true'
$cfg = $cfg -replace '(?m)^(sounds_volume|monitor_volume|mic_volume) = .*$', '$1 = 0.0'
$cfg = $cfg -replace '(?m)^(hotkey|stop_all|mute_mic|key|prev_page|next_page) = .*$', '$1 = ""'
$cfg = $cfg -replace '(?ms)^\[ptt\]\r?\nenabled = true', "[ptt]`nenabled = false"
$cfg = $cfg -replace '(?ms)^\[quick_search\]\r?\nenabled = true', "[quick_search]`nenabled = false"
$cfg = $cfg -replace '(?m)^randoms = .*$', 'randoms = []'
$cfg = $cfg -replace '(?m)^hear_mic = .*$', 'hear_mic = false'
[IO.File]::WriteAllText($cfgPath, $cfg, (New-Object Text.UTF8Encoding $false))
$ids = [regex]::Matches($cfg, '(?m)^id = "([^"]+)"') | ForEach-Object { $_.Groups[1].Value }
Say "soak copy: $soakDir ($($ids.Count) sounds, silent, no hotkeys)"

$psi = New-Object Diagnostics.ProcessStartInfo $Exe, "--tray"
$psi.UseShellExecute = $false
$psi.EnvironmentVariables["APPDATA"] = $soakAppData
$psi.EnvironmentVariables["ECHO_RING_INSTANCE"] = "Soak"
$soak = [Diagnostics.Process]::Start($psi)
Start-Sleep -Seconds 3

$tray = Get-CimInstance Win32_Process -Filter "Name='EchoRing.exe'" |
    Where-Object { $_.ProcessId -ne $soak.Id -and $_.CommandLine -notmatch '--settings' } | Select-Object -First 1
$procs = @(@{ Name = "soak"; P = $soak })
if ($tray) { $procs += @{ Name = "yours"; P = (Get-Process -Id $tray.ProcessId) }; Say "watching your Echo Ring (pid $($tray.ProcessId)) and the soak copy (pid $($soak.Id))" }
else { Say "your Echo Ring is not running: watching only the soak copy (pid $($soak.Id))" }

"time,minutes,process,pid,alive,cpu_pct,private_mb,working_set_mb,handles,threads,gdi,user,plays" | Set-Content $csv
$cores = [Environment]::ProcessorCount
$last = @{}
foreach ($x in $procs) { $last[$x.Name] = @{ T = Get-Date; C = $x.P.TotalProcessorTime } }
$start = Get-Date
$end = $start.AddHours($Hours)
$nextSample = $start
$plays = 0
$nextPlay = $start.AddSeconds(5)
$rand = New-Object Random
while ((Get-Date) -lt $end) {
    $now = Get-Date
    if ($IpcPlay -and $now -ge $nextPlay -and -not $soak.HasExited -and $ids.Count -gt 0) {
        $id = $ids[$rand.Next($ids.Count)]
        $env:ECHO_RING_INSTANCE = "Soak"
        & $IpcPlay $id | Out-Null
        Remove-Item Env:ECHO_RING_INSTANCE
        $plays++
        $nextPlay = $now.AddSeconds($PlayEverySec)
    }
    if ($now -ge $nextSample) {
        foreach ($x in $procs) {
            $p = $x.P
            $p.Refresh()
            if ($p.HasExited) {
                "{0},{1:F1},{2},{3},0,,,,,,,,{4}" -f $now.ToString("s"), ($now - $start).TotalMinutes, $x.Name, $p.Id, $plays | Add-Content $csv
                continue
            }
            $c = $p.TotalProcessorTime
            $dt = ($now - $last[$x.Name].T).TotalSeconds
            $cpu = if ($dt -gt 0) { ($c - $last[$x.Name].C).TotalSeconds / $dt * 100 } else { 0 }
            $last[$x.Name] = @{ T = $now; C = $c }
            $gdi = [SoakNative]::GetGuiResources($p.Handle, 0)
            $usr = [SoakNative]::GetGuiResources($p.Handle, 1)
            "{0},{1:F1},{2},{3},1,{4:F2},{5:F1},{6:F1},{7},{8},{9},{10},{11}" -f $now.ToString("s"), ($now - $start).TotalMinutes, $x.Name, $p.Id, $cpu,
                ($p.PrivateMemorySize64 / 1MB), ($p.WorkingSet64 / 1MB), $p.HandleCount, $p.Threads.Count, $gdi, $usr, $plays | Add-Content $csv
        }
        $nextSample = $now.AddSeconds($IntervalSec)
    }
    Start-Sleep -Seconds 1
}
Say "done after $([Math]::Round(((Get-Date) - $start).TotalHours, 2)) h, $plays sounds played by the soak copy"
if (-not $soak.HasExited) { $soak.Kill() }
[void][SoakNative]::SetThreadExecutionState([uint32]2147483648)
Say "results: $csv"
