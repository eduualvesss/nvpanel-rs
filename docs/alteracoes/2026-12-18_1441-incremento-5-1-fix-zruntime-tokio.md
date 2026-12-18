# Incremento 5.1: Hotfix zruntime vs Tokio reactor em `nvpanel-kde`

- **Data:** 2026-12-18 14:41

Hotfix cirurgico no agente `nvpanel-kde` para eliminar o panico em runtime (`there is no reactor running, must be called from the context of a Tokio 1.x runtime`) quando metodos `#[zbus::interface]` executam na thread `zruntime` do `zbus 6.7.0`.

## 1. Arquivos editados
- `crates/nvpanel-kde/src/kscreen.rs`:
  - `RealKScreenRunner` agora armazena `runtime: tokio::runtime::Handle` (construtores `new(Handle)` e `from_current()`).
  - `RealKScreenRunner::run` delega a execucao de `tokio::process::Command::new("kscreen-doctor")` via `self.runtime.spawn(async move { ... }).await`, convertendo `JoinError` e `io::Error` para `KScreenError::SpawnFailed`, preservando execucao direta via `execve` (sem shell) e toda a validacao de seguranca existente.
  - Adicionado helper de teste `block_on_without_tokio` e teste de regressao em `std::thread::spawn` sem contexto Tokio.
- `crates/nvpanel-kde/src/rollback.rs`:
  - `DisplayRollbackManager` agora armazena `runtime: tokio::runtime::Handle` (`new(bridge, timeout, runtime)` e `with_default_timeout(bridge, runtime)`).
  - `DisplayRollbackManager::arm` usa `self.runtime.spawn(...)` em vez de `tokio::spawn(...)`, garantindo que o timer `tokio::time::sleep` e o `tokio::select!` rodem dentro do runtime Tokio mesmo quando `arm()` e chamado na thread `zruntime`.
  - Testes existentes atualizados para injetar `Handle::current()`, mais novo teste de regressao a partir de `std::thread::spawn`.
- `crates/nvpanel-kde/src/dbus_service.rs`:
  - Testes unitarios atualizados para passar `tokio::runtime::Handle::current()` ao `DisplayRollbackManager`.
  - Adicionado teste de regressao executando `KdeState::apply_mode` a partir de uma `std::thread::spawn` sem contexto Tokio.
- `crates/nvpanel-kde/src/main.rs`:
  - Captura `let runtime = tokio::runtime::Handle::current();` dentro de `#[tokio::main]` e injeta em `RealKScreenRunner::new` e `DisplayRollbackManager::new`.

## 2. Testes de regressao adicionados
1. `kscreen::tests::real_kscreen_runner_executes_from_non_tokio_thread_without_panic`: cria um runtime Tokio dedicado, instancia `RealKScreenRunner::new(handle)` e, dentro de uma `std::thread::spawn` confirmadamente sem contexto Tokio (`Handle::try_current().is_err()`), executa `exec_command("echo", ...)` e `runner.run(&["--help"])` (somente leitura) sem panico.
2. `rollback::tests::arm_rollback_from_non_tokio_thread_reverts_automatically_without_panic`: agenda `DisplayRollbackManager::arm` com timeout de `50ms` a partir de uma `std::thread::spawn` sem contexto Tokio e confirma a reversao automatica do modo anterior (`output.DP-1.mode.2`) sem panico.
3. `dbus_service::tests::kde_state_apply_mode_runs_from_non_tokio_thread_without_panic`: executa `KdeState::apply_mode("DP-1", "1")` em `std::thread::spawn` via executor minimo fora do Tokio (`block_on_without_tokio`), comprovando `tokio::sync::Mutex` + `KScreenBridge` + `DisplayRollbackManager::arm` + reversao automatica sem panico.

## 3. Auditoria somente leitura em `nvpanel-daemon/src/dbus_service.rs`
**Risco encontrado (nao editado neste hotfix, conforme restricao):**
- Em `crates/nvpanel-daemon/src/dbus_service.rs:175`, `DaemonState::apply_profile_authorized` (chamado pelos metodos `#[zbus::interface]` `DaemonService::apply_profile` e `DaemonService::apply_saved_profile`, que rodam na thread `zruntime`) chama `watchdog::schedule_lock_release(self.watchdog.lock_path.clone(), self.watchdog.stabilization_window)`.
- Em `crates/nvpanel-daemon/src/watchdog.rs:166-176`, `schedule_lock_release` executa `tokio::spawn(async move { tokio::time::sleep(...).await; ... })` diretamente, sem `tokio::runtime::Handle`.
- Portanto, ao chamar `ApplyProfile` ou `ApplySavedProfile` via D-Bus ao vivo no `nvpanel-daemon`, ocorrera o mesmo panico (`there is no reactor running`) apos aplicar o perfil no hardware.
- Os demais caminhos alcancaveis por `DaemonService` nao apresentam risco de reactor Tokio:
  - `HardwareWorkerHandle` (`hw/worker.rs`): usa `std::sync::mpsc` + thread OS dedicada + `tokio::sync::oneshot` (agnostico de executor).
  - `DaemonState::apply_lock`: `tokio::sync::Mutex` (agnostico de executor).
  - `RealPolkitAuthorizer`: usa apenas `zbus::Connection` / proxy `zbus`.
  - `ProfileStore` e `watchdog::{acquire_apply_lock, release_apply_lock}`: usam `std::fs` sincrono.
  - `spawn_name_owner_watcher` (`dbus_service.rs:442`) e a chamada de boot em `main.rs:105`: executam dentro de `#[tokio::main]` (seguros).
- Recomendacao para proximo hotfix dedicado em `nvpanel-daemon`: injetar `tokio::runtime::Handle` em `DaemonState` (ou em `watchdog::schedule_lock_release_on(handle, ...)`), no mesmo padrao aplicado aqui em `nvpanel-kde`.

## 4. Resultado de `cargo test --workspace`
**56 passed, 0 failed** (`0` em `nvpanel-nvkms` e `nvpanel-ui`):
- `nvpanel-cli`: 4 passed, 0 failed.
- `nvpanel-core`: 15 passed, 0 failed.
- `nvpanel-daemon`: 23 passed, 0 failed.
- `nvpanel-kde`: 14 passed, 0 failed (11 existentes + 3 novos testes de regressao fora de contexto Tokio).

## 5. Warnings de `cargo clippy --workspace --all-targets`
- **0 warnings de codigo Rust** em todos os crates.
- Permanecem apenas os 3 warnings esperados de manifesto no `Cargo.toml` raiz (`iced`, `nvpanel-nvkms` e `workspace.package.repository`).

## 6. Confirmacoes de restricoes
- Nenhuma alteracao foi feita em `nvpanel-daemon`, `nvpanel-core`, `nvpanel-nvkms`, `nvpanel-ui` ou `Cargo.toml`.
- Nenhum arquivo do sistema operacional foi instalado ou modificado, e nenhum `systemctl`, `sudo`, `git commit` ou `git push` foi executado.
- Nenhuma mutacao foi feita na GPU nem no monitor real.
