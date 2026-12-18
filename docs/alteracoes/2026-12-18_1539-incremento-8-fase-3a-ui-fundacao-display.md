# Incremento 8 (Fix cirurgico de reset ICC + Fase 3A: fundacao `nvpanel-ui` em `iced 0.13`)

- **Data:** 2026-12-18 15:39
- **Commit base:** `29b267c`

Execucao autonoma do fix cirurgico de reset ICC em `crates/nvpanel-kde/src/kscreen.rs` (com checkfix) e construcao completa da fundacao da interface desktop desprivilegiada `nvpanel-ui` em `iced 0.13.1` (design system flat dark-mode com cantos retos, guarda contra root, IPC D-Bus com degradacao independente entre `org.nvpanel.Daemon` e `org.nvpanel.Kde`, navegacao lateral, aba `Visao Geral`, aba `Display e Cor`, placeholders da Fase 3B e 9 testes unitarios headless).

## 1. Trecho exato de `kscreen-doctor --help` e fix/checkfix em `kscreen.rs`

### Evidencia coletada na Etapa 0 (`libkscreen 6.8.4-1.1`)
Trecho exato de `kscreen-doctor --help`:

```text
   Set ICC profile path for SDR mode
   $ kscreen-doctor output.HDMI-2.iccprofile."/path/to/profile.icc"

   Set color profile source for SDR mode (possible values: sRGB, ICC, EDID)
   $ kscreen-doctor output.HDMI-2.colorProfileSource.ICC

   Set ICC profile path for HDR mode
   $ kscreen-doctor output.HDMI-2.hdrIccProfile."/path/to/profile.icc"

   Set color profile source for HDR mode (possible values: ICC, EDID)
   $ kscreen-doctor output.HDMI-2.hdrColorProfileSource.ICC
```

Complemento verificado diretamente no binario `/usr/bin/kscreen-doctor` (`libkscreen 6.8.4`) e no codigo-fonte upstream `src/doctor/doctor.cpp`:
- `iccprofile` e `hdrIccProfile` fazem `split('.')` sobre o argumento e exigem `ops.count() >= 4`, concatenando `ops[3..]` e chamando `output->setIccProfilePath(profilePath)` / `output->setHdrIccProfilePath(profilePath)`. Passar `output.<SAIDA>.iccprofile.` ou `output.<SAIDA>.hdrIccProfile.` (com ponto final) produz `ops.count() == 4` com `ops[3] == ""`, limpando `iccProfilePath` / `hdrIccProfilePath` para string vazia (ja `none` seria gravado literalmente como caminho `"none"`).
- `colorProfileSource` (SDR) aceita `"sRGB"`, `"ICC"` e `"EDID"`.
- `hdrColorProfileSource` (HDR) aceita apenas `"ICC"` e `"EDID"` (`Wrong input: only allowed values for hdrColorProfileSource are "ICC" and "EDID"`).

### Fix cirurgico aplicado em `crates/nvpanel-kde/src/kscreen.rs`
- Em `KScreenBridge::set_icc_profile` quando `icc_path.is_empty()`:
  - `ColorProfileTarget::Sdr`: envia na mesma invocacao `execve` `["output.<SAIDA>.iccprofile.", "output.<SAIDA>.colorProfileSource.sRGB"]`.
  - `ColorProfileTarget::Hdr`: envia na mesma invocacao `execve` `["output.<SAIDA>.hdrIccProfile.", "output.<SAIDA>.hdrColorProfileSource.EDID"]`.
- Testes atualizados/adicionados em `crates/nvpanel-kde/src/kscreen.rs`:
  - `generates_exact_kscreen_cli_arguments_for_modes_and_icc` (atualizado para validar ambos os argumentos no reset SDR e HDR).
  - `reset_icc_clears_profile_path_and_resets_source_in_single_invocation` (novo checkfix garantindo limpeza de caminho + reset de fonte em chamada unica `execve` sem regredir a aplicacao de `.icc`/`.icm`).

