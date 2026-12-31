# Issue #29: Expand FaultInjectingBackend mock presets for Turing/Ampere/Ada

- **Date**: 2026-12-30
- **Branch**: `feat/29-fault-injecting-backend-presets`
- **Issue**: `#29`

## Context

`FaultInjectingBackend` previously simulated only a single-fan Pascal GTX 1060 (`locked_clocks_supported: false`, `fan_count: 1`, `clock_domain_divisor: 2`), leaving multi-fan curve/fail-safe paths, locked clock application/rollback, and `1x` GPCCLK V/F curve paths under-tested in E2E runs.

## Changes

- `crates/nvpanel-daemon/src/hw/backend.rs`:
  - Added default-implemented `locked_max_clock_mhz`, `set_locked_max_clock_mhz`, and `reset_locked_clocks` methods on `GpuBackend`.
- `crates/nvpanel-daemon/src/hw/nvml.rs`:
  - Tracked `locked_max_clock_mhz` in `RealGpuBackend` and implemented `set_locked_max_clock_mhz` / `reset_locked_clocks` using `nvmlDeviceSetGpuLockedClocks` and `nvmlDeviceResetGpuLockedClocks`.
- `crates/nvpanel-daemon/src/hw/worker.rs`:
  - Wired `locked_max_clock_mhz` application/reset into `apply_profile_atomic` when `limits.locked_clocks_supported` is true, with full atomic rollback on error.
- `crates/nvpanel-daemon/src/hw/test_backend.rs`:
  - Added configurable presets (`pascal_gtx1060` default, `turing_rtx2060`, `ampere_rtx3080`, `ada_rtx4070`) and JSON overrides (`fan_count`, `locked_clocks_supported`, `vf_clock_divisor`, `temp_c`, `fail_locked_clocks`, `gpu_name`, `vram_total_mb`, `power_*_mw`).
  - Simulated per-fan manual/speed state across 1..4 fans, locked clocks, and 1x/2x V/F curve readings; exposed all fields in `state_dump_path` while preserving backward compatibility.
- `tests/src/lib.rs` & `tests/tests/e2e_10_modern_gpu_presets.rs`:
  - Extended `BackendFaultConfig` and `BackendStateDump`.
  - Added E2E test `ada_rtx4070_multifan_curve_locked_clocks_and_atomic_rollback` validating 3-fan curves, locked-clock setting and atomic rollback under injected failures, 3-fan fail-safe on telemetry errors, 1x V/F curve writes (15 MHz step), and stock reset.

## Verification

- `cargo test -p nvpanel-daemon --features test-backend test_backend`: 2 passed, 0 failed.
- `./scripts/ci-check.sh` (`[0/6]`..`[6/6]`, including `e2e_10_modern_gpu_presets` and `check_no_test_backend`): passed.
- Open Code Review (`ocr delegate`) against `origin/main`: 0 High/Medium findings.
