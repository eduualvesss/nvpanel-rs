# Contributing to nvpanel-rs

Thank you for your interest in contributing to `nvpanel-rs`. This guide covers the workspace layout, local verification commands, mock-driven development (no NVIDIA GPU required), and mandatory safety rules for hardware, display, and privilege-boundary changes.

## Workspace Map

| Crate | Path | Responsibility & Where to Work |
| --- | --- | --- |
| `nvpanel-core` | `crates/nvpanel-core` | Pure domain types, flat D-Bus contracts (`dbus_contract.rs`), validators, V/F curve math (`vf.rs`), CVT 1.2 & DisplayID 1.2 EDID builder (`cvt.rs`, `edid_builder.rs`), recovery guide, and log ring buffer. No I/O or `unsafe`. |
| `nvpanel-nvkms` | `crates/nvpanel-nvkms` | `bindgen` FFI bindings against vendored MIT NVKMS headers (`headers/nvidia-580.196.11/`), strict driver ABI lock (`abi.rs`), and `/dev/nvidia-modeset` ioctl client (`ioctl.rs`, `client.rs`). |
| `nvpanel-daemon` | `crates/nvpanel-daemon` | Privileged `systemd` daemon (`org.nvpanel.Daemon`): NVML/NvAPI hardware worker, 1s fan loop, Polkit fail-closed authorization, anti-bootloop watchdog, profile/lease stores, `login1` resume watcher, and DRM EDID override manager. |
| `nvpanel-kde` | `crates/nvpanel-kde` | Unprivileged user session agent (`org.nvpanel.Kde`): `kscreen-doctor` bridge, 15s display rollback, EDID reader, pure-Rust ICC v2.4 generator (`icc.rs`), NVKMS color controller, and DRM uevent/`login1` watchers. |
| `nvpanel-ui` | `crates/nvpanel-ui` | Unprivileged desktop UI in `iced 0.13` (`wgpu` + `tiny-skia`), strict `/proc/self/status` root guard, 10 views, pure-vector Canvas charts, and D-Bus IPC client. Never depends on hardware crates. |
| `nvpanel-cli` | `crates/nvpanel-cli` | Unprivileged pure D-Bus CLI (`nvpanel-cli`), per-game lease launcher (`nvpanel-run`), and offline read-only utilities (`cvt`, `gamescope`, `recovery-guide`). |
| `nvpanel-e2e` | `tests` | End-to-end integration test suite (`tests/tests/e2e_01..e2e_09`) using private `dbus-daemon` buses, fake Polkit/`kscreen-doctor` harnesses, real EDID fixtures, and `liblcms2`. |

## Local Setup & Verification

### Prerequisites

- Rust stable toolchain (Edition 2021) with `rustfmt` and `clippy`
- `clang` and `llvm-libs` / `libclang-dev` (required by `bindgen` in `nvpanel-nvkms`)
- `lld` (configured in `.cargo/config.toml`)
- `dbus` (`dbus-daemon`), `liblcms2` (`liblcms2.so.2`), `python3`, `ripgrep`, and `desktop-file-utils` (for full E2E tests and the CI gate script)

### Exact Verification Commands

Run the full CI gate locally before opening a pull request (this is the exact script executed in `.github/workflows/ci.yml`):

```bash
./scripts/ci-check.sh
```

Individual commands for fast iteration:

```bash
# Format check
cargo fmt --all -- --check

# Clippy with warnings denied across all targets
cargo clippy --workspace --all-targets -- -D warnings

# Run all unit, integration, and E2E tests (no GPU required)
cargo test --workspace --no-fail-fast

# Build Arch package without installing or using sudo
./install.sh --build-only
```

## Developing Without Target Hardware

You do not need an NVIDIA GPU, a specific driver version, or KDE Plasma 6 to contribute to most of `nvpanel-rs`. The full workspace test suite (400+ tests) runs completely headless on standard Linux machines (including GitHub Actions `ubuntu-latest`):

