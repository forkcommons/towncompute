# A re-configure (every update runs one) keeps the settings an administrator put
# in hub.env, and nothing else. This runs the lines of configure.ps1 that build
# the new file, on a file in a temp folder: nothing of an installed TownCompute
# is read or written.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\configure-keeps-settings-windows.ps1

$ErrorActionPreference = 'Stop'

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = (Resolve-Path (Join-Path $here '..\..')).Path
$configure = Join-Path $root 'deploy\windows\scripts\configure.ps1'
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('configure-keeps-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
$failures = 0
$checks = 0

function Check([string]$Label, $Expected, $Actual) {
    $script:checks++
    if ("$Expected" -cne "$Actual") {
        Write-Output "not ok - $Label`: expected '$Expected', got '$Actual'"
        $script:failures++
    }
}

try {
    $text = [System.IO.File]::ReadAllText($configure)
    $ast = [System.Management.Automation.Language.Parser]::ParseFile($configure, [ref]$null, [ref]$null)
    $reader = $ast.Find({ $args[0] -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
            $args[0].Name -eq 'Read-EnvFile' }, $true)
    . ([scriptblock]::Create($reader.Extent.Text))
    . (Join-Path $root 'deploy\windows\scripts\dashboard-status.ps1')

    # The two places that build the lines, and the line that writes them.
    $hub = [regex]::Match($text, "(?ms)^    (# Off unless the administrator turned it on\..*?)?\`$envLines = @\(\r?\n        'TOWNCOMPUTE_MODE=hub'.*?(?=^}\r?\nelse \{)").Value
    $helper = [regex]::Match($text, "(?ms)^    \`$envLines = @\(\r?\n        'TOWNCOMPUTE_MODE=helper'.*?(?=^}\r?\nSet-Content)").Value
    $write = [regex]::Match($text, '(?m)^Set-Content -Path \$EnvFile -Value \$envLines.*$').Value
    if (-not $hub -or -not $helper -or -not $write) { throw 'configure.ps1 no longer has the lines this test runs' }

    $InstallDir = $tmp
    $Root = $tmp
    $DataDir = "$tmp\data"
    $LucidDir = "$tmp\lucid"
    $ModelsDir = "$tmp\models"
    $PgBin = "$tmp\pg"
    $PgData = "$tmp\pgdata"
    $dbPassword = 'db'; $pgPassword = 'su'; $encKey = 'key'
    $PgPort = 5545; $ServicePort = 8090; $SearxngPort = 18888; $LucidPort = 11435; $P2pPort = 4002
    $BootstrapLine = $null; $HubUrlLine = $null; $OfferModelsLine = $null
    $EnvFile = Join-Path $tmp 'hub.env'

    function Invoke-Configure([string]$Lines) {
        $existing = Read-EnvFile $EnvFile
        . ([scriptblock]::Create($Lines))
        . ([scriptblock]::Create($write))
        $script:BindHost = $BindHost
    }
    function Get-Written([string]$Key) {
        $found = @(Get-Content -Path $EnvFile | Where-Object { $_ -cmatch "^$Key=" })
        if ($found.Count -eq 0) { return 'unset' }
        if ($found.Count -gt 1) { return "$($found.Count) lines" }
        return $found[0].Substring($Key.Length + 1)
    }

    # Text a shell would act on.
    $dirs = 'D:\town certs\;C:\a & b\$(x) "y"'
    $kept = [ordered]@{
        TOWNCOMPUTE_TRUSTED_PROXIES   = '127.0.0.1,10.0.0.2'
        TOWNCOMPUTE_TLS_DIRS          = $dirs
        TLS_CERT_PATH                 = 'C:\certs\town.pem'
        TLS_KEY_PATH                  = 'C:\certs\town.key'
        TOWNCOMPUTE_DEFAULT_MODEL     = 'granite4.2-3b'
        TOWNCOMPUTE_LOCAL_ONLY        = '1'
        TOWNCOMPUTE_SEARCH_PLAN_MODEL = 'phi4-mini:latest'
        TOWNCOMPUTE_RELEASES_URL      = 'https://example.org/latest'
    }
    Set-Content -Path $EnvFile -Encoding ASCII -Value (@('TOWNCOMPUTE_MODE=hub',
            'TOWNCOMPUTE_TRUSTED_PROXIES=10.0.0.9') +
        @($kept.Keys | ForEach-Object { "$_=$($kept[$_])" }) +
        @('TOWNCOMPUTE_COOKIE_SECURE=1', 'TOWNCOMPUTE_OLD_THING=left over', 'a broken line'))

    foreach ($run in 'first', 'second') {
        Invoke-Configure $hub
        foreach ($key in $kept.Keys) { Check "hub $run`: $key" $kept[$key] (Get-Written $key) }
        Check "hub $run`: secure cookies stay on" '1' (Get-Written 'TOWNCOMPUTE_COOKIE_SECURE')
        Check "hub $run`: an unknown line goes" 'unset' (Get-Written 'TOWNCOMPUTE_OLD_THING')
        Check "hub $run`: a broken line goes" 0 @(Get-Content $EnvFile | Where-Object { $_ -eq 'a broken line' }).Count
    }

    Invoke-Configure $helper
    foreach ($key in @($kept.Keys) + 'TOWNCOMPUTE_COOKIE_SECURE') { Check "helper: $key is hub only" 'unset' (Get-Written $key) }

    # hub.env is written as ASCII: the service reads it as UTF-8 and the scripts
    # as the ANSI code page, and only ASCII suits both.
    Set-Content -Path $EnvFile -Encoding Default -Value 'TOWNCOMPUTE_MODE=hub', ('TOWNCOMPUTE_TLS_DIRS=D:\' + [char]0xE9)
    $guard = $ast.Find({ $args[0] -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
            $args[0].Name -eq 'Assert-KeptValuesAscii' }, $true)
    $said = 'no stop'
    try {
        . ([scriptblock]::Create($guard.Extent.Text))
        Assert-KeptValuesAscii (Read-EnvFile $EnvFile)
    }
    catch { $said = $_.Exception.Message }
    Check 'a letter ASCII cannot hold stops the run' $true ($said -match 'TOWNCOMPUTE_TLS_DIRS')
    Check 'the message has no value' $false ($said -match 'D:')
    Check 'it is called before anything is written' $true ($text -match '(?m)^Assert-KeptValuesAscii \$existing')

    Set-Content -Path $EnvFile -Value 'TOWNCOMPUTE_MODE=hub' -Encoding ASCII
    Invoke-Configure $hub
    Check 'new hub: cookies as before' '0' (Get-Written 'TOWNCOMPUTE_COOKIE_SECURE')
    foreach ($key in $kept.Keys) { Check "new hub: no $key" 'unset' (Get-Written $key) }
    Check 'new hub: bundled web search' 'http://127.0.0.1:18888' (Get-Written 'TOWNCOMPUTE_SEARCH_URL')

    function Check-Search([string]$Saved, [string]$Expected, [string]$Label, [int]$Port = 18890) {
        Set-Content -Path $EnvFile -Encoding ASCII -Value 'TOWNCOMPUTE_MODE=hub', 'TOWNCOMPUTE_SEARXNG_PORT=18890', $Saved
        $SearxngPort = $Port
        foreach ($run in 'first', 'second') {
            Invoke-Configure $hub
            Check "search $run`: $Label" $Expected (Get-Written 'TOWNCOMPUTE_SEARCH_URL')
        }
    }
    Check-Search 'TOWNCOMPUTE_SEARCH_URL=' '' 'turned off stays off'
    Check-Search 'TOWNCOMPUTE_SEARCH_URL=""' '' 'off in double quotes'
    Check-Search "TOWNCOMPUTE_SEARCH_URL=''" '' 'off in single quotes'
    Check-Search 'TOWNCOMPUTE_SEARCH_URL=http://10.0.0.5:8888' 'http://10.0.0.5:8888' 'another server stays'
    Check-Search 'TOWNCOMPUTE_SEARCH_URL=http://127.0.0.1:9999' 'http://127.0.0.1:9999' 'another local server stays'
    Check-Search 'TOWNCOMPUTE_SEARCH_URL=http://127.0.0.1:18890' 'http://127.0.0.1:19000' 'bundled follows the port' 19000
    Check-Search 'TOWNCOMPUTE_SEARCH_URL=http://localhost:18890/' 'http://127.0.0.1:19000' 'bundled under another name too' 19000
    Check-Search '# no line' 'http://127.0.0.1:18890' 'a missing line gets the default'
    Check-Search 'TOWNCOMPUTE_SEARCH_URL=  ' '' 'off with blanks after it'

    # hub-host.ps1 passes all text after "=". A blank after "1" left these off
    # before the update; an update turns them on, as was meant. A comment is part
    # of the value and stays so.
    foreach ($form in @(@('1', 1), @('1 ', 1), @('1 # pin', 0), @('', 0))) {
        Set-Content -Path $EnvFile -Encoding ASCII -Value 'TOWNCOMPUTE_MODE=hub',
            "TOWNCOMPUTE_LOCAL_ONLY=$($form[0])", "TOWNCOMPUTE_COOKIE_SECURE=$($form[0])"
        Invoke-Configure $hub
        Check "value [$($form[0])]: secure cookies" $form[1] (Get-Written 'TOWNCOMPUTE_COOKIE_SECURE')
        Check "value [$($form[0])]: local only" $form[1] ([int]((Get-Written 'TOWNCOMPUTE_LOCAL_ONLY') -ceq '1'))
    }

    # <saved lines> <written> <host to ask on this computer> <loopback only>
    foreach ($case in @(
            @('# none', '0.0.0.0:8090', 'localhost', $false),
            @('BIND_ADDR=127.0.0.1:8090', '127.0.0.1:8090', 'localhost', $true),
            @('BIND_ADDR=127.0.0.2:8090', '127.0.0.2:8090', '127.0.0.2', $true),
            @('BIND_ADDR=[::1]:8090', '[::1]:8090', 'localhost', $true),
            @('BIND_ADDR=[::]:8090', '[::]:8090', 'localhost', $false),
            @('BIND_ADDR=192.168.1.20:8090 ', '192.168.1.20:8090', '192.168.1.20', $false),
            @('BIND_ADDR=[fd00::5]:8090', '[fd00::5]:8090', '[fd00::5]', $false),
            @('BIND_ADDR=localhost:8090', '127.0.0.1:8090', 'localhost', $true),
            @('BIND_ADDR=127.0.0.1', '127.0.0.1:8090', 'localhost', $true))) {
        Set-Content -Path $EnvFile -Encoding ASCII -Value 'TOWNCOMPUTE_MODE=hub', $case[0]
        foreach ($run in 'first', 'second') {
            Invoke-Configure $hub
            Check "listen $run [$($case[0])]" $case[1] (Get-Written 'BIND_ADDR')
        }
        Check "listen [$($case[0])]: asked at" $case[2] (Get-LocalName $BindHost)
        Check "listen [$($case[0])]: this computer only" $case[3] (Test-LoopbackHost $BindHost)
    }
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Output "$checks checks, $failures failed"
if ($failures -ne 0) { exit 1 }
exit 0
