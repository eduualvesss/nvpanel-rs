# Resolucao da Auditoria CodeRabbit no PR #1 (D1-D4 e U1-U5)

- **Branch:** `fix/state-vf-persistence-e2e-2026-12-22`
- **PR:** `#1`
- **Escopo:** Resolucao dos 16 achados validos do CodeRabbit + 3 bugs extras identificados na auditoria do PR #1 (`#16` em `staged.rs` descartado como falso positivo e mantido intocado).

## Tabela de Execucao

| Tarefa | Arquivos | Status | Testes adicionados |
|---|---|---|---|
| D1 | `crates/nvpanel-daemon/src/dbus_service.rs` | Concluida | `apply_vf_curve_as_rejects_invalid_offset_under_active_lease_preserving_base_profile`, `apply_vf_curve_zero_reset_clears_previous_nvml_core_offset_in_base_profile`, `validate_vf_curve_write_input_enforces_flag_and_offset_bounds` |
| D2 | `crates/nvpanel-daemon/src/hw/nvml.rs`, `crates/nvpanel-daemon/src/main.rs` | Concluida | `resolve_default_temp_limit_c_validates_persisted_range_and_fallbacks`, `ensure_stock_temp_limit_persisted_creates_preserves_replaces_and_handles_errors_atomically` |
| D3 | `crates/nvpanel-daemon/src/hw/worker.rs` | Concluida | `compute_fan_tick_interval_handles_short_long_clamped_and_non_curve_modes`, `reapply_after_resume_unifies_fan_tick_interval_and_next_tick_scheduling` |
| D4 | `crates/nvpanel-daemon/src/hw/worker.rs` | Concluida | `apply_profile_rollback_restores_vf_after_mem_wipe_when_fan_setter_fails`, `apply_profile_rollback_still_restores_snapshot_when_vf_reset_fails`, `apply_profile_rollback_still_restores_snapshot_when_vf_reapply_fails`, `apply_profile_rollback_restores_prior_vf_on_nvapi_to_nvml_late_failure` |
| U1 | `crates/nvpanel-ui/src/app/apply.rs`, `crates/nvpanel-ui/src/app/mod.rs` | Concluida | `u1_batch_apply_failure_on_vf_curve_records_all_attempted_domains_and_discards_cleanly` |
| U2 | `crates/nvpanel-ui/src/app/apply.rs`, `crates/nvpanel-ui/src/app/mod.rs` | Concluida | `u2_boot_persistence_actions_and_three_d_disk_merge_rules` |
| U3 | `crates/nvpanel-ui/src/app/sync.rs`, `crates/nvpanel-ui/src/app/apply.rs`, `crates/nvpanel-ui/src/app/update_profiles.rs`, `crates/nvpanel-ui/src/app/mod.rs` | Concluida | `u3_vf_curve_loaded_before_post_apply_daemon_snapshot_preserves_vf_offsets_and_curve` |
| U4 | `crates/nvpanel-ui/src/app/update_profiles.rs`, `crates/nvpanel-ui/src/app/sync.rs`, `crates/nvpanel-ui/src/app/mod.rs`, `crates/nvpanel-ui/src/state/messages.rs` | Concluida | `u4_stale_three_d_program_loaded_after_switching_to_global_is_ignored`, `u4_apply_selected_profile_now_preserves_concurrent_vf_staging_edits`, `u4_profile_detail_refresh_after_save_preserves_newer_inspector_edits`, `u4_profile_mutation_finished_uses_explicit_refresh_selected_flag` |
| U5 | `crates/nvpanel-ui/src/app/update.rs`, `crates/nvpanel-ui/src/app/apply.rs`, `crates/nvpanel-ui/src/app/mod.rs` | Concluida | `u5_vf_reset_curve_clears_global_core_offset_and_plans_zero_offset_profile`, `u5_failed_tuning_domain_does_not_restore_global_offset_when_applying_vf_curve`, `u5_restore_defaults_staged_respects_default_temp_limit_and_global_three_d` |
| #16 | `crates/nvpanel-ui/src/staged.rs` | Pulado (falso positivo) | Nenhuma alteracao; todos os callers de producao ja usam `build_profile_with_temp(..., app.temp_limit_range_c().is_some())` |

## Validacao (`./scripts/ci-check.sh`)

- `[0/6]` `cargo fmt --all -- --check`: OK
- `[1/6]` Invariante `zruntime` em `dbus_service.rs`: OK
- `[2/6]` Higiene estatica fora de `#[cfg(test)]`: OK
- `[3/6]` Isolamento D-Bus em `nvpanel-ui` e `nvpanel-cli`: OK
- `[4/6]` Empacotamento Arch, `.desktop` e SVG flat: OK
- `[5/6]` `cargo clippy --workspace --all-targets -- -D warnings`: OK
- `[6/6]` Ausencia de `test-backend` nos binarios debug/release + suite completa: **314 passed; 0 failed; 3 ignored** (`nvpanel-daemon`: 92 passed, 2 ignored; `nvpanel-ui`: 60 passed).
