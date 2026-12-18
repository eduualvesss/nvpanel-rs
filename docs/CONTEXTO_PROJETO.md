# Contexto do Projeto: nvpanel-rs

## Visao Geral
- **Projeto**: `nvpanel-rs`, central nativa open-source em Rust (Stable, Edition 2021) para Wayland no KDE Plasma 6, unificando tuning de GPU, cor nativa (Digital Vibrance + ICC), gerenciamento de display e perfis por jogo (`nvpanel-run`).
- **Documento de arquitetura consolidada**: `docs/arquitetura_nvpanel_rs_v2.md`.

## Arquitetura e Privilegios
- **Isolamento estrito**: `nvpanel-ui` (`iced 0.13`) e `nvpanel-cli`/`nvpanel-run` nunca rodam como root.
- **`nvpanel-daemon` (root, `systemd`)**:
  - System D-Bus `org.nvpanel.Daemon` (`/org/nvpanel/Daemon`) com verificacao Polkit (`org.freedesktop.PolicyKit1.Authority`) fail-closed em todos os metodos mutaveis.
  - `system/polkit/org.nvpanel.daemon.policy` com 3 acoes fail-closed (`allow_any=no`, `allow_inactive=no`):
    - `org.nvpanel.daemon.apply-profile` (`auth_admin_keep`)
    - `org.nvpanel.daemon.manage-profiles` (`auth_admin_keep`)
    - `org.nvpanel.daemon.acquire-lease` (`allow_active=yes`, aceitando exclusivamente `profile_name` salvo em disco no `ProfileStore` do daemon)
  - Thread dedicada para chamadas bloqueantes de NVML/NvAPI.
  - Validacao previa com rollback atomico.
  - Fan curve com ciclo de 1s, histerese e trava critica em 100%.
  - `ExecStopPost --reset`.
  - Watchdog anti-bootloop: `/var/lib/nvpanel/applying.lock` (removido apos 20s via `schedule_lock_release_on`), flag de kernel `nvpanel.safe=1` e perfil de boot exclusivo em `/etc/nvpanel/boot.toml`.
- **`nvpanel-kde` (sessao do usuario, `systemd --user`)**:
  - Unit em `system/systemd/user/nvpanel-kde.service`.
  - Session D-Bus `org.nvpanel.Kde` (`/org/nvpanel/Kde`).
  - Ponte `kscreen-doctor` (via `execve` sem shell), gerador ICC v2.4 em Rust puro (`icc.rs`, tag `vcgt` + curvas sRGB D50) gravado em `$XDG_DATA_HOME/nvpanel/icc`, perfis ICC SDR/HDR, rollback automatico de video de 15s, backend nativo `nvpanel-nvkms` (`RealNvkmsBackend::probe_or_fallback()`), persistencia TOML em `$XDG_CONFIG_HOME/nvpanel/kde-color.toml` (`color_state.rs`) e reaplicacao automatica com debounce pos-suspensao (`login1` `PrepareForSleep(false)`) e pos-DPMS/hotplug (`NETLINK_KOBJECT_UEVENT` via `libc` em `watchers.rs`).
- **`nvpanel-core`**:
  - Contratos D-Bus planos compativeis com `zvariant::Type` (sem `Option<T>` e sem enums heterogeneos na fronteira IPC).
- **Invariante `zbus` vs Tokio**:
  - Metodos `#[zbus::interface]` no `zbus 6.7` executam na thread `zruntime` sem reactor Tokio ativo; toda chamada a `tokio::process`, `tokio::spawn`, `tokio::time` ou `AsyncFd` alcancavel via D-Bus DEVE usar `tokio::runtime::Handle` injetado (`RealKScreenRunner`, `DisplayRollbackManager`, `DebouncedReapplier`, `watchers` e `KdeState` no `nvpanel-kde`, e `DaemonState` / `watchdog::schedule_lock_release_on` no `nvpanel-daemon`).

## Hardware e Ambiente Validados (Fase 0: CONCLUIDA)
- **OS**: CachyOS (`linux-cachyos-lts`), KDE Plasma 6 (Wayland), Fish shell.
- **GPU**: NVIDIA GeForce GTX 1060 6GB (Pascal, GP106, PCI `0000:03:00.0`), driver `580.196.11` (GCC `16.2.1`).
- **Bibliotecas confirmadas no sistema**: `/usr/lib/libnvidia-ml.so.1` e `/usr/lib/libnvidia-api.so.1`.
- **VBIOS real (lida via NVML)**:
  - Power Limit padrao: `120.0 W` (faixa `60.0 W .. 140.0 W`).
  - Ventoinhas: `1` ventoinha (`Fan #0`).
  - Clock P0 de VRAM: `4006 MHz`.
  - Offsets disponiveis: `gpc_clock_vf_offset` e `mem_clock_vf_offset`.
