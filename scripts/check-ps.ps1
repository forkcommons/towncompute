# Parse every PowerShell script in deploy\windows. A syntax error here would
# only show up on a real install, so CI runs this first. Resolve the folder
# from this script's own location so the checkout path does not matter.
$root = Split-Path -Parent $PSScriptRoot
$files = @(Get-ChildItem -Path (Join-Path $root 'deploy\windows') -Recurse -Filter '*.ps1' |
    Sort-Object FullName)
$failed = $false
foreach ($file in $files) {
    $errors = $null
    [void][System.Management.Automation.Language.Parser]::ParseFile($file.FullName, [ref]$null, [ref]$errors)
    if ($errors.Count -gt 0) {
        $failed = $true
        Write-Output "$($file.FullName) :"
        $errors | ForEach-Object { Write-Output ("  " + $_.Message) }
    }
    else { Write-Output "$($file.Name) ok" }
}
if ($failed) { exit 1 }
