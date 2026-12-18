# Relatorio de Alteracoes: Incremento 8.2 - Remediacao da Auditoria FULL-REVIEW.md

Data: 2026-12-18 16:22
Escopo: Remediacao ponta a ponta dos achados de seguranca, concorrencia, hardware, confiabilidade e CI levantados em `FULL-REVIEW.md` (`CR-01`, `CR-02`, `WR-01`..`WR-20`, `IN-01`, `IN-03`..`IN-06`, `IN-08`, `IN-09`, `IN-11`..`IN-13`) nos 6 crates do workspace, em `system/`, em `scripts/ci-check.sh` e na documentacao arquitetural.

## 1. Mapeamento de Achados, Arquivos Alterados e Testes Comprobatorios

| Achado | Resumo da remediacao | Arquivos alterados | Testes / verificacoes comprobatorias |
| --- | --- | --- | --- |
| `CR-01` | Fila limitada `sync_channel(64)` no worker (`try_send` em leituras com `HwError::WorkerQueueFull`), prioridade do tick termico de 1s antes de drenar o proximo comando e cache TTL de `250ms` em `DaemonState` para `GetTelemetry`/`GetDiagnostics`/`GetVfCurve` com invalidacao imediata em toda mutacao e resume. | `crates/nvpanel-daemon/src/hw/backend.rs`, `crates/nvpanel-daemon/src/hw/worker.rs`, `crates/nvpanel-daemon/src/dbus_service.rs` | `hw::worker::tests::fan_loop_executes_without_starvation_under_continuous_telemetry_flood`, `dbus_service::tests::read_cache_serves_within_ttl_and_invalidates_immediately_on_mutation` |
| `CR-02` | `should_clear_lock_on_reset(service_result)` limpa `applying.lock` em `--reset` apenas quando `SERVICE_RESULT` e `None` ou `Some("success")`, preservando o lock em crashes (`signal`, `core-dump`, `oom-kill`, `exit-code`) para ativar modo seguro no proximo boot. | `crates/nvpanel-daemon/src/watchdog.rs`, `crates/nvpanel-daemon/src/main.rs` | `watchdog::tests::should_clear_lock_on_reset_only_for_clean_exit_or_manual_invocation` |
| `WR-01` | `ApplyLockCoordinator` com geracao monotonica + `JoinHandle` abortando o timer anterior a cada nova aplicacao, e checagem de `leases` antes de adquirir `applying.lock` para evitar vazamento em `PoisonError`. | `crates/nvpanel-daemon/src/watchdog.rs`, `crates/nvpanel-daemon/src/dbus_service.rs`, `crates/nvpanel-daemon/src/main.rs` | `dbus_service::tests::second_apply_cancels_previous_lock_timer_until_second_window_expires`, `dbus_service::tests::apply_profile_runs_from_non_tokio_thread_and_releases_lock_without_panic`, `dbus_service::tests::apply_profile_updates_base_without_overriding_active_lease_until_release` |
| `WR-02` | `DaemonService::acquire_lease` consulta `org.freedesktop.DBus::GetConnectionUnixProcessID` pelo remetente D-Bus real, ignorando o PID informado pelo cliente sem quebrar a assinatura IPC. | `crates/nvpanel-daemon/src/dbus_service.rs`, `crates/nvpanel-daemon/tests/dbus_zruntime_integration.rs` | `daemon_service_executes_all_methods_on_real_zbus_zruntime_without_panic` (envia PID forjado `1` e valida `lease.pid == std::process::id()` e `!= 1`) |
| `WR-03` | `release_lease_as` usa `LeaseManager::take_by_id` e restaura o lease exatamente na posicao original via `restore_removed` caso `worker.apply_profile(next_profile)` falhe. | `crates/nvpanel-daemon/src/leases.rs`, `crates/nvpanel-daemon/src/dbus_service.rs` | `dbus_service::tests::release_lease_restores_stack_atomically_when_hardware_restore_fails` |
| `WR-04` | `GpuProfile::validate()` centralizado em `nvpanel-core` (nome `1..=64` `[a-zA-Z0-9_-]`, `fan.speed_percent <= 100`, `fan_curve.points.len() <= 32`, `core.point_offsets_khz.len() <= 255`, `core.offset_mhz` em `-1000..=1000`, `mem_offset_mhz` em `-2000..=4000`) chamado em `from_toml_str`, `ProfileStore::save` e `save_profile_as`; `ProfileStore::load` rejeita `profile.name != name`; `set_boot_profile_as` valida contra VBIOS, `locked_clocks_supported` e `VF_WRITE_VALIDATED`. | `crates/nvpanel-core/src/lib.rs`, `crates/nvpanel-daemon/src/profiles.rs`, `crates/nvpanel-daemon/src/dbus_service.rs` | `nvpanel_core::tests::gpu_profile_validate_rejects_all_invalid_bounds_and_from_toml_enforces_it`, `profiles::tests::load_rejects_internal_name_mismatch_and_save_enforces_full_profile_validation`, `dbus_service::tests::set_boot_profile_validates_against_vbios_limits_and_vf_write_lock` |
| `WR-05` | `nvml.rs` propaga falhas de `dev.num_fans()` como `HwError::Nvml` em `snapshot`, `set_fan_manual` e `set_fan_auto` em vez de mascarar com `unwrap_or(0)`. | `crates/nvpanel-daemon/src/hw/nvml.rs` | Validacao estatica `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings) e suite `hw::*` (`hw::nvml::tests::read_sysfs_bool_parses_truthy_falsy_and_missing_files`) |
| `WR-06` | `ActiveFanCurve.failsafe_auto_fallback` evita tempestade a cada 1s de `set_fan_manual(100)` + `set_fan_auto()` apos fallback bem-sucedido, resetando ao recuperar leitura valida de temperatura. | `crates/nvpanel-daemon/src/hw/worker.rs` | `hw::worker::tests::fan_loop_failsafe_falls_back_to_fan_auto_when_manual_100_fails` (6 erros consecutivos -> `fan_auto_calls == 1` + retomada da curva) |
| `WR-07` | Novo modulo `watchers.rs` no daemon com `spawn_login1_resume_watcher` (`PrepareForSleep(false)` -> `handle_system_resume()` com reset de estado da fan curve e invalidacao de cache) e `spawn_name_owner_watcher_with_shutdown` resiliente com reconexao por backoff exponencial (1s..30s) e logs explicitos. | `crates/nvpanel-daemon/src/watchers.rs`, `crates/nvpanel-daemon/src/lib.rs`, `crates/nvpanel-daemon/src/dbus_service.rs`, `crates/nvpanel-daemon/src/hw/worker.rs`, `crates/nvpanel-daemon/src/main.rs` | `dbus_service::tests::handle_system_resume_reapplies_effective_profile_and_rewrites_fan_curve`, `watchers::tests::prepare_for_sleep_triggers_only_on_resume`, `watchers::tests::backoff_doubles_and_caps_at_max`, `daemon_service_executes_all_methods_on_real_zbus_zruntime_without_panic` |
| `WR-08` | `is_nvkms_device_accessible` valida `is_char_device && (mode & 0o006) == 0o006` via `is_mode_world_rw_char`, e `hw/nvapi.rs` documenta explicitamente a restricao de GPU unica em `read_vf_curve_with_reference`. | `crates/nvpanel-daemon/src/dbus_service.rs`, `crates/nvpanel-daemon/src/hw/nvapi.rs` | `dbus_service::tests::is_mode_world_rw_char_checks_char_device_and_world_rw_bits`, `hw::nvapi::tests::nvapi_safety_invariants` |
| `WR-09` | `acquire_lease_as` envolve a aplicacao efetiva no hardware com `applying.lock` coordenado por geracao via `ApplyLockCoordinator`. | `crates/nvpanel-daemon/src/dbus_service.rs`, `crates/nvpanel-daemon/src/watchdog.rs` | `dbus_service::tests::acquire_lease_applies_saved_profile_and_rolls_back_stack_on_hw_failure`, `dbus_service::tests::second_apply_cancels_previous_lock_timer_until_second_window_expires` |
| `WR-10` | Watcher DRM netlink em `nvpanel-kde` trata `libc::ENOBUFS` com `tracing::warn!`, `reapplier.trigger("drm_uevent_enobufs")` e `continue`; watcher `login1` reconecta em loop com backoff exponencial interrompivel via `shutdown_rx`. | `crates/nvpanel-kde/src/watchers.rs` | `watchers::tests::is_netlink_enobufs_classifies_only_enobufs_errors`, `watchers::tests::watcher_sleep_or_shutdown_exits_promptly_on_shutdown_signal`, `watchers::tests::prepare_for_sleep_only_triggers_on_resume` |
| `WR-11` | Removido fallback inseguro para `/tmp/nvpanel` em `color_state.rs`, `icc.rs` e `main.rs`; usa apenas diretorios privados do usuario (`XDG_CONFIG_HOME`/`XDG_DATA_HOME` -> `HOME` -> `XDG_RUNTIME_DIR`) e falha de forma segura (`NoPrivateDir`) se nenhum existir. | `crates/nvpanel-kde/src/color_state.rs`, `crates/nvpanel-kde/src/icc.rs`, `crates/nvpanel-kde/src/main.rs` | `color_state::tests::resolve_config_path_from_env_uses_private_dirs_and_never_falls_back_to_tmp`, `icc::tests::resolve_icc_dir_from_env_uses_private_dirs_and_never_falls_back_to_tmp` |
| `WR-12` | Adicionado `color_lock: tokio::sync::Mutex<()>` em `KdeState` serializando `set_vibrance`, `reapply_saved_color`, `apply_color_calibration` e `set_icc_profile` (tambem usado pelo `DebouncedReapplier` em `main.rs`). | `crates/nvpanel-kde/src/dbus_service.rs`, `crates/nvpanel-kde/src/main.rs`, `crates/nvpanel-kde/tests/dbus_zruntime_integration.rs` | `dbus_service::tests::kde_state_apply_color_calibration_and_reapply_saved_color`, `dbus_service::tests::kde_state_integrates_vibrance_backend_and_diagnostics`, `kde_service_executes_all_methods_on_real_zbus_zruntime_without_panic` |
| `WR-13` | `RealKScreenRunner` impoe timeout padrao de `10s` (configuravel) com `cmd.kill_on_drop(true)` retornando `KScreenError::Timeout`; `validate_icc_path` exige `path.is_absolute()` e rejeita symlinks via `std::fs::symlink_metadata`. | `crates/nvpanel-kde/src/kscreen.rs` | `kscreen::tests::real_kscreen_runner_enforces_timeout_and_kills_stalled_process`, `kscreen::tests::validate_icc_path_rejects_symlinks_and_accepts_regular_files`, `kscreen::tests::rejects_path_traversal_invalid_extensions_and_malformed_outputs_before_exec` |
| `WR-14` | `RealNvkmsBackend::probe_or_fallback()` usa `NvkmsClient::probe_and_open()` em passagem unica; `get_all_vibrances()` faz leitura em lote em `list_outputs`; `get_vibrance` faz fallback `Ok(0)` apenas em `OutputNotFound`/`AttributeUnsupported`, propagando `AbiMismatch`, `IoctlFailed` e `LockPoisoned`. | `crates/nvpanel-kde/src/color.rs`, `crates/nvpanel-kde/src/dbus_service.rs` | `color::tests::real_nvkms_backend_propagates_ioctl_and_abi_errors_and_batches_get_all_vibrances`, `color::tests::real_nvkms_backend_with_mock_client_reads_writes_and_falls_back_on_unknown_output` |
| `WR-15` | `nvpanel-run` adquire o lease no daemon ANTES de `Command::spawn()` e executa `release_lease` imediatamente se `spawn()` falhar ou ao termino do processo filho. | `crates/nvpanel-cli/src/runner.rs` | `runner::tests::lease_lifecycle_acquires_before_spawn_and_releases_on_success_or_spawn_error` |
| `WR-16` | `nvpanel-ui/src/ipc.rs` reutiliza conexoes `zbus::Connection` (System e Session) em cache assincrono invalidado em erro/timeout; `app.rs` adiciona `pending_sync_in_flight` e transiciona `kde_status` para `ServiceStatus::Offline` se a consulta pos-expiracao falhar. | `crates/nvpanel-ui/src/ipc.rs`, `crates/nvpanel-ui/src/app.rs` | `app::tests::pending_sync_inflight_guard_and_offline_transition_on_error`, `ipc::tests::run_with_timeout_preserves_inner_result_when_completed_in_time`, `ipc::tests::run_with_timeout_returns_friendly_error_on_pending_future` |
| `WR-17` | `daemon_epoch` em `app.rs` descarta respostas antigas de `TelemetryLoaded` e `DaemonSnapshotLoaded` apos `ReconnectDaemon`/`ReconnectAll`; `vibrance_revision` impede que `VibranceApplied` antigo sobrescreva o slider durante novo arraste. | `crates/nvpanel-ui/src/app.rs` | `app::tests::daemon_epoch_discards_stale_responses_after_reconnect`, `app::tests::vibrance_revision_prevents_stale_apply_from_overwriting_newer_slider_drag` |
| `WR-18` | `enumerate_device_displays` registra `tracing::debug!` e usa `continue` quando um `dpy_id` individual falha, e compartilha `drm_type_counters` entre multiplos `rm_device_ids` sem colisao de `output_name` em multi-GPU. | `crates/nvpanel-nvkms/src/client.rs` | `client::tests::enumerate_skips_failing_individual_dpy_without_aborting_valid_outputs`, `client::tests::multi_gpu_enumeration_shares_drm_counters_without_output_name_collision` |
| `WR-19` | Removida a regra permissiva `<allow send_destination="org.nvpanel.Daemon"/>` sem `send_interface` em `system/dbus/org.nvpanel.Daemon.conf`, com guarda adicionada em teste de integracao de arquivos do sistema. | `system/dbus/org.nvpanel.Daemon.conf`, `crates/nvpanel-daemon/src/dbus_service.rs` | `dbus_service::tests::system_integration_files_match_core_and_polkit_constants` |
| `WR-20` | `validate_output_name` exige `bytes[0].is_ascii_alphanumeric()`, rejeitando nomes iniciados por `'-'` ou `'_'` (como `"--help"`, `"-DP1"`). | `crates/nvpanel-core/src/lib.rs` | `nvpanel_core::tests::validate_output_name_rejects_leading_hyphen_and_underscore` |
| `IN-01` | `enforce_monotonic_vf` substitui cast `as i32` por `i32::try_from(...).unwrap_or(i32::MAX)`. | `crates/nvpanel-core/src/lib.rs` | `nvpanel_core::tests::enforce_monotonic_vf_saturates_huge_diff_without_wrap` |
| `IN-03` | `NvkmsClient::probe_and_open()` executa sonda ABI + abertura em passagem unica, e `set_digital_vibrance` rejeita `valid.type_ != NV_KMS_ATTRIBUTE_TYPE_RANGE` com `NvkmsError::AttributeUnsupported`. | `crates/nvpanel-nvkms/src/client.rs`, `crates/nvpanel-kde/src/color.rs` | `client::tests::set_digital_vibrance_rejects_non_range_attribute_type_before_write`, `color::tests::real_nvkms_backend_propagates_ioctl_and_abi_errors_and_batches_get_all_vibrances` |
| `IN-04` | Escritas temporarias em `profiles.rs` e `watchdog.rs` usam `OpenOptions::new().write(true).create_new(true)` com contador atomico de sequencia. | `crates/nvpanel-daemon/src/profiles.rs`, `crates/nvpanel-daemon/src/watchdog.rs` | `profiles::tests::atomic_save_load_list_delete_and_boot_profile`, `watchdog::tests::apply_lock_write_is_atomic_and_release_is_idempotent` |
| `IN-05` | `nvapi.rs` calcula `offset_khz` normalizado a partir de `(raw_effective as i64 - raw_base as i64) / divisor as i64` para evitar erro de arredondamento por truncamento separado. | `crates/nvpanel-daemon/src/hw/nvapi.rs` | `hw::nvapi::tests::normalize_vf_points_computes_offset_from_raw_diff_before_division` |
| `IN-06` | `watchdog::schedule_lock_release` isolado com `#[cfg(test)]` para impedir uso acidental fora de testes sem `Handle` explicito. | `crates/nvpanel-daemon/src/watchdog.rs` | `watchdog::tests::schedule_lock_release_removes_lock_after_window` + etapa `[1/4]` de `scripts/ci-check.sh` |
| `IN-08` | `KdeState::set_vibrance` convertido em `async` executando NVKMS + gravacao TOML via `self.runtime.spawn_blocking(...)` sob `color_lock`, sem bloquear a thread `zruntime`. | `crates/nvpanel-kde/src/dbus_service.rs`, `crates/nvpanel-kde/tests/dbus_zruntime_integration.rs` | `dbus_service::tests::kde_state_methods_run_from_non_tokio_thread_without_panic`, `kde_service_executes_all_methods_on_real_zbus_zruntime_without_panic` |
| `IN-09` | `reapply_saved_vibrance` contabiliza tentativas/falhas e retorna `Err(ColorStateError::ReapplyFailed)` quando `attempted > 0 && reapplied == 0`. | `crates/nvpanel-kde/src/color_state.rs` | `color_state::tests::reapply_saved_vibrance_returns_error_when_all_connected_outputs_fail` |
| `IN-11` | `nvpanel-cli` diferencia `EDID` de `sRGB` para `ColorProfileTarget::Hdr` e adiciona dica acionavel de servico systemd em erros `ServiceUnknown`/`NameHasNoOwner`. | `crates/nvpanel-cli/src/display.rs`, `crates/nvpanel-cli/src/proxy.rs`, `crates/nvpanel-cli/src/main.rs` | `display::tests::default_color_source_label_distinguishes_sdr_srgb_from_hdr_edid`, `proxy::tests::format_dbus_error_adds_systemd_hint_for_service_unknown` |
| `IN-12` | Botao de reset de calibracao em `nvpanel-ui/src/views/display.rs` exibe `"Restaurar sRGB"` para SDR e `"Restaurar EDID"` para HDR. | `crates/nvpanel-ui/src/views/display.rs` | `app::tests::headless_view_renders_all_tabs_and_rollback_timer_clamps_at_zero` |
| `IN-13` | `scripts/ci-check.sh` adiciona `libloading` e `libc` em `FORBIDDEN_DEPS` e expande o lint `zruntime` para `watchdog.rs`, `kscreen.rs`, `rollback.rs` e `color_state.rs` fora de `#[cfg(test)]`. | `scripts/ci-check.sh` | Execucao de `./scripts/ci-check.sh` etapas `[1/4]` e `[2/4]` (`OK`) |

