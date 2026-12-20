# Incremento 10: Fase 4 - Empacotamento Final, Recursos Condicionais e Prontidao de Release

**Data:** 2026-12-20 14:10
**Escopo:** Conclusao integral das entregas automatizaveis da Fase 4 no `nvpanel-rs`, sem escrita em hardware real e sem instalacao de pacotes no sistema.

## 1. Resumo das Entregas

### `crates/nvpanel-core`
- **`src/cvt.rs` (novo):**
  - Struct plana `CvtTimingPreview` (`Serialize`, `Deserialize`, `zvariant::Type`, sem `Option<T>`).
  - Funcao pura `compute_cvt_timing(width, height, refresh_mhz, timing)` implementando VESA CVT 1.2 (`TimingStandard::Full`) e CVT-RB v1 (`TimingStandard::Reduced`), reutilizando `validate_custom_mode_params` e operando com aritmetica segura `u128`/`checked_*`/`saturating_*` (sem `NaN` e sem overflow).
  - Funcao pura `parse_hz_to_mhz(input)` movida para `nvpanel-core` como fonte unica de verdade para UI e CLI.
- **`src/recovery.rs` (novo):**
  - `RecoveryGuideSection`, `bootloader_recovery_sections()`, `bootloader_recovery_guide()` e `bootloader_recovery_summary()` cobrindo `systemd-boot` (`/boot/loader/entries/*.conf`), `GRUB` (`/etc/default/grub` + `grub-mkconfig`) e reset de emergencia (`nvpanel-daemon --reset`, `applying.lock.crashed`, `/etc/nvpanel/boot.toml`), exclusivamente como instrucoes de leitura.
- **`src/lib.rs`:**
  - Re-exports de `cvt` e `recovery`, variante `CoreError::InvalidCvtTiming`, extracao de `validate_custom_mode_params` e novos testes unitarios cobrindo `1920x1080@60`, `1920x1080@180`, `1280x1024@180`, `2560x1440@144`, extremos (`320x240@24000`, `15360x8640@540000`), rejeicao de limites invalidos, roundtrip D-Bus binario plano de `CvtTimingPreview`, `parse_hz_to_mhz` e conteudo/higienizacao do guia de recuperacao.

### `crates/nvpanel-ui`
- **`src/app.rs`:** delegacao de `parse_hz_to_mhz` para `nvpanel_core::parse_hz_to_mhz`, adicao de `Message::CopyRecoveryGuide` (via `iced::clipboard::write`) e teste headless de renderizacao das abas `Display e Cor` e `Diagnostico`.
- **`src/views/display.rs`:** preview informativo CVT (`compute_custom_mode_cvt_preview` e `view_cvt_preview_box` usando `inset_box_style`), exibindo `Pixel Clock (MHz)`, frequencia horizontal, `H/V Total`, blanking e bandwidth estimada `8-bit`/`10-bit`, com aviso de que o KWin 6 calcula os timings finais no `kscreen-doctor addCustomMode`.
- **`src/views/diagnostics.rs`:** secao `Recuperacao de Bootloader e Modo Seguro` com botao `Copiar guia de recuperacao` e inclusao da secao `[Recuperacao de Bootloader]` em `build_diagnostics_report`.

### `crates/nvpanel-cli`
- **`src/tools.rs` (novo), `src/lib.rs` e `src/main.rs`:** novos subcomandos puros somente leitura (sem D-Bus, sem disco, sem hardware):
  - `nvpanel-cli cvt <width> <height> <refresh_hz> [--timing reduced|full]`
  - `nvpanel-cli recovery-guide`

### `crates/nvpanel-daemon`
- **`src/hw/nvapi.rs`:** smoke test `#[ignore]` `real_hardware_nvapi_vf_readonly_smoke_test` validando leitura da curva V/F e normalizacao `clock_domain_divisor` sem qualquer escrita na GPU. `VF_WRITE_VALIDATED` permanece estritamente `false`.

### Licenca, Desktop, SVG e Empacotamento Arch Linux / CachyOS
- **`LICENSE` (novo):** licenca MIT principal do workspace na raiz, preservando `LICENSE-LACT` e `LICENSE-NVIDIA-MIT`.
- **`system/applications/nvpanel.desktop` (novo):** FreeDesktop entry valido (`Exec=/usr/bin/nvpanel-ui`, `Icon=nvpanel`, `Terminal=false`, `Categories=System;Settings;HardwareSettings;`, `Keywords=nvidia;gpu;wayland;kde;vibrance;fan;`).
- **`system/icons/nvpanel.svg` (novo):** icone vetorial dark-mode flat (`viewBox="0 0 64 64"`), cantos retos, sem gradientes, sem filtros, sem `<text>` e sem branco puro, coerente com `crates/nvpanel-ui/src/theme.rs`.
- **`packaging/arch/PKGBUILD` (novo):** sincronizado com `workspace.package.version` (`0.1.0`) e `license` (`MIT`), `prepare()` com `cargo fetch --locked`, `build()` offline-safe (`CARGO_NET_OFFLINE=true`, `cargo build --release --locked --workspace`) e instalacao de todos os 5 binarios, units systemd, politicas D-Bus/Polkit, regra udev, `.desktop`, `.svg` e `LICENSE*`.
- **`packaging/arch/nvpanel-rs.install` (novo):** mensagens de `post_install()` e `post_upgrade()` sem executar `systemctl`.

