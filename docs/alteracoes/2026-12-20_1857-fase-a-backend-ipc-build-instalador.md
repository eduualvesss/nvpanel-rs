# Relatorio de Alteracoes: Fase A (Backend, IPC, Hardware, Build Rapido e Instalador Nativo)

- **Data:** 2026-12-20 18:57 (-03:00)
- **Escopo:** Fase A baseada em `DIAGNOSTIC_REPORT.md` (sem redesign visual de `nvpanel-ui`, reservado para a Fase B).
- **Commit:** nao realizado automaticamente (`SUDO_NOPASSWD=no`; instalacao completa `./install.sh` pendente de execucao interativa pelo usuario).

## 1. Build Rapido e Empacotamento Nativo (1 Comando)

- `.cargo/config.toml`: configurado linker rapido `ld.lld` (`clang` + `-fuse-ld=lld`).
- `Cargo.toml` raiz:
  - `[profile.dev]`: `debug = "line-tables-only"`, `split-debuginfo = "unpacked"`.
  - `[profile.dev.package."*"]`: `opt-level = 1`, `debug = false`.
  - `[profile.release]`: `lto = "thin"`, `codegen-units = 16`, `strip = "symbols"`.
  - `tokio` podado para `rt-multi-thread`, `macros`, `sync`, `time`, `process`, `signal`, `io-util`, `net`.
  - `iced` podado para `default-features = false, features = ["tiny-skia", "canvas", "tokio", "fira-sans"]` (removendo `wgpu` do build).
- `packaging/arch/PKGBUILD.local`: empacotamento local que reaproveita `CARGO_TARGET_DIR` sem alterar `packaging/arch/PKGBUILD`.
- `packaging/arch/nvpanel-rs.install`: atualizado com notas pos-instalacao (sem chamadas diretas a `systemctl`, preservando regra de CI).
- `install.sh`: instalador idempotente compativel com Fish/Arch/CachyOS (suporta `--build-only`, detecta `mold`/`ld.lld`/`sccache`, gera `.pkg.tar.zst`, instala via `sudo pacman -U`, faz backup e remove overrides legados em `~/.config/systemd/user/nvpanel-{kde,vibrance}.service`, recarrega udev/dbus/systemd, reinicia servicos, atualiza caches do Menu Iniciar do KDE 6 e valida executaveis em `/usr/bin/`).

### Metricas reais medidas

- Build incremental (`touch crates/nvpanel-daemon/src/main.rs && cargo build --workspace`): **0.586s** wall clock (`0.55s` cargo).
- `cargo clippy --workspace --all-targets -- -D warnings`: **0.86s** incremental (**0 warnings**).
- Release build completo + empacotamento (`./install.sh --build-only`): **1m 51s**.
- Tamanhos dos binarios em `target/release/`:
  - `nvpanel-ui`: **11,611,120 bytes (11.1 MiB / 12M)** (reducao de ~31% vs baseline `16.8 MB`).
  - `nvpanel-daemon`: 6,432,696 bytes (6.2M).
  - `nvpanel-kde`: 6,358,552 bytes (6.1M).
  - `nvpanel-cli`: 4,160,288 bytes (4.0M).
  - `nvpanel-run`: 3,386,144 bytes (3.3M).
- Pacote gerado: `packaging/arch/nvpanel-rs-0.1.0-1-x86_64.pkg.tar.zst` (**10,135,550 bytes / 9.7M**), contendo todos os 5 binarios em `/usr/bin/`, units `systemd` (system e user), regras `udev`, D-Bus conf, politica Polkit, `.desktop`, icone SVG flat e as 3 licencas (`LICENSE`, `LICENSE-LACT`, `LICENSE-NVIDIA-MIT`).

## 2. Correcoes de Backend, IPC e Hardware

### `crates/nvpanel-core`
- Novo modulo `src/logs.rs`: `LogRingBuffer` (`DEFAULT_LOG_CAPACITY = 200`, thread-safe FIFO).
- `src/cvt.rs`: adicionado `max_cvt_refresh_mhz_for_limits`.
- `src/lib.rs`:
  - Novos tipos planos compativeis com `zvariant::Type`: `ColorSpaceKind`, `ColorRangeKind`, `GamescopeConfig` (`validate`, `build_args`, `format_command`).
  - Constante `KNOWN_ENV_3D_KEYS`, validadores `validate_process_name` e `validate_env_3d`, e novos erros em `CoreError`.
  - `GpuProfile` estendido com `#[serde(default)]` retrocompativel: `process_name`, `auto_switch`, `has_vibrance_override`, `vibrance_override`, `gamescope`, `env_3d`.
  - `GpuTelemetry` estendido: `fan_control_policy`, `fan_rpm`, `temp_limit_c`, `default_temp_limit_c`, `vram_used_mb`, `vram_total_mb`.
  - `DisplayOutputInfo` estendido: `color_profile_source`, `hdr_color_profile_source`, `color_space`, `color_range`.
  - Novo teste unitario cobrindo TOML legado, `GamescopeConfig`, `validate_env_3d`, `ColorSpaceKind`/`ColorRangeKind` e assinaturas D-Bus planas (sem variant `'v'`).

