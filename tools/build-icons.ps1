# Builds the first version of assets/icons.pack (the current one is made by tools/icon-pack): about 1,350 OpenMoji colour emoji and about 400 game icons
# from game-icons.net, as small PNGs with their category and search words.
#
#   powershell -ExecutionPolicy Bypass -File tools\build-icons.ps1 -Work <empty folder>
#
# Downloads (once, into -Work):
#   OpenMoji 17.0.0  openmoji-72x72-color.zip + data/openmoji.json   (CC BY-SA 4.0)
#   game-icons.net   one 512 px PNG per chosen icon                  (CC BY 3.0)
# Writes assets/icons.pack and assets/ICON_CREDITS.md.
param([Parameter(Mandatory = $true)][string]$Work)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$repo = Split-Path -Parent $PSScriptRoot
$om = Join-Path $Work 'openmoji'
$gi = Join-Path $Work 'gameicons'
New-Item -ItemType Directory -Force $om, $gi, (Join-Path $gi 'png') | Out-Null

# ---- OpenMoji ---------------------------------------------------------------
if (-not (Test-Path "$om\png")) {
    curl.exe -L --fail -s -S -o "$om\openmoji-72x72-color.zip" https://github.com/hfg-gmuend/openmoji/releases/download/17.0.0/openmoji-72x72-color.zip
    Expand-Archive -LiteralPath "$om\openmoji-72x72-color.zip" -DestinationPath "$om\png" -Force
}
if (-not (Test-Path "$om\openmoji.json")) {
    curl.exe -L --fail -s -S -o "$om\openmoji.json" https://raw.githubusercontent.com/hfg-gmuend/openmoji/17.0.0/data/openmoji.json
}
$pngs = @{}
Get-ChildItem "$om\png" -Recurse -Filter *.png | ForEach-Object { $pngs[$_.BaseName] = $_.FullName }
# Parentheses: Windows PowerShell 5 passes a JSON array down the pipe as one object otherwise.
$all = (Get-Content "$om\openmoji.json" -Raw -Encoding UTF8 | ConvertFrom-Json) | Where-Object { $_.skintone -eq '' }

$flags = 'FR BE CH CA US GB DE ES IT PT BR MX AR JP KR CN IN RU UA PL NL SE NO FI DK IE MA DZ TN SN'.Split(' ')
function Pick-Category($e) {
    $g = $e.group; $s = $e.subgroups
    switch ($g) {
        'smileys-emotion' { return 'Smileys' }
        'people-body' {
            if ($e.hexcode -match '200D') { return $null } # gender and other combined variants
            if ($s -match '^hand|^hands$|body-parts|person-gesture') { return 'People & gestures' }

            return $null
        }
        'animals-nature' { return 'Animals & nature' }
        'food-drink' { return 'Food & drink' }
        'travel-places' {
            if ($s -match 'transport|sky-weather|place-other|place-geographic') { return 'Travel & places' }
            return $null
        }
        'activities' { if ($s -eq 'game') { return 'Games' } return 'Activities' }
        'objects' { return 'Objects' }
        'symbols' {
            if ($s -match 'warning|av-symbol|other-symbol|punctuation|transport-sign|geometric') { return 'Symbols' }
            return $null
        }
        'flags' {
            if ($e.subgroups -eq 'country-flag') {
                $code = ($e.annotation -replace '^flag: ', '')
                foreach ($f in $flags) { if ($e.hexcode -eq (Flag-Hex $f)) { return 'Flags' } }
                return $null
            }
            return 'Flags'
        }
        'extras-openmoji' {
            switch ($s) {
                'animals-nature' { return 'Animals & nature' }
                'food-drink' { return 'Food & drink' }
                'interaction' { return 'People & gestures' }
                'people' { return 'People & gestures' }
                'smileys-emotion' { return 'Smileys' }
                'objects' { return 'Objects' }
                'technology' { return 'Objects' }
                'travel-places' { return 'Travel & places' }
                'symbol-other' { return 'Symbols' }
                default { return $null }
            }
        }
        default { return $null }
    }
}
function Flag-Hex($cc) {
    ($cc.ToCharArray() | ForEach-Object { '{0:X}' -f (0x1F1E6 + [int][char]$_ - [int][char]'A') }) -join '-'
}

