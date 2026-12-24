# Certificacao E2E Multi-Agente: `nvpanel-rs`

- **Veredito atual:** `AGUARDANDO HUMANO` (Gates 1 a 5 **APROVADOS** com 0 falhas e 0 warnings na Rodada 1; Gate 6 **read-only APROVADO**, pendente apenas execucao privilegiada de `./install.sh` + confirmacao pos-instalacao conforme Regra 1.5)
- **Branch / Tag:** `e2e-judge/2026-12-20` (tag de baseline: `e2e-judge-baseline` em `3e426ad`)
- **Commit certificado (codigo):** `bb4c48b`
- **Hardware / SO:** CachyOS (Arch Linux, Wayland `wayland-1`), NVIDIA GeForce GTX 1060 6GB (`0000:03:00.0`), driver `580.196.11`, monitor Philips `24M2N3200L` (`DP-1`), `rustc 1.100.1`, `clippy 0.1.100`, `liblcms2 2.20`
- **Trava V/F:** `VF_WRITE_VALIDATED = false` (preservada estritamente)

---

## 1. Historico de Rodadas

| Rodada | Escopo / Wave | Resultado | Commits | Observacoes |
|---|---|---|---|---|
| Round 0 | Baseline e pre-condicoes | `fmt` exit 1; `clippy` exit 0; `test` exit 0 | `3e426ad` (tag `e2e-judge-baseline`) | `.ref/prototype.html` ausente em disco (limitacao registrada na Secao 6). |
| Round 1 / Wave 0 | Juiz serial: lints workspace, `test-backend`, crate `tests/`, `dbus_contract` | `cargo check` OK; `dbus_contract` 3/3 OK | `3cdb185` | `[workspace.lints.clippy]` (`unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented` = `deny`) + `clippy.toml` + feature `test-backend = ["dep:serde_json"]`. |
| Round 1 / Wave 1 | Agente 1 (Backend/FFI/Security) + Agente 2 (KDE/CLI/IPC) | Clippy `--lib --bins` 0 warnings; testes 4 crates OK (default + `test-backend`) | `7850aee`, `3ba9fff` | `build.rs` de `nvpanel-nvkms` convertido para `Result`; `RollbackFailed` ativa modo seguro; `unreachable!()` e `#[allow(dead_code)]` eliminados. |
| Round 1 / Wave 2 | Agente 3 (Iced UI) + Agente 4 (Build/CI/Pkg) + Agente 5 (E2E/Fault Injection) + estilo + poda `fira-sans` | Gates 1 a 5 **EXIT_CODE=0**; `251 passed / 0 failed / 3 ignored` | `3571677`, `7035a91`, `ac94a5b`, `cf6f3fe`, `bb4c48b` | Ajuste pontual de lifetime em `views/realtime.rs`, campo `done` em `e2e_08_ui_headless.rs` e `#![expect(...)]` exatos em harnesses `crates/*/tests/`. |

---

## 2. Mapa das Refatoracoes

### 2.1 Modularizacao e Reducao de God-Files (`nvpanel-ui`)

| Arquivo baseline (Round 0) | Linhas (Round 0) | Modulos resultantes (Round 1) | Linhas totais (Round 1) |
|---|---:|---|---:|
| `crates/nvpanel-ui/src/app.rs` | 1690 | `app/{mod.rs (553, ~250 prod), update.rs (354), update_profiles.rs (390), apply.rs (352), sync.rs (286), update_display.rs (245)}` | 2180 (modularizado; testes + novos testes) |
| `crates/nvpanel-ui/src/views/charts.rs` | 1034 | `views/charts.rs (7, re-export)` + `widgets/{mod.rs (236), realtime_chart.rs (126), color_preview.rs (167), monitor_diagram.rs (220), fan_chart.rs (350), vf_chart.rs (440)}` | 1546 (com `canvas::Cache`) |
| `crates/nvpanel-ui/src/theme.rs` | 1013 | `theme/{mod.rs (287), containers.rs (221), tokens.rs (370), controls.rs (397)}` | 1275 |
| `crates/nvpanel-ui/src/state.rs` | 736 | `state/{mod.rs (12), three_d.rs (93), edid.rs (119), messages.rs (168), forms.rs (444)}` | 836 |
| `crates/nvpanel-ui/src/shell.rs` | 697 | `shell/{mod.rs (191), header.rs (200), sidebar.rs (78), overlays.rs (265)}` | 734 |
| `crates/nvpanel-ui/src/views/resolution.rs` | 449 | `views/resolution.rs (397)` + `widgets/monitor_diagram.rs` | 397 (view) |

