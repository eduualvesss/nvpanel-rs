# Testing Guide

This guide covers headless unit and E2E testing, fault injection with `FaultInjectingBackend`, and manual `#[ignore]` live hardware smoke probes in `nvpanel-rs`.

For general contributor setup, verification commands, and mandatory hardware/privilege safety rules, see [CONTRIBUTING.md](../CONTRIBUTING.md).

## 1. Headless Unit, E2E, and CI Gate

Run the local CI gate (formatting, zruntime invariants, static hygiene, UI/CLI dependency isolation, packaging validation, clippy, production build audit ensuring `test-backend` is absent, isolated E2E daemon build, and workspace tests):

```bash
./scripts/ci-check.sh
```

The E2E harness lives in `tests/src/lib.rs` and uses private `dbus-daemon` instances (`PrivateDbus`), temporary directories (`TempDir`), and managed child processes (`ManagedChild`) that clean up on `Drop`. It avoids `unwrap()`, `expect()`, `panic!()`, `todo!()`, `unimplemented!()`, and blind `sleep` calls (waiting via `wait_until` / `wait_until_sync`).

To build the isolated E2E daemon binary manually and point tests at it:

```bash
cargo build -p nvpanel-daemon --features test-backend --target-dir target/e2e-test-daemon
export NVPANEL_TEST_DAEMON_BIN="$PWD/target/e2e-test-daemon/debug/nvpanel-daemon"
cargo test --workspace --no-fail-fast
```

## 2. Fault Injection (`FaultInjectingBackend`)

`FaultInjectingBackend` (`crates/nvpanel-daemon/src/hw/test_backend.rs`) is an in-memory fake GPU backend (GTX 1060 6GB profile) compiled exclusively behind `--features test-backend`. Production binaries are audited by `scripts/ci-check.sh` to ensure neither `NVPANEL_TEST_BACKEND_ACTIVE` nor `FaultInjectingBackend` is linked in.

### Environment Variables

- `NVPANEL_TEST_USE_FAKE_HW`: Set to `1` to enable `FaultInjectingBackend` in a `test-backend`-enabled build (checked in `crates/nvpanel-daemon/src/main.rs`).
- `NVPANEL_TEST_BACKEND_CONFIG`: Path to a JSON configuration file. Setting this to a non-empty path also activates `FaultInjectingBackend` even without `NVPANEL_TEST_USE_FAKE_HW=1`. The file is reloaded on every backend call.
- `NVPANEL_TEST_DAEMON_BIN`: Overrides the daemon binary path resolved by `resolve_test_daemon_bin()` in `tests/src/lib.rs`.
- `NVPANEL_TEST_LOCK_PATH`: Overrides the lock file path in `--reset` mode (`run_reset_mode()`).
- `NVPANEL_TEST_SKIP_HW_RESET`: When non-root in `--reset` mode, set to `1` to skip hardware reset.

### JSON Configuration Fields

All boolean flags default to `false`. Setting a flag to `true` injects an error on the corresponding operation:

| Field | Type | Default | Effect |
| --- | --- | --- | --- |
| `fail_power_limit` | `bool` | `false` | Fails `set_power_limit_mw` with `HwError::Nvml`. |
| `fail_core_offset` | `bool` | `false` | Fails `set_core_offset_mhz` with `HwError::Nvml`. |
| `fail_mem_offset` | `bool` | `false` | Fails `set_mem_offset_mhz` with `HwError::Nvml`. |
| `fail_fan_manual` | `bool` | `false` | Fails `set_fan_manual` with `HwError::Nvml`. |
| `fail_fan_auto` | `bool` | `false` | Fails `set_fan_auto` with `HwError::Nvml`. |
| `fail_restore_snapshot` | `bool` | `false` | Fails `restore_snapshot` with `HwError::Nvml`, and when combined with `fail_vf_write`, causes `apply_vf_point_offsets` to return `NvApiError::RollbackFailed`. |
| `fail_telemetry` | `bool` | `false` | Fails `read_telemetry` with `HwError::Nvml`. |
| `fail_vf_write` | `bool` | `false` | Fails `apply_vf_point_offsets` with `NvApiError::ApiStatus` (status `-137`), or `NvApiError::RollbackFailed` when `fail_restore_snapshot` is also `true`. |
| `state_dump_path` | `string` | unset | Writes an atomic pretty-printed JSON state dump after initialization and after each recorded operation. |

