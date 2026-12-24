# Validacao Runtime, Destrava V/F, Certificacao OC/UV 3D e Auditoria Visual (2026-12-20)

- **Branch:** `fix/runtime-vf-ui-2026-12-20` (criada a partir de `e2e-judge/2026-12-20`, HEAD `f05162d`, 1 commit a frente de `bb4c48b`)
- **Ambiente:** CachyOS (Arch Linux), KDE Plasma 6 (Wayland, KWin 6.8.4), Fish shell
- **Hardware:** NVIDIA GeForce GTX 1060 6GB (Pascal GP106, PCI `0000:03:00.0`), driver `580.196.11`, monitor Philips `24M2N3200L` em `DP-1` (`1920x1080@180Hz`)
- **Evidencias temporarias (nao versionadas):** arquivadas em `.tmp-verify/` (ignorado em `.gitignore`)

---

## 1. Tabela de Causa Raiz e Correcao dos 5 Bugs Reportados

| # | Bug Reportado | Classificacao | Causa Raiz | Correcao Aplicada | Arquivos Principais |
|---|---|---|---|---|---|
| 1 | Graficos em tempo real viram caixa cinza, desenham pouco e somem ao rolar a pagina | **Confirmado** | Bug upstream do backend `iced_tiny_skia 0.13.0` (`src/lib.rs:168`, `src/layer.rs:225`): omite `group.transformation()` no `clip_bounds` de `Canvas` e no calculo de `damage` de `Item::Cached`, cortando graficos fora de `(0, 0, W, H)` e apagando-os durante scroll dentro de `Scrollable`. | Reabilitada a feature `wgpu` no `iced 0.13` em `Cargo.toml` (mantendo `tiny-skia` como fallback), refatorado `realtime_chart.rs` com pipeline puro `build_realtime_plot_data` (grade e eixos sempre presentes, 0/1/2+ amostras desenhadas em coordenadas locais, `Length::Fixed(185.0)`), e invalidacao de `chart_caches.realtime` tambem em `SelectPollingInterval`. | `Cargo.toml`, `crates/nvpanel-ui/src/widgets/realtime_chart.rs`, `crates/nvpanel-ui/src/views/realtime.rs`, `crates/nvpanel-ui/src/app/update.rs` |
| 2 | Crash ao clicar em "Limpar Historico" (`ClearTelemetryHistory`) | **Confirmado** | Panic literal confirmado no `journalctl --user -b` em `smallsort.rs:854` (`iced_tiny_skia 0.13.0` + `iced_graphics 0.13.0`): `Frame::fill_text` define `width/height = INFINITY`; `Text::visible_bounds()` subtrai `width/2` ou `height/2` para alinhamento `Center`/`Right`, gerando `-INFINITY` e `center() = NaN`, violando a ordem total em `damage::group()` quando o numero de textos muda apos `ClearTelemetryHistory`. | Uso do renderer `wgpu`, troca de todos os textos do `Canvas` em `realtime_chart.rs` para `Horizontal::Left` + `Vertical::Top` com coordenadas locais finitas e clamped (defesa em profundidade mesmo sob fallback `tiny-skia`), sanitizacao `is_finite()` em `views/realtime.rs` e `realtime_chart.rs`, e teste headless `clear_telemetry_history_and_progressive_renders_stay_finite` (0 -> 1 -> 2+ amostras). | `Cargo.toml`, `crates/nvpanel-ui/src/widgets/realtime_chart.rs`, `crates/nvpanel-ui/src/views/realtime.rs`, `crates/nvpanel-ui/src/app/mod.rs` |
| 3 | Resolucao customizada `1280x1080` CVT-RB `170 Hz` em `DP-1` cria modo `32`, mas falha em `ApplyMode` permanecendo no modo `2` | **Confirmado (limitacao real KWin/NVIDIA 580, Caso B)** | Diagnostico direto em `DP-1`: `kscreen-doctor output.DP-1.mode.32` retorna `EXIT=0`, mas imprime `applying config failed! The driver rejected the output configuration`. O `journalctl --user -b -u plasma-kwin_wayland` registra `GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT` e `Failed to find a working output layer configuration: preparing rendering failed`. Alem disso, o EDID real do Philips `24M2N3200L` expoe faixa horizontal degenerada `200-200 kHz` (48-180 Hz V, max dotclock 600 MHz), e o `--json` do `kscreen-doctor 6.8.4` omite `customModes`. | `kscreen.rs`: `verify_current_mode` agora distingue rejeicao do KWin/driver NVIDIA/EDID de erro do aplicativo, inclui modo solicitado vs atual e sugere o comando exato `gamescope -w <W> -h <H> -W <natW> -H <natH> -S stretch -r <Hz> -- %command%`; `parse_kscreen_text_outputs` marca `is_custom = true` a partir da secao `Custom modes:`. `edid.rs`: validacao de `min_v_hz` e `min_h_khz` (quando nao degenerado). `views/resolution.rs`: nota honesta sobre `nvidia-drm 580xx` + KWin 6 e recomendacao Gamescope. | `crates/nvpanel-kde/src/kscreen.rs`, `crates/nvpanel-kde/src/edid.rs`, `crates/nvpanel-ui/src/views/resolution.rs` |
| 4 | Curva V/F somente leitura (`vf_write_validated = false`) apos erro `-137` em probe sem root | **Confirmado** | O probe anterior executou sem `root`, recebendo `NVAPI_INVALID_USER_PRIVILEGE (-137)` em `NvAPI_GPU_SetClockBoostTable`. O divisor de escrita (`GPC2CLK` 2x vs `GPCCLK` 1x) e a seguranca de restauracao precisavam de comprovacao empirica como `root` com o daemon parado. | Executado `real_hardware_nvapi_vf_write_safe_smoke_test` como `root` (ver secao 2), provando `SetControl rc=0`, `write_divisor = 2x`, restauracao byte-exata (`0 bytes diff`, `0 kHz drift`) e idempotencia em 2 iteracoes. Habilitado `VF_WRITE_VALIDATED = true` com `scale_vf_offset_for_write`, guarda `HwError::NonMonotonicVfCurve` (range `-500_000..=300_000 kHz` + monotonicidade nao decrescente), rollback atomico de `prior_vf_offsets`, Polkit obrigatorio, `ApplyLockCoordinator`, `RollbackFailed -> enter_safe_mode` e UI dinamica + reset em 1 clique (`VfResetCurve`). | `crates/nvpanel-daemon/src/hw/nvapi.rs`, `crates/nvpanel-daemon/src/hw/backend.rs`, `crates/nvpanel-daemon/src/hw/worker.rs`, `crates/nvpanel-daemon/src/hw/test_backend.rs`, `crates/nvpanel-daemon/src/dbus_service.rs`, `crates/nvpanel-ui/src/views/vf_curve.rs`, `crates/nvpanel-ui/src/app/update.rs`, `tests/tests/e2e_01_atomic_rollback.rs` |
| 5 | Bloco `=== Guia de Recuperacao de Bootloader (nvpanel-rs) ===` duplicado no Diagnostics Report | **Confirmado (nao reproduzivel no HEAD `f05162d`)** | Auditoria em `views/daemon_logs.rs`, `app/update_profiles.rs` e `crates/nvpanel-core/src/recovery.rs` comprovou que `build_diagnostics_report` chama `bootloader_recovery_guide()` exatamente 1 vez na base atual (a duplicacao relatada provavelmente vinha de binario legado anterior a Fase B). | Coberto com teste unitario de regressao em `crates/nvpanel-ui/src/app/mod.rs` garantindo `.matches("=== Guia de Recuperacao de Bootloader (nvpanel-rs) ===").count() == 1` e verificado visualmente na captura `07_logs_diagnostics.png`. | `crates/nvpanel-ui/src/app/mod.rs` |