# Game icon badges are made at 48 px (the app draws icons at 34 to 50 px); OpenMoji PNGs are kept as they are.
$Px = 48
function Shrink($file) {
    $img = [System.Drawing.Image]::FromFile($file)
    $bmp = New-Object System.Drawing.Bitmap $Px, $Px, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.InterpolationMode = 'HighQualityBicubic'; $g.PixelOffsetMode = 'HighQuality'; $g.SmoothingMode = 'AntiAlias'
    $g.DrawImage($img, 0, 0, $Px, $Px)
    $g.Dispose(); $img.Dispose()
    $ms = New-Object IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
    return $ms.ToArray()
}

$entries = New-Object System.Collections.Generic.List[object]
foreach ($e in $all) {
    $cat = Pick-Category $e
    if (-not $cat) { continue }
    $file = $pngs[$e.hexcode]
    if (-not $file) { continue }
    $words = @($e.annotation, $e.tags, $e.openmoji_tags) -join ' '
    $words = ($words.ToLower() -replace '[,:]', ' ' -replace '\s+', ' ').Trim()
    $entries.Add([pscustomobject]@{ Id = "om:$($e.hexcode)"; Cat = $cat; Words = $words; Png = [IO.File]::ReadAllBytes($file); Emoji = $e.emoji })
}
Write-Host "OpenMoji: $($entries.Count)"
$entries | Group-Object Cat | ForEach-Object { Write-Host "  $($_.Name): $($_.Count)" }

# ---- game-icons.net -----------------------------------------------------------
if (-not (Test-Path "$gi\tree.json")) {
    curl.exe -L --fail -s -S -o "$gi\tree.json" 'https://api.github.com/repos/game-icons/icons/git/trees/master?recursive=1'
}
$names = (Get-Content "$gi\tree.json" -Raw | ConvertFrom-Json).tree | Where-Object { $_.path -like '*/*.svg' } | ForEach-Object { $_.path -replace '\.svg$', '' }
$keywords = @(
    'sword', 'axe', 'bow', 'arrow', 'pistol', 'revolver', 'rifle', 'shotgun', 'gun', 'grenade', 'bomb', 'dynamite', 'explosion', 'nuclear',
    'skull', 'death', 'ghost', 'zombie', 'vampire', 'dragon', 'wizard', 'witch', 'crown', 'trophy', 'medal', 'chest', 'coin', 'gem', 'diamond',
    'potion', 'shield', 'helmet', 'armor', 'heart', 'lightning', 'fire', 'flame', 'poison', 'magic', 'spell', 'gamepad', 'joystick', 'console',
    'dice', 'card', 'chess', 'target', 'crosshair', 'headshot', 'dagger', 'hammer', 'rocket', 'robot', 'alien', 'ufo', 'monster', 'demon',
    'ninja', 'pirate', 'castle', 'key', 'scroll', 'map', 'trap', 'tank', 'jet', 'car', 'wolf', 'cat', 'dog', 'music', 'drum', 'guitar',
    'microphone', 'speaker', 'laugh', 'angry', 'troll', 'goblin', 'knight', 'samurai', 'viking', 'cowboy', 'soldier', 'sniper', 'blood',
    'bullet', 'medical', 'health', 'mana', 'level', 'xp', 'star', 'thumb', 'party', 'beer', 'pizza', 'clown', 'ninja', 'punch', 'fist',
    'boxing', 'running', 'sprint', 'race', 'checkered', 'flag', 'controller', 'arcade', 'pacman', 'invader', 'tombstone', 'coffin', 'cauldron',
    'crystal', 'portal', 'tornado', 'snowflake', 'sun', 'moon', 'mushroom', 'tentacle', 'eye', 'brain', 'ammo', 'loot', 'treasure', 'money'
)
$perKeyword = 4
# Political and hate symbols are never offered.
$blocked = "sickle|swastika|nazi|confederate|hammer-sickle"
$chosen = New-Object System.Collections.Generic.List[string]
foreach ($k in $keywords) {
    $n = 0
    foreach ($p in $names) {
        if ($n -ge $perKeyword) { break }
        $leaf = ($p -split '/')[1]
        if ($leaf -match "(^|-)$k(s)?(-|$)" -and -not $chosen.Contains($p) -and $leaf -notmatch $blocked) { $chosen.Add($p); $n++ }
    }
}
$chosen = $chosen | Select-Object -First 420
Write-Host "game-icons chosen: $($chosen.Count)"

