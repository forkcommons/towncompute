# Keep the TownCompute data folder for SYSTEM and Administrators only.
#
# configure.ps1 dot-sources this file and calls Protect-DataFolder before it
# reads or writes anything there, on a new install and on every update.
#
#   * The folder gets exactly two rights: full control for SYSTEM and for
#     Administrators. Everything below inherits them. pgdata and config keep
#     the extra rights configure.ps1 gives them.
#   * Things below it that belong to somebody else (files made before this rule
#     existed) become the property of Administrators and lose their own rights.
#     Links of somebody else are removed; what they point at is not touched.
#     In the folders that only TownCompute itself fills (data\updates,
#     data\setup, run) files of somebody else are deleted. Somebody else's files
#     in lucid, engine and searxng, and a pgdata folder of somebody else, would be used
#     as our own settings and data: they are moved to the folder set-aside.
#   * A folder that somebody else made before TownCompute was ever installed is
#     renamed, never used and never deleted.
#
# Two rules for changes here. icacls /T follows links, even with /L, so this
# script walks the folder itself and changes one item at a time with /L.
# Accounts are named by SID, because their names differ by Windows language.

$script:SidSystem = 'S-1-5-18'
$script:SidAdministrators = 'S-1-5-32-544'
$script:SidNetworkService = 'S-1-5-20'
# The SID that no account has.
$script:SidNobody = 'S-1-0-0'
$script:SidTrustedInstaller = 'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464'

# The owner's SID; '' when it cannot be read. For a link this is the owner of
# the link, not of its target.
function Get-ItemOwnerSid([string]$Path) {
    try {
        $sections = [Security.AccessControl.AccessControlSections]::Owner
        if ([IO.File]::GetAttributes($Path) -band [IO.FileAttributes]::Directory) {
            $acl = [IO.Directory]::GetAccessControl($Path, $sections)
        }
        else { $acl = [IO.File]::GetAccessControl($Path, $sections) }
        return $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value
    }
    catch { return '' }
}

function Test-IsLink([string]$Path) {
    return [bool]([IO.File]::GetAttributes($Path) -band [IO.FileAttributes]::ReparsePoint)
}

function Invoke-Tool([string]$Name, [string[]]$Arguments) {
    # icacls and takeown write errors to stderr; the exit code decides.
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { & $Name @Arguments 2>&1 | Out-Null }
    finally { $ErrorActionPreference = $previous }
    return ($LASTEXITCODE -eq 0)
}

function Invoke-Icacls([string[]]$Arguments) {
    return (Invoke-Tool 'icacls.exe' $Arguments)
}

# Administrators become the owner of this one item. icacls cannot do that when
# the owner took away the rights of Administrators; takeown can, and on a link
# it changes the link itself. Never give takeown /R: it would walk the folder.
function Set-AdminOwner([string]$Path) {
    if (Invoke-Icacls @($Path, '/setowner', "*$script:SidAdministrators", '/L')) { return $true }
    return (Invoke-Tool 'takeown.exe' @('/F', $Path, '/A'))
}

# Administrators own this one item, and only the rights of its folder apply.
function Reset-ItemRights([string]$Path) {
    return (Set-AdminOwner $Path) -and (Invoke-Icacls @($Path, '/reset', '/L'))
}

# The accounts that configure.ps1 gave full control of the config folder: the
# administrators who installed TownCompute. Postgres files can belong to them.
function Get-InstallingUserSids([string]$ConfigDir, [string[]]$Trusted) {
    if (-not (Test-Path -LiteralPath $ConfigDir)) { return @() }
    if ((Get-ItemOwnerSid $ConfigDir) -notin $Trusted) { return @() }
    $rules = [IO.Directory]::GetAccessControl($ConfigDir).GetAccessRules(
        $true, $false, [Security.Principal.SecurityIdentifier])
    return @($rules | Where-Object {
            $_.AccessControlType -eq 'Allow' -and
            ($_.FileSystemRights -band [Security.AccessControl.FileSystemRights]::FullControl) -eq
            [Security.AccessControl.FileSystemRights]::FullControl
        } | ForEach-Object { $_.IdentityReference.Value })
}