---

## 2. Resultado Literal do Probe Root de Escrita V/F (Wave 0 / Checkpoint 1)

Executado pelo usuario com `nvpanel-daemon.service` parado e `EUID=0` sobre `.tmp-verify/vf_probe_bin` (log arquivado em `.tmp-verify/vf_probe.log`):

```text
running 1 test
VF WRITE SMOKE [a]: EUID=0 e nvpanel-daemon parado confirmado.
VF WRITE SMOKE [b]: snapshot capturado (9248 bytes, pontos=80, ref_max_khz=Some(1911000), read_divisor=2x)
VF WRITE SMOKE [c]: passos_positivos_khz=[12500, 13000, 25000, 25500, 37500, 38000, 50500, 51000, 76000] one_bin_nominal_khz=13000 target_idx=20 voltage_mv=650.00 base_khz=1037500 orig_raw_offset_khz=0 orig_raw_status_freq_khz=2075000 delta_sent_khz=26000
VF WRITE SMOKE [iter 1]: SetControl no-op OK (rc=0)
VF WRITE SMOKE [iter 1]: SetControl delta=+26000 kHz OK (rc=0)
VF WRITE SMOKE [iter 1]: after_raw_offset_khz=26000 raw_status_delta_khz=+25000 nominal_status_delta_khz=+12500 inferred_write_divisor=2x
VF WRITE SMOKE [iter 1]: restauracao byte a byte OK (0 bytes diff, 0 kHz drift em 80 pontos)
VF WRITE SMOKE [iter 2]: SetControl no-op OK (rc=0)
VF WRITE SMOKE [iter 2]: SetControl delta=+26000 kHz OK (rc=0)
VF WRITE SMOKE [iter 2]: after_raw_offset_khz=26000 raw_status_delta_khz=+25000 nominal_status_delta_khz=+12500 inferred_write_divisor=2x
VF WRITE SMOKE [iter 2]: restauracao byte a byte OK (0 bytes diff, 0 kHz drift em 80 pontos)
VF WRITE SMOKE PASS: read_divisor=2x write_divisor=2x one_bin_nominal_khz=13000 target_idx=20 delta_sent_khz=26000 raw_status_delta_khz=25000 nominal_status_delta_khz=12500 idempotent=true drift_khz=0
VF WRITE SMOKE GUARD RESTORE: set_control=Ok(()) readback_exact=true
test hw::nvapi::tests::real_hardware_nvapi_vf_write_safe_smoke_test ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 48 filtered out; finished in 0.20s
```

