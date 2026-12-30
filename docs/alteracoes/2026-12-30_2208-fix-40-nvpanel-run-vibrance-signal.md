# Relatorio de Alteracoes: Issue #40 (Ordenacao de `vibrance_override` e Limpeza em `SIGINT`/`SIGTERM` no `nvpanel-run`)

- **Data**: 2026-12-30 22:08
- **Issue**: #40
- **Branch**: `fix/40-nvpanel-run-vibrance-signal`

## Causa Raiz

Em `crates/nvpanel-cli/src/runner.rs`, `execute_with_lease` chamava `apply_vibrance_override` antes de `proxy.acquire_lease(...)` (mutando o display mesmo quando a aquisicao do lease falhava) e aguardava `child.wait().await` sem capturar `SIGINT`/`SIGTERM`, encerrando sem restaurar o Digital Vibrance nem liberar explicitamente o lease quando interrompido.

## Alteracoes Realizadas

- `crates/nvpanel-cli/src/runner.rs`:
  - Adicionado `run_with_lease_and_vibrance_lifecycle` garantindo a ordem `acquire -> apply_vibrance -> spawn/wait -> restore_vibrance -> release` (sem mutar vibrance quando `acquire` falha).
  - Adicionados `wait_child_until_exit_or_signal` e `wait_termination_signal` (`SIGINT` -> `130`, `SIGTERM` -> `143` via `tokio::signal::unix`, sem `libc`), encerrando o processo filho e retornando ao fluxo de restauracao de vibrance e liberacao de lease.
  - Adicionados testes unitarios cobrindo a ordenacao de lifecycle (sucesso, erro de `acquire`, erro de `spawn`) e encerramento controlado por sinal.
- `docs/CONTEXTO_PROJETO.md`: registro minimo da correcao da issue #40.

## Verificacao

- `./scripts/ci-check.sh`: etapas `[0/6]` a `[6/6]` aprovadas com `0 warnings` (mocks/headless, sem hardware real).
