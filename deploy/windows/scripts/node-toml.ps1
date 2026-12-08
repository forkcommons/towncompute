# Update the llama.cpp runtime keys in LUCID's node.toml without discarding the
# settings LUCID and the admin saved there: model_dirs, approved model lists,
# peer_labels, cluster_* settings, onboarding_completed and [[model_profiles]].
#
# Dot-sourced by configure.ps1 so the test calls the same code.
#
# A missing file is created with schema, binary and sha (a fresh install). An
# existing file keeps every other line as it was; only the top-level
# llama_server_binary and llama_server_sha256 values change. A missing key is
# added before the first table header (in TOML a key after a table header
# belongs to that table); a missing schema is added at the top. A key with the
# same name inside a table is left alone.
#
# The file is read and written as UTF-8 without a BOM. LUCID writes node.toml
# as UTF-8, and a model folder with a non-ASCII letter must survive the upgrade;
# Windows PowerShell 5.1's Get-Content/Set-Content would read a no-BOM file as
# the ANSI code page and write '?' for those characters.
#
# The file is written to a temporary file in the same folder and moved over the
# old one. UTF-8, no BOM.

# Read the top-level llama_server_binary from node.toml. LUCID saves the file
# itself and writes the key as a TOML literal string ('C:\...'), while
# configure.ps1 writes a basic string ("C:\\..."). Both forms must give the same
# path. Returns $null when the key is missing or only inside a table.
function Get-NodeTomlLlamaBinary {
    param(
        [Parameter(Mandatory = $true)][string]$Path
    )

    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    $lines = [System.IO.File]::ReadAllLines($Path, (New-Object System.Text.UTF8Encoding($false)))
    $value = $null
    foreach ($line in $lines) {
        # A key after the first table header belongs to that table.
        if ($line -match '^\s*\[') { break }
        if ($line -match '^\s*llama_server_binary\s*=\s*"(.*)"\s*$') {
            # TOML basic string: a doubled backslash is one backslash.
            $value = $Matches[1] -replace '\\\\', '\'
            break
        }
        if ($line -match "^\s*llama_server_binary\s*=\s*'(.*)'\s*$") {
            # TOML literal string: taken exactly as written.
            $value = $Matches[1]
            break
        }
    }
    if ($null -eq $value) { return $null }
    # A \\?\ prefix makes long paths work; Test-Path -LiteralPath accepts it, but
    # the plain path is what the CLI and PATH use.
    if ($value.StartsWith('\\?\')) { $value = $value.Substring(4) }
    return $value
}

function Set-NodeToml {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Binary,
        [Parameter(Mandatory = $true)][string]$Sha256
    )

    $schemaLine = 'schema = 1'
    # A TOML basic string needs backslashes doubled. Same form as before.
    $binLine = 'llama_server_binary = "{0}"' -f $Binary.Replace('\', '\\')
    $shaLine = 'llama_server_sha256 = "{0}"' -f $Sha256

    $dir = Split-Path -Parent $Path

    if (-not (Test-Path -LiteralPath $Path)) {
        $out = @($schemaLine, $binLine, $shaLine)
    }
    else {
        $lines = [System.IO.File]::ReadAllLines($Path, (New-Object System.Text.UTF8Encoding($false)))

        # Which top-level keys already exist? Stop at the first table header: a
        # key with the same name inside a table belongs to that table.
        $hasSchema = $false
        $hasBin = $false
        $hasSha = $false
        foreach ($line in $lines) {
            if ($line -match '^\s*\[') { break }
            if ($line -match '^\s*schema\s*=') { $hasSchema = $true }
            elseif ($line -match '^\s*llama_server_binary\s*=') { $hasBin = $true }
            elseif ($line -match '^\s*llama_server_sha256\s*=') { $hasSha = $true }
        }

        $out = New-Object System.Collections.Generic.List[string]
        if (-not $hasSchema) { $out.Add($schemaLine) }
        $inTable = $false
        foreach ($line in $lines) {
            if (-not $inTable -and $line -match '^\s*\[') {
                if (-not $hasBin) { $out.Add($binLine) }
                if (-not $hasSha) { $out.Add($shaLine) }
                $inTable = $true
                $out.Add($line)
                continue
            }
            if (-not $inTable -and $line -match '^\s*llama_server_binary\s*=') {
                $out.Add($binLine)
                continue
            }
            if (-not $inTable -and $line -match '^\s*llama_server_sha256\s*=') {
                $out.Add($shaLine)
                continue
            }
            $out.Add($line)
        }
        if (-not $inTable) {
            if (-not $hasBin) { $out.Add($binLine) }
            if (-not $hasSha) { $out.Add($shaLine) }
        }
    }

    $tmp = Join-Path $dir ('.node.toml.' + [guid]::NewGuid().ToString('N'))
    [System.IO.File]::WriteAllLines($tmp, [string[]]$out, (New-Object System.Text.UTF8Encoding($false)))
    Move-Item -LiteralPath $tmp -Destination $Path -Force
}
