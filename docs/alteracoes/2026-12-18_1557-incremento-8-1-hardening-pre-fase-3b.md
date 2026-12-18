# Incremento 8.1 (Fechamento P0 + Hardening P1/P2 pre-Fase 3B)

- **Data:** 2026-12-18 15:57
- **Base:** arvore de trabalho do Incremento 8 (commit base `29b267c`)

Fechamento autonomo dos itens P0, P1 e P2 pre-Fase 3B: desbloqueio do teste de reset ICC no `nvpanel-kde`, testes de integracao reais com `dbus-daemon` privado efemero (com descoberta e correcao do codec binario `u8` de `CoreMode`/`FanMode` em `nvpanel-core`), hardening completo dos crates de backend e da `nvpanel-ui`, higiene de manifesto com zero warnings totais, gate local `scripts/ci-check.sh`, utilitario `scripts/revendor-nvidia-headers.sh` e atualizacao de arquitetura e contexto.

## 1. Resumo das correcoes aplicadas

### P0-1: Desbloqueio do teste de reset ICC (`crates/nvpanel-kde/src/dbus_service.rs`)
- Atualizada a assercao de reset SDR em `kde_state_apply_color_calibration_and_reapply_saved_color` (linha 612) para validar ambos os argumentos gerados apos o fix do Incremento 8: `["output.DP-1.iccprofile.", "output.DP-1.colorProfileSource.sRGB"]`.
- Confirmado via busca global (`rg`) que nao havia nenhum outro teste antigo esperando 1 argumento no reset SDR ou HDR.

### P0-3: Testes de integracao com `dbus-daemon` privado real + lint `zruntime` + fix de wire codec
- Adicionado `RealKScreenRunner::with_program(program, runtime)` em `crates/nvpanel-kde/src/kscreen.rs` (preservando `new(runtime)` apontando para `kscreen-doctor`), permitindo testes de integracao reais via wrapper executavel fake em diretorio temporario sem tocar no `kscreen-doctor` real.
- Eliminadas as 2 ocorrencias restantes do lint `zruntime` em `crates/*/src/dbus_service.rs`:
  - `crates/nvpanel-daemon/src/dbus_service.rs`: `spawn_name_owner_watcher` passou a usar `state.runtime_handle().spawn(...)` em vez de `tokio::spawn`.
  - `crates/nvpanel-kde/src/dbus_service.rs`: substituido `tokio::time::sleep` no teste de rollback por polling limitado com `std::thread::sleep` em runtime multi-thread.
- Criado `crates/nvpanel-kde/tests/dbus_zruntime_integration.rs`: sobe um `dbus-daemon --session --nofork --nopidfile --print-address` privado com guard RAII (`kill` + `wait` no `Drop`), registra `KdeService` real e exercita via cliente `zbus` real os metodos `GetDiagnostics`, `ListOutputs`, `ApplyMode`, `GetPendingChange`, `ConfirmDisplayChange`, `ApplyMode` + `RevertDisplayChange`, `ApplyColorCalibration` (customizado e reset SDR), `SetVibrance` e `ReapplySavedColor` (0.06s, zero panicos na thread `zruntime`).
- Criado `crates/nvpanel-daemon/tests/dbus_zruntime_integration.rs`: sobe `dbus-daemon` privado com guard RAII, registra `DaemonService` real + `spawn_name_owner_watcher`, e exercita via cliente `zbus` real `GetTelemetry`, `GetDiagnostics`, `SaveProfile`, `ApplyProfile`, `ApplySavedProfile`, `AcquireLease`, `ListLeases`, `ReleaseLease`, limpeza por desconexao abrupta (`NameOwnerChanged`) e `ResetToStock`, comprovando remocao automatica de `applying.lock` e zero panicos na thread `zruntime` (0.16s).
- **Decisao tecnica autonoma (bug P0 latente revelado pelo teste D-Bus real):** ao chamar `SaveProfile` sobre o `dbus-daemon` privado real, `zbus 6.7` retornou `Signature mismatch: got 'y', expected a string, object path or signature`, pois `CoreMode` e `FanMode` em `crates/nvpanel-core/src/lib.rs` derivavam `zvariant::Type` com `#[repr(u8)]` (assinatura `"y"`), mas usavam o `Serialize`/`Deserialize` padrao de enum unitario do `serde`. Implementado codec customizado via `is_human_readable()` em `CoreMode` e `FanMode` (mantendo nomes legiveis `"NvmlOffset"`/`"Auto"`/`"Curve"` no TOML e usando `u8` puro na fronteira binaria D-Bus `zbus::wire`), coberto pelo novo teste `gpu_profile_dbus_wire_roundtrip_matches_u8_enum_signatures`.

