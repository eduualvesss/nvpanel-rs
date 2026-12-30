# Issue #31: Add schema_version and migration layer for GpuProfile TOML and D-Bus versioning policy

- **Date**: 2026-12-30
- **Branch**: `feat/31-profile-schema-version-migration`
- **Issue**: `#31`

## Context

`GpuProfile` TOML files previously had no `schema_version` header or migration pipeline, meaning future schema additions or renames could silently drop fields or break older installs. At the same time, adding a field directly to `GpuProfile` would alter its `zvariant::Type` D-Bus wire signature and break `v0.1.0` IPC compatibility.

## Changes

- `crates/nvpanel-core/src/lib.rs`:
  - Added `CURRENT_PROFILE_SCHEMA_VERSION = 1`, `LEGACY_PROFILE_SCHEMA_VERSION = 1`, `MigratedProfileToml`, `CoreError::UnsupportedProfileSchemaVersion`, and `migrate_profile_toml(input: &str)`.
  - Persists `schema_version = 1` via an internal TOML envelope (`VersionedProfileToml`) in `GpuProfile::to_toml_string()` without modifying the `GpuProfile` D-Bus wire signature.
  - Legacy unversioned TOML files migrate cleanly as `v1`; `schema_version == 0`, negative/non-integer values, and future versions (`> CURRENT_PROFILE_SCHEMA_VERSION`) fail closed with a descriptive `CoreError`.
  - Added unit tests for legacy migration, versioned roundtrip, and fail-closed rejection.
- `crates/nvpanel-core/src/dbus_contract.rs` & `docs/VERSIONING.md`:
  - Added `DBUS_CONTRACT_VERSION = "0.1.0"` and documented the TOML schema migration and D-Bus interface versioning policy.
- `crates/nvpanel-daemon/src/profiles.rs`:
  - Added integration unit test verifying `ProfileStore` loads legacy TOML, writes `schema_version = 1`, and rejects future schema versions.

## Verification

- `cargo test -p nvpanel-core` (78 unit + 6 fuzz tests) and `cargo test -p nvpanel-daemon --lib profiles` (4 tests): passed.
- `./scripts/ci-check.sh` (`[0/6]`..`[6/6]`, including `e2e_09_dbus_contract_golden`): passed.
- Open Code Review (`ocr delegate`) against `origin/main`: 0 High/Medium findings.
