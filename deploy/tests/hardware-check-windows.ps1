# The Windows hardware check must find the graphics cards that current
# llama.cpp lists with "llama-server --list-devices".
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\hardware-check-windows.ps1

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = (Resolve-Path (Join-Path $here '..\..')).Path
$check = Join-Path $root 'deploy\windows\scripts\hardware-check.ps1'
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('hardware-check-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
$failures = 0

function New-FakeServer([string]$Name, [string[]]$Lines) {
    $path = Join-Path $tmp "$Name.cmd"
    $text = "@echo off`r`n" + (($Lines | ForEach-Object { "echo $_" }) -join "`r`n") + "`r`n"
    [System.IO.File]::WriteAllText($path, $text)
    return $path
}

function Test-Case([string]$Label, [string]$Server, [string]$WantDevices, [int64]$WantMemory, [string]$WantAdvice) {
    $data = Join-Path $tmp "data-$Label"
    New-Item -ItemType Directory -Path $data | Out-Null
    & $check -DataDir $data -LlamaServer $Server | Out-Null
    $jsonPath = Join-Path $data 'hardware-check.json'
    $problems = @()
    try {
        $facts = Get-Content -LiteralPath $jsonPath -Raw | ConvertFrom-Json
    }
    catch {
        Write-Output "not ok - ${Label}: invalid JSON: $($_.Exception.Message)"
        $script:failures++
        return
    }

    $devices = @($facts.graphics_devices) | Where-Object { $_ }
    $expected = @($WantDevices -split '\|' | Where-Object { $_ })
    if (($devices -join '|') -ne ($expected -join '|')) {
        $problems += "graphics_devices=[$($devices -join ', ')] want [$($expected -join ', ')]"
    }

    if (-not ($facts.PSObject.Properties.Name -contains 'graphics_memory_bytes')) {
        $problems += 'graphics_memory_bytes is missing'
    }
    elseif ([int64]$facts.graphics_memory_bytes -ne $WantMemory) {
        $problems += "graphics_memory_bytes=$($facts.graphics_memory_bytes) want $WantMemory"
    }

    $advice = @($facts.advice)
    if ($advice -notcontains $WantAdvice) {
        $problems += "advice=[$($advice -join ' | ')] has no [$WantAdvice]"
    }
    if ($expected.Count -gt 0 -and ($advice | Where-Object { $_ -like 'No graphics card found*' })) {
        $problems += 'advice still says no graphics card was found'
    }

    $memoryBytes = [int64]$facts.total_memory_bytes
    if ($expected.Count -gt 0 -and $memoryBytes -ge 17179869184) {
        $wantRole = 'Good main hub'
    }
    else {
        $wantRole = 'Good helper'
    }
    if ($facts.role -ne $wantRole) {
        $problems += "role=[$($facts.role)] want [$wantRole]"
    }

    if ($problems.Count -gt 0) {
        Write-Output "not ok - ${Label}: $($problems -join '; ')"
        $script:failures++
    }
    else {
        Write-Output "ok - ${Label}: devices, memory, advice and role"
    }
}

try {
    $rtx = New-FakeServer 'rtx5070ti' @(
        'Available devices:',
        '  Vulkan0: NVIDIA GeForce RTX 5070 Ti (15995 MiB, 15227 MiB free)'
    )
    $two = New-FakeServer 'two-devices' @(
        'Available devices:',
        '  Vulkan0: AMD Radeon 8060S Graphics (24576 MiB, 20000 MiB free)',
        '  Vulkan1: NVIDIA GeForce RTX 5070 Ti (15995 MiB, 15227 MiB free)'
    )
    $mtl = New-FakeServer 'mtl0' @(
        'Available devices:',
        '  MTL0: Apple M4 (10922 MiB, 10922 MiB free)'
    )
    $none = New-FakeServer 'no-device' @('Available devices:')
    # The real Mac mini M4 output: a Metal GPU and the Accelerate CPU math library.
    $m4blas = New-FakeServer 'm4-blas' @(
        'Available devices:',
        '  MTL0: Apple M4 (12124 MiB, 12123 MiB free)',
        '  BLAS: Accelerate (0 MiB, 0 MiB free)'
    )
    # A computer with no graphics card at all: only the CPU math library.
    $blasOnly = New-FakeServer 'blas-only' @(
        'Available devices:',
        '  BLAS: Accelerate (0 MiB, 0 MiB free)'
    )
    # The device name itself has parentheses (AMD RADV).
    $radeon780m = New-FakeServer 'radeon780m' @(
        'Available devices:',
        '  Vulkan0: AMD Radeon 780M Graphics (RADV PHOENIX) (17999 MiB, 17662 MiB free)'
    )

    Test-Case 'rtx5070ti' $rtx 'NVIDIA GeForce RTX 5070 Ti' (15995 * 1048576) `
        'Graphics card found: NVIDIA GeForce RTX 5070 Ti (15.6 GB).'
    Test-Case 'two-devices' $two 'AMD Radeon 8060S Graphics|NVIDIA GeForce RTX 5070 Ti' `
        (24576 * 1048576) 'Graphics card found: AMD Radeon 8060S Graphics (24.0 GB).'
    Test-Case 'mtl0' $mtl 'Apple M4' (10922 * 1048576) `
        'Graphics card found: Apple M4 (10.7 GB).'
    Test-Case 'no-device' $none '' 0 'No graphics card found: answers will be slow.'
    # BLAS is a CPU math library, not a graphics card.
    Test-Case 'm4-blas' $m4blas 'Apple M4' (12124 * 1048576) `
        'Graphics card found: Apple M4 (11.8 GB).'
    Test-Case 'blas-only' $blasOnly '' 0 'No graphics card found: answers will be slow.'
    Test-Case 'radeon780m' $radeon780m 'AMD Radeon 780M Graphics (RADV PHOENIX)' `
        (17999 * 1048576) 'Graphics card found: AMD Radeon 780M Graphics (RADV PHOENIX) (17.6 GB).'
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

exit $failures