### `crates/nvpanel-nvkms`
- `src/client.rs`: adicionados `set_color_space`, `set_color_range` e `set_intbits_or_enum_dpy_attribute` validando `writable != 0`, mascara `INTBITS` e faixa `RANGE` (rejeitando `YCbCr420` explicitamente).
- Novo teste unitario `set_color_space_and_range_validate_writable_intbits_range_and_write`.

### `crates/nvpanel-kde`
- Novo modulo `src/edid.rs`: leitura de limites V-freq/H-freq/Pixel Clock em `/sys/class/drm/card*-<OUT>/edid` e validacao preventiva de modos customizados contra o monitor (com sugestao de taxa maxima em CVT-RB).
- `src/icc.rs`: adicionada tag `chad` (matriz Bradford D65->D50, `sf32` 44 bytes) alinhada ao `liblcms2`, nomes versionados `{output}_{sdr|hdr}_{hash8}.icc` (FNV-1a 32-bit) e limpeza automatica `cleanup_old_profiles`.
- `src/kscreen.rs`: adicionado parser textual `parse_kscreen_text_outputs` (`kscreen-doctor -o`), enriquecimento de `color_profile_source`/`hdr_color_profile_source` em `list_outputs()`, `verify_current_mode` pos-`apply_mode` e verificacao pos-aplicacao com retry de `colorProfileSource.ICC` em `set_icc_profile`.
- `src/color.rs`: adicionados `DisplayColorReading`, `get_all_display_colors` e `set_color_output` em `RealNvkmsBackend` (removendo duplicacao acidental em `MockVibranceBackend`).
- `src/color_state.rs`: persistencia de `sdr_calibration` e `hdr_calibration` (`#[serde(default)]`) e `reapply_saved_color_on`.
- `src/dbus_service.rs`: integrados `EdidReader`, `LogRingBuffer`, guarda de HDR desativado em `apply_color_calibration`, `set_color_output` e `get_recent_logs`.
- `src/main.rs`: startup agora chama `reapply_saved_color_on` (reaplicando vibrance e calibracoes ICC salvas, mesmo se NVKMS estiver indisponivel).
- Testes atualizados e novos: `parse_kscreen_text_outputs_extracts_color_profile_sources_and_paths`, `set_icc_profile_retries_source_and_fails_when_kwin_keeps_srgb`, `verify_current_mode_returns_error_when_mode_did_not_change`, `hdr_calibration_fails_when_hdr_disabled_and_logs_are_recorded`.

### `crates/nvpanel-daemon`
- `src/hw/nvapi.rs`: portadas structs e chamadas `VfPointsGetControl` (`0x23f1b133`, 9.248 bytes) e `VfPointsSetControl` (`0x0733e009`) com validacao `-500_000..=300_000` kHz, snapshot, rollback automatico e teste `#[ignore] real_hardware_nvapi_vf_write_safe_smoke_test`. `VF_WRITE_VALIDATED` mantido `false`.
- `src/hw/backend.rs`: adicionados `apply_vf_point_offsets` e `reset_vf_point_offsets` no trait `GpuBackend`.
- `src/hw/nvml.rs`: telemetria completa (`fan_control_policy` usando `FanControlPolicy::TemperatureContinousSw`, `fan_rpm`, `temp_limit_c`, `default_temp_limit_c`, `vram_used_mb`, `vram_total_mb`), helper `log_nvml_read` (`debug!` em `NotSupported`, `warn!` em erros reais) e integracao V/F protegida pela trava.
- `src/hw/worker.rs`: reconciliacao `reconcile_vf_baseline` quando `gpc_offset_mhz != 0`, `fan_control_policy = FanMode::Curve` quando ha curva ativa, `ApplyVfCurve`, `validate_vf_point_offsets` e suporte a `CoreMode::NvApiVfCurve` quando `VF_WRITE_VALIDATED == true`.
- `src/dbus_service.rs`: `LogRingBuffer`, `log_event` estruturado em mutacoes/resume/Polkit negado, e novos metodos D-Bus `get_recent_logs` e `apply_vf_curve` (protegido por `ACTION_APPLY_PROFILE`).
- Testes de integracao atualizados (`tests/common/mod.rs`, `tests/dbus_zruntime_integration.rs`, `tests/wire_polkit_and_watchers.rs`).

