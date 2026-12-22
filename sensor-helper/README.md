# Legacy Intel CPU Package reader (source only)

The base PC Buddy 1.2.1 installer does **not** install this reader, a scheduled task, or any driver. Normal remote-control functions work without a CPU sensor. On Windows the base app can read fresh measurements from a compatible external HWiNFO/MSI Afterburner monitor or an already configured legacy reader.

This directory documents the narrow, optional legacy provider for the explicitly checked Intel CPU family/model in `main.rs`. It is not a general Intel/AMD installer. The application will show no temperature for unavailable, stale or invalid readings. Do not grant the main network application administrative privileges. Board/ACPI readings are not substitutes for CPU Package.

## Building the legacy provider

1. Obtain `release_0_2_12.zip` from the [official PawnIO.Modules 0.2.12 release](https://github.com/namazso/PawnIO.Modules/releases/tag/0.2.12). The archive has 83,556 bytes and SHA-256 `09698897ce19b92f1043a2e322cfcf0b1fe823e0b576971b178a65244fb0af9d`.
2. From the verified archive select the single `IntelMSR.bin`. It must have 5,452 bytes and SHA-256 `30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12`. Place it in `sensor-helper/vendor/` for the local build only. Do not substitute an unsigned or modified module or relax Windows security.
3. Build from this directory using stable Rust with target `x86_64-pc-windows-gnu` and the matching Windows linker. This builds but does not install or run the reader:
   
   ```powershell
   rustc --edition 2021 --target x86_64-pc-windows-gnu main.rs -C opt-level=s -C panic=abort -C lto=fat -C codegen-units=1 -C strip=symbols -C target-feature=+crt-static -C link-self-contained=yes -o PocketPCRemoteSensor.exe
   ```

A self-built reader has its own binary digest. It does not become an official release or a trusted elevated executable by being built. Full CPU-driver rollout is not part of the 1.2.1 base package. The vendor driver/runtime is obtained separately from its publisher; no driver, private key or executable is checked in here.

## Redistribution

The precise matching [IntelMSR module source and includes](vendor/) are from upstream revision [40a95f0c812b09f78e05b2d5aa4614cbcef67b0a](https://github.com/namazso/PawnIO.Modules/tree/40a95f0c812b09f78e05b2d5aa4614cbcef67b0a). The upstream module was compiled with the Pawn compiler (64-bit cells and `-iinclude -C64 -;+ -(+ -p` options), as described in [the upstream build workflow](https://github.com/namazso/PawnIO.Modules/blob/40a95f0c812b09f78e05b2d5aa4614cbcef67b0a/.github/workflows/ci.yml). Source availability does not imply access to upstream signing keys. IntelMSR.p and registry.inc: LGPL-2.1-or-later; other included headers declare 0BSD. Original author notices have been preserved. See [COPYING](vendor/COPYING) and [THIRD_PARTY](../THIRD_PARTY.md).
