# Universal launcher for FUNK (fork of larp).
# Works on Intel Core Ultra (hybrid), Core i5/i7/i9, and AMD Ryzen 5/7/9 CPUs.
param(
    [switch]$Intro,
    [switch]$SeriesS,
    [switch]$Profile,
    [switch]$SafeFsr,
    [switch]$ManualFg,
    [string]$Resolution,
    [string]$FrameRate,
    [string]$Cores,
    [string]$RecordingThreads
)
$ErrorActionPreference = 'Stop'
$bin = $PSScriptRoot
$here = Split-Path -Parent $bin

# Prompt for game folder on first run if game-dir.txt does not exist.
$gameFile = Join-Path $here 'game-dir.txt'
if (-not (Test-Path -LiteralPath $gameFile)) {
    Write-Host 'First-time setup: paste the full folder path containing game_scarlett_master.exe' -ForegroundColor Cyan
    Write-Host 'Example: C:\Games\MyTitle'
    $entered = (Read-Host 'Game folder').Trim().Trim('"')
    if (-not $entered -or -not (Test-Path -LiteralPath (Join-Path $entered 'game_scarlett_master.exe'))) {
        throw "Could not find game_scarlett_master.exe inside '$entered'"
    }
    Set-Content -LiteralPath $gameFile -Value $entered -Encoding UTF8
}
$gameDir = (Get-Content -LiteralPath $gameFile -TotalCount 1).Trim().Trim('"')
$title = Join-Path $gameDir 'game_scarlett_master.exe'
if (-not (Test-Path -LiteralPath $title)) {
    throw "Game executable not found at $title (edit or delete $gameFile to reconfigure)"
}

$ini = Join-Path $here 'options.ini'
$opt = @{
    resolution          = '2560x1440'
    frame_rate          = 'default'
    recording_threads   = '8'
    cores               = 'fast'
    fg_backend          = 'auto'
    fg_profile          = 'auto'
    mfg_unlocker        = 'auto'
    fg_camera_matrices  = 'auto'
    fg_camera_motion    = 'auto'
    fg_dilated_motion   = 'auto'
    fg_jittered_motion  = 'auto'
    fg_hudless          = 'auto'
    dlss_preset         = 'default'
    descriptor_stripes  = '1'
    pipeline_wait_ms    = '0'
    pipeline_drop_ms    = '0'
    hot_pipelines       = 'default'
    bg_prewarm          = 'off'
    bg_prewarm_threads  = '2'
    quad_fallback       = 'on'
    patch_zen2          = 'on'
    reflex_sleep        = 'off'
    kept_mips_mb        = 'default'
    stream_budget       = 'default'
    audio_gain          = '1'
    audio_reverb        = 'on'
    audio_lock          = 'off'
    display_mode        = 'borderless'
    vsync               = 'off'
    shader_wait         = 'full'
    dualsense_triggers  = 'on'
    no_vignette         = 'on'
    no_aim_vignette     = 'on'
    no_dark_edges       = 'off'
    no_screen_overlay   = 'off'
    no_lens_flare       = 'off'
    no_dof              = 'off'
    nv_fast_float       = 'on'
    memory_fast_fault   = 'on'
    bvh_same_page       = 'on'
    memory_waterfall    = 'off'
    mesh_dynamic_counts = 'on'
    opt_cfg_merge       = 'on'
    copy_slabs          = 'on'
    buffer_ahead        = 'on'
    memory_saver        = 'on'
    wc_keep             = 'on'
    rt_struct_cache     = 'off'
    rt_fast_build       = 'off'
    virtual_hud         = 'off'
    f16_native          = 'off'
    interp_high_half    = 'off'
    trainer             = 'off'
    data_dir            = 'default'
    cache_dir           = 'default'
}
if (Test-Path -LiteralPath $ini) {
    foreach ($line in Get-Content -LiteralPath $ini) {
        $t = ($line -replace '[;#].*$', '').Trim()
        if (-not $t) { continue }
        $k, $v = $t -split '=', 2 | ForEach-Object { $_.Trim().ToLowerInvariant() }
        if ($null -eq $v -or -not $opt.ContainsKey($k)) { throw "${ini}: unknown option: $line" }
        $opt[$k] = $v
    }
}

