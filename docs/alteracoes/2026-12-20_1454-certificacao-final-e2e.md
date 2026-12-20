# Certificacao Final E2E, Cobertura, Otimizacao e Autocorrecao (`nvpanel-rs`)

Data/hora: `2026-12-20 14:54 -03`
Ambiente: CachyOS / Arch Linux (`linux-cachyos-lts`), KDE Plasma 6 (Wayland), Fish shell, Rust Stable Edition 2021, 24 nucleos (`nproc = 24`), `264G` livres em `/home`.

## 1. Descobertas da Onda 0 e Decisoes de Execucao

- **Baseline real confirmado (`./scripts/ci-check.sh`)**: `178 passed / 0 failed / 2 ignored` (180 totais), `0 warnings`.
  - Divergencia historica confirmada e corrigida: `README.md` (linha 56) e `docs/arquitetura_nvpanel_rs_v2.md` (linha 145) citavam `177`, enquanto `docs/CONTEXTO_PROJETO.md` e `2026-12-20_1415-gate-final.md` citavam `178`.
- **Ferramentas disponiveis**:
  - `dbus-daemon`: `/usr/bin/dbus-daemon` (OK)
  - `desktop-file-validate`: `/usr/bin/desktop-file-validate` (OK)
  - `xmllint`: `/usr/bin/xmllint` (OK)
  - `makepkg`: `/usr/bin/makepkg` (OK)
  - `python3`: `/usr/bin/python3` (OK)
  - `rg`: `/usr/bin/rg` (OK)
  - `fd`: `/usr/bin/fd` (OK)
  - `cargo-llvm-cov`: ausente (`error: no such command: llvm-cov`) -> registrado como `NAO VERIFICAVEL (cargo-llvm-cov ausente)`; nao foi instalado.
- **Paralelismo**: com `264G` livres (>= 15 GB) e `nproc = 24`, a Onda 1 rodou em 2 micro-ondas paralelas (`1A`: Subagentes 1 e 4; `1B`: Subagentes 2, 3 e 5), cada build com `CARGO_TARGET_DIR=target/subagent-<N>` e `-j 8` (maximo de 3 builds concorrentes). Ao iniciar a Onda 2, apenas `target/subagent-1`..`target/subagent-5` foram removidos.
- **Manifestos e dependencias (`Cargo.toml` / `Cargo.lock`)**:
  - `tempfile` nao estava descompactado no cache offline (`~/.cargo/registry/src/`); nenhum `Cargo.toml` nem `Cargo.lock` foi alterado. Todos os helpers de teste usam `TempWorkDir` em `std` com remocao automatica no `Drop`.
  - Criterio real de isolamento em `scripts/ci-check.sh` (`[2/5]`): `rg -n '^\s*(nvpanel-daemon|nvpanel-kde|nvpanel-nvkms|nvml-wrapper|libloading|libc)\b'` em `crates/nvpanel-ui/Cargo.toml` e `crates/nvpanel-cli/Cargo.toml`.
- **Confirmacao de barramentos D-Bus e pontos de injecao**:
  - `org.nvpanel.Daemon`: System D-Bus (`Connection::system()`, respeita `DBUS_SYSTEM_BUS_ADDRESS`).
  - `org.nvpanel.Kde`: Session D-Bus (`Connection::session()`, respeita `DBUS_SESSION_BUS_ADDRESS`).
  - `org.freedesktop.PolicyKit1.Authority`: System D-Bus (`RealPolkitAuthorizer::new(connection)` ja aceitava `Connection` injetada).
  - `org.freedesktop.DBus` (`NameOwnerChanged`): System D-Bus (`spawn_name_owner_watcher_with_shutdown` ja aceitava `Connection` injetada).
  - `org.freedesktop.login1.Manager` (`PrepareForSleep`): System D-Bus. Adicionados `spawn_login1_resume_watcher_with_address` em `nvpanel-daemon/src/watchers.rs` e `spawn_login1_sleep_watcher_with_address` em `nvpanel-kde/src/watchers.rs` para injecao de endereco privado sem race em env vars globais.
  - `nvpanel-ui/src/ipc.rs`: refatoracao minima para `pub struct IpcClient` com `with_addresses`, mantendo todas as funcoes livres publicas existentes delegando para `OnceLock<IpcClient>`.
  - Guarda contra root em `nvpanel-ui`: `nvpanel_ui::is_effective_root_status` em `crates/nvpanel-ui/src/lib.rs`.
