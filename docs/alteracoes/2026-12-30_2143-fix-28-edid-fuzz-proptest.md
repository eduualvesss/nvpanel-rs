# Relatorio de Alteracoes: Issue #28 (Fuzzing e Endurecimento do Parser/Builder EDID DisplayID 1.2)

- **Data**: 2026-12-30 21:43
- **Issue**: #28
- **Branch**: `fix/28-edid-builder-fuzz-proptest`

## Causa Raiz e Achados

Ao adicionar testes property-based e de fuzzing sobre entradas arbitrarias de EDID em `crates/nvpanel-core/src/edid_builder.rs`, foram identificadas 4 falhas de validacao/aritmetica:

1. `build_edid_with_custom_modes` nao verificava os checksums dos blocos de extensao existentes nem a consistencia do byte `edid[126]` no EDID base, permitindo gerar blobs com blocos intermediarios corrompidos ou devolver um EDID inconsistente quando `modes` era vazio.
2. `compute_native_matched_timing_params` nao validava `(width, height, refresh_mhz)` via `validate_custom_mode_params` e convertia `h_freq_hz` com `as u32` sem checagem de overflow/truncamento.
3. `quantize_displayid_pclk_10khz` forçava `.max(1)` ou pulava o teto quando `max_pclk_khz < 10` ou o teto calculado em passos de 10 kHz zerava, violando o limite informado em vez de falhar fechado.
4. `build_displayid_params` nao verificava `front_porch + sync < blank`, permitindo descritores DisplayID Type I com back porch nulo ou negativo.

## Alteracoes Realizadas

- `crates/nvpanel-core/src/edid_builder.rs`:
  - Adicionada validacao de consistencia `edid[126]` e de checksum (`sum % 256 == 0`) em todos os blocos de 128 bytes do `base_edid` em `build_edid_with_custom_modes`.
  - Adicionada validacao de `validate_custom_mode_params` e conversao checada `u32::try_from` para `h_freq_hz` em `compute_native_matched_timing_params`.
  - Adicionada validacao fail-closed em `quantize_displayid_pclk_10khz` quando um teto reduz o limite a zero passos de 10 kHz.
  - Adicionada verificacao de back porch horizontal e vertical (`front_porch + sync < blank`) em `build_displayid_params` e testes unitarios correspondentes.
- `crates/nvpanel-core/tests/edid_fuzz_proptest.rs`:
  - Nova suite deterministica (PRNG SplitMix64, zero dependencias externas) cobrindo fatias arbitrarias `0..=1024` bytes, mutacoes do EDID real Philips `24M2N3200L`, `edid[126]` malformado, checksums corrompidos, range limits degenerados (`0`, `255`, `minH == maxH`, invertidos), modos customizados randomizados e limites CVT/DisplayID.
- `docs/CONTEXTO_PROJETO.md`: registro minimo da entrega da issue #28.

## Verificacao

- `cargo test -p nvpanel-core --no-fail-fast`: 75 unit tests + 6 fuzz/property tests passando (`0 failed`).
- `./scripts/ci-check.sh`: etapas `[0/6]` a `[6/6]` aprovadas com `0 warnings` no Clippy e suite completa do workspace verde (mocks/headless, sem hardware real alterado).
