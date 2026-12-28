# The Windows data folder is for SYSTEM and Administrators only. Runs the same
# Protect-DataFolder that configure.ps1 dot-sources, on scratch folders under
# the temp folder. Needs an elevated shell (CI runners have one): it gives files
# to the Guests group to stand for an account that is not an administrator.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\protect-data-windows.ps1

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
. (Join-Path $here '..\windows\scripts\protect-data.ps1')

$other = 'S-1-5-32-546'
$users = 'S-1-5-32-545'
$admins = 'S-1-5-32-544'
$tmp = Join-Path ([IO.Path]::GetTempPath()) ('protect-data-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
# Like C:\ProgramData: everyone may read and add files, and new items inherit that.
& icacls.exe $tmp /grant "*${users}:(OI)(CI)(RX,WD,AD)" | Out-Null
$failures = 0

function Check([string]$Label, [bool]$Good, [string]$Why = '') {
    if ($Good) { Write-Output "ok - $Label"; return }
    Write-Output "not ok - $Label"
    if ($Why) { Write-Output "  $Why" }
    $script:failures++
}

function New-File([string]$Path, [string]$Owner = '') {
    New-Item -ItemType Directory -Force (Split-Path -Parent $Path) | Out-Null
    Set-Content -LiteralPath $Path -Value 'x' -Encoding ASCII
    if ($Owner) { Set-Owner $Path $Owner }
}

# The owner, and a right of its own like a file's maker can add.
function Set-Owner([string]$Path, [string]$Owner) {
    & icacls.exe $Path /grant "*${Owner}:F" /L | Out-Null
    & icacls.exe $Path /setowner "*$Owner" /L | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "could not give $Path to $Owner" }
}

# As above, and then only that account has a right: not even Administrators.
# The setup must be proven: an item that is not locked would pass for nothing.
function Lock-Item([string]$Path) {
    & icacls.exe $Path /setowner "*$other" /L | Out-Null
    & icacls.exe $Path /inheritance:r /grant:r "*${other}:F" /L | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "could not lock $Path" }
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    & icacls.exe $Path /setowner "*$admins" /L 2>&1 | Out-Null
    $ErrorActionPreference = $previous
    if ($LASTEXITCODE -eq 0) { throw "$Path is not locked against Administrators" }
}

function Get-Sids([string]$Path) {
    $acl = Get-Acl -LiteralPath $Path
    return @($acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier]) |
            ForEach-Object { $_.IdentityReference.Value } | Sort-Object -Unique)
}

function Get-Everything([string]$Root) {
    return @($Root) + @(Get-ChildItem -LiteralPath $Root -Recurse -Force | ForEach-Object { $_.FullName })
}

$adminOnly = 'S-1-5-18,S-1-5-32-544'

