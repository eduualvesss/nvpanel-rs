# Issue #16: Clarify ThreeDScope::Global read-only scope in Manage 3D view

- **Date**: 2026-12-30
- **Branch**: `fix/16-manage-3d-global-scope-clarity`
- **Issue**: `#16`

## Root Cause

The Manage 3D screen (`crates/nvpanel-ui/src/views/manage_3d.rs`) displayed interactive `pick_list` selectors under `ThreeDScope::Global` ("Configuracoes Globais"), which could lead users to assume `nvpanel-rs` modifies system-wide Wayland/X11 environment files (`/etc/environment` or `~/.profile`). In addition, switching from `ThreeDScope::Program` back to `ThreeDScope::Global` did not clear `applied.three_d.env_3d` or `staged.three_d.env_3d`, allowing a loaded program profile's 3D variables to linger in Global scope.

## Changes

- `crates/nvpanel-ui/src/views/manage_3d.rs`:
  - Added `three_d_scope_banner` and `is_three_d_table_editable` pure helpers.
  - Added a non-dismissible scope banner on Manage 3D explicitly stating that `nvpanel-rs` never modifies `/etc/environment`, `~/.profile`, or global Wayland/X11 session variables, and that `env_3d` overrides apply strictly per-profile via `nvpanel-run --profile <name> -- <cmd>`, with a direct button to switch to Program scope.
  - Rendered `ThreeDScope::Global` (and unloaded `ThreeDScope::Program`) table values as read-only monospace labels while keeping row selection for inspecting option documentation.
  - Added unit tests for Global and Program scope banner/editability invariants.
- `crates/nvpanel-ui/src/app/update_profiles.rs`:
  - Cleared `applied.three_d.env_3d` and `staged.three_d.env_3d` on every scope switch (`Global <-> Program`), and auto-selected the first saved profile when entering `ThreeDScope::Program` with no profile selected yet.
  - Made `selected_three_d_program_ready` `pub(crate)` for `views::manage_3d`.
- `crates/nvpanel-ui/src/app/mod.rs`:
  - Added headless UI test `switching_three_d_scope_isolates_env_3d_and_auto_selects_first_profile`.

## Verification

- `cargo test -p nvpanel-ui`: 101 lib tests + 4 IPC E2E tests passed.
- `./scripts/ci-check.sh` (`[0/6]`..`[6/6]`): passed.
- Open Code Review (`ocr delegate`) against `origin/main`: 0 High/Medium findings.