Total de linhas Rust no workspace (`fd -e rs -E target`): `37,769` (Round 0) -> `43,654` (Round 1, incluindo `tests/` com 9 suites E2E, `test_backend.rs`, `dbus_contract.rs` e novos testes unitarios).
Codigo de producao em `crates/*/src/` (fora de `#[cfg(test)]`): `24,480` linhas em `83` arquivos.

### 2.2 FFI, `unsafe`, Erros Tipados e Seguranca

- **Auditoria `unsafe` (`crates/*/src/` fora de `#[cfg(test)]`):** `34` ocorrencias auditadas (reduzido de `39` totais em `crates/*/src` incluindo testes):
  - `nvpanel-daemon/src/hw/nvapi.rs`: comentarios `// SAFETY:` objetivos em `physical_gpu_query` e smoke tests; `#[allow(clippy::cast_possible_truncation)]` substituido por `#[expect(clippy::cast_possible_truncation, reason = "...")]` com `assert!`; falha de rollback em `apply_vf_point_offsets` agora retorna `NvApiError::RollbackFailed`; `Drop` verifica retorno de `NvAPI_Unload` com `tracing::warn!`.
  - `nvpanel-nvkms/src/{lib,ioctl,client}.rs`: comentario de justificativa no unico `#[allow(...)]` do workspace (`pub mod ffi` gerado por `bindgen`); checagem de alinhamento documentada em `ioctl_typed` e validada em teste `as_mut_struct`.
  - `nvpanel-kde/src/watchers.rs`: todos os `6` blocos `unsafe` de `libc` (netlink) auditados com `// SAFETY:` e checagem de retornos (`fd < 0`, `bind < 0`, `recv < 0`, `EINTR`, `ENOBUFS`).
- **Atomicidade e modo seguro (`nvpanel-daemon`):**
  - `HwError::RollbackFailed { apply_error, rollback_error }` e alias `pub use GpuBackend as HardwareBackend;`.
  - Loop da thread `nvpanel-hw-worker` supervisionado por `catch_unwind(AssertUnwindSafe(...))` com drenagem de `rx` (evita deadlock nos callers) e tentativa de `safe_shutdown`.
  - `DaemonState` recebeu `DaemonStateConfig` (removendo `#[allow(clippy::too_many_arguments)]`) e `safe_mode: Mutex<(bool, String)>` com `enter_safe_mode(&self, reason)` acionado em qualquer `RollbackFailed`.
  - `FaultInjectingBackend` + simbolo `NVPANEL_TEST_BACKEND_ACTIVE` isolados estritamente sob `#[cfg(feature = "test-backend")]`.
- **Erros e IPC (`nvpanel-kde`, `nvpanel-cli`, `nvpanel-ui`):**
  - Eliminados os `2` `unreachable!()` em `nvpanel-kde/src/color.rs`.
  - Eliminados engolimentos com `let _ =` / `.ok()` em `nvpanel-kde/src/{dbus_service,kscreen,edid,icc,color_state,watchers}.rs`, `nvpanel-cli/src/{main,runner}.rs`, `nvpanel-daemon/src/hw/{nvml,worker}.rs`, `nvpanel-ui/src/{app/apply,state/edid}.rs`.
  - Removidos todos os `4` `#[allow(dead_code)]` em `crates/nvpanel-ui/src/ipc.rs`.
  - Corrigido `start_batch_apply` para preservar `PendingDisplayChange` em `BatchApplyOutcome`; `ThreeDScope::Global` recusa sincronizacao silenciosa sem perfil alvo; `fetch_combined_logs` reporta falha parcial e total honestamente.
- **Lints de workspace:** `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented` definidos como `deny` em `[workspace.lints.clippy]`. Os 10 harnesses de testes de integracao em `crates/*/tests/` receberam `#![expect(...)]` pontual e exato (zero em `src/`); `tests/src/lib.rs` tem 0 `.unwrap()` / `.expect()` / `panic!()`.

---

## 3. Matriz E2E (9 Cenarios Obrigatorios)

Todos executados em `Round 1 / Gate 3` via `NVPANEL_TEST_DAEMON_BIN="$PWD/target/e2e-test-daemon/debug/nvpanel-daemon" cargo test --workspace -- --nocapture`:

