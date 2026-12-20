# nvpanel-rs

A native, open-source Rust control center for NVIDIA GPUs on KDE Plasma 6 (Wayland), replacing `nvidia-settings` with strict privilege isolation, safe GPU tuning, native color control (Digital Vibrance + ICC), display management, and temporary per-game profiles (`nvpanel-run`).

Primary validated target: Arch Linux / CachyOS (`linux-cachyos-lts`), KDE Plasma 6 (Wayland), NVIDIA GTX 1060 6GB (Pascal / GP106), and driver `580.196.11`.

## Architecture and Privilege Isolation

The project separates responsibilities across three process boundaries, communicating exclusively through flat D-Bus contracts (`zbus 6.7`, with no `Option<T>` or heterogeneous enums on the IPC boundary):

1. **`nvpanel-daemon` (root, `systemd` system service, `org.nvpanel.Daemon`)**
   - Controls NVML (`libnvidia-ml.so.1`) and NvAPI (`libnvidia-api.so.1`) on a dedicated hardware thread with a bounded queue (`sync_channel(64)`), priority for the 1s thermal tick (anti-starvation), and a `250ms` TTL read cache invalidated immediately on any mutation or resume.
   - Fail-closed Polkit authorization (`allow_any=no`, `allow_inactive=no`) with 3 actions:
     - `org.nvpanel.daemon.apply-profile` (`auth_admin_keep`)
     - `org.nvpanel.daemon.manage-profiles` (`auth_admin_keep`)
     - `org.nvpanel.daemon.acquire-lease` (`allow_active=yes`, restricted to profiles already saved under `/etc/nvpanel/profiles/`, with live VBIOS revalidation, anti-DoS limits, and real caller PID resolution via `GetConnectionUnixProcessID`).
   - Multi-fan curve control with hysteresis, 100% critical temperature override, and fail-safe activation after 3 consecutive temperature read failures.
   - Anti-bootloop watchdog (`/var/lib/nvpanel/applying.lock` managed by monotonic generation, `nvpanel.safe=1` kernel flag, dedicated `/etc/nvpanel/boot.toml` boot profile, and `ExecStopPost --reset` preserving the lock on crashes via `SERVICE_RESULT`).
   - Resilient watchers for `NameOwnerChanged` (lease cleanup after `SIGKILL`) and `org.freedesktop.login1` `PrepareForSleep(false)` (post-suspend reapplication).

2. **`nvpanel-kde` (unprivileged user, `systemd --user`, `org.nvpanel.Kde`)**
   - Bridge to `kscreen-doctor` via direct `execve` (no shell), with a 10s timeout (`kill_on_drop`), support for custom modes, SDR/HDR ICC calibration, and automatic 15-second display rollback (including on `SIGTERM`/`SIGINT`).
   - Rootless native Digital Vibrance control (`-1024..=1023`) over `/dev/nvidia-modeset` via `nvpanel-nvkms`, protected by a dual ABI lock against the compiled header version (`580.196.11`).
   - Pure-Rust ICC v2.4 profile generator (D50, sRGB Bradford matrix, TRC curves, and 3x256 u16 `vcgt` LUT) with atomic private persistence in XDG directories (no `/tmp` fallback).
   - Automatic debounced color reapplication (`800ms`) driven by `NETLINK_KOBJECT_UEVENT` (with `ENOBUFS` recovery) and `login1` `PrepareForSleep(false)`.

3. **`nvpanel-ui` (`iced 0.13`) and `nvpanel-cli` / `nvpanel-run` (unprivileged user)**
   - Never run as root (`nvpanel-ui` checks `/proc/self/status` on startup in fail-closed mode and aborts if UID/EUID is `0`) and do not directly depend on privileged or hardware crates (`nvpanel-daemon`, `nvpanel-kde`, `nvpanel-nvkms`, `nvml-wrapper`, `libloading`, `libc`; `libc` in both and `libloading` in `nvpanel-ui` via `iced`/`wgpu`/`wayland-sys` appear only transitively).
   - Flat dark-mode desktop UI with square corners (`border.radius = 0.0`), cached D-Bus connections with explicit timeouts, and independent degradation between `org.nvpanel.Daemon` and `org.nvpanel.Kde`.

## Workspace Layout

