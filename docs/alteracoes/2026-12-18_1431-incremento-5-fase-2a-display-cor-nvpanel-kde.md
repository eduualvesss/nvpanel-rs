# Incremento 5: Fase 2A (Contratos de Display/Cor em `nvpanel-core` + Agente de Sessao `nvpanel-kde`)

- **Data:** 2026-12-18 14:31

Implementacao do **Incremento 5 (Fase 2A)** concluida e validada a partir do commit `cf489eb`.

## 1. Arquivos criados e modificados
- **Workspace raiz:**
  - `Cargo.toml`: adicionado `serde_json = "1.0"` em `[workspace.dependencies]` (mantendo `iced` e `nvpanel-nvkms` reservados).
  - `Cargo.lock`: atualizado com `serde_json` e dependencias transitivas.
- **`nvpanel-core`:**
  - `crates/nvpanel-core/src/lib.rs`: adicionados os contratos IPC planos (sem `Option<T>`) `TimingStandard` (`#[repr(u8)]` com `as_kscreen_str` e codec `u8` para `zbus::wire`), `ColorProfileTarget` (`#[repr(u8)]`), `DisplayModeInfo`, `DisplayOutputInfo`, `CustomModeRequest` (com `validate()`), `PendingDisplayChange` (com `none()`), `KdeDiagnostics`, helpers `validate_output_name`/`validate_vibrance`, novos erros em `CoreError` (`InvalidOutputName`, `InvalidCustomModeResolution`, `InvalidCustomModeRefresh`, `InvalidVibrance`) e testes unitarios de assinaturas `zvariant::Type`, roundtrip binario D-Bus e validacoes.
- **`nvpanel-kde`:**
  - `crates/nvpanel-kde/Cargo.toml`: configuradas dependencias do workspace (`nvpanel-core`, `tokio`, `zbus`, `serde`, `serde_json`, `thiserror`, `anyhow`, `tracing`, `tracing-subscriber`).
  - `crates/nvpanel-kde/src/lib.rs`: exportados os modulos `color`, `dbus_service`, `kscreen` e `rollback`.
  - `crates/nvpanel-kde/src/kscreen.rs` *(criado)*: trait assincrona `KScreenRunner: Send + Sync`, `RealKScreenRunner` via `tokio::process::Command::new("kscreen-doctor").args(...)` (execve direto, sem shell), limpeza de ANSI (`strip_ansi`), `KScreenBridge` (`list_outputs`, `add_custom_mode`, `remove_custom_mode`, `apply_mode`, `set_icc_profile` SDR/HDR/reset `sRGB` com validador de arquivo regular injetavel e bloqueio de `..`, `\0`, `\n`, aspas e extensoes invalidas) e testes com `MockKScreenRunner`.
  - `crates/nvpanel-kde/src/rollback.rs` *(criado)*: `DisplayRollbackManager` (timeout configuravel, padrao 15s, no maximo 1 transacao pendente, `RevertPlan`, token unico, cancelamento via `tokio::sync::oneshot`, `pending()`, `confirm(token)`, `revert_now()` e reversao automatica com `tracing::warn!`) e testes unitarios.
  - `crates/nvpanel-kde/src/color.rs` *(criado)*: trait `VibranceBackend: Send + Sync`, `ColorController` validando `-1024..=1023` antes da delegacao, `StubNvkmsBackend` (`is_available() == false`, `abi_status() == "pending_phase_2b_headers"`, `driver_version() == ""`, `get_vibrance == 0`, `set_vibrance == Err(ColorError::BackendUnavailable)`) e testes com `MockVibranceBackend`.
  - `crates/nvpanel-kde/src/dbus_service.rs` *(criado)*: `KdeState` e `KdeService` (`#[zbus::interface(name = "org.nvpanel.Kde")]`) com os 10 metodos Session D-Bus e testes de integracao interna e consistencia da unit systemd.
  - `crates/nvpanel-kde/src/main.rs` *(criado)*: binario `nvpanel-kde` com `tracing_subscriber` (`EnvFilter`), registro no Session D-Bus (`org.nvpanel.Kde` em `/org/nvpanel/Kde`), espera por `SIGTERM`/`SIGINT` e `revert_now()` automatico se houver mudanca pendente no encerramento.
- **Integracao `systemd --user`:**
  - `system/systemd/user/nvpanel-kde.service` *(criado)*: unit `Type=dbus`, `BusName=org.nvpanel.Kde`, `ExecStart=/usr/bin/nvpanel-kde`, `PartOf/After/WantedBy=graphical-session.target`, `Restart=on-failure`, `RestartSec=3`, `NoNewPrivileges=yes`.