## 2. Contagem Exata de Testes por Crate

| Crate | Resultado (`passed / failed / ignored`) | Observacoes |
| --- | --- | --- |
| `nvpanel-cli` | `8 / 0 / 0` | Unitarios (`lib.rs`) |
| `nvpanel-core` | `20 / 0 / 0` | Unitarios (`lib.rs`) |
| `nvpanel-daemon` | `46 / 0 / 0` | `45` unitarios + `1` integracao `dbus_zruntime_integration` |
| `nvpanel-kde` | `39 / 0 / 0` | `38` unitarios + `1` integracao `dbus_zruntime_integration` |
| `nvpanel-nvkms` | `18 / 0 / 1` | `1` ignorado: `real_hardware_readonly_probe_smoke_test` (sonda manual) |
| `nvpanel-ui` | `17 / 0 / 0` | Unitarios (`lib.rs`) |
| **Total do workspace** | **`148 / 0 / 1`** | **149 testes no total (+32 novos testes sobre o Incremento 8.1), 0 falhas, 0 warnings** |

## 3. Saida Exata de `./scripts/ci-check.sh`

```text
[1/4] Verificando invariante zruntime em dbus_service.rs e helpers alcancaveis...
OK: 0 ocorrencias proibidas em dbus_service.rs e modulos auxiliares.
[2/4] Verificando isolamento de linkagem em nvpanel-ui e nvpanel-cli...
OK: nvpanel-ui e nvpanel-cli preservam isolamento estrito via D-Bus.
[3/4] Executando cargo clippy --workspace --all-targets -- -D warnings...
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.80s
[4/4] Executando cargo test --workspace --no-fail-fast...
    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.35s
     Running unittests src/lib.rs (target/debug/build/nvpanel-cli/4c4ee8bdadd74772/out/nvpanel_cli-4c4ee8bdadd74772)

running 8 tests
test display::tests::default_color_source_label_distinguishes_sdr_srgb_from_hdr_edid ... ok
test display::tests::parse_display_args_handles_all_subcommands ... ok
test proxy::tests::format_dbus_error_adds_systemd_hint_for_service_unknown ... ok
test display::tests::parse_display_args_rejects_invalid_inputs ... ok
test display::tests::sort_display_modes_orders_numerically_with_lexicographical_fallback ... ok
test runner::tests::parse_run_args_accepts_profile_and_command ... ok
test runner::tests::parse_run_args_rejects_missing_profile_or_command ... ok
test runner::tests::lease_lifecycle_acquires_before_spawn_and_releases_on_success_or_spawn_error ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src/main.rs (target/debug/build/nvpanel-cli/1d4c74078798d148/out/nvpanel_cli-1d4c74078798d148)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src/bin/nvpanel_run.rs (target/debug/build/nvpanel-cli/da691d5e5890f8a7/out/nvpanel_run-da691d5e5890f8a7)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src/lib.rs (target/debug/build/nvpanel-core/753a56a60e8f2502/out/nvpanel_core-753a56a60e8f2502)

running 20 tests
test tests::custom_mode_request_validation_accepts_bounds_and_rejects_invalid_inputs ... ok
test tests::dbus_constants_and_type_signatures_are_defined ... ok
test tests::color_calibration_signature_roundtrip_and_bounds ... ok
test tests::enforce_monotonic_vf_handles_empty_slice ... ok
test tests::enforce_monotonic_vf_handles_single_point ... ok
test tests::enforce_monotonic_vf_levels_intermediate_dip ... ok
test tests::enforce_monotonic_vf_preserves_monotonic_curve ... ok
test tests::display_and_color_types_have_valid_dbus_signatures_and_roundtrip ... ok
test tests::enforce_monotonic_vf_saturates_huge_diff_without_wrap ... ok
test tests::fan_curve_interpolate_covers_clamping_linear_hysteresis_and_critical ... ok
test tests::fan_curve_validate_accepts_valid_curve ... ok
test tests::fan_curve_validate_rejects_critical_temp_less_or_equal_last_point ... ok
test tests::fan_curve_validate_rejects_empty_curve ... ok
test tests::fan_curve_validate_rejects_non_monotonic_temperatures ... ok
test tests::fan_curve_validate_rejects_speed_above_100 ... ok
test tests::validate_output_name_rejects_leading_hyphen_and_underscore ... ok
test tests::vibrance_validation_checks_bounds ... ok
test tests::gpu_profile_validate_rejects_all_invalid_bounds_and_from_toml_enforces_it ... ok
test tests::gpu_profile_toml_roundtrip_and_validation ... ok
test tests::gpu_profile_dbus_wire_roundtrip_matches_u8_enum_signatures ... ok

test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running unittests src/lib.rs (target/debug/build/nvpanel-daemon/d26028e0485d9490/out/nvpanel_daemon-d26028e0485d9490)

running 45 tests
test dbus_service::tests::is_mode_world_rw_char_checks_char_device_and_world_rw_bits ... ok
test dbus_service::tests::handle_system_resume_reapplies_effective_profile_and_rewrites_fan_curve ... ok
test dbus_service::tests::polkit_denial_blocks_all_mutating_methods_without_side_effects ... ok
test dbus_service::tests::read_cache_serves_within_ttl_and_invalidates_immediately_on_mutation ... ok
test dbus_service::tests::system_integration_files_match_core_and_polkit_constants ... ok
test hw::nvapi::tests::boxed_constructors_set_expected_versions ... ok
test hw::nvapi::tests::ffi_struct_sizes_match_nvapi_abi ... ok
test hw::nvapi::tests::normalize_vf_points_computes_offset_from_raw_diff_before_division ... ok
test hw::nvapi::tests::extract_vf_points_filters_mask_voltage_based_and_kind ... ok
test hw::nvapi::tests::nvapi_safety_invariants ... ok
test hw::nvapi::tests::normalizes_pascal_gpc2clk_with_divisor_2 ... ok
test hw::nvapi::tests::preserves_post_pascal_gpcclk_with_divisor_1 ... ok
test hw::nvml::tests::read_sysfs_bool_parses_truthy_falsy_and_missing_files ... ok
test hw::worker::tests::fan_loop_failsafe_falls_back_to_fan_auto_when_manual_100_fails ... ok
test hw::worker::tests::apply_profile_enforces_safety_guards_without_mutating_hardware ... ok
test hw::worker::tests::apply_profile_rolls_back_atomically_on_mem_offset_failure ... ok
test hw::worker::tests::worker_handle_is_send_and_sync ... ok
test leases::tests::disconnect_of_non_top_owner_does_not_reapply ... ok
test leases::tests::stack_handles_intermediate_release_disconnect_and_base_fallback ... ok
test profiles::tests::blocks_path_traversal_and_invalid_profile_names ... ok
test leases::tests::enforces_per_owner_and_total_lease_limits_against_dos ... ok
test watchdog::tests::cmdline_parser_detects_exact_safe_mode_token ... ok
test dbus_service::tests::release_lease_restores_stack_atomically_when_hardware_restore_fails ... ok
test watchdog::tests::apply_lock_write_is_atomic_and_release_is_idempotent ... ok
test watchers::tests::backoff_doubles_and_caps_at_max ... ok
test watchdog::tests::should_clear_lock_on_reset_only_for_clean_exit_or_manual_invocation ... ok
test watchdog::tests::evaluate_boot_safety_handles_normal_cmdline_and_stale_lock ... ok
test watchers::tests::prepare_for_sleep_triggers_only_on_resume ... ok
test dbus_service::tests::set_boot_profile_validates_against_vbios_limits_and_vf_write_lock ... ok
test watchdog::tests::orphan_applying_lock_activates_safe_mode_and_archives_lock_before_boot_profile ... ok
test watchdog::tests::missing_or_corrupted_boot_toml_falls_back_safely_to_stock_without_panic ... ok
test dbus_service::tests::acquire_lease_applies_saved_profile_and_rolls_back_stack_on_hw_failure ... ok
test profiles::tests::load_rejects_internal_name_mismatch_and_save_enforces_full_profile_validation ... ok
test dbus_service::tests::handle_name_owner_changed_cleans_disconnected_client_leases_and_restores_previous ... ok
test profiles::tests::atomic_save_load_list_delete_and_boot_profile ... ok
test hw::worker::tests::fan_loop_executes_without_starvation_under_continuous_telemetry_flood ... ok
test watchdog::tests::schedule_lock_release_removes_lock_after_window ... ok
test hw::worker::tests::fan_loop_triggers_failsafe_100_on_consecutive_temp_errors_and_recovers ... ok
test dbus_service::tests::acquire_lease_hardening_rejects_traversal_missing_vbios_violation_and_dos_limits ... ok
test dbus_service::tests::apply_profile_updates_base_without_overriding_active_lease_until_release ... ok
test hw::worker::tests::fan_loop_applies_hysteresis_and_critical_override ... ok
test watchdog::tests::schedule_lock_release_on_removes_lock_from_non_tokio_thread_without_panic ... ok
test hw::worker::tests::fan_loop_avoids_flapping_when_temperature_oscillates_within_hysteresis_band ... ok
test dbus_service::tests::second_apply_cancels_previous_lock_timer_until_second_window_expires ... ok
test dbus_service::tests::apply_profile_runs_from_non_tokio_thread_and_releases_lock_without_panic ... ok

test result: ok. 45 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.32s

     Running unittests src/main.rs (target/debug/build/nvpanel-daemon/0f91282763b8cad4/out/nvpanel_daemon-0f91282763b8cad4)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests/dbus_zruntime_integration.rs (target/debug/build/nvpanel-daemon/e3553c813d53ca92/out/dbus_zruntime_integration-e3553c813d53ca92)

running 1 test
test daemon_service_executes_all_methods_on_real_zbus_zruntime_without_panic ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.17s

     Running unittests src/lib.rs (target/debug/build/nvpanel-kde/6453a2f6dbfc18e7/out/nvpanel_kde-6453a2f6dbfc18e7)

running 38 tests
test color::tests::real_nvkms_backend_degrades_safely_on_abi_mismatch ... ok
test color::tests::real_nvkms_backend_degrades_safely_when_device_unavailable ... ok
test color::tests::color_controller_validates_bounds_before_delegating_to_backend ... ok
test color::tests::stub_nvkms_backend_reports_unavailable_and_enforces_range ... ok
test color::tests::real_nvkms_backend_propagates_ioctl_and_abi_errors_and_batches_get_all_vibrances ... ok
test color_state::tests::resolve_config_path_from_env_uses_private_dirs_and_never_falls_back_to_tmp ... ok
test color::tests::real_nvkms_backend_with_mock_client_reads_writes_and_falls_back_on_unknown_output ... ok
test dbus_service::tests::systemd_user_unit_matches_core_kde_dbus_constants ... ok
test color_state::tests::reapply_saved_vibrance_returns_error_when_all_connected_outputs_fail ... ok
test color_state::tests::color_state_store_roundtrip_validation_and_missing_file_behavior ... ok
test icc::tests::build_calibration_icc_produces_valid_v2_4_structure_and_d50_primaries ... ok
test icc::tests::resolve_icc_dir_from_env_uses_private_dirs_and_never_falls_back_to_tmp ... ok
test icc::tests::identity_calibration_generates_exact_linear_vcgt ... ok
test icc::tests::icc_store_writes_atomically_and_is_accepted_by_kscreen_bridge ... ok
test color_state::tests::reapply_saved_vibrance_applies_only_to_connected_outputs_and_handles_unavailable_backend ... ok
test kscreen::tests::list_outputs_strips_ansi_and_converts_refresh_rate_to_mhz ... ok
test kscreen::tests::generates_exact_kscreen_cli_arguments_for_modes_and_icc ... ok
test dbus_service::tests::kde_state_integrates_vibrance_backend_and_diagnostics ... ok
test kscreen::tests::reset_icc_clears_profile_path_and_resets_source_in_single_invocation ... ok
test kscreen::tests::validate_icc_path_rejects_symlinks_and_accepts_regular_files ... ok
test watchers::tests::is_drm_reapply_uevent_accepts_drm_change_and_hotplug ... ok
test kscreen::tests::rejects_path_traversal_invalid_extensions_and_malformed_outputs_before_exec ... ok
test dbus_service::tests::kde_state_apply_color_calibration_and_reapply_saved_color ... ok
test watchers::tests::is_drm_reapply_uevent_rejects_irrelevant_or_truncated_payloads ... ok
test watchers::tests::is_netlink_enobufs_classifies_only_enobufs_errors ... ok
test icc::tests::gamma_channel_override_and_brightness_contrast_clamping_work_correctly ... ok
test watchers::tests::prepare_for_sleep_only_triggers_on_resume ... ok
test watchers::tests::watcher_sleep_or_shutdown_exits_promptly_on_shutdown_signal ... ok
test icc::tests::independent_icc_roundtrip_parser_verifies_structure_and_vcgt_monotonicity ... ok
test kscreen::tests::real_kscreen_runner_executes_from_non_tokio_thread_without_panic ... ok
test dbus_service::tests::kde_state_apply_mode_arms_rollback_rejects_second_and_auto_reverts ... ok
test kscreen::tests::real_kscreen_runner_enforces_timeout_and_kills_stalled_process ... ok
test rollback::tests::revert_now_reverts_immediately_and_prevents_duplicate_timer_revert ... ok
test rollback::tests::confirm_cancels_timer_and_rejects_invalid_token_and_concurrent_changes ... ok
test rollback::tests::automatic_rollback_reverts_previous_mode_when_timer_expires ... ok
test rollback::tests::arm_rollback_from_non_tokio_thread_reverts_automatically_without_panic ... ok
test dbus_service::tests::kde_state_methods_run_from_non_tokio_thread_without_panic ... ok
test color_state::tests::debounced_reapplier_coalesces_burst_even_from_non_tokio_thread ... ok

test result: ok. 38 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.24s

     Running unittests src/main.rs (target/debug/build/nvpanel-kde/cad439c3fdc87789/out/nvpanel_kde-cad439c3fdc87789)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests/dbus_zruntime_integration.rs (target/debug/build/nvpanel-kde/2a64921da9d8fb8c/out/dbus_zruntime_integration-2a64921da9d8fb8c)

running 1 test
test kde_service_executes_all_methods_on_real_zbus_zruntime_without_panic ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src/lib.rs (target/debug/build/nvpanel-nvkms/d67f0d15a1eb082e/out/nvpanel_nvkms-d67f0d15a1eb082e)

running 19 tests
test abi::tests::encode_build_version_string_always_uses_compiled_constant_nul_terminated ... ok
test abi::tests::parse_gpu_information_minor_extracts_non_excluded_gpu ... ok
test abi::tests::parse_nvidia_version_file_supports_proprietary_and_open_formats ... ok
test abi::tests::parse_nvidia_version_file_rejects_empty_and_malformed_inputs ... ok
test abi::tests::verify_driver_abi_requires_exact_version_match ... ok
test abi::tests::vendorized_version_txt_matches_compiled_nvkms_header_version ... ok
test client::tests::alloc_device_version_mismatch_with_eperm_maps_to_abi_mismatch_without_free ... ok
test client::tests::connector_type_mapping_matches_drm_conventions ... ok
test client::tests::real_hardware_readonly_probe_smoke_test ... ignored, sonda somente leitura contra /dev/nvidia-modeset real (executar manualmente com --ignored)
test client::tests::dp_dual_mode_shared_physical_index_deduplicates_like_nvidia_drm ... ok
test client::tests::device_guard_calls_free_device_even_when_set_dpy_attribute_fails ... ok
test client::tests::enumerate_skips_failing_individual_dpy_without_aborting_valid_outputs ... ok
test client::tests::set_digital_vibrance_rejects_non_range_attribute_type_before_write ... ok
test client::tests::set_digital_vibrance_rejects_out_of_range_before_any_ioctl ... ok
test client::tests::mock_transport_runs_full_flow_and_always_calls_free_device_on_drop ... ok
test ffi_layout_tests::ffi_core_nvkms_structs_have_valid_nonzero_layout ... ok
test client::tests::set_digital_vibrance_respects_kernel_valid_values_and_frees_device_on_error ... ok
test ffi_layout_tests::ffi_ioctl_params_layout_and_constants_match_linux_abi ... ok
test client::tests::multi_gpu_enumeration_shares_drm_counters_without_output_name_collision ... ok

test result: ok. 18 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src/lib.rs (target/debug/build/nvpanel-ui/3670f197955c38ee/out/nvpanel_ui-3670f197955c38ee)

running 17 tests
test app::tests::calibration_form_converts_unified_per_channel_and_identity ... ok
test app::tests::format_vibrance_percent_matches_expected_endpoints ... ok
test app::tests::custom_mode_form_converts_hz_to_mhz_and_validates ... ok
test app::tests::parse_hz_to_mhz_handles_exact_decimals_pt_br_rounding_and_invalid_inputs ... ok
test app::tests::daemon_epoch_discards_stale_responses_after_reconnect ... ok
test app::tests::sort_display_modes_orders_numerically_with_lexicographical_fallback ... ok
test app::tests::pending_sync_inflight_guard_and_offline_transition_on_error ... ok
test app::tests::telemetry_timeout_resets_inflight_flag_degrades_daemon_and_recovers_after_reconnect ... ok
test app::tests::update_supports_independent_service_degradation_pending_rollback_and_inflight_guard ... ok
test app::tests::vibrance_revision_prevents_stale_apply_from_overwriting_newer_slider_drag ... ok
test root_guard_tests::detects_real_and_effective_root_uids ... ok
test theme::tests::palette_backgrounds_never_use_pure_white ... ok
test ipc::tests::run_with_timeout_preserves_inner_result_when_completed_in_time ... ok
test theme::tests::all_styles_enforce_square_corners_and_non_white_colors_across_all_states ... ok
test app::tests::vibrance_percent_is_monotonic_across_full_range_and_slider_drag_is_local_only ... ok
test app::tests::headless_view_renders_all_tabs_and_rollback_timer_clamps_at_zero ... ok
test ipc::tests::run_with_timeout_returns_friendly_error_on_pending_future ... ok

test result: ok. 17 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src/main.rs (target/debug/build/nvpanel-ui/921597a8939fa1b7/out/nvpanel_ui-921597a8939fa1b7)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests nvpanel_cli

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests nvpanel_core

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests nvpanel_daemon

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests nvpanel_kde

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests nvpanel_nvkms

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests nvpanel_ui

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

CI check concluido com sucesso.
```