### Gate de CI Local e Documentacao
- **`scripts/ci-check.sh`:** expandido de 4 para 5 etapas, incluindo validacao estatica de `PKGBUILD`, `.install`, scripts Bash (`bash -n`), sincronizacao `version`/`license`, existencia de binarios/arquivos instalados, restricoes flat do SVG e `desktop-file-validate`.
- **`docs/VALIDACAO_EMPIRICA_FASE4.md` (novo):** runbook passo a passo e reversivel para `P1-1` (`vcgt` no KWin 6 usando comandos reais `display calibrate --reset` / `display set-icc --reset`), `P1-2` (resume pos-suspensao `S3`/`s2idle`), `P1-3` (protocolo dedicado para futura validacao de escrita V/F na GTX 1060) e instrucoes locais de empacotamento `makepkg -si`.
- **`README.md`, `docs/CONTEXTO_PROJETO.md` e `docs/arquitetura_nvpanel_rs_v2.md`:** atualizados com o estado da Fase 4 e nova contagem de testes.

## 2. Decisoes de Engenharia Adotadas Autonomamente

1. Preservacao de `TimingStandard::Reduced` (CVT-RB) e `TimingStandard::Full` (CVT 1.2) sem renomear variantes existentes, evitando quebra de API e contrato.
2. Centralizacao de `parse_hz_to_mhz` e `validate_custom_mode_params` em `nvpanel-core`, eliminando duplicacao entre `nvpanel-ui` e `nvpanel-cli`.
3. Correcao imediata de referencia no runbook (`display calibrate <SAIDA> --target sdr --reset` / `display set-icc <SAIDA> sdr --reset` em vez de subcomando inexistente).
4. Aritmetica `u128` com `checked_*` e `saturating_*` em `compute_cvt_timing` para eliminar risco de overflow em resolucoes extremas (`15360x8640@540000`).
5. Validacao cruzada automatizada entre `Cargo.toml`, `PKGBUILD`, `.install`, `.desktop` e `.svg` diretamente no `scripts/ci-check.sh`.

## 3. Validacao em Terminal

- `cargo test -p nvpanel-core` e `clippy -D warnings`: `26 passed / 0 failed / 0 ignored`, 0 warnings.
- `cargo test -p nvpanel-ui` e `cargo test -p nvpanel-cli` e `clippy -D warnings`: `38 passed` e `10 passed`, 0 warnings.
- `cargo run -p nvpanel-cli --bin nvpanel-cli -- --help | cvt 1920 1080 180 | cvt 1920 1080 180 --timing full | recovery-guide`: saidas verificadas em modo somente leitura.
- `cargo test -p nvpanel-daemon` e `clippy -D warnings`: `45 passed / 0 failed / 1 ignored` (lib) + `1 passed` (`dbus_zruntime_integration`), 0 warnings.
- `bash -n packaging/arch/PKGBUILD packaging/arch/nvpanel-rs.install scripts/*.sh`: OK.
- `desktop-file-validate system/applications/nvpanel.desktop`: OK (apenas hint informativo sobre categorias multiplas solicitadas pela spec).
- `xmllint --noout system/icons/nvpanel.svg`: OK.
- `cd packaging/arch && makepkg --printsrcinfo`: OK (sem construir/instalar).
- `./scripts/ci-check.sh`: 5/5 etapas aprovadas, `177 passed / 0 failed / 2 ignored` (179 testes totais), 0 warnings.
- Scan automatizado Python: `VF_WRITE_VALIDATED = false`, `0` panicos/unwraps em producao, `0` emojis e `0` travessoes em 63 arquivos.

## 4. Tabela de Testes por Crate (`./scripts/ci-check.sh`)

| Crate / Target | Passed | Failed | Ignored |
| --- | ---: | ---: | ---: |
| `nvpanel-core` (unit) | 26 | 0 | 0 |
| `nvpanel-nvkms` (unit) | 18 | 0 | 1 |
| `nvpanel-daemon` (unit) | 45 | 0 | 1 |
| `nvpanel-daemon` (`dbus_zruntime_integration`) | 1 | 0 | 0 |
| `nvpanel-kde` (unit) | 38 | 0 | 0 |
| `nvpanel-kde` (`dbus_zruntime_integration`) | 1 | 0 | 0 |
| `nvpanel-cli` (unit) | 10 | 0 | 0 |
| `nvpanel-ui` (unit) | 38 | 0 | 0 |
| **Total** | **177** | **0** | **2** |