- **Validacao empirica NvAPI V/F (leitura validada)**:
  - `80` pontos V/F validos na faixa de tensao `450.00 mV` a `1243.75 mV`.
  - Confirmado que na Pascal (GP106) a NvAPI reporta `GPC2CLK` (fator **2x** sobre `GPCCLK` nominal: `278..3822 MHz` corresponde a `139..1911 MHz`; cruzamento exato com `nvidia-smi` em P0: `873 MHz` == ponto `idx 15` `1746.0 MHz / 2`).
  - O leitor NvAPI normaliza os pontos retornados para `GPCCLK` nominal (kHz) e expoe `clock_domain_divisor` (`2` para `GPC2CLK`, `1` para `GPCCLK`).
- **Validacao empirica `mem_clock_vf_offset` (em P0 com sleep de 400ms)**:
  - `+50` na API NVML elevou o clock de memoria de `4006 MHz` para `4032 MHz` (`+26 MHz`, razao `0.52x` pela quantizacao do PLL).
  - **Decisao registrada**: `GpuProfile.mem_offset_mhz` armazena o valor bruto da API NVML (convencao de taxa efetiva, alinhada ao LACT/`nvidia-settings`, preservando simetria `get == set`), com delta real em MCLK equivalente a `~0.5x` na GDDR5/Pascal.

## Decisoes Arquiteturais Travadas
- **`/dev/nvidia-modeset`**: permissao `crw-rw-rw-` (`0666`); `nvpanel-nvkms` roda no `nvpanel-kde` (sem root), com trava estrita de ABI contra a versao compilada `"580.196.11"` (nunca copiando `/proc/driver/nvidia/version` para o campo `versionString` da ioctl `AllocDevice`).
- **`nvidia_drm.modeset=Y` e `fbdev=Y`**: ambos em `/sys/module/nvidia_drm/parameters/` retornam `Permission denied` para usuario comum; o diagnostico le esses parametros via metodo D-Bus somente leitura no `nvpanel-daemon`.
- **Locked clocks (`nvidia-smi -lgc`)**: nao suportado na GTX 1060. `CoreMode::NvmlOffset` fica restrito a Power Limit + Core/Mem Offset; undervolt e trava de frequencia dependem do backend `NvApiVfCurve` (layouts MIT adaptados do LACT em `.ref/lact_nvapi.rs`: `Info` 6.188 bytes, `Status` 88.844 bytes no heap via `Box::new_zeroed()`, `Control` 9.248 bytes, `_lib: Library` como ultimo campo, `Send` sem `Sync`). **`VF_WRITE_VALIDATED` continua `false`** ate validacao empirica dedicada posterior.
- **`kscreen-doctor` (saida `DP-1`, `1920x1080@180.00*`)**:
  - `addCustomMode.<W>.<H>.<mHz>.<reduced|full>` e `removeCustomMode.<idx>` validados.
  - **CVT-RB** movido para escopo condicional da Fase 4 (ou preview opcional), pois o KWin 6 ja gera os timings internamente no `addCustomMode`.
  - Sintaxe ICC confirmada: `output.<SAIDA>.iccprofile."<PATH>"` + `colorProfileSource.ICC` (SDR) e `hdrIccProfile` + `hdrColorProfileSource` (HDR).
  - `/usr/share/color/icc` nao tem perfis pre-instalados.

## Crates, Headers e Stack Atual
- **Workspace com 6 crates**: `nvpanel-core`, `nvpanel-nvkms`, `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-ui`, `nvpanel-cli`.
- **Dependencias resolvidas**: `zbus 6.7`, `nvml-wrapper 0.13`, `libloading 0.9`, `tokio 1.54`, `iced 0.13`, `serde 1.0`, `serde_json 1.0`, `toml 0.8`, `libc 0.2`, `bindgen` (em `nvpanel-nvkms`).
- **Headers vendorizados**: `headers/nvidia-580.196.11/` (subconjunto minimo MIT de `NVIDIA/open-gpu-kernel-modules`, tag `580.196.11`, commit `853787f5371efe9ddcaf02b139e68b5032045d7d`) com `VERSION.txt` e licenca MIT preservada em `LICENSE-NVIDIA-MIT` na raiz.
- **Referencias**: `LICENSE-LACT` (MIT) e `LICENSE-NVIDIA-MIT` na raiz; `.ref/lact_nvapi.rs` disponivel localmente (ignorado no Git).

## Roadmap e Status das Fases
1. **Fase 0: CONCLUIDA (Incrementos 1 e 2)**:
   - Leitor NvAPI somente leitura com normalizacao automatica `GPC2CLK -> GPCCLK` e exposicao de `clock_domain_divisor` em `crates/nvpanel-daemon/src/hw/nvapi.rs`.
   - Contratos completos de `nvpanel-core` finalizados (`dbus`, `GpuTelemetry`, `SystemDiagnostics`, `LeaseInfo`, `FanCurveConfig::interpolate`, serializacao TOML de `GpuProfile`, `GpuProfile::stock_default` e suite de testes unitarios).
