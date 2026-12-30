# Relatorio de Alteracoes: Issue #14 (Watcher de Processos para `GpuProfile.auto_switch`)

- **Data**: 2026-12-30 21:48
- **Issue**: #14
- **Branch**: `fix/14-auto-switch-process-watcher`

## Causa Raiz

`GpuProfile` ja persistia `process_name` e `auto_switch` no TOML (e a tela `Perfis por Aplicativo` do `nvpanel-ui` expunha ambos os campos), mas o `nvpanel-daemon` nao possuia nenhum watcher em runtime para detectar processos em execucao e adquirir/liberar leases automaticamente.

## Alteracoes Realizadas

- `crates/nvpanel-daemon/src/dbus_service.rs`:
  - Adicionada constante `AUTO_SWITCH_LEASE_OWNER` (`"org.nvpanel.AutoSwitch"`) e metodos internos em `DaemonState` (`is_safe_mode_active`, `list_auto_switch_rules`, `acquire_auto_switch_lease`, `release_auto_switch_lease`, `release_all_auto_switch_leases`) reutilizando o fluxo verificado de carregamento do `ProfileStore`, revalidacao de limites da VBIOS, `ApplyLockCoordinator` e rollback atomico.
  - Nenhum contrato D-Bus ou politica Polkit foi alterado (exclusivamente perfis salvos no `ProfileStore` do daemon).
- `crates/nvpanel-daemon/src/process_watcher.rs` e `crates/nvpanel-daemon/src/lib.rs`:
  - Novo modulo com trait mockavel `ProcessScanner`, implementacao limitada `ProcFsScanner` (`MAX_SCANNED_PIDS = 8192`, `MAX_PROC_ENTRIES = 32768`, `MAX_COMM_BYTES = 128`, `MAX_CMDLINE_BYTES = 512`, ignorando threads do kernel/zumbis com `cmdline` vazio e suportando executaveis nativos e `.exe` via Wine/Proton), `process_matches_rule` (nome base exato case-insensitive sem falsos positivos por substring), `AutoSwitchController` (fast-path sem varredura `/proc` quando ocioso, respeito a `safe_mode_active`, protecao anti-retry-storm por PID e liberacao automatica em encerramento/mudanca de perfil/shutdown) e `spawn_process_watcher`.
  - Suite de testes unitarios e assincronos com `MockGpuBackend`, `MockScanner` e `/proc` temporario.
- `crates/nvpanel-daemon/src/main.rs`:
  - Inicializacao do `spawn_process_watcher` junto aos demais watchers e encerramento coordenado com timeout de 3s (com `abort()` em fallback) antes do `worker.shutdown()`.
- `docs/CONTEXTO_PROJETO.md`: registro minimo da entrega da issue #14.

## Verificacao

- `./scripts/ci-check.sh`: etapas `[0/6]` a `[6/6]` aprovadas com `0 warnings` no Clippy e suite completa do workspace verde (mocks/headless, sem execucao em hardware real).
