# funk-larp — Smoothness & Hybrid-CPU Fork of `larp`

[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

**FUNK** is an open-source, community-merged fork of [`larp`](https://github.com/gamingwithhomie/larp) focused on **flat frame pacing, zero stutter, long-session memory stability, and modern hybrid/multi-core CPU utilization**.

> **Hardware note:** FUNK was built, tuned, and stress-tested on an **Intel Core Ultra 7 265KF (8 P-cores + 12 E-cores, no HT) + NVIDIA RTX 5070 Ti 16 GB + 32 GB DDR5**.
> Public releases are compiled with portable **`x86-64-v3`** (AVX2/FMA) and **auto-detect Intel Core i5/i7/i9, Core Ultra, and AMD Ryzen CPUs** out of the box — see the [CPU & GPU Guide](#cpu--gpu-guide) below!

**This repository and its releases contain NO game files, game code, or game assets.** You must supply your own copy of the game. Full upstream attribution is in [CREDITS.md](CREDITS.md).

---

## What's Inside FUNK

FUNK combines our custom pacing/CPU/GPU work with the measured winners of **`larp-dilih 1.2.3`**, **`GIMZZY v3.0.0`**, **`cnf-extras`**, **`Whiplash`**, and **`Darner`**:

### Frame Pacing & Stutter Elimination
- **Sub-ms hybrid frame pacer (`sleep_precise`)**: eliminates Windows timer-overshoot sawtooth (`28 ↔ 56 ms` swings).
- **Standing buffer copy slabs + buffer ahead** (`LARP_COPY_SLABS`, `LARP_ONE_MAKER`, `LARP_BUFFER_AHEAD` from `cnf-extras` / `larp-dilih 1.2.3`): small per-frame D3D12 buffer copies come from standing heaps and prepare ahead of draws.
- **Render/recording thread priority + Windows boost + FTZ/DAZ denormal flush** (`LARP_RECORD_SIDE`, `LARP_PRIORITY_BOOST=keep`, `LARP_DENORMALS=flush` from `GIMZZY v3` / `larp-dilih 1.2.3`): dramatically cuts `>50 ms` spikes and stops long-session audio/CPU drift.
- **Opt-in `reflex_sleep = off` (`LARP_REFLEX_SLEEP=0`)**: keeps Streamline DLSS Frame Generation + PCL markers active while eliminating pre-tick CPU bubbles.
- **Hot-set pipeline pre-warmer + quad-variant fallback + `pipeline_wait_ms=8` / `pipeline_drop_ms=500`**: turns brand-new mid-drive shader compiles into brief pop-in instead of multi-second freezes.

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
- **Opt-in GPU switches** in `options.ini`: `rt_struct_cache`, `f16_native`, `interp_high_half`.

---

## Quick Start (Release ZIP)

1. **Unzip** `funk-larp-v1.0.0-win64.zip` into its own folder (e.g. `C:\Games\funk-larp\`).
2. **Download official runtime DLLs:** double-click **`setup-runtime.cmd`** (downloads Microsoft-signed D3D12 Agility SDK, SHA-256-verified SDL3, AMD-signed FSR, and NVIDIA-signed DLSS directly from Microsoft / GitHub).
   - *Optional for RTX 40/50 Streamline MFG:* if you want NVIDIA Streamline Frame Generation (`fg_backend = streamline`), copy NVIDIA's `streamline\` folder (`sl.interposer.dll` + plugins) into `bin\streamline\`. Otherwise FUNK automatically uses built-in NGX DLSS Frame Generation!
3. **Launch:** double-click **`play-1440p.cmd`** (or **`play-1080p.cmd`** / **`play-4k.cmd`**). On first launch it will ask for the path to your game folder (`game_scarlett_master.exe`) and save it in `game-dir.txt`.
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
| **AMD Radeon (RX 6000 / 7000 / 9000)** | `memory_waterfall = on`, `dlss_preset = default` (uses FSR automatically) |

### Recommended `settings.ini` for Locked 40 × 2× (80 FPS) on RTX 5070 Ti / 4080+
Edit `%APPDATA%\funk-larp\data\7952987A\settings.ini` (or toggle live in the **F10** menu):
```ini
frame_rate = 40
upscaler = dlss
upscaler_mode = quality
frame_generation = 2x
bvh_quality = low
rt_directional_shadows = medium
rt_local_shadows = low
shadow_soft_shadows = low
```
*(Tip: on 32 GB RAM PCs, set your Windows pagefile to **16384–32768 MB** so commit limit reaches ~48 GB+ and Windows never trims active working sets.)*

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