### P1-1: Parser independente ICC v2.4 e monotonia `vcgt` (`crates/nvpanel-kde/src/icc.rs`)
- Adicionado parser independente `verify_and_parse_icc_v2_4` em `#[cfg(test)]` validando cabecalho de 128 bytes, tamanho total, alinhamento de 4 bytes, tabela de tags sem duplicidade ou sobreposicao, todas as 10 tags obrigatorias (`desc`, `cprt`, `wtpt`, `rXYZ`, `gXYZ`, `bXYZ`, `rTRC`, `gTRC`, `bTRC`, `vcgt`) e monotonia nao decrescente de todos os canais `vcgt` para calibracao identidade, extremos de brilho/contraste e gama mista por canal.

### P1-3: Fail-safe termico no fan loop (`crates/nvpanel-daemon/src/hw/worker.rs`)
- Adicionado contador `consecutive_temp_errors` e estado `failsafe_active` em `ActiveFanCurve` com limiar deterministico `FAN_LOOP_TEMP_ERROR_THRESHOLD = 3`.
- Apos 3 falhas consecutivas de leitura de temperatura, o loop loga `tracing::error!` e forca `set_fan_manual(100)` (com fallback automatico para `set_fan_auto()` caso a escrita manual tambem falhe). Ao recuperar leitura valida, o controlador zera o estado de fail-safe e retoma a curva normalmente sem ficar preso em 100%.
- Adicionados 3 testes unitarios cobrindo fail-safe 100% + recuperacao, fallback para `set_fan_auto` e ausencia de flapping sob oscilacao dentro da banda de histerese.

### P1-4: Anti-bootloop (`crates/nvpanel-daemon/src/watchdog.rs` e `main.rs`)
- Extraido `resolve_boot_startup(config, profiles) -> BootStartupPlan` em `watchdog.rs` e integrado ao `main.rs`, garantindo avaliacao de `nvpanel.safe=1` e `applying.lock` antes de tentar carregar `boot.toml`.
- Adicionados 3 testes unitarios cobrindo: (a) `applying.lock` orfao ativa `safe_mode_active = true`, ignora `boot.toml` e preserva evidencia em `applying.lock.crashed`; (b) `boot.toml` ausente, sintaticamente corrompido ou com curva invalida faz fallback seguro para stock sem panico; (c) escrita atomica de `applying.lock` (sem `.tmp` residual) e idempotencia de `release_apply_lock`.

### P1-5: Hardening de `acquire-lease` (`crates/nvpanel-daemon/src/leases.rs` e `dbus_service.rs`)
- Adicionados limites defensivos configuraveis em `LeaseManager` (`DEFAULT_MAX_LEASES_PER_OWNER = 16`, `DEFAULT_MAX_TOTAL_LEASES = 64`), retornando `LeaseError::OwnerLimitExceeded` / `LeaseError::TotalLimitExceeded` (mapeados para `fdo::Error::LimitsExceeded` no D-Bus).
- Reforcado `acquire_lease_as` em `dbus_service.rs` para revalidar o perfil carregado contra os limites reais atuais da VBIOS (`validate_profile_against_limits`), `VF_WRITE_VALIDATED`, `locked_clocks_supported` e validacao de fan antes de empilhar o lease ou mutar hardware.
- Adicionados testes unitarios em `leases.rs` e `dbus_service.rs` cobrindo limites DoS em loop (por dono e global), perfil salvo violando VBIOS atual, nome inexistente, path traversal (`../etc/passwd`, `/etc/passwd`, `\0`) e limpeza apos desconexao abrupta (`NameOwnerChanged`).

### P1-6: Consistencia ABI `nvpanel-nvkms` e script de revendorizacao
- Adicionado teste `vendorized_version_txt_matches_compiled_nvkms_header_version` em `crates/nvpanel-nvkms/src/abi.rs` garantindo igualdade exata entre `headers/nvidia-580.196.11/VERSION.txt` e `NVKMS_HEADER_VERSION`.
- Expandidos os testes de `parse_nvidia_version_file` para CRLF (`\r\n`), linhas extras antes/depois, formatos proprietario/open e versoes de 2 e 3 componentes (`580.142` e `580.196.11`).
- Criado script executavel `scripts/revendor-nvidia-headers.sh` (validado com `bash -n`, nao executado contra o repo) para atualizar futuros headers MIT com checagem `clang -fsyntax-only`.