if ($Resolution) { $opt['resolution'] = $Resolution }
if ($FrameRate) { $opt['frame_rate'] = $FrameRate }
if ($Cores) { $opt['cores'] = $Cores }
if ($RecordingThreads) { $opt['recording_threads'] = $RecordingThreads }
if ($Profile -and -not $FrameRate) { $opt['frame_rate'] = '60' }

# Start with a clean LARP_* environment.
Get-ChildItem env:LARP_* -ErrorAction SilentlyContinue | ForEach-Object { Remove-Item "env:$($_.Name)" }

$funkRoot = Join-Path $env:LOCALAPPDATA 'funk-larp'
$localCache = Join-Path $here 'cache'
$localData  = Join-Path $here 'data'
if ($opt['cache_dir'] -in @('portable', 'local')) {
    $env:LARP_CACHE_DIR = $localCache
} elseif ($opt['cache_dir'] -and $opt['cache_dir'] -ne 'default') {
    $env:LARP_CACHE_DIR = $opt['cache_dir']
} elseif (Test-Path -LiteralPath $localCache -PathType Container) {
    $env:LARP_CACHE_DIR = $localCache
} else {
    $env:LARP_CACHE_DIR = Join-Path $funkRoot 'cache'
}
if ($opt['data_dir'] -in @('portable', 'local')) {
    $env:LARP_DATA_DIR = $localData
} elseif ($opt['data_dir'] -and $opt['data_dir'] -ne 'default') {
    $env:LARP_DATA_DIR = $opt['data_dir']
} elseif (Test-Path -LiteralPath $localData -PathType Container) {
    $env:LARP_DATA_DIR = $localData
} else {
    $env:LARP_DATA_DIR = Join-Path $env:APPDATA 'funk-larp\data'
}