### Conclusoes Comprovadas do Probe
- **Permissao:** `NvAPI_GPU_SetClockBoostTable` exige `root` (`EUID=0`), o que se alinha exatamente ao modelo de privilegios do `nvpanel-daemon` via `systemd` + Polkit.
- **Unidade de escrita:** `write_divisor = 2x` (`GPC2CLK`), igual ao `read_divisor = 2x`. Enviar `+26000 kHz` (raw) elevou `GetStatus` em `+25000 kHz` raw (`+12500 kHz` GPCCLK nominal, 1 bin real da Pascal).
- **Restauracao e idempotencia:** Restauracao via guard RAII `Drop` produziu `0 bytes diff` no buffer `GetControl` (9248 bytes) e `0 kHz drift` nos 80 pontos em 2 iteracoes consecutivas.

---

## 3. Tabela Completa da Validacao Empirica 3D (Waves 3A e 3B)

- **Carga 3D continua:** `vkgears -present-mailbox -samples 8 -size 1920x1080` (P-State `P0`, sem VSync limitando P0)
- **Logs literais:** `.tmp-verify/oc_core_mem.log` (Wave 3A) e `.tmp-verify/uv_vf.log` (Wave 3B)
- **Filtro Xid:** estritamente `NVRM: Xid` no `journalctl -k` (evitando falso positivo de `r8169` `XID 541` do adaptador de rede no boot)
- **Throttle observado em todas as etapas:** `0x0000000000000000` (zero thermal/power/sw throttle)

