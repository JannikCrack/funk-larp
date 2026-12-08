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