## 4. Saida Exata de `git status -s` e `git diff --stat`

### `git status -s`

```text
 M Cargo.lock
 M crates/nvpanel-cli/Cargo.toml
 M crates/nvpanel-cli/src/display.rs
 M crates/nvpanel-cli/src/main.rs
 M crates/nvpanel-cli/src/proxy.rs
 M crates/nvpanel-cli/src/runner.rs
 M crates/nvpanel-core/Cargo.toml
 M crates/nvpanel-core/src/lib.rs
 M crates/nvpanel-daemon/Cargo.toml
 M crates/nvpanel-daemon/src/dbus_service.rs
 M crates/nvpanel-daemon/src/hw/backend.rs
 M crates/nvpanel-daemon/src/hw/nvapi.rs
 M crates/nvpanel-daemon/src/hw/nvml.rs
 M crates/nvpanel-daemon/src/hw/worker.rs
 M crates/nvpanel-daemon/src/leases.rs
 M crates/nvpanel-daemon/src/lib.rs
 M crates/nvpanel-daemon/src/main.rs
 M crates/nvpanel-daemon/src/profiles.rs
 M crates/nvpanel-daemon/src/watchdog.rs
 M crates/nvpanel-kde/Cargo.toml
 M crates/nvpanel-kde/src/color.rs
 M crates/nvpanel-kde/src/color_state.rs
 M crates/nvpanel-kde/src/dbus_service.rs
 M crates/nvpanel-kde/src/icc.rs
 M crates/nvpanel-kde/src/kscreen.rs
 M crates/nvpanel-kde/src/main.rs
 M crates/nvpanel-kde/src/watchers.rs
 M crates/nvpanel-nvkms/Cargo.toml
 M crates/nvpanel-nvkms/src/abi.rs
 M crates/nvpanel-nvkms/src/client.rs
 M crates/nvpanel-ui/Cargo.toml
 M crates/nvpanel-ui/src/lib.rs
 M docs/CONTEXTO_PROJETO.md
 M docs/arquitetura_nvpanel_rs_v2.md
 M system/dbus/org.nvpanel.Daemon.conf
?? FULL-REVIEW.md
?? crates/nvpanel-daemon/src/watchers.rs
?? crates/nvpanel-daemon/tests/
?? crates/nvpanel-kde/tests/
?? crates/nvpanel-ui/src/app.rs
?? crates/nvpanel-ui/src/ipc.rs
?? crates/nvpanel-ui/src/main.rs
?? crates/nvpanel-ui/src/theme.rs
?? crates/nvpanel-ui/src/views/
?? docs/alteracoes/2026-12-18_1539-incremento-8-fase-3a-ui-fundacao-display.md
?? docs/alteracoes/2026-12-18_1557-incremento-8-1-hardening-pre-fase-3b.md
?? docs/alteracoes/2026-12-18_1605-auditoria-full-workspace.md
?? scripts/
```

