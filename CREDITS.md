# Credits & Attribution (funk-larp)

**funk-larp** is a modified fork of **larp**, released under the **GNU General Public License v3.0 or later** (`LICENSE`).
**No copyrighted game files, game code, or game assets are included in this repository or its releases.**

FUNK stands on the shoulders of an extraordinary open-source community. Every upstream project and contributor whose code or ideas are included is credited below:

## Upstream Base
- **VIctory** ([Marvisak/VIctory](https://github.com/Marvisak/VIctory)) — the original Xbox Series compatibility layer on Windows.
- **LarpCity (`larpcity/larp` v1.2.6-rc.1 + PRs #2811, #2095, #2586)** ([larpcity/larp](https://github.com/larpcity/larp)) — upstream base (`v1.2.5` + all 17 reviewed `v1.2.6-rc.1` fixes + approved `PR #2811` by `cafeoh` & `PoPoGH` fixing NVIDIA mesh-shader stale user-data flickering, approved `PR #2095` by `egemego` fixing RDNA2 ISA/`v_interp_*_f16` lowering, and `PR #2586` by `aptenstudio` & `janvitos` putting 10 tiled shadow + hair shadow shaders into `LanePairs`), D3D12.X translation, lock-free GPU hot paths (`regions`/`bufobj`/`finals`/`heapfeed`/`ownedslab`), sparse tile unmap ordering (`#2378`), enhanced barrier sync/access validation (`#2389`), Streamline FG history resets (`#590`), RT packed index buffer sizing (`#2282`), held fence ref safety (`#3033`), presenter-window Raw Input routing (`#2772`), tiered WDDM residency, 27% faster Wave32 shader translation (`#2233`), warm manifest & zero-copy pipeline catalog (`#1997`/`#2007`), 1024-pt real-FFT DSP convolution (`#1824`), cache-line coalesced texture detiling (`#1716`), full DualSense touchpad/trigger/lightbar/haptics suite, and all community stability/input fixes by all upstream contributors.

## Ported Community Forks & Patches (GPL-3.0-or-later)
- **larp-dilih (`DropItLikeItsHot` v1.2.3)** ([RicerBoy/DropItLikeItsHot](https://github.com/RicerBoy/DropItLikeItsHot)) — ParkerMcI and contributors:
  - Whole-wave shader rules for deferred lighting (`f0c91b4d2578f5bf`) and 64-lane RT local shadows trace (`eb9a057a81d18c42`), `OPT_PASSES`, and `LARP_SHADER_SAVE_ONLY` (community shadow patch via `nullpaste.org/rAgI_uV_eEkj`).
  - Verified runtime downloader `scripts/get-runtime.ps1` (PR #198 by `c0ldpiston`).
  - Curated & benchmarked ports of `GIMZZY v3`, `cnf-extras`, and `ZerefDragnee1l` DLSS NaN/Inf guard.
- **gimzzylarpv4** by **Gimzzy** (GPL-3.0-or-later), ported selectively:
  - NaN/Inf guards in the projected decal replacement shaders (`1f1fbd86759b3da2`, `b96880482a17f632`, `e4a9f58e3acfcf7b`, `c4183d3cbee28e8e`) and the final composite (`7c649c422f6208e4`), rebased onto `view_heap_layout.hlsli`.
  - The `WaveWide` rule for `CS_RTConstantCostShadowsTileClassificationNormalCones` (`0x2620618869072a85`, flat 16 px blocks in local shadows).
  - Lock-free after-call hook sites with a panic guard (`larp-loader` `after.rs`), Alt+Enter from a maximized window, premultiplied SDR UI over HDR10, run-copy DualSense haptics ring, XMA decoder FTZ/DAZ and "Pro Audio" MMCSS, `LARP_DRIVER_CACHE_TRIM` (opt-in).
  - The stuck weather and season fix (`LARP_WEATHER_FIX=1`, opt-in), from **sov87**'s `larp-weather-fix` (commit `4a675df`).
- **GIMZZY larp v3.0.0** (`COPYRIGHT-GIMZZY.txt`, GPL-3.0-or-later):
  - Thread priority preservation (`LARP_RECORD_SIDE`), Windows wake-up priority boost (`LARP_PRIORITY_BOOST=keep`), console FTZ/DAZ denormal float flushing (`LARP_DENORMALS=flush`), bulk E-core pool helper (`LARP_BULK_CORES`), and `LARP_FIRST_DRAW`.
  - Write-combined heap page retention (`LARP_WC_KEEP`), small-block heap retention (`LARP_HEAPL_KEEP`), `LARP_MEMORY_SAVER` (credited by GIMZZY to **StarRock**, GPL-3.0), and shared-mode WASAPI audio buffer sizing (`LARP_AUDIO_DEVICE_MS`).
  - Ray-tracing structure cache (`LARP_RT_STRUCT_CACHE`), native f16 shader narrowing (`LARP_F16_NATIVE`), 16-bit pixel interpolation high-half fix (`LARP_INTERP_HIGH_HALF`), DLSS-G motion flag overrides (`LARP_SLFG_CAMERA`, `LARP_SLFG_DILATED`, `LARP_SLFG_JITTERED`), and `LARP_CARD_RESERVE_MB`.
- **cnf-extras** (public GPL-3.0-or-later package):
  - Standing copy slabs (`LARP_COPY_SLABS`) and single-maker serialization (`LARP_ONE_MAKER`), buffer-ahead worker (`LARP_BUFFER_AHEAD`), heap-ahead worker (`LARP_HEAP_AHEAD`), timed/sliced card waits (`LARP_CARD_WAIT`), stall watchdog feeder (`LARP_FEED_ON_STALL`), view-finish guard (`LARP_VIEW_FINISH_GUARD`), and record-set overflow guard (`LARP_RECSET_GUARD`).
- **ZerefDragnee1l** — DLSS NGX NaN/Inf input sanitization guard (`3c88d8940`, `1fd05bbf0`).
- **Whiplash** — GPU shader optimization switches (`LARP_NV_FAST_FLOAT`, `LARP_MEMORY_FAST_FAULT`, `LARP_BVH_SAME_PAGE`, `LARP_MEMORY_WATERFALL`, `LARP_MESH_DYNAMIC_COUNTS`, `LARP_OPT_CFG_MERGE`).
- **Darner** ([TrustNo1/Darner](https://github.com/TrustNo1/Darner), PR #483 by `theforgotten669`, GPL-3.0) — zero-shader-recompile screen-effect strips (`LARP_NO_VIGNETTE`, `LARP_NO_SCREEN_GRADIENT`, `LARP_NO_SCREEN_OVERLAY`, `LARP_NO_DOF`) and `vi_patch` toggles.
- **Kelvaroq** — host physical RAM floor (`LARP_HOST_RAM_FLOOR_MB`).
- **aptenstudio** (`3782be1c2`), **hederbrian**, **smacket**, **eyyun**, **vanya890**, **ExzoTikStyle**, **P2xe1**, **Pavan Rikhi**, **sov87** — upstream fixes included in the `v1.2.3` base.

## FUNK Custom Engineering
- Hybrid topology scheduler (`cores = hybrid` / auto-promotion under `cores = fast` for `<14` P-thread Intel hybrid CPUs like Core Ultra 7 265KF / 285K while preserving `BindFast` on 16-P-thread Intel i9 & dual-CCD Ryzen 9 X3D and `Free` on uniform CPUs).
- Static load-time Zen 2 ISA patcher (`clzero`, `monitorx`/`mwaitx`, SSE4a `insertq` on non-AMD CPUs; automatic no-op on AMD Ryzen).
- Sub-millisecond hybrid sleep+spin frame pacer (`sleep_precise`) with `frame_rate` pacing floor (`30`/`40`/`60` Hz clamp fixing 40 FPS indoor fast-forward without speeding up cutscenes), `kernel::SetThreadPriority` → `placement` delegation + `recordside` non-clobbering thread-class preservation under hybrid P-core hints, controller + map/F10 cursor auto-hide & immediate capture sync (`WM_APP_SYNC_CURSOR`), opt-in RT & copy-queue tuning (`LARP_RT_FAST_BUILD`, `LARP_DIRECT_COPY_KB`, `LARP_EARLY_COPY_KICK`, split RT `cardzones` telemetry), expanded native Ultrawide presets (`2560x1080`, `3440x1440`, `3840x1600`, `5120x1440`), commit-guard recovery hysteresis, `mimalloc` commit purging, Blackwell decoupled BVH 16B loads (`LARP_BVH_VEC16`), opt-in `LARP_REFLEX_SLEEP=0`, startup gameplay hot-set pipeline pre-warmer, quad-variant fallback, `LARP_PIPELINE_DROP_MS`, live F10 color grading presets/sliders with Streamline HUD-less exclusion, and 5x/6x RTX 50-series MFG support.

## Third-Party Runtimes (Downloaded Separately via `setup-runtime.cmd`)
FUNK releases do not bundle unlicensed third-party binaries. `scripts/get-runtime.ps1` downloads official, signature/SHA-256-verified files directly from upstream:
- **Microsoft Direct3D 12 Agility SDK** (Microsoft Corporation, signed)
- **SDL 3** (libsdl.org, zlib license, SHA-256 pinned)
- **AMD FidelityFX SDK 2.4.0** (Advanced Micro Devices, signed & SHA-256 pinned)
- **NVIDIA DLSS SDK 310.9.16** (NVIDIA Corporation, signed & SHA-256 pinned)
- **mimalloc** (Microsoft, MIT license, compiled from crates.io)

## RTX 20/30 Edition additions (v1.3.1-ampere-beta.1)

The original FUNK credits above are preserved. Additional thanks to:

- [funkyraptorzz/funk-larp](https://github.com/funkyraptorzz/funk-larp/releases/tag/v1.3.1) and contributors: distribution and performance foundation.
- [RicerBoy/DropItLikeItsHot](https://github.com/RicerBoy/DropItLikeItsHot), larp-dilih 1.2.4.2, and its Skodar contributors: reference for current/previous camera transforms. Skodar's lineage includes TrustNo1/Darner's Streamline implementation.
- GIMZZY Larp V4.0.4 contributors: supplied GPL-3.0-or-later reference source; static camera reprojection, separate retained input textures, motion-vector metadata and recovery logic informed our independently adapted shared-Streamline mode. Not a complete Skodar port. See COPYRIGHT-GIMZZY.txt for the original reference notice.
- Community author(s) of the supplied Skodar-Camera-Reprojection.md: diagnostic guide (author not identified in the file). Thanks to ashvx and NEVAR for the dilated/jittered motion discussion. Their suggested toggle combination remains unverified here.
- [dashdogy/MFG-Unlocker](https://github.com/dashdogy/MFG-Unlocker) (Michael Robles and contributors): optional third-party v1.7.3 DLL, fetched directly from upstream only after consent, not bundled. Original code is MIT; [third-party notices](https://github.com/dashdogy/MFG-Unlocker/blob/v1.7.3/NOTICE.md) identify Intel-derived XeSS data and other components under separate terms. No redistribution rights for those data are assumed.

New code is part of this GPL-3.0-or-later fork. All upstream project authors remain credited; no claim of authorship of their original work is made.
