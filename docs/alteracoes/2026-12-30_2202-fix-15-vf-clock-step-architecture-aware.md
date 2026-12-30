# Relatorio de Alteracoes: Issue #15 (Passo de Quantizacao V/F Ciente de Arquitetura)

- **Data**: 2026-12-30 22:02
- **Issue**: #15
- **Branch**: `fix/15-vf-clock-step-architecture-aware`

## Causa Raiz

`crates/nvpanel-core/src/vf.rs` e seus consumidores em `nvpanel-daemon` e `nvpanel-ui` assumiam fixamente `VF_PASCAL_CLOCK_STEP_KHZ = 12_500` (12.5 MHz), o que causa deriva de quantizacao e limites subdimensionados de estabilizacao de drift termico em arquiteturas Turing/Ampere/Ada/Blackwell (passo de 15.0 MHz / `clock_domain_divisor == 1`).

## Alteracoes Realizadas

- `crates/nvpanel-core/src/vf.rs` e `lib.rs`:
  - Adicionada constante `VF_TURING_PLUS_CLOCK_STEP_KHZ = 15_000` e helpers `vf_clock_step_for_divisor`, `infer_vf_clock_step_khz` (via divisor explicito `1`/`2` ou mediana de deltas positivos entre bins adjacentes) e `format_vf_clock_step_mhz`.
  - Adicionadas variantes parametrizadas por `clock_step_khz`: `quantize_vf_khz`, `mhz_to_vf_khz`, `stabilize_vf_flatline_for_temp_drift_with_step`, `normalize_and_stabilize_vf_offsets_with_step`, `incorporate_global_core_offset_with_step`, `flatten_from_with_step`, `flatten_from_uv_with_step` e `flatten_from_anchor_with_step`, mantendo todas as funcoes existentes 100% compativeis delegando para `VF_PASCAL_CLOCK_STEP_KHZ`.
  - Novos testes unitarios cobrindo curvas de `12.5 MHz` (Pascal) e `15.0 MHz` (Turing/Ampere/Ada), incluindo drift de 4 bins (60 MHz vs 50 MHz).
- `crates/nvpanel-daemon/src/hw/worker.rs` e `dbus_service.rs`:
  - Derivacao do passo efetivo via `infer_vf_clock_step_khz(&current_vf.points, Some(current_vf.clock_domain_divisor))` passada para `normalize_and_stabilize_vf_offsets`.
- `crates/nvpanel-ui` (`app/mod.rs`, `app/update.rs`, `views/vf_curve.rs`, `widgets/vf_chart.rs`):
  - Adicionado `NvPanelApp::vf_clock_step_khz()`, propagado para parsing `F_cap`, quantizacao de offset global, `flatten_from_*_with_step`, drag do Canvas V/F e rotulos dinamicos dos botoes (`+/- 12.5 MHz` ou `+/- 15.0 MHz`).
- `docs/CONTEXTO_PROJETO.md`: registro minimo da entrega da issue #15.

## Verificacao

- `./scripts/ci-check.sh`: etapas `[0/6]` a `[6/6]` aprovadas com `0 warnings` e todos os testes de regressao Pascal e novos testes Turing/Ampere/Ada verdes (mocks/headless, sem hardware real).
