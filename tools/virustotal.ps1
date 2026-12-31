# Sends files to VirusTotal, waits for the results and writes them as Markdown for the release notes.
#
#   $env:VT_API_KEY = '...'
#   tools\virustotal.ps1 -Files a.exe, b.zip -Report report.md
# Writes <report>.flagged (report.flagged) as well when an antivirus reported something.
# What is sent is shared with the antivirus companies for good. The free key allows 4 requests a
# minute and 500 a day, for non-commercial use; files up to 32 MB.
param(
    [Parameter(Mandatory)] [string[]] $Files,
    [Parameter(Mandatory)] [string] $Report,
    [string] $Api = 'https://www.virustotal.com/api/v3',
    [int] $Pause = 20,
    [int] $MaxMinutes = 30
)
$ErrorActionPreference = 'Stop'
if (-not $env:VT_API_KEY) { throw 'VT_API_KEY is not set. In the GitHub repository: Settings > Secrets and variables > Actions.' }

# The key goes through standard input, so it is in no command line.
function Invoke-Vt([string[]] $Arguments) {
    for ($try = 1; ; $try++) {
        Start-Sleep -Seconds $Pause # stays under 4 requests a minute
        $out = "header = `"x-apikey: $env:VT_API_KEY`"" | curl.exe --silent --show-error --max-time 300 --config - --write-out '\n%{http_code}' @Arguments
        $lines = @($out)
        $code = if ($LASTEXITCODE -eq 0) { [int] $lines[-1] } else { 0 }
        if ($code -eq 200) { return ($lines[0..($lines.Count - 2)] -join "`n") | ConvertFrom-Json }
        if ($code -in 401, 403) { throw "VirusTotal refused the key (HTTP $code)" }
        # Busy, over the limit, or no answer: try again.
        if ($try -ge 5) { throw "VirusTotal did not answer (HTTP $code)" }
        Write-Host "VirusTotal: HTTP $code, trying again"
        Start-Sleep -Seconds ($Pause * $try)
    }
}

$rows = @(); $flagged = @()
$sent = foreach ($f in $Files) {
    $file = Get-Item $f
    if ($file.Length -gt 32MB) { throw "$($file.Name) is over 32 MB" }
    Write-Host "Sending $($file.Name)"
    $answer = Invoke-Vt @('--form', "file=@`"$($file.FullName.Replace('\', '/'))`"", "$Api/files")
    [pscustomobject]@{ Name = $file.Name; Hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLower(); Id = $answer.data.id }
}
$end = (Get-Date).AddMinutes($MaxMinutes)
foreach ($s in $sent) {
    do {
        if ((Get-Date) -gt $end) { throw "VirusTotal did not finish $($s.Name) in $MaxMinutes minutes" }
        $a = (Invoke-Vt @("$Api/analyses/$($s.Id)")).data.attributes
        Write-Host "$($s.Name): $($a.status)"
    } until ($a.status -eq 'completed')
    $bad = @($a.results.PSObject.Properties.Value | Where-Object { $_.category -in 'malicious', 'suspicious' })
    $total = $bad.Count + $a.stats.undetected + $a.stats.harmless
    # Nobody looked at it: that is not a clean result.
    if ($total -eq 0) { throw "No antivirus gave a result for $($s.Name)" }
    $rows += "- [``$($s.Name)``](https://www.virustotal.com/gui/file/$($s.Hash)): $($bad.Count) of $total"
    foreach ($b in $bad) { $flagged += "$($s.Name): $($b.engine_name) says $($b.result)" }
}
$text = "**VirusTotal**, how many antivirus programs reported something:`n`n" + ($rows -join "`n")
Set-Content -Path $Report -Value $text
Write-Host $text
if ($env:GITHUB_STEP_SUMMARY) { Add-Content -Path $env:GITHUB_STEP_SUMMARY -Value $text }
$mark = [IO.Path]::ChangeExtension($Report, 'flagged')
if (Test-Path $mark) { Remove-Item $mark }
if ($flagged) { Set-Content -Path $mark -Value ($flagged -join '; '); Write-Host "Reported: $($flagged -join '; ')" }