# Core & runtime setup.
$env:LARP_CORES = $opt['cores']
# Automatic GPU profile and official runtime setup.
. (Join-Path $bin 'fg-profile.ps1')
$names = @()
try { $names = @(Get-CimInstance Win32_VideoController -ErrorAction Stop | Select-Object -ExpandProperty Name) } catch { Write-Warning 'GPU detection unavailable; external mod is not enabled automatically.' }
$gpuClass = Get-FunkGpuClass -Names $names
$backend = $opt['fg_backend']
$mode = $opt['mfg_unlocker']
if ($backend -notin @('auto','ngx','streamline','skodar','gimzzy')) { throw "Invalid fg_backend: $backend" }
if ($mode -notin @('auto','0','1','off','on')) { throw "Invalid mfg_unlocker: $mode" }
if ($opt['fg_profile'] -notin @('auto','manual')) { throw 'fg_profile must be auto or manual' }
$wantUnlocker = (-not $SafeFsr) -and ($mode -in @('1','on') -or ($mode -eq 'auto' -and $gpuClass -eq 'rtx20-30'))
$unlocker = $null
if ($wantUnlocker -and $backend -ne 'ngx') {
    $consent = Join-Path $here 'mfg-consent.txt'
    $accepted = $mode -in @('1','on')
    if (-not $accepted) {
        if (Test-Path -LiteralPath $consent -PathType Leaf) { $accepted = (Get-Content -LiteralPath $consent -TotalCount 1).Trim() -eq 'yes' }
        else {
            Write-Host 'RTX 20/30 DLSS FG is unofficial. Optional third-party MFG-Unlocker v1.7.3 will be fetched from dashdogy and loaded into FUNK. SHA256 integrity checks are not a security audit. Decline for FSR 2x.' -ForegroundColor Yellow
            $answer = Read-Host 'Allow official MFG-Unlocker download and use? [y/N]'
            $accepted = $answer -match '^(?i:y|yes)$'
            Set-Content -LiteralPath $consent -Value $(if ($accepted) { 'yes' } else { 'no' }) -Encoding ASCII
        }
    }
    if ($accepted) {
        try {
            $unlocker = Get-FunkVerifiedMfg $bin
            if (-not $unlocker) { $unlocker = Install-FunkMfg $bin }
        } catch { Write-Warning "MFG setup failed; falling back on RTX 20/30. $($_.Exception.Message)" }
    }
}
if ($backend -eq 'auto') { $backend = if ($gpuClass -eq 'rtx20-30' -and $unlocker) { 'gimzzy' } else { 'ngx' } }
if ($SafeFsr -or ($gpuClass -eq 'rtx20-30' -and -not $unlocker)) { $backend = 'ngx' }
if ($SafeFsr) { $unlocker = $null }
$env:LARP_MFG_UNLOCKER = '0'
if ($unlocker -and $backend -ne 'ngx') { $env:LARP_MFG_UNLOCKER = '1'; $env:LARP_MFG_UNLOCKER_DLL = $unlocker }
$wantNvidia = @($names | Where-Object { $_ -match '(?i)\bNVIDIA\b' }).Count -gt 0 -or $backend -in @('streamline','skodar','gimzzy')
$required = @('D3D12\D3D12Core.dll','SDL3.dll','fsr\amd_fidelityfx_loader_dx12.dll')
if ($wantNvidia -and -not $SafeFsr) { $required += 'dlss\nvngx_dlss.dll' }
if ($backend -in @('streamline','skodar','gimzzy')) { $required += @('streamline\sl.interposer.dll','streamline\sl.common.dll','streamline\sl.dlss_g.dll','streamline\sl.reflex.dll','streamline\sl.pcl.dll','streamline\nvngx_dlssg.dll') }
$missing = @($required | Where-Object { -not (Test-Path -LiteralPath (Join-Path $bin $_) -PathType Leaf) })
if ($missing.Count -gt 0) {
    Write-Host 'First-run setup: fetching missing official runtime files.' -ForegroundColor Cyan
    $setupArgs = @{ Target = $bin }
    if ($wantNvidia -and -not $SafeFsr) { $setupArgs['Dlss'] = $true }
    & (Join-Path $bin 'get-runtime.ps1') @setupArgs
    $missing = @($required | Where-Object { -not (Test-Path -LiteralPath (Join-Path $bin $_) -PathType Leaf) })
    if ($missing.Count -gt 0) { throw "Runtime setup incomplete: $($missing -join ', '). Try Play-FSR-Safe.cmd." }
}
$env:LARP_FG_BACKEND = $backend
if ($backend -in @('streamline','skodar','gimzzy')) { $env:LARP_STREAMLINE_DIR = Join-Path $bin 'streamline' }
if ($SafeFsr -or (-not $ManualFg -and $opt['fg_profile'] -eq 'auto')) {
    if ($SafeFsr -or $gpuClass -eq 'fsr' -or ($gpuClass -eq 'rtx20-30' -and -not $unlocker)) {
        $env:LARP_FRAME_GENERATOR = 'fsr'
        $env:LARP_UPSCALER = 'fsr'
        $env:LARP_FRAME_GENERATION = '2x'
        $env:LARP_UPSCALER_SCALE = 'balanced'
    } elseif ($gpuClass -in @('rtx20-30','rtx40-50')) {
        $env:LARP_FRAME_GENERATOR = 'dlss'
        $env:LARP_UPSCALER = 'dlss'
        $env:LARP_FRAME_GENERATION = '2x'
        $env:LARP_UPSCALER_SCALE = 'balanced'
        $env:LARP_REFLEX = 'on'
    }
}
$motionFlags = @{
    fg_camera_matrices = 'LARP_SKODAR_CAMERA'
    fg_camera_motion = 'LARP_SLFG_CAMERA'
    fg_dilated_motion = 'LARP_SLFG_DILATED'
    fg_jittered_motion = 'LARP_SLFG_JITTERED'
    fg_hudless = 'LARP_GIMZZY_HUDLESS'
}
foreach ($key in $motionFlags.Keys) {
    $value = $opt[$key]
    if ($value -notin @('auto','on','off','1','0')) { throw "Invalid $key : $value" }
    if ($value -ne 'auto') { Set-Item -Path ("env:" + $motionFlags[$key]) -Value $(if ($value -in @('on','1')) { '1' } else { '0' }) }
}
Write-Host "GPU profile: $gpuClass, backend: $backend, verified external unlocker: $([bool]$unlocker)" -ForegroundColor Cyan
if (Test-Path -LiteralPath (Join-Path $bin 'dlss\nvngx_dlss.dll')) { $env:LARP_DLSS_PATH = Join-Path $bin 'dlss' }
if (Test-Path -LiteralPath (Join-Path $bin 'fsr\amd_fidelityfx_loader_dx12.dll')) { $env:LARP_FSR_PATH = Join-Path $bin 'fsr' }
$env:LARP_SHADER_REPLACE = Join-Path $bin 'shader-replace'

