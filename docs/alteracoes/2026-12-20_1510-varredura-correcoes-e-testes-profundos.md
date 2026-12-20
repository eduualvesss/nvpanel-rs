# Relatorio: Varredura de Arquivos, Auditoria Profunda e Testes Profundos

Data: 2026-12-20_1510
Escopo: Repositorio `nvpanel-rs` (6 crates, `scripts/`, `system/`, `packaging/arch/`, documentacao e inventario de cobertura).

## 1. Varredura de Arquivos e Dependencias

- Pre-condicao: `git status --short` limpo antes do inicio.
- Artefatos temporarios/build/empacotamento local: nenhum residuo indevido encontrado (`target/` contem apenas diretorios padrao do Cargo; `packaging/arch/` contem apenas `PKGBUILD` e `nvpanel-rs.install`; `docs/alteracoes/` sem arquivos vazios/temporarios).
- Arquivos rastreados orfaos: nenhum modulo `.rs` desconectado ou script sem referencia.
- Dependencias mortas removidas:
  - `crates/nvpanel-daemon/Cargo.toml`: removidas `serde.workspace = true` e `toml.workspace = true` (zero usos em `crates/nvpanel-daemon/src/` e `tests/`; toda serializacao TOML/serde fica em `nvpanel-core`).
  - `Cargo.lock`: atualizado via `cargo check --workspace --offline` (remove apenas `serde` e `toml` da lista de dependencias diretas de `nvpanel-daemon`), seguido de validacao `cargo check --workspace --offline --locked`.
- Mantido para revisao manual:
  - `FULL-REVIEW.md`: `MANTER (revisao manual)` por estar rastreado e referenciado em `docs/CONTEXTO_PROJETO.md`, `docs/arquitetura_nvpanel_rs_v2.md` e 3 relatorios em `docs/alteracoes/`.
- Diretorios/arquivos protegidos preservados integralmente (`.ref/`, licencas, `headers/nvidia-580.196.11/`, `system/`, `packaging/arch/`, `scripts/`, docs e historicos em `docs/alteracoes/`).

## 2. Auditoria Profunda e Correcoes Aplicadas

