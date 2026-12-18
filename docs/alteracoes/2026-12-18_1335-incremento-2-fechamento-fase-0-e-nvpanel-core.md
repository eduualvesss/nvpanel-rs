# Incremento 2: Fechamento Formal da Fase 0 + Conclusão do `nvpanel-core`

- **Data:** 2026-12-18 13:35

Implementação do **Incremento 2 (Fechamento Formal da Fase 0 + Conclusão do `nvpanel-core`)** concluída e validada.

## 1. Como `.ref/lact_nvapi.rs` trata `GPC2CLK` e estratégia adotada em `nvapi.rs`
- **Análise de `.ref/lact_nvapi.rs`:** o arquivo de referência do LACT **não** define `ClockClientClkDomainsInfo` nem faz normalização de `GPC2CLK` vs `GPCCLK` (ele apenas encapsula `ClockClientClkVfPointsGetInfo`, `GetStatus`, `GetControl`, `SetControl` e `get_all_clocks` com `Gpc = 0` comentado).
- **Estratégia implementada em `crates/nvpanel-daemon/src/hw/nvapi.rs`:**
  - Introduzida `VfCurveReading { points: Vec<VfPoint>, clock_domain_divisor: u32 }`, `NvApi::read_vf_curve_with_reference(gpu_index, reference_max_clock_khz)` e `detect_clock_domain_divisor`.
  - **Detecção primária (determinística):** quando o chamador fornece `reference_max_clock_khz` (ex.: `dev.max_clock_info(Clock::Graphics) * 1000` via NVML, como feito em `nvpanel-cli probe --vf-curve` e previsto para o daemon na Fase 1), compara o topo base da curva bruta com a referência: se `raw_max_base_khz / reference_max_clock_khz >= 1.60`, aplica divisor `2` (`GPC2CLK -> GPCCLK`); caso contrário, `1` (`GPCCLK`). Isso preserva Turing/Ampere/Ada/Blackwell e futuras GPUs 1x acima de 3500 MHz.
  - **Fallback standalone (sem NVML):** `raw_max_base_khz >= 3_500_000` kHz -> divisor `2`; caso contrário, `1`.
  - Ao normalizar por `2`, divide `base_freq_khz` e `effective_freq_khz` e recalcula `offset_khz = effective_freq_khz - base_freq_khz`, mantendo consistência exata em kHz.

## 2. Arquivos editados
- `docs/CONTEXTO_PROJETO.md`: Fase 0 marcada como **CONCLUÍDA**, com resultados empíricos da GTX 1060 6GB (`80` pontos V/F em `GPC2CLK` 2x, `mem_clock_vf_offset +50 -> +26 MHz` / `0.52x` com decisão de armazenar o valor exato da API NVML, e `VF_WRITE_VALIDATED = false` mantido).
- `crates/nvpanel-daemon/src/hw/nvapi.rs`: normalização `GPC2CLK -> GPCCLK`, `VfCurveReading`, `detect_clock_domain_divisor`, `read_vf_curve_with_reference` e testes unitários para divisor `2` (Pascal) e `1` (pós-Pascal e 1x futuro > 3500 MHz).
- `crates/nvpanel-cli/src/main.rs`: `probe --vf-curve` consulta a referência máxima de gráficos via NVML (somente leitura) e exibe `Divisor dominio: 2x (GPC2CLK -> GPCCLK)` (ou `1x (GPCCLK)`) junto das frequências já normalizadas.
- `crates/nvpanel-core/src/lib.rs`: módulo `pub mod dbus`, structs planas `GpuTelemetry`, `SystemDiagnostics` e `LeaseInfo`, `FanCurveConfig::interpolate`, `GpuProfile::{stock_default, to_toml_string, from_toml_str}` (com adaptador `u8_key_map` para chaves string em TOML e `u8` nativo no codec binário D-Bus) e testes unitários.

## 3. Resultado de `cargo test --workspace` e `cargo clippy --workspace --all-targets`
- **`cargo test --workspace`:** **18 passed, 0 failed** (`0` em `nvpanel-cli`, `nvpanel-kde`, `nvpanel-nvkms`, `nvpanel-ui`):
  - **`nvpanel-core` (12 passed):**
    - `tests::dbus_constants_and_type_signatures_are_defined`
    - `tests::fan_curve_validate_rejects_empty_curve`
    - `tests::fan_curve_validate_rejects_non_monotonic_temperatures`
    - `tests::fan_curve_validate_rejects_speed_above_100`
    - `tests::fan_curve_validate_rejects_critical_temp_less_or_equal_last_point`
    - `tests::fan_curve_validate_accepts_valid_curve`
    - `tests::fan_curve_interpolate_covers_clamping_linear_hysteresis_and_critical`
    - `tests::gpu_profile_toml_roundtrip_and_validation`
    - `tests::enforce_monotonic_vf_handles_empty_slice`
    - `tests::enforce_monotonic_vf_handles_single_point`
    - `tests::enforce_monotonic_vf_preserves_monotonic_curve`
    - `tests::enforce_monotonic_vf_levels_intermediate_dip`
  - **`nvpanel-daemon` (6 passed):**
    - `hw::nvapi::tests::ffi_struct_sizes_match_nvapi_abi`
    - `hw::nvapi::tests::nvapi_safety_invariants`
    - `hw::nvapi::tests::boxed_constructors_set_expected_versions`
    - `hw::nvapi::tests::extract_vf_points_filters_mask_voltage_based_and_kind`
    - `hw::nvapi::tests::normalizes_pascal_gpc2clk_with_divisor_2`
    - `hw::nvapi::tests::preserves_post_pascal_gpcclk_with_divisor_1`
- **`cargo clippy --workspace --all-targets`:**
  - **0 warnings de código Rust** em todos os crates e **0 warnings em `crates/nvpanel-core/Cargo.toml`** (warning de `toml` não usada resolvido).
  - Permanecem apenas os 6 warnings esperados de manifesto no `Cargo.toml` raiz referentes às dependências reservadas para as Fases 1 a 3 (`iced`, `nvpanel-nvkms`, `tokio`, `tracing`, `tracing-subscriber`) e ao campo `repository`.

## 4. Verificação de `Option<T>` nos tipos D-Bus de `nvpanel-core`
- Confirmado via busca em `crates/nvpanel-core/src/lib.rs`: **nenhuma ocorrência de `Option<T>`** em nenhum tipo D-Bus (`CoreMode`, `CoreTuning`, `FanMode`, `FanTarget`, `FanCurvePoint`, `FanCurveConfig`, `GpuProfile`, `VfPoint`, `GpuTelemetry`, `SystemDiagnostics`, `LeaseInfo`); todos os contratos IPC permanecem estritamente planos e compatíveis com `zbus::zvariant::Type`.
- Nenhum comando de escrita na GPU foi executado e nenhum `git commit` ou `git push` foi feito.
