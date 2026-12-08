# FUNK RTX 20/30 Edition — v1.3.1-ampere-beta.1

**Experimental prerelease.** An independent community fork of funkyraptorzz/funk-larp v1.3.1, aimed at Turing (RTX 20) and Ampere (RTX 30). Not affiliated with or endorsed by NVIDIA, Rockstar Games, Take-Two, Microsoft or upstream developers. No game files/assets are provided. Use only your own legally acquired files. Back up saves.

## Quick start

1. Download `FUNK-RTX20-30-v1.3.1-beta.1-win64.zip` from this repository's Releases and extract to a writable folder.
2. Run `Play.cmd` (or an existing resolution-specific play command). Select your own game folder once. On RTX 20/30, accept the optional one-time official MFG-Unlocker setup if you want experimental DLSS FG. The launcher fetches the pinned version and required official runtimes automatically; no manual DLL placement or INI editing is needed. Internet is required for first setup. The original runtime installer may offer an optional shader-heap change; approval is not mandatory.
3. Auto mode selects 2x FG on detected RTX 20/30/40/50 or Radeon/Arc. RTX 20/30 with the verified external mod uses our Gimzzy-compatible Streamline mode; RTX 20/30 without it uses native FSR FG. Known RTX 40/50 use native DLSS FG, with no external mod by default. Other/ambiguous GPUs keep stock frame-generator choices. Detection is best effort.
4. Use `Play-FSR-Safe.cmd` for FSR 2x without the external unlocker. Use `Play-Manual.cmd` to leave FG/upscaler choices to F10 while retaining the selected startup backend. Automatic mode fixes the startup FG multiplier and upscaler settings; manual mode permits experiments such as 3x–6x. Delete `mfg-consent.txt` to change your first-run consent choice. If an unknown pre-existing DLL is present, the installer refuses to overwrite it.

## What's changed

- Base: original FUNK 1.3.1 distribution, upstream scripts and shader replacements, with a freshly compiled fork executable.
- `gimzzy`: shared Streamline backend with static camera reprojection by default, Gimzzy-inspired zero-scale normalization, optional HUD-less color (off by default), an ownership-checked pool of up to 12 depth/motion-vector pairs, at least eight retained presents, and a bounded recovery watchdog (90 presents without additional frames; 900 after three tries). The pool's Arc checks reduce premature reuse; they are not a GPU fence guarantee.
- `skodar`: alternative Dilih-inspired true title-camera reprojection using current/previous View transforms, axes and reset logic. A/B flags keep the previous static-camera path available.
- `ngx` and `streamline`: original backend choices retained. Our experimental modes share FUNK's existing Streamline transport; they are NOT full copies of the independent Skodar backends and are not separate F10 generators.
- New launcher/config support for automatic GPU profiles, explicit backend selection, verified optional external unlocker installation, first-run official runtime setup, safe FSR and manual-FG entry points.
- `fg_camera_matrices`, `fg_camera_motion`, `fg_dilated_motion`, `fg_jittered_motion` and `fg_hudless` in options.ini accept auto/on/off. The new-look F10 menu (switch Menu Style from Classic to New) has corresponding restart-based choices under Frames > Experimental FG metadata. An explicit options.ini override takes priority over saved menu values. Backend choice is fixed by the launcher and is changed in options.ini. The community's suggested dilated+jittered override is experimental, not enabled by default.
- CI builds and tests the Windows executable, validates launcher syntax/GPU classification, assembles the ZIP using a SHA256-pinned upstream v1.3.1 package, exports corresponding source and SHA256 checksums, and is configured to publish a GitHub prerelease only after successful tests and packaging.

## Testing status and limits

The previous code build (#19, da9154e) passed automated Windows CI and ran on one RTX 3080 12 GB with the tester's locally installed external MFGUnlocker. Higher multipliers showed more artifacts. DLSS FG on RTX 20/30 is not officially supported by NVIDIA. Other GPUs, the pinned external version and the new first-run installation flow have not been independently GPU-tested. No claim of artifact-free frames, better performance than Gimzzy, or universal compatibility is made. Automated CI tests do not validate visual results. Report issues with GPU/driver, backend, multiplier, upscaler, and a privacy-reviewed play-funk.log.

## Thanks

- **funkyraptorzz and FUNK contributors** — original FUNK v1.3.1 code, launcher, performance fixes, runtime setup and packaging foundation.
- **LarpCity / larpcity/larp and its contributors**, and **Marvisak / VIctory** — upstream compatibility layer and graphics work.
- **RicerBoy / DropItLikeItsHot (larp-dilih 1.2.4.2)** and contributors — Skodar/title-camera reprojection reference; **TrustNo1 / Darner** — earlier Streamline driver inspiration.
- **GIMZZY and contributors (GIMZZY Larp V4.0.4)** — static-camera alternative, input ring/retention, motion-vector flags and recovery reference.
- **The community author(s) of Skodar-Camera-Reprojection.md** — camera-reprojection diagnosis and porting guide; the supplied document did not identify its author.
- **ashvx and NEVAR** — community discussion/screenshot pointing out dilated/jittered motion flags; not a verified fix for this fork.
- **dashdogy (Michael Robles) and MFG-Unlocker contributors** — external unlocker, downloaded separately by the launcher from its original release, with integrity checks. Its original project code is MIT; embedded Intel XeSS data and other third-party components have their own terms.
- **All contributors credited in CREDITS.md**, which retains the upstream attributions.

## Third-party software

FUNK source: GPL-3.0-or-later, see LICENSE and CREDITS.md. The external MFG DLL is not in this ZIP. It is optionally obtained directly from the pinned official [MFG-Unlocker v1.7.3 release](https://github.com/dashdogy/MFG-Unlocker/releases/tag/v1.7.3) after consent. See its [license](https://github.com/dashdogy/MFG-Unlocker/blob/v1.7.3/LICENSE) and [NOTICE](https://github.com/dashdogy/MFG-Unlocker/blob/v1.7.3/NOTICE.md). Checksums verify integrity against the identified upstream release, not safety or endorsement. The standard FUNK runtime installer fetches official Microsoft, SDL, AMD and NVIDIA components under their respective licenses; they are not redistributed here. No game files are included.
