# Relatorio de Alteracoes: Incremento 9 - Fase 3B (`nvpanel-ui` Completo)

Data: 2026-12-20 13:55
Escopo: Implementacao completa das abas `Performance`, `Perfis e Jogos` e `Diagnostico` no `nvpanel-ui` (substituindo `views/placeholders.rs`), graficos vetoriais flat em `iced::widget::canvas`, integracao de clipboard (`iced::clipboard::write`), testes unitarios headless e atualizacao da documentacao do projeto.

## 1. Resumo por Modulo

- **`crates/nvpanel-ui/src/ipc.rs`**: `DaemonSnapshot` ampliado com `boot_profile: GpuProfile` obtido via `GetBootProfile`.
- **`crates/nvpanel-ui/src/views/charts.rs` (novo)**:
  - `map_to_plot` (seguro contra divisao por zero) e `vf_chart_bounds`.
  - `FanCurveChart` (`canvas::Program<Message>`): grade discreta flat 0..100 C / 0..100 %, curva interpolada ate a trava critica em 100%, linha vertical `Crit <N>C`, marcadores quadrados 6x6 e crosshair/marcador ao vivo (`live_temp_c`, `live_fan_percent`).
  - `VfCurveChart` (`canvas::Program<Message>`): estado vazio explicito, grade 4x4 (`mV` vs `GPCCLK MHz`), linha base vs efetivo e marcadores quadrados 4x4.
- **`crates/nvpanel-ui/src/views/performance.rs` (novo)**:
  - `PerformanceForm`, `PerformanceCoreChoice` (`Stock`/`NvmlOffset`), `FanCurvePointDraft` e parser decimal exato `parse_watts_to_mw` (`.` e `,`).
  - Banners de contexto: `offline_service_banner`, alerta de modo seguro e aviso de lease temporario ativo (esclarecendo que aplicar atualiza o perfil base).
  - Controles de Power Limit (slider + input W + `Padrao VBIOS`), nota de `locked_clocks_supported == false`, Core/Mem Offset com nota tecnica de `~0.5x` efetivo em GDDR5/Pascal, `FanMode` (`Auto`/`Manual`/`Curve` com adicao/remocao `1..=32` pontos, histerese, temp critica e `FanCurveChart`).
  - Validacao previa via `GpuProfile::validate()` e limites VBIOS antes de acionar Polkit; visualizador V/F somente leitura com badge explicito de Fase 4 e `VfCurveChart`.
- **`crates/nvpanel-ui/src/views/profiles.rs` (novo)**:
  - Formulario para salvar o perfil montado em `Performance` com validacao em tempo real via `validate_profile_name`.
  - Lista de perfis salvos com badges `Boot` e `Ativo`, detalhes do perfil selecionado, acoes `Aplicar agora`, `Editar em Performance`, `Definir como Boot` e `Excluir` com confirmacao inline em 2 passos (`Confirmar exclusao` / `Cancelar`).
  - Pilha de leases ativos ordenada do topo (`Topo / Efetivo`) para a base com `Liberar Lease`.
  - Guia `nvpanel-run` com sintaxe exata (`nvpanel-run --profile <perfil> -- %command%` e `nvpanel-run --profile <perfil> -- <comando>`) e botao `Copiar comando Steam`.
- **`crates/nvpanel-ui/src/views/diagnostics.rs` (novo)**:
  - Cards de status para `org.nvpanel.Daemon` e `org.nvpanel.Kde`, ultimo erro e acoes `Reconectar Daemon`, `Reconectar KDE`, `Atualizar Tudo` e `Copiar Relatorio`.
  - Painel de seguranca/kernel (`safe_mode_active`, `safe_mode_reason`, `nvidia_drm.modeset`, `nvidia_drm.fbdev`, `/dev/nvidia-modeset`, versao driver, ABI NVKMS, `session_type`), capacidades VBIOS (`power_min/default/max`, ventoinhas, `locked_clocks_supported`, `VF_WRITE_VALIDATED=false`, `vf_clock_divisor`, pontos V/F), telemetria e saidas de display.
  - Funcao pura `build_diagnostics_report(app)` testada contra ausencia de travessoes longos.
- **`crates/nvpanel-ui/src/views/placeholders.rs` (removido)** e **`crates/nvpanel-ui/src/views/mod.rs`**: substituicao integral dos placeholders pelos modulos reais.
- **`crates/nvpanel-ui/src/app.rs`**:
  - Integracao das 3 abas, polling 1s em `Overview` e `Performance`, carregamento sob demanda de `GetVfCurve` e `GetProfile`.
  - Guardas `daemon_epoch`, `daemon_mutation_in_flight`, `vf_curve_in_flight`, `profile_detail_in_flight` e `performance_dirty` (reset garantido em `Ok`, `Err`, timeout e reconexao).
  - `DaemonSnapshot` encaixotado em `Message::DaemonSnapshotLoaded(u64, Result<Box<DaemonSnapshot>, String>)` eliminando `clippy::large_enum_variant` sem `#[allow]`.
  - Renderizacao headless ampliada para todas as 5 abas populadas (incluindo canvas V/F, curva de fan, modo seguro, perfis, confirmacao de exclusao e leases) e estado `Offline`.

## 2. Contagem Exata de Testes por Crate

| Crate | Resultado (`passed / failed / ignored`) | Observacoes |
| --- | --- | --- |
| `nvpanel-cli` | `8 / 0 / 0` | Unitarios (`lib.rs`) |
| `nvpanel-core` | `21 / 0 / 0` | Unitarios (`lib.rs`) |
| `nvpanel-daemon` | `46 / 0 / 0` | `45` unitarios + `1` integracao (`dbus_zruntime_integration`) |
| `nvpanel-kde` | `39 / 0 / 0` | `38` unitarios + `1` integracao (`dbus_zruntime_integration`) |
| `nvpanel-nvkms` | `18 / 0 / 1` | `1` ignorado: `real_hardware_readonly_probe_smoke_test` |
| `nvpanel-ui` | `33 / 0 / 0` | `+10` novos testes (`charts`, `performance`, `profiles`, `diagnostics`, `app`) |
| **Total do workspace** | **`165 / 0 / 1`** | **166 testes no total (+10 novos), 0 falhas, 0 warnings** |

## 3. Verificacoes de Restricoes e Higiene

- `./scripts/ci-check.sh`: Exit 0 (0 violacoes `zruntime`, isolamento D-Bus ok, `clippy --all-targets -- -D warnings` com 0 warnings, `165 passed / 0 failed / 1 ignored`).
- `cargo check --workspace --all-targets`: Exit 0.
- `VF_WRITE_VALIDATED`: mantido estritamente como `false` em `crates/nvpanel-daemon/src/hw/nvapi.rs:16`.
- Scan de panicos: `0` `unwrap`/`expect`/`panic`/`todo`/`unimplemented` fora de `build.rs` e `#[cfg(test)]`.
- Scan de texto: `0` emojis e `0` travessoes longos em codigo-fonte, UI, scripts e documentacao ativa.
- Nenhuma escrita em GPU/monitor real, nenhuma leitura/escrita em `~/.config/nvpanel`, `~/.local/share/nvpanel`, `/etc`, `/usr`, `/var` ou `~/.config/systemd`, e nenhum uso de `systemctl`, `sudo`, `git commit` ou `git push`.