- **Decisao sobre `nvpanel-daemon --reset` (Pilar 3)**:
  - Nenhuma flag CLI `--lock-path` foi adicionada.
  - `is_effective_root_status` fail-closed (ausente/corrompido/UID=0/EUID=0 => `true`).
  - `resolve_reset_lock_path` e `should_skip_hw_reset_for_test` ignoram completamente `NVPANEL_TEST_LOCK_PATH` e `NVPANEL_TEST_SKIP_HW_RESET` quando `is_root == true`, mantendo `/var/lib/nvpanel/applying.lock` e o reset real da GPU em producao.
  - Somente quando nao-root comprovado, `NVPANEL_TEST_LOCK_PATH` redireciona o lock e `NVPANEL_TEST_SKIP_HW_RESET=1` omite `nvml::init()`.
  - O teste `daemon_bin_reset_clears_lock_on_success_and_preserves_on_crash_service_result` aborta com `assert!(!is_effective_root_status(&status))` se executado como root e valida `SERVICE_RESULT` = `success`, ausente, `signal`, `oom-kill` e `exit-code`.
- **Layout de binarios Cargo neste ambiente**:
  - Os executaveis de testes de integracao sao emitidos em `target/<profile>/build/<pkg>/<hash>/out/<test-bin>` (nao em `deps/`). `resolve_workspace_bin` suporta `NVPANEL_BIN_DIR`, `deps/` e `build/<pkg>/<hash>/out/`, falhando com `panic!` explicito caso o binario nao exista.

## 2. Matriz dos 4 Pilares e Ferramentas

| Item | Status | Evidencia principal |
| --- | --- | --- |
| Pilar 1 - E2E Cliente <-> Servidor em `dbus-daemon` privado | PASS | `e2e_cli_daemon_status_profiles_apply_and_reset`, `e2e_nvpanel_run_acquires_propagates_exit_code_and_releases`, `e2e_nvpanel_run_releases_lease_when_spawn_fails`, `e2e_cli_kde_display_list_vibrance_calibrate_and_reset_icc`, `e2e_ui_ipc_daemon_and_kde_roundtrip`, `e2e_ui_ipc_cache_reuses_invalidates_on_transport_error_and_keeps_on_domain_error`, `static_parity_ui_ipc_matches_daemon_and_kde_dbus_interfaces` (`15/15` Daemon, `11/12` KDE; `set_icc_profile` exclusivo do CLI) |
| Pilar 2 - Wire D-Bus real Polkit e Watchers | PASS | `polkit_wire_authorized`, `polkit_wire_denied`, `polkit_wire_cancelled`, `polkit_wire_service_missing_fails_closed`, `polkit_wire_empty_sender_rejected`, `login1_wire_prepare_for_sleep_ignores_true_and_reapplies_on_false`, `name_owner_changed_wire_cleans_lease_on_abrupt_client_disconnect`, `kde_login1_wire_prepare_for_sleep_triggers_debounced_color_reapply` |
| Pilar 3 - Subprocessos e funcoes puras startup/CLI/UI/rollback | PASS | `cli_bin_help_cvt_recovery_guide_and_invalid_args`, `cli_bin_service_unknown_prints_systemd_hint`, `run_bin_help_and_invalid_args`, `daemon_bin_reset_clears_lock_on_success_and_preserves_on_crash_service_result`, `root_guard_tests::*`, `all_message_variants_transition_state_deterministically` (89 variantes), `headless_view_renders_all_tabs_in_extreme_states`, `fan_curve_geometry_*`, `vf_curve_geometry_*`, `theme::tests::*`, `rollback::tests::*` |
| Pilar 4 - Inventario de cobertura por funcao | PASS (ressalva `PARCIAL`) | `docs/alteracoes/inventario-cobertura-funcoes.csv`: `717` itens (`655 COBERTA_POR_INSPECAO`, `59 HARDWARE_SO_ONLY`, `3 PARCIAL`). Metodo: script `python3` + verificacao de referencia em corpos de testes (`rg`-equivalente) e alcancabilidade transitiva. Nota honesta: existencia do nome do teste nao substitui prova de cobertura de linha por `llvm-cov`. |
| `dbus-daemon` | PASS | `/usr/bin/dbus-daemon` (sanity test metodo + broadcast signal aprovado nos 3 crates) |
| `desktop-file-validate` | PASS | exit 0, 0 hints apos ajuste de `Categories=Settings;HardwareSettings;` |
| `xmllint` | PASS | `xmllint --noout system/icons/nvpanel.svg` exit 0 |
| `makepkg --printsrcinfo` | PASS | exit 0 (`pkgver=0.1.0`, `license=MIT`, `depends=polkit, dbus, libkscreen, nvidia-utils`, `sha256sums=SKIP`) |
| `cargo-llvm-cov` | NAO VERIFICAVEL | Ausente no ambiente; nao instalado |

