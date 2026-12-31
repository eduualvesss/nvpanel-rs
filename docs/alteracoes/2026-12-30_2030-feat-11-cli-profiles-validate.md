# Issue #11: Add offline nvpanel-cli profiles validate <path.toml> subcommand

- **Date**: 2026-12-30
- **Branch**: `feat/11-cli-profiles-validate`
- **Issue**: `#11`

## Context

`nvpanel-core` provides strict TOML parsing and validation via `GpuProfile::from_toml_str` and `GpuProfile::validate()`, but users and packagers had no offline CLI command to validate a profile TOML file before deploying it to `/etc/nvpanel/profiles/` or `/etc/nvpanel/boot.toml`.

## Changes

- `crates/nvpanel-cli/src/tools.rs`:
  - Added `ProfileValidateCliAction`, `parse_profile_validate_args`, `validate_profile_file` (with a 1 MiB read cap), `format_profile_validation_summary`, and `run_profiles_validate_command`.
  - Added unit tests covering CLI argument parsing, valid summary formatting, out-of-range fan speed, and forbidden `env_3d` keys.
- `crates/nvpanel-cli/src/main.rs`:
  - Routed `nvpanel-cli profiles validate <path.toml>` before `connect_daemon()` so validation runs 100% offline without D-Bus.
  - Updated CLI usage text.
- `crates/nvpanel-cli/tests/cli_subprocess.rs`:
  - Added subprocess test `cli_bin_profiles_validate_works_offline_for_valid_and_invalid_files` verifying exit 0 with an unreachable `DBUS_SYSTEM_BUS_ADDRESS` on valid files and non-zero exit with diagnostic stderr on broken TOML, forbidden `env_3d` keys, and missing arguments.

## Verification

- `./scripts/ci-check.sh` (`[0/6]`..`[6/6]`): passed.
- Open Code Review (`ocr delegate`) against `origin/main`: 0 High/Medium findings.