## 2. Bloqueio tecnico documentado (restricao estrita sobre `dbus_service.rs`)

Ao executar `cargo test --workspace --no-fail-fast`, **97 de 98 testes passaram**, com **1 unica falha** em um teste preexistente fora do arquivo permitido em `nvpanel-kde`:
- **Teste:** `nvpanel_kde::dbus_service::tests::kde_state_apply_color_calibration_and_reapply_saved_color` (`crates/nvpanel-kde/src/dbus_service.rs:605-615`).
- **Causa exata:** o teste chama `state.apply_color_calibration("DP-1", ColorProfileTarget::Sdr, ColorCalibration::identity())` (que delega a `KScreenBridge::set_icc_profile("DP-1", ColorProfileTarget::Sdr, "")`) e faz `assert_eq!` contra o formato antigo de 1 argumento:
  - Obtido (pos-fix da Etapa 1): `["output.DP-1.iccprofile.", "output.DP-1.colorProfileSource.sRGB"]`
  - Esperado no teste congelado (`dbus_service.rs:612`): `["output.DP-1.colorProfileSource.sRGB"]`
- **Motivo de nao edicao:** a restricao obrigatoria determina alterar apenas `crates/nvpanel-kde/src/kscreen.rs` dentro de `nvpanel-kde` (proibindo explicitamente alterar `dbus_service.rs`). Em respeito integral a restricao, `crates/nvpanel-kde/src/dbus_service.rs` foi mantido 100% intacto.
- **Correcao trivial pendente de autorizacao:** atualizar a linha 612 de `crates/nvpanel-kde/src/dbus_service.rs` para `vec![String::from("output.DP-1.iccprofile."), String::from("output.DP-1.colorProfileSource.sRGB")]` (fazendo o workspace atingir 98 passed / 0 failed / 1 ignored).

## 3. Resumo arquitetural de `nvpanel-ui` e decisoes tecnicas autonomas

### Modulos criados/alterados em `crates/nvpanel-ui`
- `crates/nvpanel-ui/Cargo.toml`: configurado como lib (`nvpanel_ui`) + binario (`nvpanel-ui`) dependendo exclusivamente de `nvpanel-core`, `iced` (`0.13.1`, features `canvas`, `tokio`), `tokio`, `zbus`, `tracing` e `tracing-subscriber`.
- `crates/nvpanel-ui/src/lib.rs`: exporta os modulos para testes headless e implementa `is_effective_root_status(status: &str) -> bool` + `ensure_not_root()`.
- `crates/nvpanel-ui/src/main.rs`: inicializa `tracing_subscriber`, executa `ensure_not_root()` (abortando com erro em `stderr` e `ExitCode::FAILURE` sem abrir janela se UID real ou efetivo for `0`) e inicia `iced::application`.
- `crates/nvpanel-ui/src/theme.rs`: design system flat dark-mode com paleta travada (`#121417`, `#181B20`, `#20242B`, `#2C323B`, `#E6E9EF`, `#9AA4B2`, `#5CB85C`, `#D9A441`, `#D9534F`), `border.radius = 0.0` em todos os widgets (inclusive handles retangulares de slider), `Shadow::default()`, zero gradientes e zero branco puro `#FFFFFF`.
- `crates/nvpanel-ui/src/ipc.rs`: proxies `zbus` alinhados aos contratos reais de `org.nvpanel.Daemon` (`/org/nvpanel/Daemon`) e `org.nvpanel.Kde` (`/org/nvpanel/Kde`), retornando `Result<..., String>` amigavel para a barra de feedback.
- `crates/nvpanel-ui/src/app.rs`: maquina de estado `NvPanelApp`, `Tab` (5 categorias), `ServiceStatus` independente por servico, `CustomModeForm`, `CalibrationForm`, `subscription()` com `iced::time::every(1s)` sob demanda (somente na aba `Visao Geral` com daemon conectado e nao pausado, ou com rollback ativo), trava `telemetry_in_flight`, helpers de ordenacao numerica e percentual de Digital Vibrance (`-1024` = `0%`, `0` = `100%`, `1023` = `200%`).
- `crates/nvpanel-ui/src/views/mod.rs`: helpers `section_card` e `metric_tile`.
- `crates/nvpanel-ui/src/views/overview.rs`: aba `Visao Geral` com botoes `Pausar/Retomar telemetria` e `Atualizar agora`, painel offline independente com `Tentar reconectar` e grade de metricas reais da GPU.
- `crates/nvpanel-ui/src/views/display.rs`: aba `Display e Cor` com banner de rollback de 15s (`Confirmar` / `Reverter agora` + contagem regressiva), seletor de saidas com resumo, lista de modos ordenada numericamente, formulario de modo customizado (`Reduced`/`Full` + remocao por indice), slider e acoes de Digital Vibrance com status da ABI NVKMS, e calibracao ICC SDR/HDR com toggle `Gama unificada` vs `Por canal (R/G/B)` e `Restaurar sRGB`.
- `crates/nvpanel-ui/src/views/placeholders.rs`: placeholders limpos para `Performance`, `Perfis e Jogos` e `Diagnostico` (Fase 3B).