- **`nvpanel-cli`:**
  - `crates/nvpanel-cli/src/kde_proxy.rs` *(criado)*: proxy `#[zbus::proxy]` para `org.nvpanel.Kde` no Session D-Bus (`connect_kde`).
  - `crates/nvpanel-cli/src/display.rs` *(criado)*: parser e executor dos 10 subcomandos `display` (`list`, `diagnostics`, `pending`, `add-mode`, `remove-mode`, `apply-mode`, `confirm`, `revert`, `set-icc`, `set-vibrance`) e testes unitarios de parsing.
  - `crates/nvpanel-cli/src/lib.rs` e `crates/nvpanel-cli/src/main.rs`: exportados `display` e `kde_proxy` e integrado o subcomando `display` sem alterar os subcomandos da Fase 1.
- **Documentacao:**
  - `docs/CONTEXTO_PROJETO.md`: Fase 2A registrada como concluida e Fase 2B (`nvpanel-nvkms` com headers `580xx` + trava de ABI) registrada como proximo passo.

## 2. Resultado de `cargo test --workspace`
**53 passed, 0 failed** (`0` em `nvpanel-nvkms` e `nvpanel-ui`):
- **`nvpanel-core` (15 passed):** 12 testes existentes + 3 novos testes de assinaturas/roundtrip D-Bus de Display/Cor, validacao de `CustomModeRequest` e limites de Digital Vibrance.
- **`nvpanel-daemon` (23 passed):** todos os testes da Fase 0 e Fase 1 preservados.
- **`nvpanel-kde` (11 passed):** cobrindo todos os 7 cenarios exigidos:
  1. Parse de `kscreen-doctor --json` com limpeza de ANSI e conversao para mHz: `kscreen::tests::list_outputs_strips_ansi_and_converts_refresh_rate_to_mhz` (`ok`).
  2. Geracao exata de argumentos CLI (`addCustomMode`, `removeCustomMode`, `apply_mode`, ICC SDR/HDR e reset `sRGB`): `kscreen::tests::generates_exact_kscreen_cli_arguments_for_modes_and_icc` (`ok`).
  3. Rejeicao de path traversal (`..`), extensoes invalidas, nomes de saida malformados e `mode_id` invalido: `kscreen::tests::rejects_path_traversal_invalid_extensions_and_malformed_outputs_before_exec` (`ok`).
  4. Rollback automatico ao expirar timeout curto (`50ms`) restaurando `previous_mode_id`: `rollback::tests::automatic_rollback_reverts_previous_mode_when_timer_expires` e `dbus_service::tests::kde_state_apply_mode_arms_rollback_rejects_second_and_auto_reverts` (`ok`).
  5. `confirm(token)`, `revert_now()` e rejeicao de segunda mudanca simultanea: `rollback::tests::confirm_cancels_timer_and_rejects_invalid_token_and_concurrent_changes` e `rollback::tests::revert_now_reverts_immediately_and_prevents_duplicate_timer_revert` (`ok`).
  6. Faixa de Digital Vibrance (`-1024..=1023`), comportamento seguro do `StubNvkmsBackend` e integracao de diagnostico/vibrance: `color::tests::stub_nvkms_backend_reports_unavailable_and_enforces_range`, `color::tests::color_controller_validates_bounds_before_delegating_to_backend` e `dbus_service::tests::kde_state_integrates_vibrance_backend_and_diagnostics` (`ok`).
  7. Consistencia entre `system/systemd/user/nvpanel-kde.service` e `nvpanel_core::dbus::KDE_BUS_NAME`: `dbus_service::tests::systemd_user_unit_matches_core_kde_dbus_constants` (`ok`).
- **`nvpanel-cli` (4 passed):** 2 testes existentes de `runner` + 2 novos testes de parsing dos subcomandos `display`.

## 3. Warnings do `cargo clippy --workspace --all-targets`
- **0 warnings de codigo Rust** em todos os crates.
- Permanecem apenas os 3 warnings esperados de manifesto no `Cargo.toml` raiz (`iced`, `nvpanel-nvkms` reservados e `workspace.package.repository`).

## 4. Confirmacoes de contrato e seguranca
- Nenhum `Option<T>` existe nos tipos IPC de `nvpanel-core`.
- Nenhum arquivo foi instalado no sistema operacional (`/usr`, `/etc`, `~/.config/systemd`) e nenhum `systemctl` foi executado.
- Nenhum comando alterou o monitor real (`kscreen-doctor` em modo de escrita nao foi executado; toda mutacao foi testada apenas contra `MockKScreenRunner`).
- Nenhum `git commit` ou `git push` foi executado, e as dependencias reservadas no `Cargo.toml` raiz foram preservadas.