function New-DataFolderSecurity {
    $security = New-Object Security.AccessControl.DirectorySecurity
    $security.SetAccessRuleProtection($true, $false)
    foreach ($sid in @($script:SidSystem, $script:SidAdministrators)) {
        $security.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule(
                    (New-Object Security.Principal.SecurityIdentifier($sid)),
                    'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')))
    }
    return $security
}

# -Installed: TownCompute is already installed here, so the folder is in use and
# must stay in its place, whoever owns it.
function Protect-DataFolder {
    param(
        [Parameter(Mandatory = $true)][string]$Root,
        [switch]$Installed
    )

    $trusted = @($script:SidSystem, $script:SidAdministrators, $script:SidTrustedInstaller,
        [Security.Principal.WindowsIdentity]::GetCurrent().User.Value)

    # A folder that is not there now, or that is moved away below, must be ours
    # when it is made: another account can make it in between.
    $mustBeOurs = -not (Test-Path -LiteralPath $Root)
    if (-not $mustBeOurs) {
        $rootTrusted = (Get-ItemOwnerSid $Root) -in $trusted
        $configDir = Join-Path $Root 'config'
        $envFile = Join-Path $configDir 'hub.env'
        $ours = $rootTrusted
        if (Test-Path -LiteralPath $configDir) {
            $ours = (Get-ItemOwnerSid $configDir) -in $trusted
            if ($ours -and (Test-Path -LiteralPath $envFile)) { $ours = (Get-ItemOwnerSid $envFile) -in $trusted }
        }
        if ((Test-IsLink $Root) -and -not $rootTrusted) { $ours = $false; $Installed = $false }
        if (-not $ours -and -not $Installed) {
            $aside = "$Root.set-aside-" + (Get-Date -Format 'yyyyMMddHHmmss')
            try { [IO.Directory]::Move($Root, $aside) }
            catch {
                # Its owner can lock it against a rename: take it over first.
                try {
                    if (-not (Reset-ItemRights $Root)) { throw "could not take over $Root" }
                    [IO.Directory]::Move($Root, $aside)
                }
                catch {
                    # It must not count as ours at the next run.
                    [void](Invoke-Icacls @($Root, '/setowner', "*$script:SidNobody", '/L'))
                    throw
                }
            }
            $mustBeOurs = $true
            Write-Output ("TownCompute: {0} was not made by TownCompute. It is now {1} and is not used." -f $Root, $aside)
        }
    }

    # An administrator can keep the data on another drive with a link; then the
    # folder behind the link is the one to protect.
    if ((Test-Path -LiteralPath $Root) -and (Test-IsLink $Root)) {
        if ($mustBeOurs -and (Get-ItemOwnerSid $Root) -notin $trusted) {
            throw "another account made the data folder $Root during the install; run the installer again"
        }
        $target = [string](@((Get-Item -LiteralPath $Root -Force).Target)[0])
        if (-not $target) { throw "could not read where $Root points" }
        $Root = $target
    }

    # A new folder gets its rights in the same step that makes it.
    [void][IO.Directory]::CreateDirectory($Root, (New-DataFolderSecurity))
    if ($mustBeOurs -and (Get-ItemOwnerSid $Root) -notin $trusted) {
        throw "another account made the data folder $Root during the install; run the installer again"
    }
    if (-not (Set-AdminOwner $Root)) {
        throw "could not take over the data folder $Root"
    }
    [IO.Directory]::SetAccessControl($Root, (New-DataFolderSecurity))

    $trusted += Get-InstallingUserSids (Join-Path $Root 'config') $trusted
    $pgData = (Join-Path $Root 'pgdata') + '\'
    $onlyOurs = @('data\updates', 'data\setup', 'run' | ForEach-Object { (Join-Path $Root $_) + '\' })
    $settings = @('lucid', 'engine', 'searxng' | ForEach-Object { (Join-Path $Root $_) + '\' })
    # Where SYSTEM runs files from or takes settings from. Not run or logs: the
    # hub writes there, and a file it cannot open would stop every start.
    $noOpen = @('data\updates', 'data\setup', 'lucid', 'engine', 'searxng' | ForEach-Object { (Join-Path $Root $_) + '\' })
    $asideDir = Join-Path $Root 'set-aside'
    $ignoreCase = [StringComparison]::OrdinalIgnoreCase
    $changed = 0
    $failed = @()

    $folders = New-Object 'System.Collections.Generic.Stack[string]'
    $folders.Push($Root)
    while ($folders.Count -gt 0) {
        $folder = $folders.Pop()
        try { $items = [IO.Directory]::GetFileSystemEntries($folder) }
        catch { $failed += $folder; continue }
        foreach ($item in $items) {
            $known = $true
            $takenOver = $false
            try {
                $isLink = Test-IsLink $item
                $isFolder = [bool]([IO.File]::GetAttributes($item) -band [IO.FileAttributes]::Directory)
                $owner = Get-ItemOwnerSid $item
                $known = $owner -in $trusted -or
                    ($owner -eq $script:SidNetworkService -and "$item\".StartsWith($pgData, $ignoreCase))
                if (-not $known) {
                    if (-not (Reset-ItemRights $item)) { throw 'the rights could not be set' }
                    $takenOver = $true
                    $changed++
                    # Look again: only now can nobody else swap the item.
                    $isLink = Test-IsLink $item
                    $isFolder = [bool]([IO.File]::GetAttributes($item) -band [IO.FileAttributes]::Directory)
                    $inOurs = [bool]($onlyOurs | Where-Object { $item.StartsWith($_, $ignoreCase) })
                    if ($isLink -or ($inOurs -and -not $isFolder)) {
                        # Not recursive: this removes a link, never what is behind it.
                        if ($isFolder) { [IO.Directory]::Delete($item, $false) }
                        else {
                            [IO.File]::SetAttributes($item, [IO.FileAttributes]::Normal)
                            [IO.File]::Delete($item)
                        }
                        Write-Output "TownCompute: removed $item (not made by TownCompute)"
                        continue
                    }
                    if ("$item\" -eq $pgData -or
                        ($settings | Where-Object { "$item\".StartsWith($_, $ignoreCase) })) {
                        [void][IO.Directory]::CreateDirectory($asideDir)
                        $place = Join-Path $asideDir ('{0}-{1}' -f [guid]::NewGuid().ToString('N').Substring(0, 8),
                            [IO.Path]::GetFileName($item))
                        [IO.Directory]::Move($item, $place)
                        Write-Output "TownCompute: moved $item to $place (not made by TownCompute)"
                        $item = $place
                    }
                }
                if ($isFolder -and -not $isLink) { $folders.Push($item) }
            }
            catch {
                # A file that TownCompute itself removed in the meantime is fine.
                if (-not (Test-Path -LiteralPath $item)) { continue }
                $failed += $item
                if ($known) { continue }
                # Somebody holds it open, for example. It must not count as ours
                # now, so that a later run corrects it. What is in it is corrected
                # in this run, but only if the folder itself is already ours:
                # else its owner could swap a link into it during the walk.
                $marked = Invoke-Icacls @($item, '/setowner', "*$script:SidNobody", '/L')
                try {
                    # A file there that stays is not read either: nobody may open
                    # it, also not SYSTEM, until a later run corrects it. Only
                    # with the mark, so that a later run does correct it.
                    if ($marked -and ($noOpen | Where-Object { $item.StartsWith($_, $ignoreCase) }) -and
                        [IO.File]::Exists($item) -and -not (Test-IsLink $item)) {
                        [void](Invoke-Icacls @($item, '/deny', '*S-1-1-0:F', '/L'))
                    }
                    if ($takenOver -and [IO.Directory]::Exists($item) -and -not (Test-IsLink $item)) {
                        $folders.Push($item)
                    }
                }
                catch { }
            }
        }
    }

    Write-Output ("TownCompute: only SYSTEM and Administrators can use {0} ({1} older items corrected)" -f $Root, $changed)
    foreach ($item in $failed) { Write-Output "TownCompute: warning: could not check or correct $item" }
    if ($failed) { Write-Output 'TownCompute: warning: restart this computer, then run the installer again' }
}
