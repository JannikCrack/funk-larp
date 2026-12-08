# FUNK RTX 20/30 Edition — community beta

Experimental independent fork of FUNK 1.3.1, aimed at RTX 20/30 (Turing/Ampere). Download the Windows ZIP from [Releases](https://github.com/JannikCrack/funk-larp/releases), extract and run **Play.cmd**. First run automatically sets up missing official runtimes and offers the optional official external MFG-Unlocker download on detected RTX 20/30; no manual DLL placement is required. No game files are included. **Use your own legally acquired files.** [Complete changes, installation, limitations and credits](CHANGELOG-AMPERE.md). [Full credits](CREDITS.md).

Previous fork code build #19 was tested on one RTX 3080; higher FG multipliers showed artifacts. The new distribution/automatic setup is a beta, not a guarantee of compatibility or artifact-free output. NVIDIA does not officially support DLSS FG on RTX 20/30. Safe FSR fallback is provided. Original upstream documentation follows.

---

# funk-larp — Smoothness & Hybrid-CPU Fork of `larp`

[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

**FUNK** is an open-source, community-merged fork of [`larp`](https://github.com/larpcity/larp) (rebased onto **LarpCity `v1.2.6-rc.1`**) focused on **flat frame pacing, zero stutter, rock-solid visuals, long-session memory stability, and modern hybrid/multi-core CPU utilization**.

> **Hardware note:** FUNK was built, tuned, and stress-tested on an **Intel Core Ultra 7 265KF (8 P-cores + 12 E-cores, no HT) + NVIDIA RTX 5070 Ti 16 GB + 32 GB DDR5**.
> Public releases are compiled with portable **`x86-64-v3`** (AVX2/FMA) and **auto-detect Intel Core i5/i7/i9, Core Ultra, and AMD Ryzen CPUs** out of the box — see the [CPU & GPU Guide](#cpu--gpu-guide) below!

**This repository and its releases contain NO game files, game code, or game assets.** You must supply your own copy of the game. Full upstream attribution is in [CREDITS.md](CREDITS.md).

---

## What's Inside FUNK

FUNK combines **LarpCity `v1.2.6-rc.1`** (100% of `v1.2.5` + all 17 reviewed `v1.2.6-rc.1` Cache: NONE fixes) with our custom pacing/CPU/GPU work and the measured winners of **`larp-dilih 1.2.3`**, **`GIMZZY v3.0.0`**, **`cnf-extras`**, **`Whiplash`**, and **`Darner`**:

### Frame Pacing & Stutter Elimination
- **Sub-ms hybrid frame pacer (`sleep_precise`) + 40 FPS indoor speed fix**: eliminates Windows timer-overshoot sawtooth (`28 ↔ 56 ms` swings) and clamps the frame pacer floor to the title's `frame_rate` setting (`30` / `40` / `60`) so 40 FPS mode never fast-forwards 1.5× in light indoor scenes (while preserving 30 FPS cutscenes).
- **Standing buffer copy slabs + shared owned-buffer heaps + buffer ahead** (`LARP_COPY_SLABS`, `LARP_ONE_MAKER`, `LARP_BUFFER_AHEAD` + upstream `ownedslab` `#1717`): small per-frame D3D12 buffer copies come from standing heaps and prepare ahead of draws.
- **Lock-free GPU hot paths & VRAM stability** (LarpCity `v1.2.4`): seqlock fast paths in `regions`/`bufobj`/`finals`, coalesced copy-queue feeds, tiered WDDM residency priorities to prevent VRAM eviction stalls, atomic-free indirect clamp shader, and immediate copy-fence signaling to overlap upload with prep.
- **27% faster Wave32 shader translation + warm manifest startup** (LarpCity `v1.2.4`): bit-exact translator speedup (`#2233`), zero-copy pipeline catalog parsing (`#1997`), warm manifest (`#2007`), and opt-in `LARP_KEEP_WORLD_LOAD` / `LARP_QUAD_PREWARM`.
- **Render/recording thread priority + Windows boost + FTZ/DAZ denormal flush** (`LARP_RECORD_SIDE`, `LARP_PRIORITY_BOOST=keep`, `LARP_DENORMALS=flush` from `GIMZZY v3` / `larp-dilih 1.2.3`): dramatically cuts `>50 ms` spikes and stops long-session audio/CPU drift (fixed `kernel::SetThreadPriority` shadowing + non-clobbering hybrid P-core hints so `render` and all 8 `recording` threads actually hold priority **12**).
- **Opt-in `reflex_sleep = off` (`LARP_REFLEX_SLEEP=0`)**: keeps Streamline DLSS Frame Generation + PCL markers active while eliminating pre-tick CPU bubbles.
- **Hot-set pipeline pre-warmer + quad-variant fallback (`pipeline_wait_ms=0` / `pipeline_drop_ms=0` in `v1.2.1`)**: pre-warms gameplay PSOs on startup and waits cleanly for rare late compiles instead of dropping one-time sky/hair/tree/car LOD draws.

### Controllers, Input & Stability (LarpCity `v1.2.5` + FUNK `v1.3.0`)
- **Controller & map mouse cursor fix (`v1.3.0`)**: in `Auto` mode, using a controller immediately hides the OS cursor and releases mouse capture so bumping your mouse never spins the camera; closing the world map or F10 menu hides/re-captures instantly without needing a mouse jiggle (click the game window anytime to hand back to KB+M).
- **Full PS5 DualSense suite**: capacitive touchpad support, touchpad → View mapping, live F10 adaptive trigger intensity (Strong/Medium/Weak/Off), and live F10 light bar & USB haptics controls.
- **Input & settings resilience**: presenter-window Raw Input routing (`#2772`), F10 close never wedges input on stick drift/held keys, multi-key movement binds in `controls.ini`, UTF-16/ANSI `settings.ini` never wipes, and Italian translation added.
- **Crash, hang & audio fixes**: held queue waits/signals retain fence refs (`#3033`), spatial audio COM fallback (`#3179`), empty/sampler descriptor null-view safety (`#2493`/`#3196`), global atom table frame-1 hang, panic-safe `LoaderLock`, `XAsyncGetStatus` race, `VIEW_FINISH_GUARD` infinite-loop guard, duplicate migrated save slot fix, and Opus flush audio fix.

### CPU & Memory Stability
- **Smart CPU topology placement (`cores = fast` auto-detect)**:
  - Automatically switches to **`hybrid`** on `<14` P-thread hybrid Intel CPUs (Core Ultra 265KF / 285K, 12700K, 13600K/14600K): keeps game threads unbound across all cores with soft P-core hints while pinning background workers (DirectStorage, COM reaper, blob writer, watchdog, XMA audio) onto E-cores.
  - Automatically uses **`BindFast`** on 16+ fast-thread CPUs (**Intel Core i9-12900K/13900K/14900K** and **Dual-CCD Ryzen 9 X3D**).
  - Automatically runs unbound (`free`) on uniform CPUs (**Ryzen 7 5800X3D / 7800X3D / 9800X3D**).
- **Static load-time Zen 2 ISA patcher** (`clzero`, `monitorx`/`mwaitx`, SSE4a `insertq`): eliminates `#UD` kernel traps on Intel CPUs; automatically skips on AMD CPUs that support them natively.
- **Long-session RAM & commit control**: `mimalloc` commit purging, `LARP_WC_KEEP` (64 MB write-combined page reuse), `LARP_MEMORY_SAVER` (5 s idle shadow release), and commit-guard recovery hysteresis.

### GPU, Ray Tracing & Visuals
- **NVIDIA 32-lane whole-wave shadow & lighting fix** (`larp-dilih 1.2.3`): fixes 8×4 blocky lighting and lamp shadows on NVIDIA cards, allowing `bvh_quality=low` + `shadow_soft_shadows=low` + `rt_local_shadows=low` + `rt_directional_shadows=medium` to look clean while freeing substantial GPU headroom.
- **Blackwell / NVIDIA shader tuning**: `LARP_BVH_VEC16` (16B BVH loads decoupled from AMD waterfall loops), `LARP_NV_FAST_FLOAT`, `LARP_MEMORY_FAST_FAULT`, `LARP_BVH_SAME_PAGE`, `LARP_MESH_DYNAMIC_COUNTS`, `LARP_OPT_CFG_MERGE`.
- **DLSS NaN/Inf guard** (`ZerefDragnee1l`): prevents pink/white blob glitches.
- **Zero-recompile screen-effect toggles** (vignette, aim vignette, dark edges, DoF) + live F10 color grading + RTX 50-series 2×–6× MFG & Streamline HUD-less exclusion.
- **Flicker-free Ray Tracing, Mesh Shaders & Geometry (`v1.3.0`)**:
  - **NVIDIA mesh-shader stale user-data fix** (`LarpCity PR #2811`, approved): works around an NVIDIA RTX 20–50 driver bug where mesh-shader pixel programs read stale user-data rows from older draws, fixing disappearing/flickering trees, popping props, and flashing black/white objects & textures.
  - **RDNA2 ISA & tiled shadow shader fixes** (`LarpCity PR #2095` & `PR #2586`): fixes `v_interp_*_f16` `omod`/`clamp`/high-half lowering, bitwise `abs`/`neg`, `v_cvt_rpi_i32_f32` rounding, `image_get_lod`, and puts all 10 tiled shadow + hair shadow shaders into exact `LanePairs` on 32-lane NVIDIA.
  - Full stock global `uav_barrier()` before and after `BuildRaytracingAccelerationStructure`, with `rt_fast_build = off` and experimental copy-queue flags opt-in only.
  - Upstream **LarpCity `v1.2.6-rc.1`** stability fixes: sparse tile unmaps ordered after copy-queue writes (`#2378`), enhanced barrier sync/access validation (`#2389`), Streamline FG reprojection/history resets (`#590`), lock-free readbacks seqlock fix (`#1774`), full block scan when sizing packed RT index buffers (`#2282`), held fence ref safety (`#3033`), and spatial audio COM fallback (`#3179`).
  - Complete `bin\shader-replace\` bundle (86 `.dxil` + 64 `.views` + 5 `.interface`) fixing reflective indoor floors and enabling full host DXR.
- **Opt-in Native Ultrawide & 16:10 Support**: native `2560x1600` / `2880x1800` / `3840x2400` (16:10) and `2560x1080` / `3440x1440` / `3840x1600` (21:9) / `5120x1440` (32:9) presets in F10 → Resolution, `options.ini`, and `play-ultrawide.cmd`, with automatic UI pool sizing, F10 HUD placement/scale, and opt-in `virtual_hud = on`.
- **Opt-in experiments** in `options.ini` / env: `rt_fast_build` (`off`/`tlas`/`dynamic`/`all`), `f16_native`, `interp_high_half`, `LARP_DIRECT_COPY_KB`, `LARP_EARLY_COPY_KICK`.

---

## Quick Start (Release ZIP)

1. **Unzip** `funk-larp-v1.3.0-win64.zip` into its own folder (e.g. `C:\Games\funk-larp\`).
   - *Migrating existing saves:* copy your `7952987A` folder into `%APPDATA%\funk-larp\data\7952987A\`.
   - *Upgrading from `v1.0.0` / `v1.1.0` / `v1.2.x`:* **replace your entire `bin\` folder (including `bin\shader-replace\`) and update `options.ini`** so `pipeline_wait_ms = 0`, `pipeline_drop_ms = 0`, `rt_fast_build = off`, and `memory_waterfall = off`. Your saves & shader cache carry over automatically!
2. **Download official runtime DLLs & apply NVIDIA crash fix:** double-click **`setup-runtime.cmd`** (downloads Microsoft-signed D3D12 Agility SDK, SHA-256-verified SDL3, AMD-signed FSR, and NVIDIA-signed DLSS directly from Microsoft / GitHub, and offers to raise NVIDIA's shader heap from 512 MiB to 2048/1024 MiB so you don't hit `exit -2005270523` / `0x887A0005` crashes after the loading screen).
   - *NVIDIA `0x887A0005` (`-2005270523`) crash fix:* if you skipped the prompt during setup or upgraded from an older version, double-click **`fix-nvidia-crash.cmd`** once (sets `bin\larp.exe nv-profile --mb 2048`, or `1024` on 8–10 GB cards). You can also check/change it live in **F10**.
   - *Optional for RTX 40/50 Streamline MFG:* if you want NVIDIA Streamline Frame Generation (`fg_backend = streamline`), copy NVIDIA's `streamline\` folder (`sl.interposer.dll` + plugins) into `bin\streamline\`. Otherwise FUNK automatically uses built-in NGX DLSS Frame Generation!
3. **Launch:** double-click **`play-1440p.cmd`** (or **`play-1080p.cmd`** / **`play-4k.cmd`** / **`play-ultrawide.cmd`** for 3440×1440, or **`play-series-s.cmd`** on 8–12 GB GPUs). On first launch it will ask for the path to your game folder (`game_scarlett_master.exe`) and save it in `game-dir.txt`.
   - **Screen tearing without Frame Gen:** set `vsync = on` in `options.ini` (`off` by default for lowest latency with G-SYNC / Frame Gen).
   - **8–12 GB GPUs hitting `0x887A0005`:** use **`play-series-s.cmd`** and set `stream_budget = 2500` in `options.ini`.
   - **Intel i9 (12900K/13900K/14900K) & AMD Ryzen users:** you can use the same `play-1440p.cmd` / `play-1080p.cmd` — `cores = fast` auto-detects your CPU! Dedicated **`play-i9-ryzen.cmd`** and **`play-hybrid-ultra.cmd`** launchers are also included if you want to override placement explicitly.

---

## CPU & GPU Guide

| Your Hardware | Recommended `options.ini` settings |
|---|---|
| **Intel Core Ultra 7/9 (265KF / 285K)** | `cores = hybrid` (or `fast` — auto-selects `hybrid`), `recording_threads = 8` |
| **Intel Core i9 (12900K / 13900K / 14900K)** | `cores = fast` (pins game to 16 P-threads), `recording_threads = 8` (or `5` if testing stock async compute) |
| **AMD Ryzen 7 (5800X3D / 7800X3D / 9800X3D)** | `cores = fast` (auto-runs `free`), `recording_threads = 8` |
| **AMD Ryzen 9 X3D (7950X3D / 9950X3D)** | `cores = fast` (auto-pins game to 3D V-Cache CCD), `recording_threads = 8` |
| **RTX 5070 Ti / 5080 / 5090 / 4080 / 4090 (16 GB+)** | `kept_mips_mb = 2048`, `memory_waterfall = off`, `reflex_sleep = off` |
| **8–12 GB GPUs (RTX 3070 / 4060 / 4070 / RX 6700)** | `kept_mips_mb = 512` (default) |
| **AMD Radeon (RX 6000 / 7000 / 9000)** | `memory_waterfall = off` (default — avoids RX 9070 XT `amdxc64.dll` compile crashes), `dlss_preset = default` (uses FSR automatically) |

### Recommended `settings.ini` for Locked 40 × 2× (80 FPS) on RTX 5070 Ti / 4080+
Edit `%APPDATA%\funk-larp\data\7952987A\settings.ini` (or toggle live in the **F10** menu):
```ini
frame_rate = 40
upscaler = dlss
upscaler_mode = quality
frame_generation = 2x
rt_directional_shadows = default
rt_local_shadows = low
```
*(Keep `rt_directional_shadows` / **Ray-traced sun shadows** on `default` or `low` so backlit hair stays normal instead of glowing. On 32 GB RAM PCs, set your Windows pagefile to **16384–32768 MB** so commit limit reaches ~48 GB+ and Windows never trims active working sets.)*

---

## Building From Source & Verifying Releases

Anyone can inspect the code and compile FUNK from scratch (Rust 1.94+ / MSVC toolchain):

```powershell
git clone https://github.com/funkyraptorzz/funk-larp.git
cd funk-larp
# Portable build (works on any AVX2 Intel/AMD CPU):
$env:RUSTFLAGS = '-C target-cpu=x86-64-v3'
cargo build --release --bin larp
# Or native build tuned for your exact CPU:
$env:RUSTFLAGS = '-C target-cpu=native'
cargo build --release --bin larp
```

Check `SHA256SUMS.txt` on the Releases page to verify every binary and zip before running:
```powershell
Get-FileHash .\bin\larp.exe -Algorithm SHA256
```

---

## License
GNU General Public License v3.0 or later — see [LICENSE](LICENSE) and [CREDITS.md](CREDITS.md).