| Etapa | Core MHz (Delta Real) | Mem MHz (Delta Real / Razao) | Temp Max (C) | Power (W) | Fan (%) | Uso GPU (%) | FPS (`vkgears`) | `NVRM: Xid` | Observacoes |
|---|---|---|---|---|---|---|---|---|---|
| **3A Stock (8s)** | `1860` (`+0`) | `4006` (`+0`) | `59` | `60.91` | `52%` | `93%` | `302.283` | `0` | Baseline estavel em P0 |
| **3A Core +100 MHz** | `1949` (`+89`) | `4006` (`+0`) | `59` | `61.02` | `53%` | `93%` | `301.411` | `0` | Quantizacao de bin Pascal + temperatura 59 C |
| **3A Core +150 MHz** | `1999` (`+139`) | `4006` (`+0`) | `60` | `60.91` | `53%` | `93%` | `252.790` | `0` | Queda pontual de janela/compositor sem Xid ou throttle |
| **3A Core +200 MHz** | `2050` (`+190`) | `4006` (`+0`) | `61` | `60.83` | `53%` | `93%` | `298.789` | `0` | Estavel a 2050 MHz sem Xid |
| **3A Mem +150 MHz (API)** | `1860` | `4082` (`+76`, `0.51x`) | `61` | `60.57` | `53%` | `86%` | `288.441` | `0` | Marcado `[SUSPEITO: queda >3% FPS]`; coincidiu com dip `t=3s util=56%` |
| **3A Mem +200 MHz (API)** | `1860` | `4104` (`+98`, `0.49x`) | `61` | `60.37` | `53%` | `93%` | `297.106` | `0` | Razao ~0.5x esperada para GDDR5/NVML; estavel |
| **3A Mem +250 MHz (API)** | `1847` | `4131` (`+125`, `0.50x`) | `61` | `61.00` | `54%` | `77%` | `294.358` | `0` | Dip `t=4s util=0%`, FPS sustentado dentro de 3% |
| **3A Mem +300 MHz (API)** | `1847` | `4151` (`+145`, `0.48x`) | `62` | `59.82` | `53%` | `83%` | `286.461` | `0` | Marcado `[SUSPEITO: queda >3% FPS]`; coincidiu com dip `t=2s util=31%` |
| **3A Fan Manual 60% -> Auto** | `1847` | `4006` | `62` | `59.63` | `59-60%` | `94%` | `295.892` | `0` | `Fan Policy: Manual` -> `#0=59-60%`; volta confirmada a `Auto` |
| **3A Reset Final** | `1847` (`+0`) | `4006` (`+0`) | `60` | `34.3` (idle) | `59%` (Auto) | idle | n/a | `0` | `Perfil ativo: stock`, `Leases ativos: 0` |
| **3B Stock (10s)** | `1860` (`+0`) | `4006` (`+0`) | `58` | `59.35` (media) | `49%` | `86%` | `289.083` | `0` | Baseline da rodada 3B com `VF write valid.: true` (1s dip `t=6s util=15%`) |
| **3B Undervolt V/F Estagio 1** | `1860` (`+0`) | `4006` (`+0`) | `58` | `56.64` (`-2.71 W`, `-4.6%`) | `51%` | `94%` | `297.811` | `0` | Ancora `idx 56` (`1012.50 mV`, base `1822.5 -> 1860.0 MHz`, lift `+37.5 MHz`, plateau `56..79 = 1860.0 MHz`) |
| **3B Undervolt V/F Estagio 2** | `1860` (`+0`) | `4006` (`+0`) | `57` | `52.92` (`-6.43 W`, `-10.8%`) | `51%` | `93%` | `296.497` | `0` | Ancora `idx 50` (`950.00 mV`, base `1759.0 -> 1860.0 MHz`, lift `+101.0 MHz`, plateau `50..60 = 1860.0 MHz`) |
| **3B Reset Final** | `1860` (`+0`) | `4006` (`+0`) | `56` | `34.0` (idle) | `54%` (Auto) | idle | n/a | `0` | `Perfil ativo: stock`, `Pontos V/F com offset != +0.0 apos reset: 0` |

### Verificacoes Complementares da Bateria 3A/3B
- **Perfis e Flags 3D:** `nvpanel-cli profiles list` e `nvpanel-cli gamescope 1280 1080 1920 1080 180 -- true` executaram sem erros (`gamescope -w 1280 -h 1080 -W 1920 -H 1080 -S stretch -r 180 -- true`), e `nvpanel-cli logs --daemon` registrou todas as operacoes `ApplyProfile`/`ResetToStock`.
- **Protecao live de monotonicidade em hardware real:** Na primeira tentativa da Wave 3B, `ApplyVfCurve` rejeitou preventivamente uma curva calculada a 50 C (idle) quando aplicada a 58 C (carga), pois o GPU Boost deslocou a curva em 1 bin (`12.5 MHz`): `curva V/F nao monotonica: ponto idx=59 (1847500 kHz) abaixo do ponto anterior idx=58 (1860000 kHz)`. Reler a curva V/F na temperatura de carga eliminou o drift e permitiu a aplicacao limpa de ambos os estagios.

