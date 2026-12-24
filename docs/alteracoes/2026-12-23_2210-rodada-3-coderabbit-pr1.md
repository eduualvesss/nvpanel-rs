# Rodada 3 CodeRabbit (PR #1): Resolucao dos 14 Achados

- **Branch:** `fix/state-vf-persistence-e2e-2026-12-22`
- **Base analisada:** `facea86`
- **Excecao respeitada:** `crates/nvpanel-ui/src/app/mod.rs:13` (reexports sob `#[cfg(test)]` mantidos intocados).

## Tabela de Execucao

| # | Arquivo | Corrigido/Pulado | Motivo/Teste |
|---|---|---|---|
| D1 | `crates/nvpanel-daemon/src/dbus_service.rs` | Corrigido | `validate_profile_against_limits` pula `temp_default_c == 0` indisponivel com bounds nao-zero (`RealGpuBackend::read_limits`). Teste: `validate_profile_against_limits_skips_unavailable_default_temp_limit`. |
| D2 | `crates/nvpanel-daemon/src/dbus_service.rs`, `crates/nvpanel-daemon/src/hw/worker.rs` | Corrigido | Extraido `normalize_and_stabilize_vf_offsets` e reutilizado no caminho diferido (`!mgr.is_empty()`) de `apply_vf_curve_as` usando `read_vf_curve().await` antes de commitar `base_profile`. Teste: `apply_vf_curve_as_rejects_non_monotonic_under_active_lease_preserving_base_profile`. |
| D3 | `crates/nvpanel-daemon/src/hw/nvml.rs`, `crates/nvpanel-daemon/src/main.rs` | Corrigido | Baseline termico validado e cacheado em memoria (`validate_stock_temp_limit_c`, `capture_stock_temp_limit_baseline`) em `RealGpuBackend::new` e `read_limits` mesmo se a persistencia em disco falhar. Teste: `capture_stock_temp_limit_baseline_caches_and_preserves_across_states`. |
| D4 | `crates/nvpanel-daemon/src/hw/nvapi.rs`, `crates/nvpanel-daemon/src/hw/worker.rs` | Corrigido | `NvApi::reset_vf_point_offsets` passou a capturar snapshot e executar rollback em erro de `SetControl` (retornando `NvApiError::RollbackFailed` se rollback falhar), com `.map_err(map_nvapi_rollback_err)` em `worker.rs`. |
| D5 | `crates/nvpanel-daemon/src/hw/worker.rs`, `crates/nvpanel-daemon/src/hw/nvml.rs` | Corrigido | `apply_vf_curve_atomic` zera `rollback_snap.temp_limit_c = 0` e `RealGpuBackend::restore_snapshot` usa `should_restore_temp_limit` para pular escrita termica quando `0` ou inalterada. Testes: `apply_vf_curve_resets_nvml_core_offset_atomically_and_rolls_back_on_error`, `should_restore_temp_limit_skips_zero_and_unchanged_values`. |
| D6 | `crates/nvpanel-daemon/src/main.rs`, `crates/nvpanel-daemon/src/hw/nvml.rs` | Corrigido | `stock_temp_limit_c` vinculado a identidade estavel da GPU (`gpu_id=...`) em startup e `--reset`; arquivos de outra GPU ou legados sem identidade sao recapturados atomicamente. Parser ajustado para usar `?` (`clippy::question-mark`). Teste: `ensure_stock_temp_limit_persisted_creates_preserves_replaces_and_handles_errors_atomically`. |
| U1 | `crates/nvpanel-ui/src/app/apply.rs`, `crates/nvpanel-ui/src/app/mod.rs` | Corrigido | Adicionado `BatchApplyProgress` (`SharedBatchApplyProgress`) para promover apenas etapas concluidas e manter `need_*` inacabados no retry. Teste: `r3_1_partial_batch_progress_promotes_only_completed_and_keeps_unfinished_in_retry`. |
| U2 | `crates/nvpanel-ui/src/app/apply.rs`, `crates/nvpanel-ui/src/app/mod.rs` | Corrigido | Removido `.await.ok()` em saves; `classify_fetch_profile_result` / `is_confirmed_profile_not_found` trata apenas ausencia confirmada (`FileNotFound`/`NotFound` do daemon) como `Ok(None)`. Teste: `r3_2_classify_fetch_profile_result_only_treats_confirmed_not_found_as_none`. |
| U3 | `crates/nvpanel-ui/src/app/apply.rs`, `crates/nvpanel-ui/src/app/mod.rs` | Corrigido | Falha de persistencia apos escrita de hardware ainda marca `awaiting_post_apply_snapshot = true` e atualiza `telemetry.core_offset_mhz`. Teste: `r3_3_persistence_failure_marks_awaiting_snapshot_and_updates_telemetry_offset`. |
| U4 | `crates/nvpanel-ui/src/app/apply.rs`, `crates/nvpanel-ui/src/app/update.rs`, `crates/nvpanel-ui/src/app/update_profiles.rs`, `crates/nvpanel-ui/src/app/sync.rs`, `crates/nvpanel-ui/src/app/mod.rs` | Corrigido | `pending_profile_persistence` reutilizado apenas se compativel com o tuning atual e invalidado em discard, restore defaults, stock, apply bem-sucedido, delecao e reconnect. Teste: `r3_4_pending_profile_persistence_reused_when_matching_and_invalidated_on_changes`. |
| U5 | `crates/nvpanel-ui/src/app/sync.rs`, `crates/nvpanel-ui/src/app/mod.rs` | Corrigido | Adicionado `vf_curve_generation`, exigindo `vf_curve_generation == apply_generation` antes de copiar offsets em `force_sync_vf`. Teste: `r3_5_and_6_apply_generation_rejects_stale_snapshots_and_stale_vf_curve_copy`. |
| U6 | `crates/nvpanel-ui/src/state/messages.rs`, `crates/nvpanel-ui/src/app/sync.rs`, `crates/nvpanel-ui/src/app/update.rs`, `crates/nvpanel-ui/src/app/apply.rs`, `crates/nvpanel-ui/src/app/update_profiles.rs`, `crates/nvpanel-ui/src/app/mod.rs` | Corrigido | Adicionado `apply_generation` e `forced_snapshot_generation`, campo de geracao em `Message::DaemonSnapshotLoaded`, rejeitando snapshots antigos antes de limpar `awaiting_post_apply_snapshot`. Teste: `r3_5_and_6_apply_generation_rejects_stale_snapshots_and_stale_vf_curve_copy`. |
| U7 | `crates/nvpanel-ui/src/app/update_profiles.rs`, `crates/nvpanel-ui/src/app/apply.rs`, `crates/nvpanel-ui/src/app/mod.rs` | Corrigido | `SelectThreeDProgram`/`SelectThreeDScope` limpam `three_d_program_detail` e `SetThreeDOption`/`SaveProgramThreeD`/planejamento exigem nome correspondente. Teste: `r3_7_three_d_program_switch_clears_detail_and_blocks_mismatched_edit_or_save`. |
| U8 | `crates/nvpanel-ui/src/views/app_profiles.rs`, `crates/nvpanel-ui/src/app/mod.rs` | Corrigido | `InspectorCoreOffsetChanged(c != 0)` ja converte para `NvmlOffset` e limpa pontos (`worker.rs` tambem honra `offset_mhz` em `NvApiVfCurve`); `views/app_profiles.rs` atualizado para exibir `V/F (N pts)` e aviso honesto. Teste: `r3_8_saved_vf_profile_inspector_edit_to_plus_100_switches_to_nvml_and_zero_preserves_vf`. |
| Excecao | `crates/nvpanel-ui/src/app/mod.rs:13` | Pulado | Reexports permanecem sob `#[cfg(test)]` para preservar `clippy -D warnings` e a trava `[2/6]` do CI. |

## Validacao (`./scripts/ci-check.sh`)

- `[0/6]` `cargo fmt --all -- --check`: OK
- `[1/6]` Invariante `zruntime`: OK
- `[2/6]` Higiene estatica fora de `#[cfg(test)]`: OK
- `[3/6]` Isolamento D-Bus em `nvpanel-ui` e `nvpanel-cli`: OK
- `[4/6]` Scripts, `PKGBUILD`, `.desktop` e SVG flat: OK
- `[5/6]` `cargo clippy --workspace --all-targets -- -D warnings`: OK
- `[6/6]` Binarios debug/release sem `test-backend` + suite completa: **332 passed; 0 failed; 3 ignored** (`nvpanel-daemon`: 99 passed, 2 ignored; `nvpanel-ui`: 71 passed).