2. **Fase 1A: CONCLUIDA (Incremento 3 - Motor Interno do `nvpanel-daemon`)**:
   - `SystemDiagnostics` com `drm_modeset`, `drm_fbdev`, `safe_mode_active` e `safe_mode_reason` (planos, sem `Option<T>`).
   - Camada `hw/` (`GpuBackend`, `RealGpuBackend`, `HardwareWorkerHandle` com rollback atomico, travas `VF_WRITE_VALIDATED`/`locked_clocks_supported`/VBIOS e fan curve de 1s com histerese), `watchdog.rs`, `profiles.rs` e `leases.rs`.
3. **Fase 1B: CONCLUIDA (Incremento 4 - Servidor D-Bus, Polkit, Integracao e CLI)**:
   - Autorizacao Polkit fail-closed (`polkit.rs`) com 3 acoes (`apply-profile`, `manage-profiles`, `acquire-lease`).
   - Servico System D-Bus `org.nvpanel.Daemon` em `dbus_service.rs`, watcher `NameOwnerChanged`, `nvpanel-daemon --reset`, arquivos em `system/`, `nvpanel-cli` migrado para cliente D-Bus puro e binario `nvpanel-run`.
4. **Fase 2A: CONCLUIDA (Incremento 5 + Hotfixes 5.1 e 5.2 - Display/Cor e `nvpanel-kde`)**:
   - Contratos planos de display/cor em `nvpanel-core`.
   - Agente `nvpanel-kde` (`kscreen.rs`, `rollback.rs`, `color.rs`, `dbus_service.rs`, `main.rs`, `system/systemd/user/nvpanel-kde.service`) e `nvpanel-cli display`.
   - Hotfixes 5.1 e 5.2 injetando `tokio::runtime::Handle` em `nvpanel-kde` e `nvpanel-daemon` para eliminar panicos em chamadas `#[zbus::interface]` na thread `zruntime`.
5. **Fase 2B: CONCLUIDA (Incremento 6 - `nvpanel-nvkms` `580.196.11` e integracao `nvpanel-kde`)**:
   - Vendorizacao minima dos headers MIT `580.196.11` em `headers/nvidia-580.196.11/` + `LICENSE-NVIDIA-MIT`.
   - Crate `nvpanel-nvkms` implementado com `bindgen`, trava estrita de ABI (`parse_nvidia_version_file`, `verify_driver_abi`, `encode_build_version_string`), transporte abstrato `NvkmsTransport` + `RealNvkmsDevice` (guard RAII de `FreeDevice`) e controle de Digital Vibrance sobre `/dev/nvidia-modeset`.
   - Integracao de `RealNvkmsBackend::probe_or_fallback()` no `nvpanel-kde` com fallback seguro em caso de divergencia de ABI ou indisponibilidade do device.
   - Ordenacao numerica dos modos por `mode.id` no `nvpanel-cli display list`.
6. **Fase 2C: CONCLUIDA (Incremento 7 - Calibracao ICC v2.4, persistencia e reaplicacao automatica de cor)**:
   - Contrato plano `ColorCalibration` (`brightness_milli`, `contrast_milli`, `gamma_r/g/b_milli`, assinatura D-Bus `(iuuuu)`) e `CoreError::InvalidColorCalibration` em `nvpanel-core`.
   - Gerador ICC v2.4 em Rust puro (`crates/nvpanel-kde/src/icc.rs`, cabecalho D50, primarias sRGB Bradford, `rTRC`/`gTRC`/`bTRC` sRGB e `vcgt` 3x256 u16) com escrita atomica em `IccStore` (`$XDG_DATA_HOME/nvpanel/icc`).
   - Persistencia TOML atomica de Digital Vibrance por saida (`$XDG_CONFIG_HOME/nvpanel/kde-color.toml`), reaplicacao seletiva em saidas conectadas e `DebouncedReapplier` (800ms) em `color_state.rs`.
   - Watchers em background (`watchers.rs`) sem `libudev`: netlink `NETLINK_KOBJECT_UEVENT` via `libc` + `AsyncFd::register` para `SUBSYSTEM=drm` (`ACTION=change`/`HOTPLUG=1`) e System D-Bus `org.freedesktop.login1` (`PrepareForSleep(false)`), com cancelamento limpo em `SIGTERM`/`SIGINT`.
   - Metodos `ApplyColorCalibration` e `ReapplySavedColor` no `org.nvpanel.Kde` e subcomandos `nvpanel-cli display calibrate` e `nvpanel-cli display reapply-color`.
7. **Fase 3: PROXIMA**:
   - Interface grafica desktop `nvpanel-ui` em `iced 0.13` (dark mode minimalista, alto contraste, cantos retos, sem gradientes fortes, sem emojis).
8. **Fase 4: PLANEJADA**:
   - Validacao empirica dedicada de escrita V/F (`VF_WRITE_VALIDATED`), fallback condicional de bootloader/EDID/CVT-RB e empacotamento final.