| # | Cenario | Arquivo de teste | Status | Tempo | Log de evidencia |
|---|---|---|---|---:|---|
| 1 | Rollback atomico (passo 2 e passo 3) + falha dupla ativando `safe_mode_active` | `tests/tests/e2e_01_atomic_rollback.rs` | PASS | 0.04s | `target/e2e-evidence/round-1/gate-3-test.log` |
| 2 | Polkit fail-closed em todos os 9 metodos mutaveis (descobertos por introspeccao + `dbus_contract`) | `tests/tests/e2e_02_polkit_fail_closed.rs` | PASS | 0.04s | `target/e2e-evidence/round-1/gate-3-test.log` |
| 3 | Lease + crash (`SIGKILL` no filho e no `nvpanel-run` via `NameOwnerChanged`) | `tests/tests/e2e_03_lease_and_crash.rs` | PASS | 0.12s | `target/e2e-evidence/round-1/gate-3-test.log` |
| 4 | Rejeicao silenciosa do KWin (exit 0 com `currentModeId` antigo e `Color profile source: sRGB`) | `tests/tests/e2e_04_kwin_silent_rejection.rs` | PASS | 0.34s | `target/e2e-evidence/round-1/gate-3-test.log` |
| 5 | EDID real Philips `24M2N3200L` (fixture 256B, H-freq 200 kHz, bloqueio `1280x1024@180Hz` + CVT-RB independente) | `tests/tests/e2e_05_edid_philips.rs` | PASS | 0.00s | `target/e2e-evidence/round-1/gate-3-test.log` |
| 6 | ICC v2.4 validado por `liblcms2.so.2` (`chad`/`wtpt`/`vcgt`/`rTRC`/`gTRC`/`bTRC`, monotonicidade, rotacao por hash) | `tests/tests/e2e_06_icc_lcms2.rs` | PASS | 0.01s | `target/e2e-evidence/round-1/gate-3-test.log` |
| 7 | Watchdog / Recovery (`SERVICE_RESULT=signal` preserva lock -> `safe_mode_active` + `.crashed`; `success` limpa; aborta se `EUID == 0`) | `tests/tests/e2e_07_watchdog_recovery.rs` | PASS | 0.04s | `target/e2e-evidence/round-1/gate-3-test.log` |
| 8 | UI headless (`NvPanelApp` 10 telas, `staged` -> `Descartar` -> erro IPC -> sucesso IPC + tokens/raios/fontes) | `tests/tests/e2e_08_ui_headless.rs` | PASS | 0.04s | `target/e2e-evidence/round-1/gate-3-test.log` |
| 9 | Contrato D-Bus golden ao vivo (`org.nvpanel.Daemon` 17 metodos + `org.nvpanel.Kde` 14 metodos) | `tests/tests/e2e_09_dbus_contract_golden.rs` | PASS | 0.20s | `target/e2e-evidence/round-1/gate-3-test.log` |

Total consolidado do workspace no Gate 3: **`251 passed; 0 failed; 3 ignored`** (`3` ignorados sao os smoke tests manuais contra hardware real NvAPI/NVKMS).

---

## 4. Auditoria Visual, Performance e Empacotamento

### 4.1 Camada Visual (`nvpanel-ui`)
- **Tokens oficiais validados por teste automatizado** (`theme::tests::official_hex_palette_radii_and_fonts_match_specification`, `wcag_aa_contrast_ratios_pass_across_official_semantic_pairs`, `e2e_08_ui_headless.rs`): `#0b0d10`, `#121417`, `#171a1f`, `#1d2128`, `#242933`, `#2a303a`, `#76b900`, `#84cc08`, `rgba(118,185,0,0.14)`, `#e8edf2`, `#98a2b3`, `#667085`, `#3ecf8e`, `#f59e0b`, `#ef4444`.
- **Tipografia e raios:** `Inter` + `JetBrains Mono`, raios `10/6/5/4/9/3px`, zero sombras, zero gradientes, zero branco puro, zero emojis, zero travessoes longos.
- **`canvas::Cache` implementado em todos os 5 widgets Canvas:** `RealtimeLineChart`, `InteractiveVfCurveChart`, `InteractiveFanCurveChart`, `ColorPreviewCanvas`, `MonitorDiagramCanvas`, com invalidacao seletiva via `ChartCaches` em `NvPanelApp` (evita redraw ocioso e flicker).
- **Bugs de estado eliminados:** `BatchApplyOutcome` preserva `PendingDisplayChange`; `ThreeDScope::Global` nao sincroniza estado falso; `fetch_combined_logs` expoe erros parciais/totais; `selected_output` sem `unwrap_or_default()`.
- **Integracao desktop:** `desktop-file-validate system/applications/nvpanel.desktop` aprovado (`DESKTOP_OK`); `system/icons/nvpanel.svg` (`349 bytes`, flat, `rx="4"`, validado por `scripts/ci-check.sh`).

