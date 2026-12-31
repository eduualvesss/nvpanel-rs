# Issue #8: Architecture-aware VRAM offset note in Clocks & Power view

- **Date**: 2026-12-30
- **Branch**: `fix/8-architecture-aware-vram-offset-note`
- **Issue**: `#8`

## Root Cause

`crates/nvpanel-ui/src/views/clocks_power.rs` unconditionally rendered a hardcoded `"Nota Pascal/GDDR5: NVML aplica valor bruto (~0.5x efetivo em MCLK real)."` caption regardless of the detected GPU architecture, which is inaccurate on Turing, Ampere, Ada, and Blackwell GPUs using GDDR6/GDDR6X/GDDR7.

## Changes

- Added `is_maxwell_or_pascal_gddr5_gpu` and `vram_offset_caption` helpers in `crates/nvpanel-ui/src/views/clocks_power.rs`.
- Kept the GDDR5 `~0.5x` MCLK hint for GTX 900/1000 series and Titan X/Xp GPUs, while displaying an architecture-neutral NVML effective-rate offset caption for GTX 16-series, RTX 20/30/40/50, and unknown/offline GPUs.
- Added unit tests covering Maxwell/Pascal and Turing/Ampere/Ada/Blackwell/unknown GPU names.

## Verification

- `./scripts/ci-check.sh` (`[0/6]`..`[6/6]`): passed.
- Open Code Review (`ocr delegate`) against `origin/main`: 0 High/Medium findings.