### `git diff --stat`

```text
 Cargo.lock                                | 4802 +++++++++++++++++++++++++----
 crates/nvpanel-cli/Cargo.toml             |    1 +
 crates/nvpanel-cli/src/display.rs         |   96 +-
 crates/nvpanel-cli/src/main.rs            |   49 +-
 crates/nvpanel-cli/src/proxy.rs           |   39 +
 crates/nvpanel-cli/src/runner.rs          |  234 +-
 crates/nvpanel-core/Cargo.toml            |    1 +
 crates/nvpanel-core/src/lib.rs            |  389 ++-
 crates/nvpanel-daemon/Cargo.toml          |    2 +
 crates/nvpanel-daemon/src/dbus_service.rs |  641 +++-
 crates/nvpanel-daemon/src/hw/backend.rs   |    2 +
 crates/nvpanel-daemon/src/hw/nvapi.rs     |   25 +-
 crates/nvpanel-daemon/src/hw/nvml.rs      |   12 +-
 crates/nvpanel-daemon/src/hw/worker.rs    |  366 ++-
 crates/nvpanel-daemon/src/leases.rs       |  163 +-
 crates/nvpanel-daemon/src/lib.rs          |    1 +
 crates/nvpanel-daemon/src/main.rs         |  120 +-
 crates/nvpanel-daemon/src/profiles.rs     |   80 +-
 crates/nvpanel-daemon/src/watchdog.rs     |  310 +-
 crates/nvpanel-kde/Cargo.toml             |    2 +
 crates/nvpanel-kde/src/color.rs           |  139 +-
 crates/nvpanel-kde/src/color_state.rs     |  135 +-
 crates/nvpanel-kde/src/dbus_service.rs    |   90 +-
 crates/nvpanel-kde/src/icc.rs             |  363 ++-
 crates/nvpanel-kde/src/kscreen.rs         |  252 +-
 crates/nvpanel-kde/src/main.rs            |   28 +-
 crates/nvpanel-kde/src/watchers.rs        |  181 +-
 crates/nvpanel-nvkms/Cargo.toml           |    2 +
 crates/nvpanel-nvkms/src/abi.rs           |   33 +
 crates/nvpanel-nvkms/src/client.rs        |  425 ++-
 crates/nvpanel-ui/Cargo.toml              |   18 +
 crates/nvpanel-ui/src/lib.rs              |   55 +
 docs/CONTEXTO_PROJETO.md                  |   49 +-
 docs/arquitetura_nvpanel_rs_v2.md         |   81 +-
 system/dbus/org.nvpanel.Daemon.conf       |    5 +-
 35 files changed, 7961 insertions(+), 1230 deletions(-)
```