```text
nvpanel-rs/
├── crates/
│   ├── nvpanel-core/       # Flat D-Bus contracts, TOML schemas, and shared validators
│   ├── nvpanel-nvkms/      # bindgen bindings (MIT 580.196.11 headers) and NVKMS ioctl client
│   ├── nvpanel-daemon/     # Privileged service: NVML, NvAPI, fan curve, watchdog, Polkit, leases
│   ├── nvpanel-kde/        # Session agent: kscreen-doctor, 15s rollback, ICC v2.4, NVKMS, watchers
│   ├── nvpanel-ui/         # Unprivileged desktop UI in iced 0.13
│   └── nvpanel-cli/        # Pure D-Bus CLI (nvpanel-cli) and per-game launcher (nvpanel-run)
├── headers/nvidia-580.196.11/  # Minimal MIT subset from NVIDIA/open-gpu-kernel-modules
├── system/                 # systemd units, D-Bus policy, Polkit policy, udev rules, .desktop, and SVG icon
├── packaging/arch/         # Arch Linux / CachyOS packaging (PKGBUILD and nvpanel-rs.install)
├── scripts/                # Local CI gate (ci-check.sh) and header revendor script
└── docs/                   # Consolidated architecture (v2), project context, empirical runbook, and changelogs
```

## Roadmap Status

- [x] **Phase 0:** empirical hardware validation (GTX 1060 6GB + driver `580.196.11`), NvAPI `GPC2CLK -> GPCCLK` normalization, and core contracts in `nvpanel-core`.
- [x] **Phase 1 (1A + 1B):** `nvpanel-daemon` core engine, System D-Bus server, fail-closed Polkit authorization, anti-bootloop watchdog, pure D-Bus `nvpanel-cli`, and `nvpanel-run`.
- [x] **Phase 2 (2A + 2B + 2C):** `nvpanel-kde` session agent, 15s display rollback, `nvpanel-nvkms` (`580.196.11`, dual ABI lock), ICC v2.4 generator, and `login1`/DRM netlink watchers.
- [x] **Phase 3A + Hardening (Increments 8, 8.1, 8.2, and Pre-Phase 3B Check):** `nvpanel-ui` foundation (`Overview` and `Display & Color` tabs), real private `dbus-daemon` integration tests, full security/concurrency audit remediation, and WCAG AA refinement (`155 passed / 0 failed / 1 ignored`, 0 warnings).
- [x] **Phase 3B (Increment 9 + Pre-Phase 4 Gate):** `Performance` (Power Limit, offsets, fan curve editor, read-only V/F chart), `Profiles & Games` (profile CRUD, boot profile, leases, and `nvpanel-run` helpers), and `Diagnostics` tabs in `nvpanel-ui` with flat vector charts in `iced::widget::canvas` (`168 passed / 0 failed / 1 ignored`, 0 warnings).
- [x] **Phase 4 (Increment 10 - Automatable Scope):** deterministic CVT 1.2 / CVT-RB calculator (`nvpanel-core`, UI preview, and `nvpanel-cli cvt`), read-only bootloader recovery guide (`nvpanel-core`, `Diagnostics` card, and `nvpanel-cli recovery-guide`), read-only NvAPI smoke probe (`--ignored`), root `LICENSE`, `.desktop` entry, flat SVG icon, Arch/CachyOS packaging (`packaging/arch/PKGBUILD` + `nvpanel-rs.install`), 5-stage packaging validation in `scripts/ci-check.sh`, and empirical runbook `docs/VALIDACAO_EMPIRICA_FASE4.md` (`178 passed / 0 failed / 2 ignored`, 0 warnings).
- [x] **Final E2E Certification and Deep Automated Audit:** real private `dbus-daemon` E2E suites (`system` and `session`), concurrent burst tests (TTL cache, mutation invalidation, `color_lock`, `16`/`64` lease limits, and transactional rollback), Polkit/`login1`/`NameOwnerChanged` wire tests, subprocess tests (`nvpanel-cli`, `nvpanel-run`, non-root-safe `nvpanel-daemon --reset`), headless coverage of all 89 `Message::*` variants and pure chart/theme functions (`249 passed / 0 failed / 2 ignored` in both debug and release, 0 warnings, 3/3 `--release` anti-flake runs green, and zero partial entries in the inspection coverage inventory). Only tooling caveat: `cargo-llvm-cov` is not installed in the local environment.
- [ ] **Pre-Release Hands-On Hardware Checklist (`docs/VALIDACAO_EMPIRICA_FASE4.md`):** visual `vcgt` verification on KWin 6 (P1-1), real `S3`/`s2idle` suspend/resume verification on `nvpanel-daemon` (P1-2), and dedicated empirical V/F write validation on GTX 1060 (P1-3; `VF_WRITE_VALIDATED` remains `false`).

