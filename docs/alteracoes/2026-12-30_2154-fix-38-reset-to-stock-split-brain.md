# Relatorio de Alteracoes: Issue #38 (Fix split-brain estado/hardware em `DaemonState::reset_to_stock_as`)

- **Data**: 2026-12-30 21:54
- **Issue**: #38
- **Branch**: `fix/38-reset-to-stock-split-brain`

## Causa Raiz

Em `crates/nvpanel-daemon/src/dbus_service.rs`, `DaemonState::reset_to_stock_as` executava `mgr.clear_and_set_base(GpuProfile::stock_default())` antes de chamar `self.worker.reset_to_stock().await`, liberava `applying.lock` incondicionalmente mesmo em erro e nao passava falhas por `self.handle_hw_error(...)`. Em caso de falha no reset do hardware, o daemon apagava os leases e reportava `"stock"` enquanto a GPU mantinha o perfil anterior (split-brain).

## Alteracoes Realizadas

- `crates/nvpanel-daemon/src/dbus_service.rs`:
  - Reordenado `reset_to_stock_as` para validar integridade do mutex `leases`, executar `self.worker.reset_to_stock().await` primeiro e somente limpar `LeaseManager` / liberar `applying.lock` quando o reset de hardware concluir com sucesso.
  - Em caso de falha, invalida cache de leitura, registra log `"Aviso"` e delega o erro a `self.handle_hw_error("ResetToStock", err)`, preservando leases, perfil base e `applying.lock`.
  - Adicionado teste de regressao `reset_to_stock_failure_preserves_leases_base_profile_and_lock` (com `fail_reset_to_stock` no `MockGpuBackend`).
- `docs/CONTEXTO_PROJETO.md`: registro minimo da correcao da issue #38.

## Verificacao

- `cargo test -p nvpanel-daemon --lib reset_to_stock_failure_preserves_leases_base_profile_and_lock`: falhou antes da correcao (RED) e passou apos a correcao (GREEN).
- `./scripts/ci-check.sh`: etapas `[0/6]` a `[6/6]` aprovadas com `0 warnings` (mocks/headless, sem hardware real).
