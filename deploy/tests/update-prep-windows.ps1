# Tests deploy\windows\scripts\update-prep.ps1 cases that need no admin rights.
# Case: reinstall after "uninstall, keep my data": hub.env is kept, the program
# folder is gone. update-prep must exit 0 and say why (it used to throw on
# Resolve-Path and stop the reinstall with exit 1).
$ErrorActionPreference = 'Stop'
$script = Join-Path $PSScriptRoot '..\windows\scripts\update-prep.ps1'
$failed = 0
function Check([string]$Name, [bool]$Ok) {
    if ($Ok) { "ok - $Name" } else { "not ok - $Name"; $script:failed++ }
}
$root = Join-Path ([IO.Path]::GetTempPath()) ("tc-update-prep-" + [guid]::NewGuid().ToString('N'))
try {
    New-Item -ItemType Directory -Force (Join-Path $root 'config') | Out-Null
    Set-Content -Path (Join-Path $root 'config\hub.env') -Value 'TOWNCOMPUTE_MODE=hub'
    $missing = Join-Path $root 'no-such-program-folder'
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script -InstallDir $missing -Root $root | Out-Null
    Check 'missing program folder with kept data exits 0' ($LASTEXITCODE -eq 0)
    $log = Get-Content (Join-Path $root 'logs\update-prep.log') -Raw -ErrorAction SilentlyContinue
    Check 'the log says there is nothing to stop' ([bool]($log -match 'no program folder'))
}
finally {
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
if ($failed) { "update-prep tests FAILED: $failed"; exit 1 }
'all update-prep tests passed'