## 3. Correcoes e Otimizacoes Aplicadas

| Categoria | Arquivo | Causa / Medicao antes-depois | Teste / Evidencia |
| --- | --- | --- | --- |
| CLI UX | `crates/nvpanel-cli/src/bin/nvpanel_run.rs` | Tratamento explicito de `--help`/`-h` em stdout com exit code `0` (mantendo exit code `2` para args invalidos) | `run_bin_help_and_invalid_args` |
| Testabilidade IPC | `crates/nvpanel-ui/src/ipc.rs` | Refatoracao minima para `IpcClient` com `with_addresses` e inspecao sincrona de cache, preservando funcoes livres publicas | `e2e_ui_ipc_daemon_and_kde_roundtrip`, `e2e_ui_ipc_cache_reuses_invalidates_on_transport_error_and_keeps_on_domain_error` |
| Testabilidade Watchers | `crates/nvpanel-daemon/src/watchers.rs`, `crates/nvpanel-kde/src/watchers.rs` | Adicionados `spawn_login1_resume_watcher_with_address` e `spawn_login1_sleep_watcher_with_address` | `login1_wire_prepare_for_sleep_ignores_true_and_reapplies_on_false`, `kde_login1_wire_prepare_for_sleep_triggers_debounced_color_reapply` |
| Testabilidade `--reset` | `crates/nvpanel-daemon/src/main.rs` | `is_effective_root_status` fail-closed + `resolve_reset_lock_path` + `should_skip_hw_reset_for_test` (ignorados como root, sem `--lock-path`) | `daemon_bin_reset_clears_lock_on_success_and_preserves_on_crash_service_result` |
| Otimizacao medida | `crates/nvpanel-ui/src/views/charts.rs` | Extracao pura `build_fan_curve_geometry` / `build_vf_curve_geometry` com `Vec::with_capacity` e sem clonar pontos (`iters=20000`, debug): Fan 32 pts `92.392 ms -> 67.215 ms` (`-27.2%`); VF 80 pts `299.656 ms -> 215.010 ms` (`-28.2%`). `canvas::Cache` nao adicionado por nao haver estado persistente em `NvPanelApp`. | `benchmark_chart_geometry_before_vs_after`, `fan_curve_geometry_handles_zero_one_32_points_unsorted_and_clamped_limits`, `vf_curve_geometry_handles_zero_one_80_points_and_degenerate_ranges` |
| Otimizacao medida | `crates/nvpanel-daemon/src/dbus_service.rs` | `DaemonState::get_telemetry` compara `active_profile` emprestado com ordem fixa `leases -> read_cache` sem clonar `String` em cache hit (`50000` hits, debug, alocador contador): `53.359 ms -> 47.264 ms` (`-11.4%`), `300000 -> 250000` alocacoes (`-16.7%`), `2900000 -> 2650000` bytes (`-8.6%`). | `tests/cache_perf_measure.rs`, `read_cache_serves_within_ttl_and_invalidates_immediately_on_mutation` |
| Autocorrecao (flake release) | `crates/nvpanel-kde/src/kscreen.rs` | `real_kscreen_runner_timeout_prevents_post_sleep_side_effect` falhou uma vez em `--release` paralelo por corrida `ETXTBSY` ao gravar e executar script imediatamente. Corrigidos os dois testes de timeout (`#[cfg(test)]`) para usar `/bin/sh -c` com mensagem de erro detalhada. | `cargo test --workspace --release --no-fail-fast` (`48 passed / 0 failed` em `nvpanel-kde --lib`) |
| CI / Packaging | `scripts/ci-check.sh` | Etapa `[5/5]` atualizada para `cargo build --bins && cargo test --workspace --no-fail-fast` (gate autonomo do zero) | `./scripts/ci-check.sh` exit 0 |
| Packaging / Desktop | `system/applications/nvpanel.desktop` | `Categories=System;Settings;HardwareSettings;` -> `Categories=Settings;HardwareSettings;` (elimina hint de multiplas categorias principais) | `desktop-file-validate` exit 0, 0 hints |
| Docs / Install | `packaging/arch/nvpanel-rs.install`, `README.md`, `docs/arquitetura_nvpanel_rs_v2.md`, `docs/CONTEXTO_PROJETO.md` | Corrigido uso de `scripts/revendor-nvidia-headers.sh <versao> <checkout>`; corrigido `177 -> 178` da Fase 4; precisada frase de dependencias transitivas em `README.md`; adicionados numeros finais da certificacao | Validacao documental e higiene |