### Decisoes tecnicas autonomas registradas
1. **Alinhamento ao contrato congelado de `org.nvpanel.Daemon` e `GpuTelemetry`:** como `nvpanel-core` e `nvpanel-daemon` sao imutaveis neste incremento, `ipc.rs` consome os metodos realmente expostos por `org.nvpanel.Daemon` (`get_telemetry`, `get_diagnostics`, `list_profiles`, `list_leases`), obtendo `active_profile` diretamente de `GpuTelemetry.active_profile` (nao existe metodo separado `get_active_profile_name`). Na aba `Visao Geral`, sao exibidas todas as metricas reais presentes em `GpuTelemetry` (modelo, indice, PCI bus, driver, P-State, temperatura C, potencia atual/limite/faixa VBIOS em W, clocks e offsets de nucleo/VRAM em MHz, velocidades das ventoinhas em %, perfil ativo, leases ativos e resumo de diagnostico do daemon).
2. **Reset HDR via `hdrColorProfileSource.EDID`:** confirmado no `kscreen-doctor --help` e no binario `libkscreen 6.8.4` que `hdrColorProfileSource` rejeita `sRGB` e aceita apenas `ICC` ou `EDID`; o reset HDR limpa `hdrIccProfile.` e aplica `hdrColorProfileSource.EDID`.
3. **Slider retangular flat em `iced 0.13.1`:** utilizado `HandleShape::Rectangle { width: 10, border_radius: 0.0.into() }` e passo explicito `0.01_f32` (evitando warning `float_literal_f32_fallback` do Rust 1.100).

## 4. Resultados de testes e `clippy`

### `cargo test --workspace --no-fail-fast`
- **Total:** `97 passed`, `1 failed` (bloqueio documentado na secao 2), `1 ignored`
  - `nvpanel-cli`: **5 passed**, 0 failed
  - `nvpanel-core`: **16 passed**, 0 failed
  - `nvpanel-daemon`: **25 passed**, 0 failed
  - `nvpanel-kde`: **28 passed**, **1 failed** (`dbus_service::tests::kde_state_apply_color_calibration_and_reapply_saved_color` em `dbus_service.rs:612`; todos os 5 testes de `kscreen::tests` incluindo o checkfix passaram)
  - `nvpanel-nvkms`: **14 passed**, 0 failed, 1 ignored (`real_hardware_readonly_probe_smoke_test`)
  - `nvpanel-ui`: **9 passed**, 0 failed