| Erro/Risco encontrado | Causa raiz | Correcao | Teste que comprovou |
| --- | --- | --- | --- |
| Guarda root de `nvpanel-ui` fail-open | `is_effective_root_status` em `crates/nvpanel-ui/src/lib.rs` retornava `false` quando `Uid:` estava ausente, vazio ou malformado (divergindo de `nvpanel-daemon/src/main.rs`) | Reescrito para parsing `u32` de UID real/efetivo retornando `true` (fail-closed) se `Uid:` estiver ausente/ilegivel ou se `real == 0 \|\| effective == 0` | `nvpanel-ui::root_guard_tests::handles_empty_malformed_and_saved_only_uid_status` |
| `validate_output_name` permissivo em `nvpanel-nvkms` | `crates/nvpanel-nvkms/src/abi.rs` aceitava nomes iniciados por `.`/`-` ou contendo `..` | Exigido primeiro byte alfanumerico ASCII e rejeicao explicita de `..` | `nvpanel-nvkms::abi::tests::validate_output_name_accepts_drm_names_and_rejects_traversal_or_leading_punct` |
| Diretorios XDG relativos ou com `..` em `nvpanel-kde` | `resolve_icc_dir_from_env` (`icc.rs`), `resolve_config_path_from_env` (`color_state.rs`) e `IccStore::write_calibration_profile` (`icc.rs`) verificavam apenas `!is_empty()` / ausencia de `..` no `base_dir` | Helper `is_valid_private_root` exigindo caminho absoluto sem `Component::ParentDir`; `write_calibration_profile` tambem exige `base_dir.is_absolute()` | `icc::tests::resolve_icc_dir_from_env_uses_private_dirs_and_never_falls_back_to_tmp`, `icc::tests::rejects_out_of_range_calibration_and_unsafe_base_dir_without_creating_files`, `color_state::tests::resolve_config_path_from_env_uses_private_dirs_and_never_falls_back_to_tmp` |
| Filtro parcial de caracteres de controle em caminhos ICC | `KScreenBridge::validate_icc_path` (`kscreen.rs`) bloqueava apenas `\0`, `\n` e `\r` | Substituido por `icc_path.chars().any(char::is_control)` | `kscreen::tests::validate_icc_path_rejects_cr_control_char` e `dbus_zruntime_integration::concurrent_color_burst_serializes_color_lock_and_rejects_adversarial_inputs` |
| `NaN`/`Inf` aceito em `CalibrationForm` | Em `crates/nvpanel-ui/src/app.rs`, `f32::NAN` convertido com `as i32`/`as u32` virava `0`, podendo passar `validate()` em `brightness` | Verificacao explicita de `is_finite()` em brilho, contraste e canais de gama ativos antes da escala/cast | `nvpanel-ui::app::tests::calibration_form_rejects_nan_and_infinite_values` |
| Limite superior IEEE-754 em `cvt.rs::checked_floor_u64` | `u64::MAX as f64` arredonda para `2^64`, entao `value > u64::MAX as f64` permitia saturacao | Alterado para `value >= u64::MAX as f64` | `nvpanel-core::cvt::tests::checked_floor_helpers_reject_nan_inf_negative_and_overflow` |
| Vazamento de arquivo `.tmp` em falha de `write_all`/`sync_all` | `profiles.rs::atomic_write_string` e `watchdog.rs::acquire_apply_lock` so removiam `tmp_path` em erro de `fs::rename` | Encapsulada escrita/sync/drop/rename com limpeza garantida de `tmp_path` em qualquer erro | Suites unitarias existentes de `profiles.rs` e `watchdog.rs` |
| Comentario `SAFETY`, indexacao direta e cast `usize as u32` em `nvpanel-daemon` | `nvapi.rs:139` sem comentario `SAFETY` proprio; `is_mask_bit_set` usava `mask[word]`; `dbus_service.rs:119` usava `mgr.len() as u32` | Adicionado `// SAFETY:`, trocado por `mask.get(word).is_some_and(...)` e `u32::try_from(mgr.len()).unwrap_or(u32::MAX)` | Compilacao clippy `-D warnings` e suites de `nvpanel-daemon` |

## 3. Fechamento das 3 Funcoes `PARCIAL` e Novos Testes Profundos

As 3 linhas `PARCIAL` em `docs/alteracoes/inventario-cobertura-funcoes.csv` foram fechadas com testes diretos (`658 COBERTA_POR_INSPECAO`, `59 HARDWARE_SO_ONLY`, `0 PARCIAL` em `717` linhas):
- `DaemonState::schedule_boot_lock_release` -> `crates/nvpanel-daemon/src/dbus_service.rs::schedule_boot_lock_release_removes_lock_and_handles_missing_or_superseded_lock` (caminho feliz fora da thread Tokio, borda idempotente sem arquivo e borda de geracao substituida por nova aplicacao).
- `read_active_driver_version_from` -> `crates/nvpanel-nvkms/src/abi.rs::read_active_driver_version_from_handles_valid_missing_dir_and_malformed_files` (formatos proprietario/open, arquivo ausente `NotFound`, diretorio, vazio e malformado).
- `NvkmsClient::capabilities` -> `crates/nvpanel-nvkms/src/client.rs::capabilities_exposes_compiled_header_version_and_vibrance_range` (versao compilada `580.196.11` e faixa `-1024..=1023`).