## Build and Runtime Requirements

- Rust Stable (Edition 2021)
- `clang` and `llvm` (for `bindgen` in `nvpanel-nvkms`)
- `dbus-daemon` (for private D-Bus integration tests)
- KDE Plasma 6 with `kscreen-doctor` (for display and ICC features)
- NVIDIA driver `580.196.11` with accessible `/dev/nvidia-modeset` (for native Digital Vibrance; if the driver version diverges, the agent degrades safely without crashing)

## Local Validation and Testing

The repository includes an automated 5-stage local CI gate in `scripts/ci-check.sh` that checks the `zruntime` invariant, link isolation for `nvpanel-ui`/`nvpanel-cli`, static validation of scripts/Arch packaging/`.desktop`/`.svg`, `clippy -D warnings`, and the full test suite without touching real hardware:

```fish
./scripts/ci-check.sh
```

To run the read-only hardware probes against `/dev/nvidia-modeset` and `libnvidia-api.so.1`:

```fish
cargo test -p nvpanel-nvkms -- --ignored --nocapture
cargo test -p nvpanel-daemon real_hardware_nvapi_vf_readonly_smoke_test -- --ignored --nocapture
```

To use the pure read-only CLI utilities (no D-Bus or system access required):

```fish
cargo run -p nvpanel-cli --bin nvpanel-cli -- cvt 1920 1080 180
cargo run -p nvpanel-cli --bin nvpanel-cli -- cvt 1920 1080 180 --timing full
cargo run -p nvpanel-cli --bin nvpanel-cli -- recovery-guide
```

## Development Usage (Without System Installation)

Start the `nvpanel-kde` session agent in one terminal:

```fish
cargo run -p nvpanel-kde
```

Inspect diagnostics, list outputs, adjust Digital Vibrance, or apply ICC calibration from another terminal:

```fish
cargo run -p nvpanel-cli --bin nvpanel-cli -- display diagnostics
cargo run -p nvpanel-cli --bin nvpanel-cli -- display list
cargo run -p nvpanel-cli --bin nvpanel-cli -- display set-vibrance DP-1 400
cargo run -p nvpanel-cli --bin nvpanel-cli -- display set-vibrance DP-1 0
cargo run -p nvpanel-cli --bin nvpanel-cli -- display calibrate DP-1 --gamma 1.05
cargo run -p nvpanel-cli --bin nvpanel-cli -- display calibrate DP-1 --reset
```

Launch the desktop UI `nvpanel-ui` (degrades gracefully if `nvpanel-daemon` is offline):

```fish
cargo run -p nvpanel-ui
```

Per-game execution with a temporary lease (e.g., Steam launch options when the daemon is running):

```text
nvpanel-run --profile <profile-name> -- %command%
```

## Safety and Hardware Notes

- **`VF_WRITE_VALIDATED`:** remains `false` at compile time until dedicated empirical V/F table write validation is completed on Pascal hardware.
- **NVKMS ABI Lock:** `nvpanel-nvkms` compares `/proc/driver/nvidia/version` against the compiled constant `NVKMS_HEADER_VERSION` (`580.196.11`) and never copies `/proc/driver/nvidia/version` into `AllocDevice::versionString`. When upgrading the NVIDIA driver, run `scripts/revendor-nvidia-headers.sh <version> <checkout>` and rebuild.
- **VRAM Offset Scale on Pascal:** `GpuProfile.mem_offset_mhz` stores the raw NVML API value (preserving `get == set` symmetry), where the effective MCLK delta is approximately `0.5x` on GDDR5/Pascal GPUs.

## Technical Documentation

- Consolidated architecture and threat model: `docs/arquitetura_nvpanel_rs_v2.md`
- Technical context and current status: `docs/CONTEXTO_PROJETO.md`
- Hands-on empirical validation and local packaging runbook: `docs/VALIDACAO_EMPIRICA_FASE4.md`
- Detailed increment history: `docs/alteracoes/`

## Licenses

- Project source code: MIT (`LICENSE`)
- NvAPI structs and IDs adapted from LACT: MIT (`LICENSE-LACT`)
- Vendored NVKMS headers from `NVIDIA/open-gpu-kernel-modules` (`580.196.11`): MIT (`LICENSE-NVIDIA-MIT`)