### 4.2 Metricas de Build e Tamanhos (Antes vs Depois)

| Artefato | Baseline (pre-auditoria) | Round 1 (`bb4c48b`) | Delta |
|---|---:|---:|---:|
| `target/release/nvpanel-daemon` | `6,432,696` bytes | `6,453,584` bytes | `+20,888` bytes (`+0.3%`, supervisao panic + safe-mode dinamico) |
| `target/release/nvpanel-kde` | `6,358,552` bytes | `6,424,520` bytes | `+65,968` bytes (`+1.0%`, propagacao de erros + verificacao HDR) |
| `target/release/nvpanel-cli` | `4,160,288` bytes | `4,160,288` bytes | `0` bytes |
| `target/release/nvpanel-run` | `3,386,144` bytes | `3,386,144` bytes | `0` bytes |
| `target/release/nvpanel-ui` | `11,938,752` bytes | `11,996,456` bytes | `+57,704` bytes (`+0.5%`, `canvas::Cache` + modularizacao; `fira-sans` podada) |
| `packaging/arch/nvpanel-rs-0.1.0-1-x86_64.pkg.tar.zst` | `10,247,617` bytes | `10,260,357` bytes | `+12,740` bytes (`+0.1%`) |

- Tempo de `./install.sh --build-only` (rebuild release apos poda de `fira-sans` + `makepkg`): `145,805 ms` (`145.8s`).
- Isolamento de `test-backend` em `target/release/nvpanel-daemon`: `NM_CLEAN=0_MATCHES`, `STRINGS_CLEAN=0_MATCHES`.
- Presenca confirmada em `target/e2e-test-daemon/debug/nvpanel-daemon`: simbolos `FaultInjectingBackend` presentes via `nm`.
- Proposta futura opcional de performance (nao aplicada nesta rodada): dividir features de `tokio` por crate (`nvpanel-ui` usa apenas `sync`/`time`; `nvpanel-kde` usa `net` sem necessidade obvia de `io-util`).

---

## 5. Gates e Evidencias Literais (SHA-256)

| Gate | Arquivo de log | Status | EXIT_CODE | SHA-256 |
|---|---|---|---:|---|
| Gate 1 (`cargo fmt --all -- --check`) | `target/e2e-evidence/round-1/gate-1-fmt.log` | PASS | 0 | `1ca4a13146b2891c0e462123ac0cb848f92e6221f18b870a1b78c232d1956c35` |
| Gate 2 (`cargo clippy --workspace --all-targets -- -D warnings` + `test-backend`) | `target/e2e-evidence/round-1/gate-2-clippy.log` | PASS | 0 | `3322413d28e4f3a248f0a626c8d21fcacf13c1264bf8c7c2f12786111e8e219a` |
| Gate 3 (`cargo build --bins` + daemon E2E + `cargo test --workspace -- --nocapture`) | `target/e2e-evidence/round-1/gate-3-test.log` | PASS | 0 | `bfcd4412a979ba31b4ce75484a995dda3aa8e851e8946e5dd3695b919e42f432` |
| Gate 4 (`scripts/ci-check.sh` + `./install.sh --build-only` + leak check) | `target/e2e-evidence/round-1/gate-4-ci-and-pkg.log` | PASS | 0 | `8e8ec8f0c85486bd00307a5bacdcfec41199f81bfe23936eaeadaefc2988b787` |
| Gate 5 (higiene estatica e LOC em `crates/*/src/` fora de `#[cfg(test)]`) | `target/e2e-evidence/round-1/gate-5-static-hygiene.log` | PASS | 0 | `40309100319b9b5702d7a79e3b6044a1ff6c96d153d5f5445be05eaa53e4eea6` |
| Gate 6 read-only (host atual antes de `./install.sh`) | `target/e2e-evidence/round-1/gate-6-runtime-readonly.log` | PASS (pre-install) | 0 | `163ff5c1ae2bf39d12ac7044820b4164d4f559a2e02efdead3bd3304508aff8f` |
| Metricas de performance | `target/e2e-evidence/round-1/perf-metrics.log` | INFO | - | `dfc344c618ef311140d27e443315a6ecc9c611bd8990a025646aa71b7f737ae3` |