The state dump contains: `power_limit_mw`, `core_offset_mhz`, `mem_offset_mhz`, `fan_manual`, `fan_speed_percent`, `temp_c`, `vf_offsets_khz`, and `ops_history` (capped at the last 200 entries).

Example JSON config:

```json
{
  "fail_vf_write": true,
  "fail_restore_snapshot": false,
  "state_dump_path": "/tmp/nvpanel-fault-state.json"
}
```

## 3. Manual `#[ignore]` Hardware Smoke Probes

The workspace contains 3 `#[ignore]` tests that talk to real NVIDIA hardware. Never run them in CI or headless environments.

### 3.1 NVKMS Read-Only Probe

- Test: `real_hardware_readonly_probe_smoke_test` (`crates/nvpanel-nvkms/src/client.rs`)
- Purpose: Calls `NvkmsClient::probe()`, `NvkmsClient::open()`, and `list_displays()` against the real `/dev/nvidia-modeset` device and asserts at least one display output is returned.
- Safety preconditions: Real NVIDIA driver with accessible `/dev/nvidia-modeset`. Read-only; does not mutate display or GPU state.
- Command:

```bash
cargo test -p nvpanel-nvkms --lib real_hardware_readonly_probe_smoke_test -- --ignored --nocapture
```

### 3.2 NvAPI V/F Read-Only Probe

- Test: `real_hardware_nvapi_vf_readonly_smoke_test` (`crates/nvpanel-daemon/src/hw/nvapi.rs`)
- Purpose: Initializes `libnvidia-api.so.1` via `NvApi::new()`, reads the V/F curve with `read_vf_curve_with_reference()`, and checks that the clock domain divisor is `1` or `2` and that points are ordered with positive voltage/frequency values.
- Safety preconditions: Real NVIDIA GPU and `libnvidia-api.so.1` available. Asserts `VF_WRITE_VALIDATED` at compile time (currently `true` in `nvapi.rs`). Read-only; does not write V/F offsets.
- Command:

```bash
cargo test -p nvpanel-daemon --lib real_hardware_nvapi_vf_readonly_smoke_test -- --ignored --nocapture
```

### 3.3 NvAPI V/F Controlled Write-Safe Probe

- Test: `real_hardware_nvapi_vf_write_safe_smoke_test` (`crates/nvpanel-daemon/src/hw/nvapi.rs`)
- Purpose: Captures a byte-for-byte snapshot of `VfPointsGetControl` and initial `VfPointsGetStatus`, dynamically discovers one nominal bin step on the curve, applies a temporary delta at an intermediate safe point, verifies behavior, and immediately restores the original snapshot.
- Safety preconditions:
  - Must run as root (`EUID == 0`, checked via `/proc/self/status`).
  - `nvpanel-daemon.service` must be stopped and no `nvpanel-daemon` process may be running (checked via `systemctl is-active --quiet nvpanel-daemon.service` and `pgrep -x nvpanel-daemon`).
  - Asserts `VF_WRITE_VALIDATED` at compile time.
  - Use only on a real test GPU when you are prepared to inspect the printed diagnostics and restore defaults if anything fails unexpectedly.
- Command:

```bash
sudo systemctl stop nvpanel-daemon.service
sudo -E cargo test -p nvpanel-daemon --lib real_hardware_nvapi_vf_write_safe_smoke_test -- --ignored --nocapture
```