if ($opt['dlss_preset'] -and $opt['dlss_preset'] -ne 'default') { $env:LARP_DLSS_PRESET = $opt['dlss_preset'].ToUpperInvariant() }
if ($opt['descriptor_stripes'] -and $opt['descriptor_stripes'] -ne 'default') { $env:LARP_DESCRIPTOR_STRIPES = $opt['descriptor_stripes'] }
if ($opt['frame_rate'] -and $opt['frame_rate'] -ne 'default') { $env:LARP_FRAME_RATE = $opt['frame_rate'] }
if ($opt['resolution'] -and $opt['resolution'] -ne 'default') { $env:LARP_RESOLUTION = $opt['resolution'] }
if ($opt['recording_threads'] -ne 'default') { $env:LARP_SUBRENDER_WORKERS = $opt['recording_threads'] }
if ($opt['pipeline_wait_ms'] -ne '0' -and $opt['pipeline_wait_ms'] -ne 'default') { $env:LARP_PIPELINE_WAIT_MS = $opt['pipeline_wait_ms'] }
if ($opt['pipeline_drop_ms'] -ne '0' -and $opt['pipeline_drop_ms'] -ne 'default') { $env:LARP_PIPELINE_DROP_MS = $opt['pipeline_drop_ms'] }
if ($opt['hot_pipelines'] -and $opt['hot_pipelines'] -ne 'default') { $env:LARP_HOT_PIPELINES = $opt['hot_pipelines'] }
if ($opt['bg_prewarm'] -and $opt['bg_prewarm'] -ne 'default') { $env:LARP_BG_PREWARM = $opt['bg_prewarm'] }
if ($opt['bg_prewarm_threads'] -and $opt['bg_prewarm_threads'] -ne 'default') { $env:LARP_BG_PREWARM_THREADS = $opt['bg_prewarm_threads'] }
if ($opt['quad_fallback'] -eq 'off') { $env:LARP_QUAD_FALLBACK = '0' }
if ($opt['patch_zen2'] -eq 'off') { $env:LARP_PATCH_ZEN2 = '0' }
if ($opt['reflex_sleep'] -eq 'off') { $env:LARP_REFLEX_SLEEP = '0' }
if ($opt['kept_mips_mb'] -and $opt['kept_mips_mb'] -ne 'default') { $env:LARP_KEPT_MIPS_MB = $opt['kept_mips_mb'] }
if ($Profile) { $env:LARP_CARD_TIMES = '1' }
if ($opt['audio_reverb'] -eq 'off') { $env:LARP_DSP_CONVOLVE = '0' }
if ($opt['audio_gain'] -ne 'default') { $env:LARP_DSP_GAIN = $opt['audio_gain'] }
if ($opt['audio_lock'] -eq 'on') { $env:LARP_AUDIO_LOCK = '1' }
if ($opt['display_mode'] -eq 'borderless') { $env:LARP_DISPLAY_MODE = 'borderless' }
if ($opt['vsync'] -eq 'on') { $env:LARP_VSYNC = '1' }
if ($opt['shader_wait'] -eq 'skip') { $env:LARP_PIPELINE_WAIT = '0' }
if ($opt['dualsense_triggers'] -eq 'on') { $env:LARP_DS_TRIGGERS = '1' }
if ($opt['no_vignette'] -eq 'on') { $env:LARP_NO_VIGNETTE = '1' }
if ($opt['no_aim_vignette'] -eq 'on') { $env:LARP_NO_AIM_VIGNETTE = '1' }
if ($opt['no_dark_edges'] -eq 'on') { $env:LARP_NO_SCREEN_GRADIENT = '1' }
if ($opt['no_screen_overlay'] -eq 'on') { $env:LARP_NO_SCREEN_OVERLAY = '1' }
if ($opt['no_lens_flare'] -eq 'on') { $env:LARP_NO_LENS_FLARE = '1' }
if ($opt['no_dof'] -eq 'on') { $env:LARP_NO_DOF = '1' }
if ($opt['nv_fast_float'] -eq 'off') { $env:LARP_NV_FAST_FLOAT = '0' }
if ($opt['memory_fast_fault'] -eq 'off') { $env:LARP_MEMORY_FAST_FAULT = '0' }
if ($opt['bvh_same_page'] -eq 'off') { $env:LARP_BVH_SAME_PAGE = '0' }
if ($opt['memory_waterfall'] -eq 'on') { $env:LARP_MEMORY_WATERFALL = '1' }
if ($opt['mesh_dynamic_counts'] -eq 'off') { $env:LARP_MESH_DYNAMIC_COUNTS = '0' }
if ($opt['opt_cfg_merge'] -eq 'off') { $env:LARP_OPT_CFG_MERGE = '0' }
if ($opt['copy_slabs'] -eq 'off') { $env:LARP_COPY_SLABS = '0'; $env:LARP_ONE_MAKER = '0' }
if ($opt['buffer_ahead'] -eq 'off') { $env:LARP_BUFFER_AHEAD = '0' }
if ($opt['memory_saver'] -eq 'off') { $env:LARP_MEMORY_SAVER = '0' }
if ($opt['wc_keep'] -eq 'off') { $env:LARP_WC_KEEP = '0' }
if ($opt['rt_struct_cache'] -eq 'on') {
    $env:LARP_RT_STRUCT_CACHE = '1'
    $env:LARP_RT_STRUCT_CACHE_MB = '128'
    $env:LARP_RT_STRUCT_CACHE_SECS = '45'
}
if ($opt['rt_fast_build'] -and $opt['rt_fast_build'] -ne 'off') { $env:LARP_RT_FAST_BUILD = $opt['rt_fast_build'] }
if ($opt['virtual_hud'] -eq 'on') { $env:LARP_EXPERIMENTAL_VIRTUAL_HUD = '1' }
if ($opt['f16_native'] -eq 'on') { $env:LARP_F16_NATIVE = '1' }
if ($opt['interp_high_half'] -eq 'on') { $env:LARP_INTERP_HIGH_HALF = '1' }
if ($opt['trainer'] -eq 'on') { $env:LARP_TRAINER = '1' }
$env:LARP_STALL_S = '5'

