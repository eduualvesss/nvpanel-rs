# Incremento 5.2: Hotfix zruntime vs Tokio reactor em `nvpanel-daemon`

- **Data:** 2026-12-18 14:46

Hotfix cirurgico no `nvpanel-daemon` para eliminar o risco de panico em runtime (`there is no reactor running`) quando `DaemonService::apply_profile` ou `DaemonService::apply_saved_profile` executam na thread `zruntime` do `zbus 6.7.0`.

## 1. Inspeção previa
- Confirmado que `watchdog::schedule_lock_release` (chamado em `DaemonState::apply_profile_authorized`) era o unico uso de API dependente de reactor Tokio (`tokio::spawn` + `tokio::time::sleep`) alcancavel a partir de metodos `#[zbus::interface]` em `DaemonService`.
- Nenhum uso de `tokio::process`, `tokio::fs` ou `tokio::time::timeout` existe em `nvpanel-daemon`.

## 2. Arquivos alterados
- `crates/nvpanel-daemon/src/watchdog.rs`:
  - Adicionada `schedule_lock_release_on(handle: &tokio::runtime::Handle, lock_path: PathBuf, stabilization_window: Duration) -> tokio::task::JoinHandle<()>` despachando o timer sempre via `handle.spawn(...)`.
  - Mantida `schedule_lock_release(...)` delegando para `schedule_lock_release_on(&tokio::runtime::Handle::current(), ...)`, enquanto todas as chamadas internas do daemon foram migradas para `schedule_lock_release_on` com passagem explicita do `Handle`.
  - Adicionado teste de regressao fora de contexto Tokio.
- `crates/nvpanel-daemon/src/dbus_service.rs`:
  - Injetado `runtime: tokio::runtime::Handle` em `DaemonState` (`DaemonState::new`).
  - Atualizado `DaemonState::apply_profile_authorized` para chamar `watchdog::schedule_lock_release_on(&self.runtime, ...)`.
  - Adicionados helper `setup_fixture_with_runtime`, executor minimo `block_on_without_tokio` e teste de regressao fora de contexto Tokio cobrindo `apply_profile_as` e `apply_saved_profile_as`.
- `crates/nvpanel-daemon/src/main.rs`:
  - Capturado `let runtime = tokio::runtime::Handle::current();` em `run_daemon()` e passado para `watchdog::schedule_lock_release_on(&runtime, ...)` no fluxo de boot seguro e para `DaemonState::new`.

## 3. Testes de regressao adicionados
1. `watchdog::tests::schedule_lock_release_on_removes_lock_from_non_tokio_thread_without_panic`: cria um runtime Tokio dedicado, cria `applying.lock` em diretorio temporario e invoca `schedule_lock_release_on(&handle, ..., 50ms)` dentro de `std::thread::spawn` confirmadamente sem contexto Tokio (`Handle::try_current().is_err()`), validando ausencia de panico e remocao automatica do lock.
2. `dbus_service::tests::apply_profile_runs_from_non_tokio_thread_and_releases_lock_without_panic`: instancia `DaemonState` com `MockGpuBackend`, `MockPolkitAuthorizer`, diretorio temporario de lock (`50ms`) e `Handle` de runtime Tokio em background, executando `apply_profile_as` e `apply_saved_profile_as` via `block_on_without_tokio` dentro de `std::thread::spawn`, comprovando sucesso sem panico, atualizacao do backend mock e remocao posterior do lock.

## 4. Resultado de `cargo test --workspace`
**58 passed, 0 failed** (`0` em `nvpanel-nvkms` e `nvpanel-ui`):
- `nvpanel-cli`: 4 passed, 0 failed.
- `nvpanel-core`: 15 passed, 0 failed.
- `nvpanel-daemon`: 25 passed, 0 failed (23 existentes + 2 novos testes de regressao fora de contexto Tokio).
- `nvpanel-kde`: 14 passed, 0 failed.

## 5. Warnings de `cargo clippy --workspace --all-targets`
- **0 warnings de codigo Rust** em todos os crates.
- Permanecem apenas os 3 warnings esperados de manifesto no `Cargo.toml` raiz (`iced`, `nvpanel-nvkms` e `workspace.package.repository`).

## 6. Confirmacoes de restricoes
- Nenhuma alteracao foi feita em `nvpanel-core`, `nvpanel-kde`, `nvpanel-nvkms`, `nvpanel-ui`, `nvpanel-cli` ou `Cargo.toml`.
- Nenhuma mutacao foi feita na GPU real nem no monitor real.
- Nenhum arquivo de sistema foi instalado ou modificado, e nenhum `systemctl`, `sudo`, `git commit` ou `git push` foi executado.
