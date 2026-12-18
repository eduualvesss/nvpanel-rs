# Incremento 4: Fase 1B (Servidor D-Bus, Polkit, Integração de Sistema e Migração da CLI)

- **Data:** 2026-12-18 14:18

Implementação do **Incremento 4 (Fase 1B: Servidor D-Bus, Polkit, Integração de Sistema e Migração da CLI)** concluída e validada, fechando a Fase 1 do `nvpanel-rs`.

## 1. Arquivos criados e modificados
- **`nvpanel-daemon`:**
  - `crates/nvpanel-daemon/Cargo.toml`: adicionadas dependências `zbus`, `anyhow` e `tracing-subscriber` (via workspace).
  - `crates/nvpanel-daemon/src/lib.rs`: exportados os módulos `polkit` e `dbus_service` junto a `hw`, `leases`, `profiles` e `watchdog`.
  - `crates/nvpanel-daemon/src/leases.rs`: adicionado helper `LeaseManager::clear_and_set_base` para `reset_to_stock`.
  - `crates/nvpanel-daemon/src/polkit.rs` *(criado)*: constantes `ACTION_APPLY_PROFILE`, `ACTION_MANAGE_PROFILES`, `ACTION_ACQUIRE_LEASE`, trait assíncrona `PolkitAuthorizer: Send + Sync` e implementação fail-closed `RealPolkitAuthorizer` consultando `org.freedesktop.PolicyKit1.Authority::CheckAuthorization` (`system-bus-name`, `flags = 0x1`).
  - `crates/nvpanel-daemon/src/dbus_service.rs` *(criado)*: `DaemonState`, `DaemonService` (`#[zbus::interface(name = "org.nvpanel.Daemon")]`) com 7 métodos somente leitura e 8 métodos mutáveis validados via `#[zbus(header)]` + Polkit, `handle_name_owner_changed`, `spawn_name_owner_watcher` e suíte de testes unitários com `MockGpuBackend` + `MockPolkitAuthorizer`.
  - `crates/nvpanel-daemon/src/main.rs` *(criado)*: ponto de entrada com `--reset` (para `ExecStopPost`) e inicialização normal (tracing `EnvFilter`, watchdog `evaluate_boot_safety`, `RealGpuBackend` + `HardwareWorkerHandle`, `boot.toml` com `applying.lock` + liberação em 20s, System D-Bus em `org.nvpanel.Daemon` / `/org/nvpanel/Daemon`, watcher `NameOwnerChanged` e encerramento limpo em `SIGTERM`/`SIGINT`).
- **Integração de sistema (`system/`):**
  - `system/systemd/nvpanel-daemon.service` *(criado)*: `Type=dbus`, `BusName=org.nvpanel.Daemon`, `ExecStart=/usr/bin/nvpanel-daemon`, `ExecStopPost=/usr/bin/nvpanel-daemon --reset` e endurecimento compatível com NVIDIA, `/etc/nvpanel`, `/var/lib/nvpanel`, `/sys/module/nvidia_drm/parameters/` e `/proc/cmdline`.
  - `system/dbus/org.nvpanel.Daemon.conf` *(criado)*: posse restrita a `root` e envio/introspecção abertos no barramento (autorização granular delegada ao Polkit no daemon).
  - `system/polkit/org.nvpanel.daemon.policy` *(criado)*: políticas das 3 ações (`apply-profile` e `manage-profiles` com `auth_admin_keep`; `acquire-lease` com `allow_active=yes`).
  - `system/udev/99-nvpanel.rules` *(criado)*: regra mínima `TAG+="systemd"` para nós `nvidia*`, `nvidia-modeset` e `nvidiactl`, sem alterar permissões do driver.