### P2-2, P2-3, P2-5 e P2-7: Hardening da `nvpanel-ui`
- **P2-2 (`crates/nvpanel-ui/src/app.rs`):** implementado parser decimal exato por string `parse_hz_to_mhz(&str) -> Result<u32, String>` sem ponto flutuante, aceitando `.` e `,`, arredondando na 4a casa decimal e rejeitando vazio, sinais, multiplos separadores, `NaN`/`inf`, caracteres invalidos e overflow.
- **P2-3 (`crates/nvpanel-ui/src/app.rs`):** confirmado que `VibranceChanged` atualiza apenas estado local (escrita D-Bus somente em `ApplyVibrance`/`ResetVibrance`) e adicionado teste varrendo todo o intervalo `-1024..=1023` comprovando monotonia em `0%..=200%` com `-1024` = `0%`, `0` = `100%`, `1023` = `200%`.
- **P2-5 (`crates/nvpanel-ui/src/ipc.rs` e `app.rs`):** adicionadas constantes `READ_TIMEOUT = 5s` e `WRITE_TIMEOUT = 15s` e helper `run_with_timeout` envolvendo todas as operacoes de conexao e chamada `zbus`, com testes de future pendente (`ipc.rs`) e recuperacao de `telemetry_in_flight` + degradacao `Offline` apos timeout (`app.rs`).
- **P2-7 (`crates/nvpanel-ui/src/theme.rs`, `app.rs`, `views/display.rs`):** adicionado `scrollable_style` em `theme.rs` com `border.radius = 0.0` e aplicado aos dois widgets `scrollable` de `app.rs` e `views/display.rs` (100% dos widgets com estilo flat customizado). Estendido o teste do tema para cobrir todos os estados (`Active`, `Hovered`, `Pressed`, `Disabled`, `Focused`, `Opened`, `Dragged`, checked/unchecked) garantindo cantos retos e ausencia de branco puro (`>= 0.99`) em fundos, bordas e selecoes.

### P2-8, CI local e documentacao
- Adicionado `repository.workspace = true` (e `license.workspace = true` nos crates que ainda nao o declaravam) em todos os 6 `crates/*/Cargo.toml`, eliminando o ultimo warning de manifesto (`unused field repository in workspace.package`).
- Criado gate executavel `scripts/ci-check.sh` com `set -euo pipefail` executando lint `zruntime`, verificacao de isolamento de linkagem em `nvpanel-ui`/`nvpanel-cli`, `cargo clippy --workspace --all-targets -- -D warnings` e `cargo test --workspace --no-fail-fast`.
- Atualizados `docs/arquitetura_nvpanel_rs_v2.md` (secao 5.2 com `iced 0.13.1` em uso, nova secao **Modelo de Ameaca**, pendencias empiricas manuais P1-1/P1-2 e roadmap) e `docs/CONTEXTO_PROJETO.md` (status verde `116 passed / 0 failed / 1 ignored`, scripts e pre-requisitos travados da Fase 3B).

## 2. Resultados de testes e `clippy` (`./scripts/ci-check.sh`)

### Gate `./scripts/ci-check.sh`
- `[1/4]` Lint `zruntime` (`crates/*/src/dbus_service.rs`): **0 ocorrencias** (PASS).
- `[2/4]` Isolamento de linkagem (`nvpanel-ui`, `nvpanel-cli`): **OK** (PASS).
- `[3/4]` `cargo clippy --workspace --all-targets -- -D warnings`: **0 warnings totais** (0 warnings de codigo Rust e 0 warnings de manifesto).
- `[4/4]` `cargo test --workspace --no-fail-fast`: **116 passed / 0 failed / 1 ignored** (total de 117 testes).

### Contagem exata por crate (`passed / failed / ignored`)
- `nvpanel-cli`: **5 passed / 0 failed / 0 ignored**
- `nvpanel-core`: **17 passed / 0 failed / 0 ignored** (+1 novo teste de wire roundtrip D-Bus de `GpuProfile`)
- `nvpanel-daemon`: **34 passed / 0 failed / 0 ignored** (33 unitarios + 1 teste de integracao `tests/dbus_zruntime_integration.rs`)
- `nvpanel-kde`: **31 passed / 0 failed / 0 ignored** (30 unitarios + 1 teste de integracao `tests/dbus_zruntime_integration.rs`)
- `nvpanel-nvkms`: **15 passed / 0 failed / 1 ignored** (`real_hardware_readonly_probe_smoke_test`)
- `nvpanel-ui`: **14 passed / 0 failed / 0 ignored** (todos headless)

## 3. Autoauditoria Git (`git status -s` e `git diff --stat`)