**Lista dos novos testes adicionados (10 testes):**
1. `nvpanel_kde::kscreen::tests::reset_icc_clears_profile_path_and_resets_source_in_single_invocation`
2. `nvpanel_ui::root_guard_tests::detects_real_and_effective_root_uids`
3. `nvpanel_ui::theme::tests::all_styles_enforce_square_corners`
4. `nvpanel_ui::theme::tests::palette_backgrounds_never_use_pure_white`
5. `nvpanel_ui::app::tests::sort_display_modes_orders_numerically_with_lexicographical_fallback`
6. `nvpanel_ui::app::tests::custom_mode_form_converts_hz_to_mhz_and_validates`
7. `nvpanel_ui::app::tests::calibration_form_converts_unified_per_channel_and_identity`
8. `nvpanel_ui::app::tests::format_vibrance_percent_matches_expected_endpoints`
9. `nvpanel_ui::app::tests::update_supports_independent_service_degradation_pending_rollback_and_inflight_guard`
10. `nvpanel_ui::app::tests::headless_view_renders_all_tabs_and_rollback_timer_clamps_at_zero`

### `cargo clippy --workspace --all-targets`
- **0 warnings de codigo Rust** em todos os 6 crates (`nvpanel-cli`, `nvpanel-core`, `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-nvkms`, `nvpanel-ui`).
- O warning `unused workspace dependency iced` desapareceu do manifesto.
- Resta apenas o 1 warning esperado de manifesto no `Cargo.toml` raiz (`unused field repository in workspace.package`).

## 5. Autoauditoria Git (`git status -s` e `git diff --stat`)

```text
 M Cargo.lock
 M crates/nvpanel-kde/src/kscreen.rs
 M crates/nvpanel-ui/Cargo.toml
 M crates/nvpanel-ui/src/lib.rs
 M docs/CONTEXTO_PROJETO.md
 M docs/arquitetura_nvpanel_rs_v2.md
?? crates/nvpanel-ui/src/app.rs
?? crates/nvpanel-ui/src/ipc.rs
?? crates/nvpanel-ui/src/main.rs
?? crates/nvpanel-ui/src/theme.rs
?? crates/nvpanel-ui/src/views/
?? docs/alteracoes/2026-12-18_1539-incremento-8-fase-3a-ui-fundacao-display.md
```

```text
 Cargo.lock                        | 4802 ++++++++++++++++++++++++++++++++-----
 crates/nvpanel-kde/src/kscreen.rs |  101 +-
 crates/nvpanel-ui/Cargo.toml      |   16 +
 crates/nvpanel-ui/src/lib.rs      |   55 +
 docs/CONTEXTO_PROJETO.md          |   15 +-
 docs/arquitetura_nvpanel_rs_v2.md |    8 +-
 6 files changed, 4389 insertions(+), 608 deletions(-)
```

## 6. Checklist de cumprimento das restricoes obrigatorias
- [x] Nenhuma escrita ou mutacao executada na GPU real nem no monitor real (todos os testes executados em modo headless com mocks).
- [x] Nenhum arquivo real em `~/.config/nvpanel` ou `~/.local/share/nvpanel` lido ou modificado durante os testes.
- [x] Nenhum arquivo do sistema (`/etc`, `/usr`, `/var`, `~/.config/systemd`) instalado ou modificado.
- [x] Nenhum comando `systemctl`, `sudo`, `git commit` ou `git push` executado.
- [x] `nvpanel-ui` depende apenas de `nvpanel-core`, `iced`, `tokio`, `zbus`, `tracing` e `tracing-subscriber` (sem `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-nvkms` ou `nvml-wrapper`).
- [x] `nvpanel-core`, `nvpanel-daemon`, `nvpanel-nvkms` e `nvpanel-cli` permaneceram 100% inalterados.
- [x] Em `nvpanel-kde`, apenas `crates/nvpanel-kde/src/kscreen.rs` foi alterado (`dbus_service.rs` e demais arquivos intactos).
- [x] `workspace.package.repository` preservado no `Cargo.toml` raiz.
- [x] Zero emojis e zero travessoes longos na interface, logs, comentarios e relatorios.