## 4. Resultados de Validacao (Debug e Release)

### Gate `./scripts/ci-check.sh`
- `[1/5]` Invariante `zruntime`: OK (0 ocorrencias proibidas).
- `[2/5]` Isolamento de linkagem (`nvpanel-ui`, `nvpanel-cli`): OK.
- `[3/5]` Validacao estatica (`PKGBUILD v0.1.0`, `MIT`, 5 binarios, ABI NVKMS `580.196.11`, `.desktop`, `.svg` flat, higiene): OK; `desktop-file-validate` aprovado (0 hints).
- `[4/5]` `cargo clippy --workspace --all-targets -- -D warnings`: OK (0 warnings).
- `[5/5]` `cargo build --bins && cargo test --workspace --no-fail-fast`: OK (`240 passed / 0 failed / 2 ignored`).

### Suite `cargo test --workspace --release --no-fail-fast` e demais checks
- `cargo test -p nvpanel-ui static_parity_ui_ipc_matches_daemon_and_kde_dbus_interfaces`: `1 passed / 0 failed`.
- `cargo check --workspace --all-targets`: exit 0.
- `cargo build --release --bins`: exit 0.
- `cargo check --workspace --release`: exit 0.
- `cargo test --workspace --release --no-fail-fast`: exit 0 (`240 passed / 0 failed / 2 ignored`, apos correcao `ETXTBSY` em `kscreen.rs`).

### Contagem de testes por crate (debug e release identicos)

| Crate | Baseline (Fase 4) | Final (debug/release) | Delta | Detalhamento |
| --- | --- | --- | --- | --- |
| `nvpanel-cli` | `10 / 0 / 0` | `13 / 0 / 0` | `+3` | 10 unit + 3 `cli_subprocess` |
| `nvpanel-core` | `27 / 0 / 0` | `43 / 0 / 0` | `+16` | 43 unit |
| `nvpanel-daemon` | `46 / 0 / 1` | `62 / 0 / 1` | `+16` | 45 lib + 3 main + 1 `cache_perf_measure` + 1 `daemon_reset_subprocess` + 1 `dbus_zruntime_integration` + 4 `e2e_cli_and_run` + 7 `wire_polkit_and_watchers` |
| `nvpanel-kde` | `39 / 0 / 0` | `52 / 0 / 0` | `+13` | 48 unit + 1 `dbus_zruntime_integration` + 2 `e2e_cli_kde` + 1 `wire_login1_kde` |
| `nvpanel-nvkms` | `18 / 0 / 1` | `22 / 0 / 1` | `+4` | 22 unit (`real_hardware_readonly_probe_smoke_test` ignored) |
| `nvpanel-ui` | `38 / 0 / 0` | `48 / 0 / 0` | `+10` | 44 unit + 4 `ipc_e2e` |
| **Total** | **`178 / 0 / 2` (180)** | **`240 / 0 / 2` (242)** | **`+62`** | 2 testes de hardware real permanecem `#[ignore]` |

## 5. `cargo tree`, Packaging e Scans Estaticos Finais

