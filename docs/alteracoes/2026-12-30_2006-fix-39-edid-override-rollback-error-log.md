# Issue #39: Log explicit error when edid_override rollback fails after persistence failure

- **Date**: 2026-12-30
- **Branch**: `fix/39-edid-override-rollback-error-log`
- **Issue**: `#39`

## Root Cause

In `crates/nvpanel-daemon/src/edid_override.rs`, both `add_custom_mode` and `remove_custom_mode` discarded the `Result` of `reapply_or_reset_list(...)` with `let _ =` when rolling back the kernel `edid_override` after `save_persisted_modes` failed. If both disk persistence and kernel rollback failed, no diagnostic log was emitted to signal that the active kernel EDID override diverged from `/etc/nvpanel/edid-modes.conf`.

## Changes

- Added helper `rollback_kernel_after_persist_error` in `crates/nvpanel-daemon/src/edid_override.rs` that invokes `reapply_or_reset_list` and emits `tracing::error!` with `operation`, `output`, `persist_error`, and `rollback_error` when kernel rollback fails.
- Wired both `add_custom_mode` and `remove_custom_mode` to call `rollback_kernel_after_persist_error` on persistence failure while preserving the original `Err(err)` return value.
- Added unit tests:
  - `rollback_kernel_after_persist_error_logs_explicit_error_on_double_failure` (captures `tracing` output and verifies structured `ERROR` logging for both `add_custom_mode` and `remove_custom_mode` double failures).
  - `remove_custom_mode_rolls_back_kernel_when_persist_fails` (verifies `remove_custom_mode` restores the previous DisplayID override when persistence fails).

## Verification

- `cargo test -p nvpanel-daemon --lib edid_override`: 12 passed, 0 failed.
- `./scripts/ci-check.sh` (`[0/6]`..`[6/6]`): passed.
- Open Code Review (`ocr delegate`) against `origin/main`: 0 High/Medium findings.