## 5. Checklist Explicito de Restricoes Obrigatorias

- [x] Nenhuma escrita ou mutacao executada na GPU real nem no monitor real (`kscreen-doctor` em modo de escrita, `SetDpyAttribute`, `nvidia-smi` de escrita ou janela grafica): todos os testes usam mocks, diretorios temporarios e `dbus-daemon` privado efemero com limpeza RAII.
- [x] Nenhum arquivo real em `~/.config/nvpanel` ou `~/.local/share/nvpanel` foi lido ou modificado.
- [x] Nenhum arquivo do sistema (`/etc`, `/usr`, `/var`, `~/.config/systemd`) foi instalado ou modificado.
- [x] `systemctl` e `sudo` nao foram executados.
- [x] `git commit` e `git push` nao foram executados.
- [x] Isolamento de privilegios preservado e verificado por `./scripts/ci-check.sh` (`nvpanel-ui` e `nvpanel-cli` sem dependencias de `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-nvkms`, `nvml-wrapper`, `libloading` ou `libc`).
- [x] Contratos IPC planos em `nvpanel-core` preservados sem `Option<T>` nem enums heterogeneos na fronteira `zvariant::Type`.
- [x] `VF_WRITE_VALIDATED` mantido estritamente como `false` em `crates/nvpanel-daemon/src/hw/nvapi.rs`.
- [x] `AllocDevice::versionString` em `nvpanel-nvkms` preenchido exclusivamente pela constante compilada via `encode_build_version_string()` (nunca copiado de `/proc/driver/nvidia/version`).
- [x] Ausencia de emojis e de travessoes longos validada em codigo, UI, scripts, documentacao e neste relatorio.