- `cargo tree -p nvpanel-ui --edges normal`: ausentes `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-nvkms`, `nvml-wrapper`. `libc v0.2.191` apenas transitivo. `libloading` apenas transitivo via `iced`/`wgpu-hal`/`wayland-sys` (`v0.7.4` e `v0.8.9`).
- `cargo tree -p nvpanel-cli --edges normal`: ausentes inclusive transitivamente `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-nvkms`, `nvml-wrapper`, `libloading`. `libc v0.2.191` apenas transitivo.
- `cargo tree --duplicates`: duplicidades transitivas esperadas do ecossistema (`zbus 4.4.0` via `dark-light`/`iced_core` vs `6.7.0` direto; `libloading 0.7.4/0.8.9/0.9.1`; `thiserror 1.0/2.0`; `syn 2/3`; `smithay-client-toolkit 0.19/0.20`).
- `bash -n packaging/arch/PKGBUILD packaging/arch/nvpanel-rs.install scripts/*.sh`: exit 0.
- `VF_WRITE_VALIDATED`: `pub const VF_WRITE_VALIDATED: bool = false;` em `crates/nvpanel-daemon/src/hw/nvapi.rs:16`.
- ABI NVKMS: `580.196.11` sincronizado entre `headers/nvidia-580.196.11/VERSION.txt`, `crates/nvpanel-nvkms/build.rs:12` e `packaging/arch/nvpanel-rs.install`.
- Panicos em producao (`unwrap`/`expect`/`panic!`/`todo!`/`unimplemented!` fora de `build.rs` e `#[cfg(test)]`): `0`.
- Execucoes via shell em `crates/*/src/`: `0`.
- `/tmp` em codigo de producao fora de `#[cfg(test)]`: `0`.
- Locks `std::sync::Mutex` cruzando `.await`: `0` (2 pontos sinalizados pela janela heuristica em `dbus_service.rs:228,293` inspecionados manualmente e confirmados fora de `.await`).
- Inventario `unsafe` em `crates/*/src/`: restrito a FFI/ioctl/netlink existentes (`crates/nvpanel-daemon/src/hw/nvapi.rs`, `crates/nvpanel-kde/src/watchers.rs`, `crates/nvpanel-kde/src/color.rs`, `crates/nvpanel-nvkms/src/client.rs`, `crates/nvpanel-nvkms/src/ioctl.rs`, `crates/nvpanel-nvkms/src/abi.rs`); zero novos blocos `unsafe` adicionados nesta certificacao.

## 6. Resumo do Inventario de Cobertura (`docs/alteracoes/inventario-cobertura-funcoes.csv`)

- Total de linhas: `717`
- `COBERTA_POR_INSPECAO`: `655`
- `HARDWARE_SO_ONLY`: `59` (chamadas NVML/NvAPI reais, ioctl `/dev/nvidia-modeset`, netlink kernel real, leitura `/proc/driver/nvidia/version`, leitura de `$XDG_CONFIG_HOME`/`$XDG_DATA_HOME` do usuario, entrypoints `main()`/`run_daemon()`, `canvas::Program::draw` pixels reais e `inner_plot_rect`, `subscription` iced)
- `PARCIAL`: `3`
  - `nvpanel-daemon`: `crates/nvpanel-daemon/src/dbus_service.rs::DaemonState::schedule_boot_lock_release`
  - `nvpanel-nvkms`: `crates/nvpanel-nvkms/src/abi.rs::read_active_driver_version_from`
  - `nvpanel-nvkms`: `crates/nvpanel-nvkms/src/client.rs::NvkmsClient::capabilities`

## 7. Veredito

`CERTIFICADO COM RESSALVAS`

Motivos objetivos que impedem `CERTIFICADO PARA VALIDACAO EMPIRICA PRESENCIAL` sem ressalva:
1. `cargo-llvm-cov` esta ausente no ambiente (`NAO VERIFICAVEL`), portanto a cobertura foi auditada por inspecao estatica e alcancabilidade transitiva (`COBERTA_POR_INSPECAO`), sem medicao percentual de linhas por instrumentacao LLVM.
2. Restam `3` funcoes classificadas como `PARCIAL` no inventario (`DaemonState::schedule_boot_lock_release`, `read_active_driver_version_from` e `NvkmsClient::capabilities`).
3. Validacoes presenciais em hardware real continuam pendentes em `docs/VALIDACAO_EMPIRICA_FASE4.md` (`P1-1` visual `vcgt` no KWin 6, `P1-2` resume pos-suspensao `S3`/`s2idle`, `P1-3` escrita V/F dedicada com `VF_WRITE_VALIDATED = false`).

Nenhum bloqueio de CI, build, clippy, invariante de seguranca ou teste automatizado permanece aberto.