```text
 M Cargo.lock
 M crates/nvpanel-cli/Cargo.toml
 M crates/nvpanel-core/Cargo.toml
 M crates/nvpanel-core/src/lib.rs
 M crates/nvpanel-daemon/Cargo.toml
 M crates/nvpanel-daemon/src/dbus_service.rs
 M crates/nvpanel-daemon/src/hw/worker.rs
 M crates/nvpanel-daemon/src/leases.rs
 M crates/nvpanel-daemon/src/main.rs
 M crates/nvpanel-daemon/src/watchdog.rs
 M crates/nvpanel-kde/Cargo.toml
 M crates/nvpanel-kde/src/dbus_service.rs
 M crates/nvpanel-kde/src/icc.rs
 M crates/nvpanel-kde/src/kscreen.rs
 M crates/nvpanel-nvkms/Cargo.toml
 M crates/nvpanel-nvkms/src/abi.rs
 M crates/nvpanel-ui/Cargo.toml
 M crates/nvpanel-ui/src/lib.rs
 M docs/CONTEXTO_PROJETO.md
 M docs/arquitetura_nvpanel_rs_v2.md
?? crates/nvpanel-daemon/tests/
?? crates/nvpanel-kde/tests/
?? crates/nvpanel-ui/src/app.rs
?? crates/nvpanel-ui/src/ipc.rs
?? crates/nvpanel-ui/src/main.rs
?? crates/nvpanel-ui/src/theme.rs
?? crates/nvpanel-ui/src/views/
?? docs/alteracoes/2026-12-18_1539-incremento-8-fase-3a-ui-fundacao-display.md
?? docs/alteracoes/2026-12-18_1557-incremento-8-1-hardening-pre-fase-3b.md
?? scripts/
```

```text
 Cargo.lock                                | 4802 +++++++++++++++++++++++++----
 crates/nvpanel-cli/Cargo.toml             |    1 +
 crates/nvpanel-core/Cargo.toml            |    1 +
 crates/nvpanel-core/src/lib.rs            |  191 +-
 crates/nvpanel-daemon/Cargo.toml          |    2 +
 crates/nvpanel-daemon/src/dbus_service.rs |  151 +-
 crates/nvpanel-daemon/src/hw/worker.rs    |  227 +-
 crates/nvpanel-daemon/src/leases.rs       |  116 +-
 crates/nvpanel-daemon/src/main.rs         |   77 +-
 crates/nvpanel-daemon/src/watchdog.rs     |  158 +-
 crates/nvpanel-kde/Cargo.toml             |    2 +
 crates/nvpanel-kde/src/dbus_service.rs    |   12 +-
 crates/nvpanel-kde/src/icc.rs             |  288 ++
 crates/nvpanel-kde/src/kscreen.rs         |  138 +-
 crates/nvpanel-nvkms/Cargo.toml           |    2 +
 crates/nvpanel-nvkms/src/abi.rs           |   33 +
 crates/nvpanel-ui/Cargo.toml              |   18 +
 crates/nvpanel-ui/src/lib.rs              |   55 +
 docs/CONTEXTO_PROJETO.md                  |   31 +-
 docs/arquitetura_nvpanel_rs_v2.md         |   50 +-
 20 files changed, 5646 insertions(+), 709 deletions(-)
```

## 4. Checklist de cumprimento das restricoes obrigatorias
- [x] Nenhuma escrita ou mutacao executada na GPU real nem no monitor real (testes executados com mocks, diretorios temporarios e `dbus-daemon` privado efemero isolado com limpeza RAII).
- [x] Nenhum arquivo real em `~/.config/nvpanel` ou `~/.local/share/nvpanel` lido ou modificado durante os testes.
- [x] Nenhum arquivo do sistema (`/etc`, `/usr`, `/var`, `~/.config/systemd`) instalado ou modificado.
- [x] Nenhum comando `systemctl`, `sudo`, `git commit` ou `git push` executado.
- [x] `scripts/revendor-nvidia-headers.sh` apenas criado e validado com `bash -n` (nao executado contra o repositorio).
- [x] `nvpanel-ui` e `nvpanel-cli` mantem isolamento estrito sem depender de `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-nvkms` ou `nvml-wrapper` (verificado por `scripts/ci-check.sh`).
- [x] Nenhum `Option<T>` ou enum heterogeneo adicionado nos contratos IPC de `nvpanel-core`.
- [x] `AllocDevice::versionString` em `nvpanel-nvkms` segue preenchido exclusivamente pela constante compilada `NVKMS_HEADER_VERSION`.
- [x] Zero emojis e zero travessoes longos no codigo, UI, scripts, docs e relatorios (verificado por `rg`).