- **`nvpanel-cli` (migração para cliente D-Bus puro + `nvpanel-run`):**
  - `crates/nvpanel-cli/Cargo.toml`: removidas as dependências `nvpanel-daemon` e `nvml-wrapper`; adicionados `zbus` e `tokio` (via workspace) e declarados os binários `nvpanel-cli` e `nvpanel-run`.
  - `crates/nvpanel-cli/src/lib.rs` *(criado)*: exporta `proxy` e `runner`.
  - `crates/nvpanel-cli/src/proxy.rs` *(criado)*: proxy `#[zbus::proxy]` para `org.nvpanel.Daemon` com `allow_interactive_auth` nos métodos mutáveis e helper `connect_daemon`.
  - `crates/nvpanel-cli/src/runner.rs` *(criado)*: fluxo compartilhado `--profile <name> -- <cmd> [args...]` mantendo a conexão System D-Bus viva durante a execução do processo filho, liberando o lease ao encerrar e propagando o código de saída exato do filho.
  - `crates/nvpanel-cli/src/main.rs`: migrado para subcomandos D-Bus puros (`status`, `vf-curve`, `profiles list|show|apply|delete`, `leases`, `reset`, `run`).
  - `crates/nvpanel-cli/src/bin/nvpanel_run.rs` *(criado)*: binário dedicado `nvpanel-run`.
- **Workspace / Documentação:**
  - `Cargo.lock`: atualizado com dependências transitivas de `tracing-subscriber`.
  - `docs/CONTEXTO_PROJETO.md`: Fase 1 marcada como **CONCLUÍDA** e Fase 2 (`nvpanel-nvkms` + `nvpanel-kde`) registrada como próximo passo.

## 2. Resultado de `cargo test --workspace`
**37 passed, 0 failed** (`0` em `nvpanel-kde`, `nvpanel-nvkms`, `nvpanel-ui`):
- **`nvpanel-core` (12 passed):** contratos D-Bus, `FanCurveConfig::{validate, interpolate}`, TOML round-trip de `GpuProfile` e `enforce_monotonic_vf`.
- **`nvpanel-cli` (2 passed):** `runner::tests::parse_run_args_accepts_profile_and_command` e `parse_run_args_rejects_missing_profile_or_command`.
- **`nvpanel-daemon` (23 passed):** 18 testes da Fase 0/1A + 5 novos cenários da Fase 1B:
  1. **Negação Polkit sem efeitos colaterais:** `dbus_service::tests::polkit_denial_blocks_all_mutating_methods_without_side_effects` (`ok`).
  2. **`acquire_lease` com rollback de pilha em falha de hardware:** `dbus_service::tests::acquire_lease_applies_saved_profile_and_rolls_back_stack_on_hw_failure` (`ok`).
  3. **`apply_profile` sob lease ativo:** `dbus_service::tests::apply_profile_updates_base_without_overriding_active_lease_until_release` (`ok`).
  4. **`handle_name_owner_changed` e restauração após desconexão:** `dbus_service::tests::handle_name_owner_changed_cleans_disconnected_client_leases_and_restores_previous` (`ok`).
  5. **Consistência entre `system/` e constantes Rust:** `dbus_service::tests::system_integration_files_match_core_and_polkit_constants` (`ok`).

## 3. Warnings do `cargo clippy --workspace --all-targets`
- **0 warnings de código Rust** em todos os crates.
- Permanecem apenas os 3 warnings esperados de manifesto no `Cargo.toml` raiz (`iced`, `nvpanel-nvkms` reservados às fases seguintes e `workspace.package.repository`).

## 4. Confirmação de segurança
- Nenhum arquivo foi instalado no sistema operacional (nada copiado para `/etc`, `/usr` ou `/var`, sem `systemctl` ou `sudo`).
- Nenhum comando que altere o estado real da GPU foi executado (todos os testes rodaram contra `MockGpuBackend`, `MockPolkitAuthorizer` e diretórios temporários).
- Nenhum `git commit` ou `git push` foi executado, e as dependências reservadas no `Cargo.toml` raiz foram preservadas.