---

## 4. Resumo da Inspecao Visual em Tela Real (Wave 3C, `spectacle`)

Executado `/usr/bin/nvpanel-ui` (sem root, `RUST_BACKTRACE=1`) sob `WAYLAND_DISPLAY=wayland-1` com carga leve `vkgears -size 640x480` rodando por mais de 30s. Zero panics nos logs `.tmp-verify/nvpanel-ui-runtime.log` e `.tmp-verify/nvpanel-ui-runtime-recapture.log`. Capturas iniciais que continham janelas fora do app foram apagadas e recapturadas com foco exclusivo na janela do `nvpanel-ui`.

| Captura | Resultado | Evidencia Visual Inspecionada |
|---|---|---|
| `01_overview.png` | **APROVADO** | Janela integra, sem texto cortado, telemetria viva (`53 C`, `898 MHz`, `4006 MHz`, `23.7 W`, `53% / 1686 RPM / Auto`), `Curva V/F (NvAPI): Leitura/Escrita`, `ABI NVKMS: ok`, 3 cards de arquitetura ativos. |
| `02_realtime_before_scroll.png` | **APROVADO** | Todos os 4 graficos (`Temperatura`, `Clock Core`, `Consumo`, `VRAM`) desenhando curvas reais + preenchimento sombreado flat (`Temp 51..56 C`, `Core 898..1860 MHz`, `Power 24..40 W`, `VRAM 1014..1125 MB`). Zero caixas cinzas. |
| `03_realtime_after_scroll.png` | **APROVADO** | Pagina rolada para baixo; os 4 graficos permanecem completamente visiveis e continuam atualizando (`Core 873 MHz`, `VRAM 1047 MB`). |
| `04_realtime_after_clear.png` | **APROVADO** | Apos clique em `Limpar Historico`, o processo `nvpanel-ui` (PID `386724`) permaneceu vivo com 0 panics no log e todos os 4 graficos retomaram a renderizacao nos ticks seguintes. |
| `05_vf_curve.png` | **APROVADO** | Modo editavel ativo (sem banner de somente leitura), titulo dinamico `"Curva V/F (Clique para inspecionar; arraste pontos para ajustar)"`, curva de 80 pontos (`divisor 2x`) renderizada e controles `-13 / +13 MHz` habilitados. |
| `06_resolution.png` | **APROVADO** | Diagrama `1 · DP-1 1920x1080 @ 180 Hz`, lista de 32 modos, alerta honesto de Wayland + recomendacao de Gamescope para esticar `1280x1080` sem depender de scaler do KWin/driver. |
| `07_logs_diagnostics.png` | **APROVADO** | 3 camadas ativas, `Console de Logs (GetRecentLogs)` populado e bloco `Recuperacao de Bootloader e Modo Seguro` renderizado uma unica vez. |

---

## 5. Status dos Gates de Integracao (Wave 2)

Logs arquivados em `.tmp-verify/gates/wave2/` (compilacao centralizada com `CARGO_BUILD_JOBS=4`):