$logs = Join-Path $funkRoot 'logs'
New-Item -ItemType Directory -Force $env:LARP_CACHE_DIR, $env:LARP_DATA_DIR, $logs | Out-Null
$log = Join-Path $logs 'play-funk.log'

Set-Location $here
$args_ = @('run', "`"$title`"", '--execute')
if ($SeriesS) { $args_ += @('--console', 'series-s') }
if ($opt['stream_budget'] -ne 'default') { $args_ += @('--stream-budget', $opt['stream_budget']) }
$args_ += '--'
if (-not $Intro) { $args_ += '-skipToIIS' }

$exe = Join-Path $bin 'larp.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw "Executable not found at $exe" }

# Pre-flight read-only check for NVIDIA default 512 MiB shader heap (main cause of exit -2005270523 / 0x887A0005).
$nvHeapDefault = $false
try {
    $prevPref = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $nvOut = (& $exe nv-profile 2>&1) -join "`n"
    $ErrorActionPreference = $prevPref
    if ($LASTEXITCODE -eq 0 -and $nvOut -match 'not set \(the driver''s 512 MiB\)') {
        $nvHeapDefault = $true
    }
} catch {}

Write-Host 'FUNK RTX 20/30 Edition (Windows x64 beta)' -ForegroundColor Cyan
Write-Host "  game:       $title ($(if ($SeriesS) { 'Series S' } else { 'Series X' }))"
Write-Host "  display:    $($opt['resolution']) @ $($opt['frame_rate']) fps ($($opt['display_mode']), vsync=$($opt['vsync']))"
Write-Host "  cpu/fg:     cores=$($opt['cores']), rec_threads=$($opt['recording_threads']), fg=$(if ($env:LARP_FG_BACKEND) { $env:LARP_FG_BACKEND } else { 'ngx-builtin' }), wait=$($opt['pipeline_wait_ms'])ms/drop=$($opt['pipeline_drop_ms'])ms"
Write-Host "  cache:      $($env:LARP_CACHE_DIR)"
Write-Host "  saves/data: $($env:LARP_DATA_DIR)"
Write-Host "  log:        $log"
if ($nvHeapDefault) {
    Write-Host ''
    Write-Host '  WARNING: NVIDIA shader heap is still at the default 512 MiB!' -ForegroundColor Yellow
    Write-Host '  This commonly causes exit -2005270523 (0x887A0005 GPU Device Removed) after the loading screen.' -ForegroundColor Yellow
    Write-Host '  Run fix-nvidia-crash.cmd once (or change NVIDIA shader heap in F10) to raise it to 2048 MiB.' -ForegroundColor Yellow
}

