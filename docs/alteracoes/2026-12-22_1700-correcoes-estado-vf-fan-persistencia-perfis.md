# Relatorio de Alteracoes: Correcoes de Estado, V/F, Fan, Persistencia e Perfis

- **Data**: `2026-12-22`
- **Branch**: `fix/state-vf-persistence-e2e-2026-12-22` (criada sobre `83fd7ba`, PR alvo `main` `a320271`)
- **Hardware validado**: `NVIDIA GeForce GTX 1060 6GB` (Pascal GP106), driver `580.196.11`, CachyOS (Arch Linux), KDE Plasma 6 Wayland, shell Fish
- **Contratos D-Bus**: preservados intactos (`17` metodos em `org.nvpanel.Daemon`, `14` metodos em `org.nvpanel.Kde`, zero variants `v`, validados por `e2e_09_dbus_contract_golden`)
- **`VF_WRITE_VALIDATED`**: mantido conforme estado da base (`true` no codigo da branch `83fd7ba` apos validacao empirica anterior em `2026-12-20`)

## 1. Escopo do Diff de Codigo

- Total: `28` arquivos modificados (`3932 insertions(+), 365 deletions(-)`)
- `nvpanel-cli`: `crates/nvpanel-cli/src/main.rs` (`+19/-`)
- `nvpanel-core`: `crates/nvpanel-core/src/lib.rs` (`+130/-`)
- `nvpanel-daemon`: `dbus_service.rs`, `hw/backend.rs`, `hw/nvapi.rs`, `hw/nvml.rs`, `hw/test_backend.rs`, `hw/worker.rs` (`+1440/-`), `main.rs`, `tests/common/mod.rs`, `tests/dbus_zruntime_integration.rs`
- `nvpanel-ui`: `app/apply.rs`, `app/mod.rs`, `app/sync.rs`, `app/update.rs`, `app/update_profiles.rs`, `shell/mod.rs`, `shell/overlays.rs`, `staged.rs`, `state/messages.rs`, `views/app_profiles.rs`, `views/clocks_power.rs`, `views/fan_control.rs`, `views/mod.rs`, `views/vf_curve.rs`, `widgets/fan_chart.rs`, `widgets/vf_chart.rs`, `tests/ipc_e2e.rs`

## 2. Fatias TDD Implementadas (5 Fatias)

1. **Fatia 1 (Isolamento de estado, vazamento entre menus e recuperacao de erro)**:
   - Verificacao de dirty state por dominio e snapshot `pending_apply_plan` (`apply.rs`, `sync.rs`, `update.rs`, `app/mod.rs`).
   - Adicao de `failed_domains`, `last_apply_error` e `apply_error_banner` (`views/mod.rs`, `shell/mod.rs`).
   - Remocao de vazamento de `env_3d` em `ProfileDetailLoaded`.
   - Remocao de chamada duplicada `ApplyVfCurve` quando `ApplyProfile` ja envia `NvApiVfCurve`.

2. **Fatia 2 (Curva V/F)**:
   - `extract_normalized_vf_curve_with_control` (`nvapi.rs`).
   - `apply_vf_curve_atomic` (`worker.rs`).
   - Atualizacao de `LeaseManager::base_profile` em `apply_vf_curve_as` (`dbus_service.rs`).
   - Mensagens e snap no step nativo Pascal `12_500 kHz` (`vf_curve.rs`, `vf_chart.rs`, `messages.rs`).
   - `VfFlattenFrom900Mv` zerando `core_offset_mhz` e garantindo monotonicidade.

3. **Fatia 3 (Controle de Ventoinha)**:
   - Unificacao de `FanCurveConfig::default()`.
   - Adicao de `fan_update_interval_ms` em `GpuProfile` e campos de telemetria (`fan_min_speed_percent`, `fan_max_speed_percent`, `fan_target_speed_percent`, `fan_update_interval_ms`, `active_fan_curve`) em `GpuTelemetry` (`nvpanel-core/src/lib.rs`).
   - Consulta real `min_max_fan_speed()` (`nvml.rs`, retornando `38..=100` na GTX 1060).
   - Rastreamento autonomo da curva, intervalo e velocidade manual com backoff de fail-safe (`worker.rs`).
   - Ajuste de `compute_fan_drag_temp_bounds` para espacamento de `1 C` (`fan_chart.rs`).
   - Remocao de `ToggleZeroRpm` do modo `Curve` (`views/fan_control.rs`).
   - Fix de clamp em `FanCriticalTempChanged` (`update.rs`).