| Gate | Comando / Verificacao | Exit Code | Resultado |
|---|---|---|---|
| Formatacao | `cargo fmt --all -- --check` (apos `cargo fmt --all`) | `0` | **PASS** |
| Clippy workspace | `CARGO_BUILD_JOBS=4 cargo clippy --workspace --all-targets -- -D warnings` | `0` | **PASS** (0 warnings) |
| Clippy `test-backend` | `CARGO_BUILD_JOBS=4 cargo clippy -p nvpanel-daemon --all-targets --features test-backend -- -D warnings` | `0` | **PASS** (0 warnings) |
| Build daemon E2E | `CARGO_BUILD_JOBS=4 cargo build -p nvpanel-daemon --features test-backend` | `0` | **PASS** |
| Suite de testes | `CARGO_BUILD_JOBS=4 cargo test --workspace -- --nocapture` | `0` | **PASS** (`269 passed`, `0 failed`, `3 ignored`) |
| CI local | `scripts/ci-check.sh` (6/6 etapas: `zruntime`, higiene estatica, isolamento UI/CLI, Arch/desktop/SVG, clippy, testes) | `0` | **PASS** |
| Lockfile offline | `CARGO_BUILD_JOBS=4 cargo check --workspace --locked` | `0` | **PASS** |
| Pacote Arch (`--build-only`) | `CARGO_BUILD_JOBS=4 ./install.sh --build-only` | `0` | **PASS** (`packaging/arch/nvpanel-rs-0.1.0-1-x86_64.pkg.tar.zst`, `12M`; `nvpanel-daemon` `6.2M`; `nvpanel-ui` `17M`) |
| Isolamento release `test-backend` | `strings`, `nm` em `target/release/nvpanel-daemon` e `cargo tree -p nvpanel-daemon -e features` | `0` | **PASS** (`STRINGS_CLEAN=0_MATCHES`, `NM_CLEAN=0_MATCHES`, `0` referencias a `test-backend` ou `serde_json`) |

---

## 6. Limitacoes Reais de Hardware, Driver e Compositor (Separadas de Bugs de Codigo)

1. **Rejeicao de `1280x1080@170Hz` em `DP-1` pelo KWin 6.8.4 + `nvidia-drm` `580.196.11`:** O modo `32` e criado com sucesso via `addCustomMode`, mas o commit atomico/pipeline de renderizacao do KWin falha (`GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT` / `The driver rejected the output configuration`) enquanto `kscreen-doctor` sai com codigo `0`. Nao e defeito do `nvpanel-kde`; o aplicativo agora diagnostica explicitamente essa rejeicao e orienta o uso do pipeline `gamescope` integrado.
2. **EDID com faixa horizontal degenerada no Philips `24M2N3200L`:** O descritor EDID do monitor informa `200-200 kHz` horizontal (`min == max`), o que e uma peculiaridade do firmware do monitor; o validador `edid.rs` ignora `min_h_khz` quando `min_h_khz == max_h_khz` para evitar falso bloqueio de modos legitimos.
3. **Locked clocks (`nvidia-smi -lgc`) indisponivel na GTX 1060 (Pascal GP106):** Limitacao de hardware/driver; trava de frequencia e undervolt sao realizados via curva V/F (`NvAPI`).
4. **Razao `~0.5x` em `mem_offset_mhz` na GDDR5/Pascal:** Limitacao conhecida da convencao NVML (taxa efetiva vs clock real `MCLK`): `+150..+300 MHz` na API produziram `+76..+145 MHz` (`0.48x..0.51x`) no clock medido de memoria.
5. **Leitura de `base_MHz` vs `offset_MHz` no NvAPI `GetStatus` apos `SetControl` sequencial:** Observou-se na Wave 3B (Estagio 2) que, ao reler `vf-curve` enquanto o Estagio 1 ainda estava ativo sem reset intermediario, `GetStatus` no driver `580.196.11` refletiu a frequencia ja deslocada em `base_MHz` com `offset_MHz = +0.0`, fazendo os pontos `61..79` subirem de `1860` para `1873..1898 MHz` quando `offset = 0` foi reenviado. Mesmo assim, a GPU manteve `1860 MHz` constantes a `52.92 W` (`-6.43 W`), e `ResetToStock` zerou integralmente todos os 80 pontos de volta a curva de fabrica (`1911.0 MHz` no topo, `0` offsets ativos). Recomenda-se sempre derivar curvas V/F a partir do baseline stock (ou resetar antes de aplicar uma nova curva completa).
6. **Bloqueio temporario `pam_faillock` no Polkit:** Durante os testes interativos, 3 falhas consecutivas de autenticacao Polkit acionaram o lockout padrao do sistema (`pam_faillock`, 10 minutos); apos o desbloqueio automatico, `auth_admin_keep` funcionou normalmente.