# Coloured round badge with the white icon on top, 72 px.
$palette = @('#E5534B', '#F08A24', '#E8B020', '#4CB050', '#21A6A6', '#3E8EDE', '#7B61D9', '#C04FA8', '#6B7280')
function Make-Badge($src, $name) {
    $img = [System.Drawing.Image]::FromFile($src)
    $bmp = New-Object System.Drawing.Bitmap $Px, $Px, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'; $g.InterpolationMode = 'HighQualityBicubic'; $g.PixelOffsetMode = 'HighQuality'
    $h = [Math]::Abs($name.GetHashCode()) % $palette.Count
    $brush = New-Object System.Drawing.SolidBrush ([System.Drawing.ColorTranslator]::FromHtml($palette[$h]))
    $g.FillEllipse($brush, 1, 1, $Px - 2, $Px - 2)
    $g.DrawImage($img, [int]($Px * 0.17), [int]($Px * 0.17), [int]($Px * 0.66), [int]($Px * 0.66))
    $g.Dispose(); $img.Dispose(); $brush.Dispose()
    $ms = New-Object IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
    return $ms.ToArray()
}
$credits = @{}
foreach ($p in $chosen) {
    $author, $leaf = $p -split '/'
    $file = Join-Path $gi "png\$author--$leaf.png"
    if (-not (Test-Path $file)) {
        curl.exe -L --fail -s -S -o $file "https://game-icons.net/icons/ffffff/transparent/1x1/$author/$leaf.png"
        Start-Sleep -Milliseconds 120
    }
    if (-not (Test-Path $file)) { continue }
    $words = ($leaf -replace '-', ' ') + ' game'
    $entries.Add([pscustomobject]@{ Id = "gi:$p"; Cat = 'Games'; Words = $words; Png = (Make-Badge $file $p); Emoji = '' })
    $credits[$author] = 1 + [int]$credits[$author]
}
Write-Host "total icons: $($entries.Count)"

# ---- Pack: "ERIP" v1, then per icon: id, category, words (u16 length + UTF-8), png (u32 length + bytes)
$out = New-Object IO.MemoryStream
$w = New-Object IO.BinaryWriter($out)
$w.Write([byte[]][char[]]'ERIP'); $w.Write([uint32]1); $w.Write([uint32]$entries.Count)
$utf8 = New-Object Text.UTF8Encoding($false)
foreach ($e in $entries) {
    foreach ($s in @($e.Id, $e.Cat, $e.Words)) { $b = $utf8.GetBytes($s); $w.Write([uint16]$b.Length); $w.Write($b) }
    $w.Write([uint32]$e.Png.Length); $w.Write([byte[]]$e.Png)
}
$w.Flush()
[IO.File]::WriteAllBytes((Join-Path $repo 'assets\icons.pack'), $out.ToArray())
Write-Host ("icons.pack: {0:N1} MB" -f ($out.Length / 1MB))

$lines = @('# Icon credits', '',
    'Echo Ring includes icons from two open-source sets.', '',
    '## OpenMoji', '',
    'Emoji from [OpenMoji](https://openmoji.org/), the open-source emoji and icon project (version 17.0.0),',
    'licensed under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). Echo Ring uses the',
    '72 px colour PNGs unchanged.', '',
    '## game-icons.net', '',
    'Game icons from [game-icons.net](https://game-icons.net/), licensed under',
    '[CC BY 3.0](https://creativecommons.org/licenses/by/3.0/). Echo Ring draws each one in white on a',
    'coloured round badge. Authors of the icons used:', '')
foreach ($a in ($credits.Keys | Sort-Object)) { $lines += "- $a ($($credits[$a]) icons), https://game-icons.net/" }
[IO.File]::WriteAllLines((Join-Path $repo 'assets\ICON_CREDITS.md'), $lines, $utf8)
