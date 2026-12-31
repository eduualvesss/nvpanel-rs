# Versioning and Compatibility Policy

This document defines the persistence schema and D-Bus interface versioning guarantees for `nvpanel-rs`.

## 1. `GpuProfile` TOML Schema Versioning

- Profiles stored under `/etc/nvpanel/profiles/<name>.toml` and `/etc/nvpanel/boot.toml` include a top-level integer `schema_version` field (currently `CURRENT_PROFILE_SCHEMA_VERSION = 1`).
- **Backward compatibility (legacy files)**: Unversioned TOML files created before `schema_version` was introduced are treated as schema version `1` by `nvpanel_core::migrate_profile_toml()` and `GpuProfile::from_toml_str()`.
- **Forward safety (fail-closed)**: Files declaring `schema_version == 0`, negative/non-integer values, or `schema_version > CURRENT_PROFILE_SCHEMA_VERSION` fail closed with `CoreError::UnsupportedProfileSchemaVersion` (or `CoreError::TomlDeserialize`) rather than silently dropping unknown fields or writing corrupt state.
- **Sequential migrations**: When `CURRENT_PROFILE_SCHEMA_VERSION` increases (e.g. to `2`), `migrate_profile_toml()` runs ordered step-by-step table transforms (`v1 -> v2 -> ... -> current`) before deserializing and validating `GpuProfile`.
- **D-Bus wire separation**: `schema_version` is a TOML persistence envelope field (`VersionedProfileToml`), NOT a field on the `zvariant::Type` `GpuProfile` struct, preserving `v0.1.0` D-Bus wire compatibility.

## 2. D-Bus Interface Versioning (`org.nvpanel.Daemon` / `org.nvpanel.Kde`)

- The canonical contract is defined in `crates/nvpanel-core/src/dbus_contract.rs` (`DBUS_CONTRACT_VERSION = "0.1.0"`) and verified against live introspection in `tests/tests/e2e_09_dbus_contract_golden.rs`.
- All D-Bus payloads use flat `zvariant::Type` structs (no `Option<T>`, no heterogeneous enums, no dynamic `v` variants).
- Existing method signatures on `org.nvpanel.Daemon` and `org.nvpanel.Kde` must not be modified in place in a backward-incompatible way.
- Breaking IPC changes must be introduced on a versioned interface name (such as `org.nvpanel.Daemon2`) while keeping `org.nvpanel.Daemon` intact during the deprecation window, allowing clients to inspect `SystemDiagnostics.daemon_version` and D-Bus introspection XML cleanly.