4. **Fatia 4 (Clocks, Temperature Limit e Persistencia TOML)**:
   - `#[serde(default)] pub temp_limit_c: u32` (`40..=110` ou `0`) em `GpuProfile`, `temp_min_limit_c`/`temp_max_limit_c` em `GpuTelemetry`, `temp_min_c`/`temp_max_c`/`temp_default_c` em `GpuLimits`, e `temp_limit_c` em `HardwareSnapshot`.
   - `set_temp_limit_c` via NVML `AcousticCurr` (na GTX 1060: min `60 C`, max `92 C`, padrao `83 C`).
   - Cache `/run/nvpanel/stock_temp_limit_c` para `--reset` (`main.rs`).
   - Erros `TempLimitOutOfRange`/`TempLimitUnsupported` (`backend.rs`, `worker.rs`, `dbus_service.rs`).
   - Slider e input editaveis de Temp Limit (`views/clocks_power.rs`, `update.rs`, `staged.rs`).
   - `save_profile_to_disk` e `update_boot_profile` preservando metadados (`apply.rs`).
   - Fix de corrida `VfCurveLoaded` vs `DaemonSnapshotLoaded` (`sync.rs`).
   - Exibicao da faixa termica no `nvpanel-cli`.

5. **Fatia 5 (Troca de Perfis)**:
   - Separacao de `QuickProfileLoaded`, `ThreeDProgramLoaded` e `ProfileDetailLoaded` (`messages.rs`, `sync.rs`, `update.rs`, `update_profiles.rs`, `app/mod.rs`).
   - `QuickProfileSelected` sincronizando `staged.tuning` nas 10 telas sem mutar inspetor nem `Manage3d`.
   - `compute_diff` verificando `profile_name`.
   - Troca explicita para `stock` via `GpuProfile::stock_default()`.
   - Sliders editaveis Core/Mem/Power/Temp no inspetor (`views/app_profiles.rs`).
   - Reset de `inspector_gs_*` para `1280/1024/180` quando `width==0`.
   - `NewProfileModal` respeitando `stock`, `atual (staging)` e clonagem.
   - Limpeza de dominios com erro em `ProfileAppliedFinished`.
   - Limpeza de `selected_three_d_program` em `ConfirmDeleteProfile`.

## 3. Correcoes Adicionais via Handoff do QA Real em Hardware (4 Handoffs TDD)

1. **Handoff 1 (`worker.rs`, `update.rs`, `sync.rs`)**:
   - `apply_profile_atomic` passa a capturar snapshot antes de validar V/F, aplicar `core_offset_mhz` alvo antes de `read_vf_curve()` com `clear_unmentioned = true`, e restaurar NvAPI V/F antes de `restore_snapshot(&snap)` em rollback.
   - UI ganhou `zero_vf_curve_offsets` e refetch ao descartar staged/erros.

2. **Handoff 2 (`worker.rs`)**:
   - `VF_ROUNDING_SNAP_MAX_KHZ = 1_000` e `normalize_vf_rounding_jitter` absorvendo apenas jitter de arredondamento Pascal (`12.5` vs `13.0 MHz`, `<= 1_000 kHz`) em pontos explicitamente presentes.
   - Quedas reais (`1_500`, `12_500 kHz`) e pontos omitidos seguem estritamente rejeitados.
   - Introduzida `struct PreparedVfApply` (eliminando `clippy::type-complexity`).

3. **Handoff 3 (`worker.rs`)**:
   - No driver `580.196.11` Pascal, setters NVML posteriores (como `nvmlDeviceSetMemClkVfOffset`) apagavam offsets `CLK_VF_POINTS_CONTROL`.
   - `CoreMode::NvApiVfCurve` foi movido para o final da etapa 6 em `apply_profile_atomic`, apos Power Limit, Temp Limit, Mem Offset e Fan, evitando `reset_vf_point_offsets()` redundante quando nao ha pontos omitidos nao-zero.

4. **Handoff 4 (`worker.rs`)**:
   - Ao resfriar de `44-46 C` para `42 C`, o GPU Boost 3.0 deslocou o degrau de `25 MHz` da curva `base` stock de `49->50` para `47->48`, fazendo `qa_perfil_b` (salvo como offsets relativos) oscilar `1721.0 -> 1708.0 MHz` (`NonMonotonicVfCurve` em `idx=50`).
   - Adicionado `stabilize_vf_flatline_for_temp_drift` (somente em `apply_profile_atomic`, nunca em `apply_vf_curve_atomic`), com `VF_THERMAL_FLATLINE_DRIFT_MAX_KHZ = 50_000`, `VF_THERMAL_FLATLINE_MIN_POINTS = 5` e `VF_THERMAL_FLATLINE_MIN_OFFSET_DROP_KHZ = 12_000`: nivela exclusivamente a cauda decrescente para baixo ate `min_eff` (nunca eleva clocks), preservando prefixo constante anterior ao ancora e mantendo rejeicao estrita para quedas reais, pontos omitidos, platos curtos e erros abaixo do plato.
   - Teste TDD: `apply_profile_stabilizes_pascal_thermal_drift_in_flatline_only` (helper `type QaVfCurveFixture`).

## 4. Validacao Automatizada (`./scripts/ci-check.sh` e Build)