Novos testes profundos e adversariais adicionados (+9 testes totais, de `242` para `251`):
- `crates/nvpanel-daemon/tests/dbus_zruntime_integration.rs::concurrent_burst_cache_invalidation_lease_limits_and_transactional_rollback`: rajada concorrente de 24 leituras sobre `dbus-daemon` privado validando cache TTL e invalidacao imediata em `ApplyProfile`, limites de leases `16` por dono e `64` globais com 5 clientes D-Bus distintos, e rollback transacional em `ReleaseLease` sob falha injetada com retry bem-sucedido.
- `crates/nvpanel-kde/tests/dbus_zruntime_integration.rs::concurrent_color_burst_serializes_color_lock_and_rejects_adversarial_inputs`: rajada concorrente de 16 mutacoes de cor (`SetVibrance`, `ApplyColorCalibration`, `SetIccProfile`, `ReapplySavedColor`) comprovando `max_concurrent == 1` sob `color_lock` e rejeicao de caminhos ICC hostis e nomes de saida invalidos com runner em memoria (sem risco de `ETXTBSY`).
- `crates/nvpanel-core/src/lib.rs::adversarial_toml_fan_curve_monotonic_vf_and_color_boundaries`: TOML corrompido, offsets/fan/nomes fora de faixa, `FanCurveConfig` (0, 1, 32, 33, nao monotonico, `critical <= max`), `enforce_monotonic_vf` em extremos com saturacao e limites exatos +/-1 de `ColorCalibration`.
- `crates/nvpanel-core/src/cvt.rs::compute_cvt_timing_accepts_exact_min_and_max_valid_boundaries`: extremos validos `320x240@24000` e `15360x8640@540000` em `Reduced` e `Full`.

## 4. Validacao Final e Invariantes

- `./scripts/ci-check.sh`: exit `0`, `0 warnings`.
- `cargo check --workspace --offline --locked`: exit `0`.
- `cargo check --workspace --all-targets`: exit `0`.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit `0`, `0 warnings`.
- `cargo test --doc --workspace`: `0 passed / 0 failed / 0 ignored` (exit `0`).
- `cargo build --release --offline --locked --workspace` e `cargo build --release --bins`: exit `0`.
- `cargo test --workspace --no-fail-fast` (debug): `249 passed / 0 failed / 2 ignored` (total `251`).
  - `nvpanel-cli`: `13 passed / 0 failed / 0 ignored` (`10` lib + `3` subprocess).
  - `nvpanel-core`: `45 passed / 0 failed / 0 ignored`.
  - `nvpanel-daemon`: `64 passed / 0 failed / 1 ignored` (`46` lib + `3` main + `1` cache_perf_measure + `1` daemon_reset_subprocess + `2` dbus_zruntime_integration + `4` e2e_cli_and_run + `7` wire_polkit_and_watchers).
  - `nvpanel-kde`: `53 passed / 0 failed / 0 ignored` (`48` lib + `2` dbus_zruntime_integration + `2` e2e_cli_kde + `1` wire_login1_kde).
  - `nvpanel-nvkms`: `25 passed / 0 failed / 1 ignored`.
  - `nvpanel-ui`: `49 passed / 0 failed / 0 ignored` (`45` lib + `4` ipc_e2e).
- `cargo test --workspace --release --no-fail-fast`: `249 passed / 0 failed / 2 ignored` (total `251`).
- 3 rodadas consecutivas anti-flake em `--release` (`nvpanel-daemon`, `nvpanel-kde`, `nvpanel-ui`, `nvpanel-cli` `--tests --no-fail-fast`): 3/3 aprovadas (`0 failed`, `0 flakes`).
- Empacotamento e artefatos externos: `bash -n`, `desktop-file-validate`, `xmllint --noout` e `makepkg --printsrcinfo` retornaram exit `0`.
- Invariantes confirmados: `VF_WRITE_VALIDATED = false` em `crates/nvpanel-daemon/src/hw/nvapi.rs`; ABI NVKMS `580.196.11` sincronizada em `headers/nvidia-580.196.11/VERSION.txt`, `crates/nvpanel-nvkms/build.rs` e `packaging/arch/nvpanel-rs.install`.
- Ressalva de ferramenta: `cargo-llvm-cov` ausente no ambiente.
