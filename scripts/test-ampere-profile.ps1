$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'fg-profile.ps1')
function Assert-Gpu($Names,$Expected) {
    $actual = Get-FunkGpuClass -Names $Names
    if ($actual -ne $Expected) { throw "Expected $Expected, got $actual" }
}
Assert-Gpu @('NVIDIA GeForce RTX 2060') 'rtx20-30'
Assert-Gpu @('NVIDIA GeForce RTX 3080','Intel UHD Graphics') 'rtx20-30'
Assert-Gpu @('NVIDIA GeForce RTX 3050 Laptop GPU') 'rtx20-30'
Assert-Gpu @('NVIDIA GeForce RTX 4070 Ti SUPER') 'rtx40-50'
Assert-Gpu @('NVIDIA GeForce RTX 5080') 'rtx40-50'
Assert-Gpu @('NVIDIA GeForce RTX 3080','NVIDIA GeForce RTX 5080') 'nvidia-other'
Assert-Gpu @('AMD Radeon RX 7900 XTX') 'fsr'
Assert-Gpu @('Intel(R) Arc(TM) A770 Graphics') 'fsr'
Assert-Gpu @() 'unknown'
Write-Host 'GPU classification tests passed.'