### `crates/nvpanel-cli` e ajustes minimos em `crates/nvpanel-ui`
- `nvpanel-cli`:
  - `proxy.rs` e `kde_proxy.rs`: novos metodos `get_recent_logs`, `apply_vf_curve`, `set_color_output`.
  - `main.rs`: `status` exibe `Fan Policy`, `Temp Limit` e `VRAM`; novos subcomandos `logs [--daemon|--kde]` e `gamescope <w> <h> <out_w> <out_h> <hz> [--no-stretch] [-- <cmd...>]`.
  - `display.rs`: `list` exibe `Color Source SDR/HDR`, `Color Space` e `Color Range`; novo subcomando `set-color-output`.
  - `runner.rs`: `nvpanel-run` busca perfil salvo, injeta `env_3d`, encapsula em `gamescope` quando habilitado e aplica/restaura `vibrance_override` (best-effort). Novo teste unitario `build_command_invocation_wraps_gamescope_only_when_enabled`.
- `nvpanel-ui` (sem redesign visual):
  - `ipc.rs`: adicionados `fetch_daemon_logs`, `apply_vf_curve`, `set_color_output`, `fetch_kde_logs`.
  - `app.rs`: rotulos honestos `CVT-RB (Reduzido)` / `CVT Padrao (Full Blanking)` e uso de `"custom"` quando `source_profile_name == "stock" && performance_dirty`.
  - `views/performance.rs`: `from_telemetry` le `t.fan_control_policy` real (`Default` mantido em `FanMode::Auto`).
  - `tests/ipc_e2e.rs`: roundtrip e paridade estatica atualizados para **17** metodos em `org.nvpanel.Daemon` e **13** metodos de UI em `org.nvpanel.Kde` (14 no servidor incluindo `set_icc_profile`).

## 3. Verificacoes e Probes Empiricos

- `bash -n install.sh packaging/arch/PKGBUILD.local packaging/arch/nvpanel-rs.install`: OK.
- `bash scripts/ci-check.sh`: **5/5 aprovado** (`259 passed / 0 failed / 3 ignored`, **0 warnings** no Clippy, isolamento estrito OK, `zruntime` lint OK, `desktop-file-validate` OK, SVG flat e higiene OK).
- `target/release/nvpanel-cli gamescope 1280 1024 1920 1080 180 -- %command%`:
  - `gamescope -w 1280 -h 1024 -W 1920 -H 1080 -S stretch -r 180 -- %command%`.
- **Probe empirico ICC no KWin 6.8.4 (`DP-1`, nao-root):**
  - Perfil gerado com `IccStore::write_calibration_profile` (`gamma = 1.35`): `/tmp/nvpanel-icc-probe/DP-1_sdr_63ae2a45.icc`.
  - Apos aplicar via `kscreen-doctor`: `Color profile source: ICC` (zero erros de ICC no journal do KWin).
  - Restaurado imediatamente: `ICC profile: none` e `Color profile source: sRGB`.
- **Probe empirico V/F (`real_hardware_nvapi_vf_write_safe_smoke_test`, nao-root):**
  - `GetControl`: OK (`divisor=2x target_idx=25 orig_raw_offset_khz=0`).
  - `SetControl` (no-op `+0 kHz`): `status: -137` (`0xffffff77`, `NVAPI_INVALID_USER_PRIVILEGE`).
  - `VF_WRITE_VALIDATED` mantido `false` ate execucao validada como `root`.

## 4. Proximos Passos

1. Executar `./install.sh` interativamente no Fish shell para instalar o pacote `.pkg.tar.zst` em `/usr/bin/`, remover os overrides legados em `~/.config/systemd/user/` e reiniciar `nvpanel-daemon` e `nvpanel-kde`.
2. Opcional: executar como `root` o teste controlado `real_hardware_nvapi_vf_write_safe_smoke_test` para decidir sobre `VF_WRITE_VALIDATED`.
3. Repositorio pronto para iniciar a **Fase B** (redesign visual 1:1 com o prototipo HTML em `nvpanel-ui`).