$p = Start-Process -FilePath $exe -ArgumentList $args_ -NoNewWindow -PassThru `
    -RedirectStandardOutput $log -RedirectStandardError "$log.err"
$null = $p.Handle
$p.WaitForExit()
if (Test-Path -LiteralPath "$log.err") {
    Get-Content -LiteralPath "$log.err" | Add-Content -LiteralPath $log
    Remove-Item -LiteralPath "$log.err" -Force
}
Write-Host "exit $($p.ExitCode)"
if ($p.ExitCode -eq -2005270523 -or $p.ExitCode -eq -2005270522) {
    Write-Host ''
    Write-Host '====================================================================' -ForegroundColor Red
    Write-Host " GPU Device Removed / Hung (exit $($p.ExitCode) / 0x887A0005)" -ForegroundColor Red
    Write-Host '====================================================================' -ForegroundColor Red
    if ($nvHeapDefault) {
        Write-Host ' Your NVIDIA driver shader heap is still at 512 MiB.' -ForegroundColor Yellow
        Write-Host ' Fix: run fix-nvidia-crash.cmd (sets larp.exe nv-profile --mb 2048, or 1024 on 8 GB cards).' -ForegroundColor Yellow
    } else {
        Write-Host ' NVIDIA: run fix-nvidia-crash.cmd (larp.exe nv-profile --mb 2048, or 1024 on 8 GB cards).' -ForegroundColor Yellow
    }
    Write-Host ' 8-12 GB VRAM / AMD: try play-series-s.cmd and set stream_budget = 2500 in options.ini.' -ForegroundColor Yellow
    Write-Host " Log saved to: $log" -ForegroundColor Cyan
}
exit $p.ExitCode
