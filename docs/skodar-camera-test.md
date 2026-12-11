# Skodar-compatible camera test (experimental)

This branch ports the camera input behavior of Dilih 1.2.4.2 (GPL-3.0-or-later) into FUNK's existing Streamline backend. It does not import Dilih's separate interposer/queue/swap-chain implementation. Only one Streamline instance is used. All other FUNK generators remain unchanged.

## RTX 3080 / Ampere

Use the existing FUNK release directory and back up bin/larp.exe. Replace it only with the Windows CI artifact from this branch after CI passes. Keep the existing runtime files, including the official NVIDIA Streamline DLLs under bin/streamline and the external Ampere-compatible MFGUnlocker if already installed and trusted. No DLLs are supplied by this patch. Native NVIDIA DLSS frame generation is not supported on Ampere; an external unlocker is required and not validated here.

In options.ini (replace existing entries, do not duplicate them):

```ini
fg_backend = skodar
mfg_unlocker = 1
frame_generation = 2x
frame_generator = dlss
reflex = on
```

Alternatively set LARP_FG_BACKEND=skodar and LARP_MFG_UNLOCKER=1 in the existing launcher environment. Do not select the literal frame_generator value skodar: this is a startup backend, not a new F10 generator enum. Restart the entire process after changes. Keep an upscaler active. Start with FSR if the external unlocker conflicts with DLSS Super Resolution.

Expected log: "Skodar-compatible mode: using shared Streamline backend with title-camera constants", "Streamline: valid title camera acquired for reprojection", then tagged inputs and DLSS Frame Generation switched. Verify the shown FPS and not merely the requested multiplier. If the camera is invalid or absent, the new path does not generate a frame. If Reflex or the runtime fails, diagnose the actual warning.

## A/B and rollback

Use the same scene, base resolution, upscaler and 2x FG. Compare camera rotation, reflections, object edges, HUD, loading, cuts and menus. Set LARP_SKODAR_CAMERA=0 for identity-matrix comparison or restore the original exe and settings. Do not merge until Windows CI and GPU runtime testing pass.

Known limitation: this is not a full independent Skodar backend or a new F10 item, and neither visual correctness nor RTX 3080 compatibility can be guaranteed by compilation.

## Recommended second experiment: Gimzzy 4.0.4-compatible profile

Because the supplied Gimzzy 4.0.4 Skodar uses static camera transforms and has a rotating input texture pool, and the tester reports no artifacts on the same RTX 3080, start with this profile:

```ini
fg_backend = gimzzy
mfg_unlocker = 1
frame_generation = 2x
frame_generator = dlss
reflex = on
```

Leave LARP_SKODAR_CAMERA and LARP_SLFG_MATRICES unset (or set to 0). If using the launcher environment directly, use LARP_FG_BACKEND=gimzzy. Use a clean restart. The existing external Ampere-compatible unlocker and Streamline runtime are still required; no third-party binaries are supplied. NVIDIA does not officially support DLSS-G on RTX 3080.

This profile shares FUNK's own Streamline transport and follows Gimzzy Skodar's identity reprojection, zero motion-vector-scale normalization, and default omission of HUD-less tagging. It additionally uses up to 12 depth/vector pairs, reusing a slot only when the pool owns the last Arc reference; it keeps at least eight tagged frames and skips allocations when saturated. This reduces overlapping resource writes but is not proof of GPU completion. It schedules a one-present restart after 90 consecutive presents without generated frames (after three attempts, 900 presents). It does not import Gimzzy's entire independent backend or its alternate command-list tagging path.

For an isolated A/B test in this mode: LARP_SKODAR_CAMERA=1 restores title camera transforms, LARP_GIMZZY_HUDLESS=1 enables HUD-less tagging, and LARP_SLFG_CAMERA/DILATED/JITTERED preserve the existing static-path flags. Change only one switch per test and restart. Use fg_backend=streamline or the stock exe for baseline.

Look for "Gimzzy-compatible FG: static camera, retained input pool and recovery watchdog" and "Streamline: DLSS Frame Generation switched", verify actual presented frames rather than the requested setting. If the pool-full warning appears or FG drops out, save play.log. Use the same scene, resolution, upscaler and 2x across comparisons. For HUD ghosting try the HUD-less override. This test profile is not a guarantee of artifact-free frames.
