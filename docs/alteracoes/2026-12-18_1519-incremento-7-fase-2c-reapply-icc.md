# Incremento 7 (Fase 2C): Calibracao ICC v2.4, persistencia de Digital Vibrance e reaplicacao automatica

- **Data:** 2026-12-18 15:19

Conclusao da Fase 2C do `nvpanel-rs`: contrato plano `ColorCalibration` em `nvpanel-core`, gerador leve de perfis ICC v2.4 em Rust puro (`vcgt` + sRGB D50) com gravacao atomica, persistencia TOML de Digital Vibrance por saida, reaplicacao automatica com debounce pos-suspensao (`login1` `PrepareForSleep(false)`) e pos-DPMS/hotplug (`NETLINK_KOBJECT_UEVENT` via `libc`), novos metodos Session D-Bus em `org.nvpanel.Kde` e novos subcomandos no `nvpanel-cli display`.

## 1. Arquivos criados e alterados

### `nvpanel-core`
- `crates/nvpanel-core/src/lib.rs` (alterado):
  - Adicionada struct plana `ColorCalibration` (`brightness_milli: i32`, `contrast_milli: u32`, `gamma_r_milli: u32`, `gamma_g_milli: u32`, `gamma_b_milli: u32`) derivando `Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type` (assinatura D-Bus `(iuuuu)`, sem floats e sem `Option<T>`).
  - Implementados `ColorCalibration::identity()`, `Default`, `is_identity()` e `validate()` (faixas `-500..=500`, `500..=2000`, `500..=3000`).
  - Adicionada variante `CoreError::InvalidColorCalibration(String)` e teste unitario `color_calibration_signature_roundtrip_and_bounds`.

### `nvpanel-kde`
- `crates/nvpanel-kde/Cargo.toml` (alterado): adicionadas dependencias `toml.workspace = true` e `libc.workspace = true` (sem `libudev` nem bibliotecas C adicionais).
- `crates/nvpanel-kde/src/lib.rs` (alterado): exportados novos modulos `color_state`, `icc` e `watchers`.
- `crates/nvpanel-kde/src/icc.rs` (criado):
  - Gerador puro em Rust `build_calibration_icc(output_name, calibration)` de perfil ICC v2.4 RGB Display (cabecalho 128 bytes big-endian com versao `0x02400000`, `'mntr'`, `'RGB '`, `'XYZ '`, `'acsp'`, D50, criador `'NVPN'`, tabela de 10 tags alinhadas em 4 bytes: `desc`, `cprt`, `wtpt`, `rXYZ`/`gXYZ`/`bXYZ` sRGB Bradford D50, `rTRC`/`gTRC`/`bTRC` EOTF sRGB de 256 entradas u16 e `vcgt` 3x256 u16 aplicando `((x - 0.5) * contrast + 0.5 + brightness).clamp(0.0, 1.0).powf(1.0 / gamma)`).
  - `IccStore` com diretorio base injetavel (`default_dir()` em `$XDG_DATA_HOME/nvpanel/icc` com fallback `$HOME/.local/share/nvpanel/icc`) e gravacao atomica (`<output>_<sdr|hdr>.icc`) com bloqueio de path traversal.
  - 4 testes unitarios cobrindo estrutura ICC v2.4, soma D50 das primarias, `vcgt` linear na identidade, override por canal R/G/B, clamping `0..=65535` e integracao com o validador do `KScreenBridge`.
- `crates/nvpanel-kde/src/color_state.rs` (criado):
  - `PersistedColorState` (`vibrance: BTreeMap<String, i32>`) com validacao de nomes e faixa `-1024..=1023` na carga e gravacao.
  - `ColorStateStore` com caminho injetavel (`$XDG_CONFIG_HOME/nvpanel/kde-color.toml` / `$HOME/.config/nvpanel/kde-color.toml`), leitura tolerante sem criar arquivo quando ausente e escrita atomica (arquivo temporario + `sync_all` + `rename`).
  - `reapply_saved_vibrance` aplicando valores salvos apenas nas saidas conectadas atualmente e tratando backend indisponivel sem panico.
  - `DebouncedReapplier` usando `tokio::runtime::Handle` injetado (padrao `800ms`) para coalescer rajadas de eventos inclusive quando disparado de thread fora do Tokio.
  - 3 testes unitarios cobrindo roundtrip/validacao TOML, reaplicacao seletiva + backend indisponivel e debounce a partir de thread fora do Tokio.
