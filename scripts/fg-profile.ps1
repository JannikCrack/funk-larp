# Automatic FG startup and verified optional third-party setup.
function Get-FunkGpuClass {
    param([string[]]$Names = @())
    $n = @($Names | Where-Object { $_ -match '(?i)\bNVIDIA\b' })
    $old = @($n | Where-Object { $_ -match '(?i)\bRTX\s+(20|30)\d{2}\b' })
    $new = @($n | Where-Object { $_ -match '(?i)\bRTX\s+(40|50)\d{2}\b' })
    if ($n.Count -gt 0 -and $old.Count -eq $n.Count) { return 'rtx20-30' }
    if ($n.Count -gt 0 -and $new.Count -eq $n.Count) { return 'rtx40-50' }
    if ($n.Count -gt 0) { return 'nvidia-other' }
    if (@($Names | Where-Object { $_ -match '(?i)\b(Radeon|Arc)\b' }).Count -gt 0) { return 'fsr' }
    return 'unknown'
}
function Get-FunkMfgHash {
    param([string]$Sums)
    if ((Get-FileHash -LiteralPath $Sums -Algorithm SHA256).Hash -ne 'dbef1b48ca4164c56b2599dedade8c46b48e5854aa0c41d4eb2ca03855588a64') { throw 'MFG checksum list SHA256 mismatch' }
    $hashes = @(Get-Content -LiteralPath $Sums | ForEach-Object {
        $m = [regex]::Match($_.Trim(), '^([a-fA-F0-9]{64})\s+\*?MFGUnlocker\.dll$')
        if ($m.Success) { $m.Groups[1].Value }
    })
    if ($hashes.Count -ne 1) { throw 'Expected exactly one MFG DLL checksum' }
    return $hashes[0]
}
function Get-FunkVerifiedMfg {
    param([string]$Bin)
    $dir = Join-Path $Bin 'mfg'
    $dll = Join-Path $dir 'MFGUnlocker.dll'
    try {
        if (-not (Test-Path -LiteralPath $dll -PathType Leaf)) { return $null }
        $hash = Get-FunkMfgHash (Join-Path $dir 'SHA256SUMS.txt')
        if ((Get-FileHash -LiteralPath $dll -Algorithm SHA256).Hash -eq $hash) { return $dll }
    } catch {}
    return $null
}
function Install-FunkMfg {
    param([string]$Bin)
    $existing = Get-FunkVerifiedMfg $Bin
    if ($existing) { return $existing }
    $dir = Join-Path $Bin 'mfg'
    $dest = Join-Path $dir 'MFGUnlocker.dll'
    if ((Test-Path -LiteralPath $dest) -or (Test-Path -LiteralPath (Join-Path $dir 'winmm.dll'))) {
        throw 'Unverified existing MFG DLL: back it up outside bin\mfg before retrying official setup. It will not be overwritten.'
    }
    $temp = Join-Path ([IO.Path]::GetTempPath()) ('funk-mfg-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $temp | Out-Null
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $base = 'https://github.com/dashdogy/MFG-Unlocker/releases/download/v1.7.3/'
        $sums = Join-Path $temp 'SHA256SUMS.txt'
        $archive = Join-Path $temp 'MFGUnlocker-v1.7.3.zip'
        Write-Host 'Fetching pinned official MFG-Unlocker v1.7.3...' -ForegroundColor Cyan
        Invoke-WebRequest -UseBasicParsing -Uri ($base + 'SHA256SUMS.txt') -OutFile $sums -TimeoutSec 120
        $hash = Get-FunkMfgHash $sums
        Invoke-WebRequest -UseBasicParsing -Uri ($base + 'MFGUnlocker-v1.7.3.zip') -OutFile $archive -TimeoutSec 120
        if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne '004a22747fd00aa0ea906b5d9a6f2f7ef35578631b7f3849da73cba811cd1222') { throw 'MFG ZIP SHA256 mismatch' }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [IO.Compression.ZipFile]::OpenRead($archive)
        $dll = Join-Path $temp 'MFGUnlocker.dll'
        try {
            $entries = @($zip.Entries | Where-Object { $_.Name -ieq 'MFGUnlocker.dll' })
            if ($entries.Count -ne 1 -or $entries[0].Length -le 0 -or $entries[0].Length -gt 64MB) { throw 'Unexpected MFG ZIP entries' }
            $inputStream = $entries[0].Open()
            try {
                $outputStream = [IO.File]::Create($dll)
                try { $inputStream.CopyTo($outputStream) } finally { $outputStream.Dispose() }
            } finally { $inputStream.Dispose() }
        } finally { $zip.Dispose() }
        if ((Get-FileHash -LiteralPath $dll -Algorithm SHA256).Hash -ne $hash) { throw 'MFG DLL SHA256 mismatch' }
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        Copy-Item -LiteralPath $sums -Destination (Join-Path $dir 'SHA256SUMS.txt') -Force
        [IO.File]::Copy($dll, $dest, $false)
        $verified = Get-FunkVerifiedMfg $Bin
        if (-not $verified) { throw 'Installed MFG DLL failed verification' }
        return $verified
    } finally { Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue }
}
