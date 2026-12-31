# CI hardening and Dependabot setup for GitHub Actions

- **Date**: 2026-12-30
- **Branch**: `ci/harden-workflow-and-dependabot`

## Changes

- Updated `.github/workflows/ci.yml`:
  - Added `workflow_dispatch` trigger alongside `push` on `main` and `pull_request`.
  - Pinned runner to `ubuntu-24.04`, added `timeout-minutes: 30`, and set `defaults.run.shell: bash`.
  - Updated `actions/checkout` to `v7` with `persist-credentials: false`.
  - Restricted `Swatinem/rust-cache@v2` cache saves to `refs/heads/main` (`save-if: ${{ github.ref == 'refs/heads/main' }}`).
  - Removed redundant `chmod +x scripts/ci-check.sh` step and invoked `./scripts/ci-check.sh` directly.
- Confirmed executable mode (`100755`) via `git update-index --chmod=+x scripts/ci-check.sh`.
- Added `.github/dependabot.yml` for weekly `github-actions` dependency updates.
- Updated `docs/CONTEXTO_PROJETO.md`.

## Notes (Not Applied Per Rules)

- `rust-toolchain.toml` does not exist in the repository (no conflict with `dtolnay/rust-toolchain@stable`).
- `scripts/ci-check.sh` already uses `set -euo pipefail`, but runs `cargo clippy`, `cargo build`, and `cargo test` without `--locked` (suggested only, not modified).