- `crates/nvpanel-kde/src/watchers.rs` (criado):
  - Parser puro `is_drm_reapply_uevent(payload: &[u8]) -> bool` filtrando payloads separados por `\0` com `SUBSYSTEM=drm` e (`ACTION=change` ou `HOTPLUG=1`).
  - Watcher DRM netlink em Rust puro via `libc` (`AF_NETLINK`, `SOCK_DGRAM | SOCK_NONBLOCK | SOCK_CLOEXEC`, `NETLINK_KOBJECT_UEVENT`, grupo `1`) encapsulado em `tokio::io::unix::AsyncFd::register` dentro do runtime Tokio.
  - Watcher System D-Bus `org.freedesktop.login1` (`org.freedesktop.login1.Manager::PrepareForSleep(bool)`) acionando o `DebouncedReapplier` apenas no resume (`going_to_sleep == false`).
  - Degradacao segura com `tracing::warn!` caso netlink ou `login1` estejam indisponiveis, e cancelamento limpo via `WatcherHandles::shutdown`.
  - 3 testes unitarios cobrindo `is_drm_reapply_uevent` (DRM change/hotplug vs USB, `add`, `remove`, truncado e vazio) e `should_reapply_on_prepare_for_sleep`.
- `crates/nvpanel-kde/src/dbus_service.rs` (alterado):
  - Injetados `ColorStateStore`, `IccStore` e `tokio::runtime::Handle` em `KdeState`.
  - `set_vibrance` agora persiste no `ColorStateStore` apos sucesso no `ColorController` (logando eventual erro de E/S sem perder o estado aplicado).
  - Adicionados os metodos `ApplyColorCalibration` (gera/aplica `.icc` ou reseta para `sRGB` na identidade) e `ReapplySavedColor` no `#[zbus::interface(name = "org.nvpanel.Kde")]`.
  - Adicionados testes unitarios para `apply_color_calibration`, `reapply_saved_color` e execucao fora de contexto Tokio (`std::thread::spawn` + `block_on_without_tokio`).
- `crates/nvpanel-kde/src/main.rs` (alterado):
  - Carrega `ColorStateStore::default_path()` e `IccStore::default_dir()`; executa reaplicacao inicial somente se o arquivo de estado existir e o backend NVKMS estiver disponivel; inicia `DebouncedReapplier` + watchers `login1`/DRM netlink e cancela ambos no encerramento (`SIGTERM`/`SIGINT`).

### `nvpanel-cli`
- `crates/nvpanel-cli/src/kde_proxy.rs` (alterado): adicionados metodos proxy `apply_color_calibration` e `reapply_saved_color`.
- `crates/nvpanel-cli/src/display.rs` (alterado): adicionados subcomandos `display calibrate` (`--target`, `--brightness`, `--contrast`, `--gamma`, `--gamma-r/-g/-b`, `--reset`, conversao para `*_milli` com override individual por canal) e `display reapply-color`, com testes unitarios de parsing e rejeicao de entradas invalidas.
- `crates/nvpanel-cli/src/main.rs` (alterado): atualizado texto de ajuda `print_usage()`.

### Documentacao
- `docs/CONTEXTO_PROJETO.md` (atualizado): Fase 2C marcada como concluida e Fase 3 (`nvpanel-ui` em `iced 0.13`) como proxima.
- `docs/arquitetura_nvpanel_rs_v2.md` (atualizado): documentados `icc.rs`, `color_state.rs`, `watchers.rs`, invariante `AsyncFd`/`zruntime` e roadmap atualizado.

## 2. Validacao executada

### `cargo test --workspace`
- **Total: 88 passed, 0 failed, 1 ignored** (zero testes escrevendo no hardware real):
  - `nvpanel-cli`: 5 passed, 0 failed.
  - `nvpanel-core`: 16 passed, 0 failed (+1 teste de `ColorCalibration`).
  - `nvpanel-daemon`: 25 passed, 0 failed.
  - `nvpanel-kde`: 28 passed, 0 failed (17 anteriores + 11 novos testes em `icc`, `color_state`, `watchers` e `dbus_service`).
  - `nvpanel-nvkms`: 14 passed, 0 failed, 1 ignored (`real_hardware_readonly_probe_smoke_test`).
  - `nvpanel-ui`: 0 passed, 0 failed.

### `cargo clippy --workspace --all-targets`
- **0 warnings de codigo Rust** em todos os 6 crates.
- Permanecem apenas os 2 warnings esperados de manifesto no `Cargo.toml` raiz (`iced` e `workspace.package.repository`).

## 3. Confirmacao explicita das restricoes
- Nenhuma escrita ou mutacao foi executada na GPU real nem no monitor real (`SetDpyAttribute` e `kscreen-doctor` em modo de escrita nunca foram invocados contra hardware real; todos os testes usam mocks e diretorios temporarios).
- Nenhum arquivo de sistema (`/etc`, `/usr`, `/var`, `~/.config/systemd`) foi instalado ou modificado.
- Nenhum comando `systemctl` ou `sudo` foi executado.
- Nenhum `git commit` ou `git push` foi executado.
- `nvpanel-daemon`, `nvpanel-nvkms`, `nvpanel-ui` e `Cargo.toml` raiz nao foram alterados, preservando `iced` e `repository`.
- Nenhum `Option<T>` ou enum heterogeneo foi introduzido nos contratos IPC de `nvpanel-core`.
- A invariante `zbus 6.7` (`zruntime`) vs Tokio foi preservada e testada fora de contexto Tokio.