### Resumo literal do Gate 5 (`crates/*/src/` fora de `#[cfg(test)]`)
- `unwrap`: `0`
- `expect`: `0`
- `panic!`: `0`
- `todo!`: `0`
- `unimplemented!`: `0`
- `unreachable!`: `0`
- `#[allow(`: `1` (exclusivamente `crates/nvpanel-nvkms/src/lib.rs:14`, modulo `ffi` gerado pelo `bindgen`)
- `dot_ok`: `19` (parsing numerico de UID/vibrance, leitura de env vars de teste em `main.rs`, conversoes `try_from` em `nvpanel-nvkms/src/client.rs`; nenhum erro de hardware/D-Bus engolido)
- `let_discard`: `22` (`oneshot::Sender::send`, `watch::Sender::send`, `try_init` de tracing, `pop_front` de ring buffer, limpeza `.tmp` e `chars.next()` de parser)
- `unwrap_or_default`: `12` (campos `Option<String>` de JSON do `kscreen-doctor`, `XDG_SESSION_TYPE` e defaults puros)
- `unsafe`: `34` (todos auditados com `// SAFETY:`)

### Resumo literal do Gate 6 read-only (host antes de `./install.sh`)
- `pacman -Q nvpanel-rs`: `nvpanel-rs 0.1.0-1` (versao instalada anterior a esta rodada)
- `nvpanel-daemon.service`: `active`; `nvpanel-kde.service`: `active`
- Overrides em `~/.config/systemd/user/`: nenhum ativo (apenas `.nvpanel-legacy-backup`)
- `busctl introspect`: `org.nvpanel.Daemon` com 17 metodos; `org.nvpanel.Kde` com 14 metodos
- `target/release/nvpanel-cli status`: GTX 1060 6GB, driver `580.196.11`, `49 C`, `614/6144 MiB`, `23.4 W / 120.0 W`, `Core 873 MHz`, `Mem 4006 MHz`, `Fan #0=49%`, `VF write valid.: false`, `NVKMS acessivel: true`, `drm_modeset: true`, `drm_fbdev: true`, `safe_mode_active: false`
- `target/release/nvpanel-cli vf-curve`: `Divisor dominio: 2x`, `Pontos validos: 80`
- `kscreen-doctor -o`: `DP-1`, `1920x1080@180.00*`, `Color profile source: ICC` (`/home/eduardo/.local/share/nvpanel/icc/DP-1_sdr_9aebb62d.icc`)

---

## 6. Limitacoes de Ambiente, Hardware e Pontos Humanos

1. **`.ref/prototype.html` ausente em disco:** o diretorio `.ref/` contem apenas `.ref/lact_nvapi.rs`. A fidelidade visual foi validada contra a Regra 5 de `GEMINI.md` e `docs/alteracoes/2026-12-20_1912-fase-b-redesign-ui-prototipo.md` (sem comparacao automatizada por screenshot HTML).
2. **Escrita na curva V/F (`VF_WRITE_VALIDATED = false`):** probe empirico nao-root anterior (`docs/alteracoes/2026-12-20_1857-fase-a-backend-ipc-build-instalador.md`) retornou `NVAPI_INVALID_USER_PRIVILEGE` (`-137`). A trava permanece fechada ate validacao dedicada como `root`.
3. **Instalacao privilegiada pendente (Regra 1.5):** os binarios atualmente em `/usr/bin/` pertencem ao build anterior. O pacote atualizado ja esta gerado em `packaging/arch/nvpanel-rs-0.1.0-1-x86_64.pkg.tar.zst`. Execute `./install.sh` interativamente para atualizar os servicos e concluir o Gate 6 pos-instalacao.
4. **Ferramenta de cobertura `cargo-llvm-cov`:** nao instalada no ambiente (ja registrada em certificacao anterior).
5. **Validacoes presenciais de hardware real (`docs/VALIDACAO_EMPIRICA_FASE4.md`):** checagem visual da aplicacao de `vcgt` no KWin 6 e teste fisico de suspensao/resume (`S3`/`s2idle`) do `nvpanel-daemon` permanecem separados dos testes automatizados E2E.
