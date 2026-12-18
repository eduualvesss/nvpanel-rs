# Incremento 3: Fase 1A (Motor Interno do `nvpanel-daemon`)

- **Data:** 2026-12-18 13:42

Implementação do **Incremento 3 (Fase 1A: Motor Interno do `nvpanel-daemon`)** concluída e validada.

## 1. Arquivos criados e modificados
- **`nvpanel-core`:**
  - `crates/nvpanel-core/src/lib.rs`: adicionados os campos planos `drm_modeset`, `drm_fbdev`, `safe_mode_active` e `safe_mode_reason` (sem `Option<T>`) em `SystemDiagnostics` e atualizado o teste de contratos/assinaturas D-Bus.
- **`nvpanel-daemon`:**
  - `crates/nvpanel-daemon/Cargo.toml`: adicionadas dependências `nvml-wrapper`, `tokio`, `serde`, `toml` e `tracing` (via workspace).
  - `crates/nvpanel-daemon/src/lib.rs`: exporta `hw`, `leases`, `profiles` e `watchdog`.
  - `crates/nvpanel-daemon/src/hw/mod.rs`: exporta `backend`, `nvapi`, `nvml` e `worker`.
  - `crates/nvpanel-daemon/src/hw/backend.rs` *(criado)*: `HwError`, `FanSnapshot`, `HardwareSnapshot`, `GpuLimits` e trait `GpuBackend: Send`.
  - `crates/nvpanel-daemon/src/hw/nvml.rs` *(criado)*: `RealGpuBackend` (`Nvml` + `Option<NvApi>` best-effort, `mem_offset_mhz` direto sem fator, referência `max_clock_info(Clock::Graphics) * 1000` para normalização `GPC2CLK -> GPCCLK`, `power_limit_mw == 0` -> `power_default_mw`) e helper `read_sysfs_bool`.
  - `crates/nvpanel-daemon/src/hw/worker.rs` *(criado)*: `HardwareWorkerHandle` (`Clone + Send + Sync`) com thread dedicada (`std::sync::mpsc` + `tokio::sync::oneshot`), validação prévia, rollback atômico via `HardwareSnapshot`, loop determinístico de fan curve com histerese/trava crítica e desligamento seguro (`reset_to_stock` com fallback `set_fan_auto`).
  - `crates/nvpanel-daemon/src/watchdog.rs` *(criado)*: `WatchdogConfig`, `BootDecision`, `cmdline_has_safe_mode` (token exato `nvpanel.safe=1`), `evaluate_boot_safety`, `acquire_apply_lock` atômico, `release_apply_lock` e `schedule_lock_release`.
  - `crates/nvpanel-daemon/src/profiles.rs` *(criado)*: `ProfileStore` com `validate_profile_name` (`[a-zA-Z0-9_-]`, 1..=64), escrita atômica via temporário + `rename`, `list`/`load`/`save`/`delete` e `boot.toml`.
  - `crates/nvpanel-daemon/src/leases.rs` *(criado)*: `LeaseManager` com pilha de leases, proteção de dono em `release_by_id`, revogação em lote por `release_all_for_owner` sem reaplicação desnecessária quando o topo não muda, `list` e `effective_profile`.
- **Workspace / Documentação:**
  - `Cargo.lock`: atualizado com dependências transitivas do `tokio`.
  - `docs/CONTEXTO_PROJETO.md`: atualizado registrando a conclusão da Fase 1A e o próximo passo (Fase 1B).

## 2. Resultado de `cargo test --workspace`
**30 passed, 0 failed** (`0` em `nvpanel-cli`, `nvpanel-kde`, `nvpanel-nvkms`, `nvpanel-ui`):
- **`nvpanel-core` (12 passed):** contratos D-Bus (`SystemDiagnostics` atualizado), `FanCurveConfig::{validate, interpolate}`, TOML round-trip de `GpuProfile` e `enforce_monotonic_vf`.
- **`nvpanel-daemon` (18 passed):**
  - **NvAPI / NVML (7 passed):** ABI (`6188` B / `88844` B), `Send` + `!VF_WRITE_VALIDATED`, filtragem, normalização divisor `2` e `1`, e `read_sysfs_bool`.
  - **Cenário 1 — Rollback atômico (`worker.rs`):** `hw::worker::tests::apply_profile_rolls_back_atomically_on_mem_offset_failure` (`ok`).
  - **Cenário 2 — Travas de segurança (`worker.rs`):** `hw::worker::tests::apply_profile_enforces_safety_guards_without_mutating_hardware` e `worker_handle_is_send_and_sync` (`ok`).
  - **Cenário 3 — Fan loop com histerese e trava crítica (`worker.rs`):** `hw::worker::tests::fan_loop_applies_hysteresis_and_critical_override` (`ok`).
  - **Cenário 4 — Watchdog (`watchdog.rs`):** `cmdline_parser_detects_exact_safe_mode_token`, `evaluate_boot_safety_handles_normal_cmdline_and_stale_lock` e `schedule_lock_release_removes_lock_after_window` (`ok`).
  - **Cenário 5 — ProfileStore (`profiles.rs`):** `blocks_path_traversal_and_invalid_profile_names` e `atomic_save_load_list_delete_and_boot_profile` (`ok`).
  - **Cenário 6 — LeaseManager (`leases.rs`):** `stack_handles_intermediate_release_disconnect_and_base_fallback` e `disconnect_of_non_top_owner_does_not_reapply` (`ok`).

## 3. Warnings do `cargo clippy --workspace --all-targets`
- **0 warnings de código Rust** em todos os crates.
- Permanecem apenas os 4 warnings esperados de manifesto no `Cargo.toml` raiz para dependências reservadas às fases futuras (`iced`, `nvpanel-nvkms`, `tracing-subscriber`) e o campo `repository`.

## 4. Confirmação de segurança
- Nenhum comando de escrita ou mutação de estado na GPU real foi executado (todos os testes rodaram exclusivamente contra `MockGpuBackend` e arquivos temporários).
- Nenhum `git commit` ou `git push` foi executado, e as dependências reservadas do `Cargo.toml` raiz foram preservadas.