- **Pure logic (`nvpanel-core`, `nvpanel-cli/src/tools.rs`):** 100% pure Rust with zero hardware or D-Bus dependencies.
- **Daemon hardware mocks (`nvpanel-daemon`):** Implement or extend `GpuBackend` (`crates/nvpanel-daemon/src/hw/backend.rs`). For integration and E2E tests, `nvpanel-daemon` exposes `FaultInjectingBackend` behind the `--features test-backend` cargo feature (audited by CI so it is never linked into production binaries). See [docs/TESTING.md](docs/TESTING.md) for `FaultInjectingBackend` configuration, environment variables, and manual `#[ignore]` hardware smoke probe preconditions.
- **Display & color mocks (`nvpanel-kde`, `nvpanel-nvkms`):** Use `KScreenRunner` (`MockKScreenRunner`), `VibranceBackend` (`MockVibranceBackend`), and `NvkmsTransport` to test display mode switching, 15s rollback, ICC v2.4 generation, and NVKMS ioctl flows without touching `/dev/nvidia-modeset` or `kscreen-doctor`.
- **UI testing (`nvpanel-ui`):** Headless unit tests cover state transitions, `Message` handling, WCAG AA contrast, flat theme invariants, and `IpcClient::with_addresses` against private `dbus-daemon` instances. You can also launch the UI locally without `nvpanel-daemon` running (it degrades gracefully):
  ```bash
  NVPANEL_START_SCREEN=overview cargo run -p nvpanel-ui
  ```

## Safety Rules for Hardware & Display PRs

Pull requests touching FFI, NVML/NvAPI, V/F curves, fan control, EDID/KMS, D-Bus, or privilege boundaries must satisfy all of the following rules:

1. **Zero panicking primitives in production code:** `.unwrap()`, `.expect()`, `panic!()`, `todo!()`, `unimplemented!()`, and `unreachable!()` are forbidden outside `#[cfg(test)]` (enforced by `[workspace.lints.clippy]` and `scripts/ci-check.sh`).
2. **Strict privilege isolation:** `nvpanel-ui`, `nvpanel-cli`, and `nvpanel-run` must never run as root or depend on `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-nvkms`, `nvml-wrapper`, `libloading`, or `libc`. Every mutable method on `org.nvpanel.Daemon` must enforce fail-closed Polkit authorization.
3. **Flat D-Bus contracts:** Never use `Option<T>` or dynamic `zvariant::Value` (`v`) types on the IPC boundary. Any D-Bus signature change must update `crates/nvpanel-core/src/dbus_contract.rs` and pass `e2e_09_dbus_contract_golden`.
4. **Preserve the `zruntime` invariant:** `#[zbus::interface]` methods run on `zbus`'s executor without an active Tokio reactor. Never call `tokio::spawn`, `tokio::time::sleep`, `tokio::time::timeout`, or `tokio::process::Command::new` directly inside D-Bus handlers or helpers reachable from them; always route through an injected `tokio::runtime::Handle`.
5. **Strict NVKMS ABI lock:** Never copy `/proc/driver/nvidia/version` into `AllocDevice::versionString`. ABI version strings must always come from the compiled `NVKMS_HEADER_VERSION` constant.
6. **Atomic rollback and non-destructive CI:** Any hardware or display mutation must have a tested rollback path (mocked via `GpuBackend`, `KScreenRunner`, or `FaultInjectingBackend`). Hardware smoke tests that touch live devices must be marked `#[ignore]` and never run automatically in CI.
7. **Safety comments on `unsafe`:** Every `unsafe` block in production code must carry an explicit `// SAFETY:` comment explaining the upheld invariants.

## Issue Labels & PR Workflow

### Finding an Issue

- Start with [`good first issue`](https://github.com/eduualvesss/nvpanel-rs/labels/good%20first%20issue) and [`no-hardware-required`](https://github.com/eduualvesss/nvpanel-rs/labels/no-hardware-required) for self-contained tasks you can build and test without an NVIDIA GPU.
- Use effort labels (`size: S`, `size: M`, `size: L`) and area labels (`ui`, `cli`, `daemon`, `gpu-driver`, `wayland-compositor`, `packaging`, `architecture`, `scalability`) to filter by interest.
- If you want to test on untested hardware or a new Wayland compositor, check [`hardware-required`](https://github.com/eduualvesss/nvpanel-rs/labels/hardware-required) issues or file a Hardware Compatibility Report.

### Pull Request Workflow

1. Comment on the issue you plan to work on so effort is not duplicated.
2. Keep pull requests small and focused on one issue or logical slice.
3. Add or update unit/integration tests for any behavior change.
4. Run `./scripts/ci-check.sh` and verify all stages `[0/6]` through `[6/6]` pass with zero warnings.
5. Fill out `.github/PULL_REQUEST_TEMPLATE.md` accurately, clearly stating whether changes were verified with mocks only or on live hardware (including GPU, driver version, and compositor).