- Etapas `0/6` a `6/6` aprovadas (`cargo fmt --check`, invariante `zruntime`, higiene estatica, isolamento D-Bus de UI/CLI, empacotamento Arch/.desktop/SVG flat, `cargo clippy --workspace --all-targets -- -D warnings`, ausencia de `test-backend` nos binarios debug/release e suite completa de testes).
- Resultado exato dos testes: **`293 passed; 0 failed; 3 ignored`**:
  - `nvpanel-cli`: `11 + 3 = 14`
  - `nvpanel-core`: `50`
  - `nvpanel-daemon`: `63 [2 ignored] + 3 + 1 + 1 + 2 + 4 + 7 = 81`
  - `nvpanel-e2e`: `2 + 1*8 = 10`
  - `nvpanel-kde`: `57 + 2 + 2 + 1 = 62`
  - `nvpanel-nvkms`: `26 [1 ignored]`
  - `nvpanel-ui`: `46 + 4 = 50`
  - `doc-tests`: `0`
- Build release e pacote gerados via `./install.sh --build-only`: `packaging/arch/nvpanel-rs-0.1.0-1-x86_64.pkg.tar.zst` (instalado no sistema pelo usuario).

## 5. QA E2E Real em Wayland (GTX 1060 6GB, Driver 580.196.11)

- `0 - Init`: **PASSOU** (`nvpanel-ui` `1248x838`, `nvpaneld · zbus ativo`, `VF write valid.: true`, `safe_mode_active: false`; `/tmp/nvpanel_qa_00_init.png`).
- `1 - Estresse Fan Control`: **PASSOU** (3 aplicacoes consecutivas sem fechar UI: `50C/45% -> 50C/50% -> 50C/41%`, `14:43:33`/`14:44:42`/`14:45:01`, `Fan Policy: Curve`, `#0=51%`; `/tmp/nvpanel_qa_01_fan_stress.png`).
- `2 - Clocks & Limite Energia`: **PASSOU** (`+50 MHz` Core, `+50 MHz` Mem, `130.0 W`, `84 C`, `14:46:39`, zero falso erro V/F; `/tmp/nvpanel_qa_02_clocks_temp.png`).
- `3 - Curva V/F, Monotonicidade & Recuperacao`: **PASSOU** (rejeicao legitima de `#46` em `1670500 kHz < 1695500 kHz` em `15:37:16` e `15:40:08`, recuperacao sem reiniciar UI `15:42:09` `ApplyVfCurve aplicado (80 pontos)`, aplicacao Fan subsequente `15:44:10` `50C/44%` preservando os 80 pontos V/F; `/tmp/nvpanel_qa_03_vf_nonmono_err.png`, `/tmp/nvpanel_qa_03_vf_recovered.png`, `/tmp/nvpanel_qa_03_fan_after_err.png`).
- `4 - Troca de Perfis`: **PASSOU** (`qa_perfil_b -> qa_perfil_a -> qa_perfil_b -> qa_perfil_a -> qa_perfil_b`, `16:26:36`/`16:28:06`/`16:28:47`/`16:29:31`, sincronizacao completa em UI/daemon/GPU e `Gerenciar Configuracoes 3D` sem vazamento; `/tmp/nvpanel_qa_04_final_a.png`, `/tmp/nvpanel_qa_04_final_b.png`, `/tmp/nvpanel_qa_04_3d.png`). Nota: em `45-48 C` o log de estabilizacao termica nao precisou ser disparado.
- `5A - Sobrevivencia ao Fechar UI`: **PASSOU** (`nvpanel-ui` fechado >5s com `qa_perfil_b` ativo, mantido autonomamente pelo `nvpanel-daemon` `PID 368744`; reabertura `PID 371022` sincronizada; `/tmp/nvpanel_qa_05a_reopened.png`, `/tmp/nvpanel_qa_05a_vf.png`).
- `5B - Persistencia Apos Restart Daemon`: **PASSOU** (`sudo systemctl restart nvpanel-daemon.service`, `PID 371373` em `16:36:42` reaplicou `qa_perfil_b` no boot com `safe_mode=false`, `130.00 W`, `84 C`, `Mem +50`, `Curve`, curva flat `1695.5 MHz`; UI reaberta `PID 371540` sincronizada; `/tmp/nvpanel_qa_05b_restarted.png`, `/tmp/nvpanel_qa_05b_vf.png`).
- `6 - Restauracao Limpa & Limpeza`: **PASSOU** (`16:41:25` `ApplyProfile 'stock'`, `16:49:59`/`16:50:03` `SetBootProfile 'stock'`, `16:56:20`/`16:56:27` `DeleteProfile 'qa_perfil_a'` e `'qa_perfil_b'`; `overclock.toml` do usuario preservado; final: `boot.toml` em `stock`, `vf-curve` `data_rows_nonzero=0`, `nvidia-smi` `120.00 W` / `83 C`, `nvpanel-daemon` `active`; `/tmp/nvpanel_qa_06_restored.png`).