try {
    # --- A new install ------------------------------------------------------
    $root = Join-Path $tmp 'new'
    Protect-DataFolder -Root $root | Out-Null
    Check 'a new folder is for SYSTEM and Administrators' ((Get-Sids $root) -join ',' -eq $adminOnly) ((Get-Sids $root) -join ',')
    New-File (Join-Path $root 'data\updates\later.txt')
    $sids = (Get-Sids (Join-Path $root 'data\updates\later.txt')) -join ','
    Check 'what is made there later has the same rights' ($sids -eq $adminOnly) $sids

    # --- An update of an older install --------------------------------------
    $root = Join-Path $tmp 'old'
    $canary = Join-Path $tmp 'elsewhere'
    New-File (Join-Path $canary 'keep.txt') $other
    Set-Owner $canary $other
    $canaryBefore = (Get-Acl $canary).Sddl + (Get-Acl (Join-Path $canary 'keep.txt')).Sddl
    foreach ($name in @('config\hub.env', 'lucid\identity.key', 'pgdata\PG_VERSION', 'models\ours.gguf',
            'data\updates\Setup-1.exe', 'run\service.pid')) { New-File (Join-Path $root $name) }
    foreach ($name in @('models\theirs.gguf', 'models\sub\deep.gguf', 'backups\theirs.dump', 'logs\theirs.log',
            'data\updates\theirs.exe', 'data\updates\sub\theirs.txt', 'data\setup\theirs.json', 'run\theirs.pid',
            'pgdata\theirs', 'lucid\theirs.toml')) { New-File (Join-Path $root $name) $other }
    # Made by them as a whole: the folder and what is in it.
    New-File (Join-Path $root 'searxng\settings.yml') $other
    Set-Owner (Join-Path $root 'searxng') $other
    New-File (Join-Path $root 'engine\state.json') $other
    Set-Owner (Join-Path $root 'engine') $other
    Set-Owner (Join-Path $root 'models\sub') $other
    Set-Owner (Join-Path $root 'data\updates\sub') $other
    New-File (Join-Path $root 'pgdata\base\1') $script:SidNetworkService
    & cmd.exe /c mklink /J "$root\logs\link" "$canary" | Out-Null
    Set-Owner (Join-Path $root 'logs\link') $other
    # The rights configure.ps1 gives, one of them to an installing account.
    & icacls.exe "$root\pgdata" /grant '*S-1-5-20:(OI)(CI)F' | Out-Null
    & icacls.exe "$root\config" /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' "*${admins}:(OI)(CI)F" '*S-1-5-32-551:(OI)(CI)F' | Out-Null
    $configBefore = (Get-Sids (Join-Path $root 'config\hub.env')) -join ','

    $said = (Protect-DataFolder -Root $root -Installed) -join "`n"
    Check 'no warning' ($said -notmatch 'warning') $said

    $bad = @(Get-Everything $root | Where-Object {
            $sids = @(Get-Sids $_); ($sids -contains $other) -or ($sids -contains $users) -or
            ((Get-ItemOwnerSid $_) -eq $other)
        })
    Check 'nobody else owns or can use anything' ($bad.Count -eq 0) ($bad -join '; ')
    $kept = @('models\theirs.gguf', 'models\sub\deep.gguf', 'backups\theirs.dump', 'logs\theirs.log', 'pgdata\theirs',
        'config\hub.env', 'lucid\identity.key', 'models\ours.gguf', 'data\updates\Setup-1.exe', 'run\service.pid')
    $lost = @($kept | Where-Object { -not (Test-Path (Join-Path $root $_)) })
    Check 'our files, models, backups and logs stay' ($lost.Count -eq 0) ($lost -join '; ')
    $left = @('data\updates\theirs.exe', 'data\updates\sub\theirs.txt', 'data\setup\theirs.json', 'run\theirs.pid',
        'logs\link' | Where-Object { Test-Path (Join-Path $root $_) })
    Check 'their files in our own folders and their links are gone' ($left.Count -eq 0) ($left -join '; ')
    $used = @('lucid\theirs.toml', 'searxng', 'engine' | Where-Object { Test-Path (Join-Path $root $_) })
    $aside = @(Get-ChildItem -LiteralPath (Join-Path $root 'set-aside') -Recurse -File -Force | ForEach-Object { $_.Name })
    Check 'their settings are set aside, not used' ($used.Count -eq 0 -and
        (($aside | ForEach-Object { $_ -replace '^[0-9a-f]{8}-', '' } | Sort-Object) -join ',') -eq 'settings.yml,state.json,theirs.toml') (($used + $aside) -join '; ')
    $canaryAfter = (Get-Acl $canary).Sddl + (Get-Acl (Join-Path $canary 'keep.txt')).Sddl
    Check 'what a link points at is not touched' ($canaryAfter -ceq $canaryBefore) "$canaryBefore / $canaryAfter"
    Check 'the database service keeps its right' ((Get-Sids (Join-Path $root 'pgdata\theirs')) -contains 'S-1-5-20')
    Check 'database files keep their owner' ((Get-ItemOwnerSid (Join-Path $root 'pgdata\base\1')) -eq 'S-1-5-20')
    $configAfter = (Get-Sids (Join-Path $root 'config\hub.env')) -join ','
    Check 'the config folder keeps its own rights' ($configAfter -eq $configBefore) "$configBefore / $configAfter"

    $again = (Protect-DataFolder -Root $root -Installed) -join "`n"
    Check 'a second run corrects nothing' ($again -match '\(0 older items corrected\)') $again

    # A database folder of somebody else, for example on a helper.
    $root = Join-Path $tmp 'helper'
    New-File (Join-Path $root 'config\hub.env')
    New-File (Join-Path $root 'pgdata\PG_VERSION') $other
    Set-Owner (Join-Path $root 'pgdata') $other
    Protect-DataFolder -Root $root -Installed | Out-Null
    Check 'a database of somebody else is set aside' (-not (Test-Path (Join-Path $root 'pgdata')))

    # --- Items that Administrators have no right on --------------------------
    $root = Join-Path $tmp 'locked'
    $far = Join-Path $tmp 'locked-far'
    New-File (Join-Path $far 'keep.txt') $other
    Set-Owner $far $other
    New-File (Join-Path $tmp 'locked-far.txt') $other
    $farItems = @($far, (Join-Path $far 'keep.txt'), (Join-Path $tmp 'locked-far.txt'))
    $farBefore = ($farItems | ForEach-Object { (Get-Acl $_).Sddl }) -join '|'
    New-File (Join-Path $root 'config\hub.env')
    foreach ($name in @('data\updates\file.dll', 'data\updates\folder\in.dll', 'models\file.gguf',
            'models\folder\in.gguf', 'lucid\file.toml', 'logs\x.log')) { New-File (Join-Path $root $name) $other }
    & cmd.exe /c mklink /J "$root\data\updates\junction" "$far" | Out-Null
    & cmd.exe /c mklink "$root\data\updates\filelink" "$tmp\locked-far.txt" | Out-Null
    foreach ($name in @('data\updates\file.dll', 'data\updates\folder\in.dll', 'data\updates\folder',
            'data\updates\junction', 'data\updates\filelink', 'models\file.gguf', 'models\folder\in.gguf',
            'models\folder', 'lucid\file.toml')) { Lock-Item (Join-Path $root $name) }
    $said = (Protect-DataFolder -Root $root -Installed) -join "`n"
    Check 'locked items: no warning' ($said -notmatch 'warning') $said
    $left = @(Get-ChildItem -LiteralPath (Join-Path $root 'data\updates') -Recurse -Force |
            Where-Object { -not $_.PSIsContainer -or (Test-IsLink $_.FullName) } | ForEach-Object { $_.FullName })
    Check 'locked items in our own folders are gone' ($left.Count -eq 0) ($left -join '; ')
    $bad = @(Get-Everything $root | Where-Object {
            $sids = @(Get-Sids $_); ($sids -contains $other) -or ((Get-ItemOwnerSid $_) -eq $other)
        })
    Check 'locked items: nobody else owns or can use anything' ($bad.Count -eq 0) ($bad -join '; ')
    Check 'locked models stay' ((Test-Path (Join-Path $root 'models\file.gguf')) -and
        (Test-Path (Join-Path $root 'models\folder\in.gguf')))
    Check 'locked settings are set aside' (-not (Test-Path (Join-Path $root 'lucid\file.toml')))
    $farAfter = ($farItems | ForEach-Object { (Get-Acl $_).Sddl }) -join '|'
    Check 'what a locked link points at is not touched' ($farAfter -ceq $farBefore) "$farBefore / $farAfter"

    # A file that is held open cannot be removed now. It is removed later.
    $held = Join-Path $root 'data\updates\held.dll'
    New-File $held $other
    $stream = [IO.File]::Open($held, 'Open', 'ReadWrite', 'ReadWrite')
    $opened = $true
    try {
        $said = (Protect-DataFolder -Root $root -Installed) -join "`n"
        try { [IO.File]::Open($held, 'Open', 'Read', 'ReadWrite').Dispose() }
        catch [UnauthorizedAccessException] { $opened = $false }
    }
    finally { $stream.Dispose() }
    Check 'a file held open cannot be opened again' (-not $opened) $said
    Check 'a file held open gives a warning' ($said -match 'warning: could not check or correct .*held\.dll') $said
    Protect-DataFolder -Root $root -Installed | Out-Null
    Check 'the next run removes it' (-not (Test-Path -LiteralPath $held))

    # In run the hub writes: a file left there must stay usable after a restart.
    $flag = Join-Path $root 'run\stop.flag'
    New-File $flag $other
    $stream = [IO.File]::Open($flag, 'Open', 'ReadWrite', 'ReadWrite')
    try { Protect-DataFolder -Root $root -Installed | Out-Null }
    finally { $stream.Dispose() }
    $usable = $true
    try { Set-Content -LiteralPath $flag -Value 'y' -Encoding ASCII } catch { $usable = $false }
    Check 'a file held open in run can be written afterwards' $usable
    Protect-DataFolder -Root $root -Installed | Out-Null

    # A settings folder of somebody else that cannot be moved now: its files are
    # moved in this run, the folder itself in the next one.
    $folder = Join-Path $root 'lucid\busy'
    New-File (Join-Path $folder 'open.toml') $other
    New-File (Join-Path $folder 'other.toml') $other
    Set-Owner $folder $other
    $stream = [IO.File]::Open((Join-Path $folder 'open.toml'), 'Open', 'ReadWrite', 'ReadWrite')
    try { $said = (Protect-DataFolder -Root $root -Installed) -join "`n" }
    finally { $stream.Dispose() }
    Check 'a folder that cannot be moved gives a warning' ($said -match 'warning: could not check or correct .*busy') $said
    Check 'what is in it is set aside all the same' (-not (Test-Path (Join-Path $folder 'other.toml'))) $said
    Protect-DataFolder -Root $root -Installed | Out-Null
    Check 'the next run sets the folder aside' (-not (Test-Path -LiteralPath $folder))

    # Entries that deny Administrators and SYSTEM, not only missing ones.
    $denied = @('models\deny.gguf', 'models\deny-folder', 'data\updates\deny.dll')
    New-File (Join-Path $root 'models\deny.gguf') $other
    New-File (Join-Path $root 'models\deny-folder\in.gguf') $other
    Set-Owner (Join-Path $root 'models\deny-folder') $other
    New-File (Join-Path $root 'data\updates\deny.dll') $other
    foreach ($name in $denied) {
        $path = Join-Path $root $name
        & icacls.exe $path /inheritance:r /grant:r "*${other}:F" "*${admins}:(R)" /deny "*${admins}:(WD,AD,WDAC,WO,DE)" '*S-1-5-18:(WD,AD,WDAC,WO,DE)' | Out-Null
        if ($LASTEXITCODE -ne 0 -or (Get-Acl -LiteralPath $path).Sddl -notmatch '\(D;') { throw "no deny entry on $path" }
    }
    $said = (Protect-DataFolder -Root $root -Installed) -join "`n"
    Check 'denied items: no warning' ($said -notmatch 'warning') $said
    $bad = @('models\deny.gguf', 'models\deny-folder', 'models\deny-folder\in.gguf' | Where-Object {
            $path = Join-Path $root $_
            (Get-Acl -LiteralPath $path).Sddl -match '\(D;' -or (Get-Sids $path) -contains $other -or
            (Get-ItemOwnerSid $path) -eq $other
        })
    Check 'denied items are corrected' ($bad.Count -eq 0) ($bad -join '; ')
    Check 'a denied file in our own folders is gone' (-not (Test-Path -LiteralPath (Join-Path $root 'data\updates\deny.dll')))

    # The data folder itself, locked.
    $root = Join-Path $tmp 'locked-root'
    New-File (Join-Path $root 'config\hub.env')
    Lock-Item $root
    Protect-DataFolder -Root $root -Installed | Out-Null
    Check 'a locked data folder is taken over' ((Get-Sids $root) -join ',' -eq $adminOnly -and
        (Test-Path (Join-Path $root 'config\hub.env')))

    $root = Join-Path $tmp 'locked-first'
    New-File (Join-Path $root 'planted.dll') $other
    Lock-Item (Join-Path $root 'planted.dll')
    Lock-Item $root
    Protect-DataFolder -Root $root | Out-Null
    Check 'a locked folder made before the first install is set aside' (
        @(Get-ChildItem -LiteralPath $tmp -Filter 'locked-first.set-aside-*').Count -eq 1 -and
        @(Get-ChildItem -LiteralPath $root -Force).Count -eq 0)
    # It stays locked, by design. Unlock it so that the clean-up can remove it.
    foreach ($aside in @(Get-ChildItem -LiteralPath $tmp -Filter 'locked-first.set-aside-*')) {
        [void](Reset-ItemRights $aside.FullName)
        foreach ($item in @(Get-ChildItem -LiteralPath $aside.FullName -Force)) { [void](Reset-ItemRights $item.FullName) }
    }

    # A folder made before the first install that cannot be renamed now: the run
    # stops, and the next run still does not take it as ours.
    $root = Join-Path $tmp 'busy-first'
    New-File (Join-Path $root 'models\theirs.gguf') $other
    Set-Owner $root $other
    $stream = [IO.File]::Open((Join-Path $root 'models\theirs.gguf'), 'Open', 'ReadWrite', 'ReadWrite')
    $stopped = $false
    try { Protect-DataFolder -Root $root | Out-Null }
    catch { $stopped = $true }
    finally { $stream.Dispose() }
    Check 'a folder that cannot be renamed stops the run' $stopped
    Protect-DataFolder -Root $root | Out-Null
    Check 'the next run sets it aside' (@(Get-ChildItem -LiteralPath $tmp -Filter 'busy-first.set-aside-*').Count -eq 1 -and
        @(Get-ChildItem -LiteralPath $root -Force).Count -eq 0)

    # --- A folder that was there before the first install -------------------
    foreach ($case in @(
            @{ name = 'theirs-empty'; owned = @('') },
            @{ name = 'theirs-config'; owned = @('', 'config', 'config\hub.env') },
            @{ name = 'theirs-env'; owned = @('config\hub.env') })) {
        $root = Join-Path $tmp $case.name
        New-File (Join-Path $root 'config\hub.env')
        if ($case.name -eq 'theirs-empty') { Remove-Item -Recurse -Force (Join-Path $root 'config') }
        foreach ($part in $case.owned) { Set-Owner $(if ($part) { Join-Path $root $part } else { $root }) $other }
        Protect-DataFolder -Root $root | Out-Null
        $aside = @(Get-ChildItem -LiteralPath $tmp -Filter "$($case.name).set-aside-*")
        Check "$($case.name): set aside, a clean folder takes its place" ($aside.Count -eq 1 -and
            @(Get-ChildItem -LiteralPath $root -Force).Count -eq 0 -and (Get-Sids $root) -join ',' -eq $adminOnly)
    }

    # Reinstall after "uninstall, keep my data".
    $root = Join-Path $tmp 'kept'
    New-File (Join-Path $root 'config\hub.env')
    & icacls.exe $root /setowner "*$admins" /T | Out-Null
    Protect-DataFolder -Root $root | Out-Null
    Check 'data kept from an earlier install stays in place' (Test-Path (Join-Path $root 'config\hub.env'))

    # An administrator's link to another place.
    $far = Join-Path $tmp 'far'
    New-File (Join-Path $far 'config\hub.env')
    & icacls.exe $far /setowner "*$admins" /T | Out-Null
    $root = Join-Path $tmp 'linked'
    & cmd.exe /c mklink /J "$root" "$far" | Out-Null
    Protect-DataFolder -Root $root -Installed | Out-Null
    Check 'the folder behind an administrator''s link is protected' ((Get-Sids $far) -join ',' -eq $adminOnly -and
        (Test-Path (Join-Path $root 'config\hub.env')))
    [IO.Directory]::Delete($root, $false)
}
finally {
    & icacls.exe $tmp /reset /T /L | Out-Null
    & cmd.exe /c rd /s /q "$tmp"
}

if ($failures -gt 0) { Write-Output "$failures failed"; exit 1 }
Write-Output 'all passed'
