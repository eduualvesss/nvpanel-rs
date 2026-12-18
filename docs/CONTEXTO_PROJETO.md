# Contexto do Projeto: nvpanel-rs

## Visao Geral
- **Projeto**: `nvpanel-rs`, central nativa open-source em Rust (Stable, Edition 2021) para Wayland no KDE Plasma 6, unificando tuning de GPU, cor nativa (Digital Vibrance + ICC), gerenciamento de display e perfis por jogo (`nvpanel-run`).
- **Documento de arquitetura consolidada**: `docs/arquitetura_nvpanel_rs_v2.md`.

## Arquitetura e Privilegios
- **Isolamento estrito**: `nvpanel-ui` (`iced 0.13`) e `nvpanel-cli`/`nvpanel-run` nunca rodam como root (`nvpanel-ui` valida `/proc/self/status` via `is_effective_root_status` e aborta se UID real ou efetivo for `0`, comunicando-se exclusivamente via `zbus`).
- **`nvpanel-daemon` (root, `systemd`)**:
  - System D-Bus `org.nvpanel.Daemon` (`/org/nvpanel/Daemon`) com verificacao Polkit (`org.freedesktop.PolicyKit1.Authority`) fail-closed em todos os metodos mutaveis.
  - `system/polkit/org.nvpanel.daemon.policy` com 3 acoes fail-closed (`allow_any=no`, `allow_inactive=no`):
    - `org.nvpanel.daemon.apply-profile` (`auth_admin_keep`)
    - `org.nvpanel.daemon.manage-profiles` (`auth_admin_keep`)
    - `org.nvpanel.daemon.acquire-lease` (`allow_active=yes`, aceitando exclusivamente `profile_name` salvo em disco no `ProfileStore` do daemon)
  - Thread dedicada para chamadas bloqueantes de NVML/NvAPI com fila limitada (`sync_channel(64)`), prioridade do tick termico de 1s anti-starvation sobre rajadas de leitura e cache TTL de `250ms` para `GetTelemetry`/`GetDiagnostics`/`GetVfCurve` invalidado imediatamente em qualquer mutacao ou resume.
  - Validacao previa (`GpuProfile::validate` em `nvpanel-core` e `ProfileStore` com checagem `profile.name == name`), rollback atomico de hardware/leases (inclusive em `ReleaseLease`) e revalidacao live de limites da VBIOS em `AcquireLease` e `SetBootProfile`, resolvendo o PID real do remetente via `GetConnectionUnixProcessID` (com limites defensivos de pilha: `16` leases por dono e `64` globais).
  - Fan curve com ciclo de 1s, histerese, trava critica em 100%, fail-safe apos 3 falhas consecutivas de leitura de temperatura (forcando 100% ou devolvendo ao automatico do driver sem tempestade de retries a cada 1s) e propagacao de erro de `num_fans()`.
  - `ExecStopPost --reset` ciente de `SERVICE_RESULT`: remove `applying.lock` apenas em saida limpa (`None | Some("success")`), preservando o lock em crashes de userspace (`signal`, `core-dump`, `oom-kill`, `exit-code`) para acionar modo seguro no proximo inicio.
  - Watchdog anti-bootloop: `/var/lib/nvpanel/applying.lock` (criado atomicamente com `create_new(true)`, arquivado em `applying.lock.crashed` ao ativar modo seguro e gerenciado por `ApplyLockCoordinator` com geracao monotonica + cancelamento do timer anterior em `ApplyProfile`, `ApplySavedProfile`, `AcquireLease` e boot), flag de kernel `nvpanel.safe=1` e perfil de boot exclusivo em `/etc/nvpanel/boot.toml` com fallback seguro para stock se ausente/corrompido (`resolve_boot_startup`).
  - Watchers resilientes em `watchers.rs` com reconexao por backoff exponencial (1s..30s) e encerramento limpo via `watch::Receiver<bool>`: `NameOwnerChanged` (limpeza de leases) e `org.freedesktop.login1.Manager::PrepareForSleep(false)` (reaplicacao do perfil efetivo pos-suspensao com reescrita forcada da curva de fan).
  - `system/dbus/org.nvpanel.Daemon.conf` sem regra generica `<allow send_destination="org.nvpanel.Daemon"/>` sem `send_interface`, expondo apenas interfaces explicitas.
- **`nvpanel-kde` (sessao do usuario, `systemd --user`)**:
  - Unit em `system/systemd/user/nvpanel-kde.service`.
  - Session D-Bus `org.nvpanel.Kde` (`/org/nvpanel/Kde`) com `color_lock` serializando `SetVibrance` (executado via `spawn_blocking` fora da thread `zruntime`), `ReapplySavedColor`, `ApplyColorCalibration` e `SetIccProfile`.
  - Ponte `kscreen-doctor` (via `execve` sem shell, timeout padrao de `10s` com `kill_on_drop(true)` e validacao de caminho ICC absoluto/nao-symlink), gerador ICC v2.4 em Rust puro (`icc.rs`, tag `vcgt` + curvas sRGB D50) gravado exclusivamente em diretorios privados do usuario (`$XDG_DATA_HOME` -> `$HOME/.local/share` -> `$XDG_RUNTIME_DIR`, sem fallback em `/tmp`), perfis ICC SDR/HDR, rollback automatico de video de 15s, backend nativo `nvpanel-nvkms` (`RealNvkmsBackend::probe_or_fallback()` via `NvkmsClient::probe_and_open()` em passagem unica + leitura em lote `get_all_vibrances()`), persistencia TOML privada (`$XDG_CONFIG_HOME` -> `$HOME/.config` -> `$XDG_RUNTIME_DIR`, `color_state.rs`, falhando explicitamente com `ReapplyFailed` quando todas as saidas falham) e reaplicacao automatica com debounce pos-suspensao (`login1` `PrepareForSleep(false)` com reconexao por backoff) e pos-DPMS/hotplug (`NETLINK_KOBJECT_UEVENT` via `libc` em `watchers.rs` com recuperacao de `ENOBUFS`).
- **`nvpanel-core`**:
  - Contratos D-Bus planos compativeis com `zvariant::Type` (sem `Option<T>` e sem enums heterogeneos na fronteira IPC), validacao centralizada `GpuProfile::validate` (tambem aplicada em `from_toml_str`), `validate_output_name` exigindo primeiro byte alfanumerico ASCII e aritmetica saturada em `enforce_monotonic_vf`.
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
  - Sintaxe ICC confirmada (`libkscreen 6.8.4` / `kscreen-doctor`):
    - Aplicacao: `output.<SAIDA>.iccprofile.<PATH>` + `colorProfileSource.ICC` (SDR) e `output.<SAIDA>.hdrIccProfile.<PATH>` + `hdrColorProfileSource.ICC` (HDR).
    - Reset sem residuo de caminho: `output.<SAIDA>.iccprofile.` + `output.<SAIDA>.colorProfileSource.sRGB` (SDR) e `output.<SAIDA>.hdrIccProfile.` + `output.<SAIDA>.hdrColorProfileSource.EDID` (HDR, ja que `hdrColorProfileSource` no Plasma 6 aceita apenas `ICC` e `EDID`).
  - `/usr/share/color/icc` nao tem perfis pre-instalados.

## Crates, Headers e Stack Atual
- **Workspace com 6 crates**: `nvpanel-core`, `nvpanel-nvkms`, `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-ui`, `nvpanel-cli`.
- **Dependencias resolvidas**: `zbus 6.7`, `nvml-wrapper 0.13`, `libloading 0.9`, `tokio 1.54`, `iced 0.13`, `serde 1.0`, `serde_json 1.0`, `toml 0.8`, `libc 0.2`, `bindgen` (em `nvpanel-nvkms`).
- **Headers vendorizados**: `headers/nvidia-580.196.11/` (subconjunto minimo MIT de `NVIDIA/open-gpu-kernel-modules`, tag `580.196.11`, commit `853787f5371efe9ddcaf02b139e68b5032045d7d`) com `VERSION.txt` e licenca MIT preservada em `LICENSE-NVIDIA-MIT` na raiz.
- **Scripts de manutencao e CI local**:
  - `scripts/ci-check.sh`: gate local fail-fast executando lint `zruntime` em `crates/*/src/dbus_service.rs` e em modulos alcancaveis via D-Bus (`watchdog.rs`, `kscreen.rs`, `rollback.rs`, `color_state.rs`), verificacao de isolamento de linkagem em `nvpanel-ui`/`nvpanel-cli` (bloqueando `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-nvkms`, `nvml-wrapper`, `libloading`, `libc`), `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings totais, inclusive manifesto) e `cargo test --workspace --no-fail-fast`.
  - `scripts/revendor-nvidia-headers.sh`: utilitario para revendorizar headers MIT de futuras versoes de `NVIDIA/open-gpu-kernel-modules` com checagem `clang -fsyntax-only`.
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
7. **Fase 3A + Incrementos 8.1 e 8.2: CONCLUIDA E VERDE (`148 passed / 0 failed / 1 ignored` - total de 149 testes; 0 warnings em `cargo clippy --workspace --all-targets -- -D warnings`)**:
   - **Incremento 8**: fix cirurgico + checkfix em `crates/nvpanel-kde/src/kscreen.rs` (`iccprofile.` + `colorProfileSource.sRGB` / `hdrIccProfile.` + `hdrColorProfileSource.EDID`) e fundacao do `nvpanel-ui` (`iced 0.13.1`, guarda contra root, tema flat dark-mode de cantos retos, IPC D-Bus com degradacao independente, sidebar com 5 categorias, abas `Visao Geral` e `Display e Cor`, placeholders da Fase 3B).
   - **Incremento 8.1 (Fechamento P0 + Hardening P1/P2 pre-Fase 3B)**:
     - Desbloqueio do teste de reset ICC em `crates/nvpanel-kde/src/dbus_service.rs`.
     - Testes de integracao reais com `dbus-daemon` privado efemero (`crates/nvpanel-kde/tests/dbus_zruntime_integration.rs` e `crates/nvpanel-daemon/tests/dbus_zruntime_integration.rs`), comprovando zero panicos na thread `zruntime` e revelando/corrigindo o codec binario `u8` de `CoreMode`/`FanMode` em `nvpanel-core` (mantendo nomes legiveis no TOML).
     - Hardening de backend: parser independente ICC v2.4 + monotonia `vcgt` em `icc.rs`, fail-safe termico no loop de fan curve (`worker.rs`), `resolve_boot_startup` anti-bootloop testado em `watchdog.rs`/`main.rs`, limites DoS (`16`/`64`) e revalidacao VBIOS em `AcquireLease` (`leases.rs`/`dbus_service.rs`), consistencia `VERSION.txt == NVKMS_HEADER_VERSION` e parser de versao expandido em `nvpanel-nvkms`.
     - Hardening de `nvpanel-ui`: parser decimal exato `parse_hz_to_mhz` (suportando `.` e `,`), varredura completa `-1024..=1023` do Digital Vibrance, timeouts explicitos (`5s` leitura / `15s` escrita) em todas as chamadas D-Bus (`ipc.rs`), estilo flat `scrollable_style` e testes de cantos retos + ausencia de branco puro em todos os estados de widgets (`theme.rs`).
     - Higiene de manifesto (`repository.workspace = true` nos 6 crates), `scripts/ci-check.sh`, `scripts/revendor-nvidia-headers.sh` e secao **Modelo de Ameaca** em `docs/arquitetura_nvpanel_rs_v2.md`.
   - **Incremento 8.2 (Remediacao integral da auditoria `FULL-REVIEW.md` - `CR-01`..`CR-02`, `WR-01`..`WR-20`, `IN-01`, `IN-03`..`IN-06`, `IN-08`, `IN-09`, `IN-11`..`IN-13`)**:
     - `nvpanel-core`: primeiro byte alfanumerico em `validate_output_name` (`WR-20`), `GpuProfile::validate()` centralizado e imposto em `from_toml_str` (`WR-04`) e aritmetica saturada em `enforce_monotonic_vf` (`IN-01`).
     - `nvpanel-daemon` e `system/`: anti-starvation termico com fila `sync_channel(64)`, prioridade do tick de fan e cache TTL `250ms` com invalidacao imediata em mutacoes (`CR-01`); `ExecStopPost --reset` preservando `applying.lock` quando `SERVICE_RESULT` indica crash (`CR-02`); `ApplyLockCoordinator` geracional protegendo tambem `AcquireLease` e evitando vazamento em `PoisonError` (`WR-01`/`WR-09`); resolucao do PID real do remetente em `AcquireLease` via `GetConnectionUnixProcessID` (`WR-02`); rollback transacional em `ReleaseLease` (`WR-03`); validacao completa + `NameMismatch` + `create_new(true)` em `ProfileStore`/`watchdog` e checagem VBIOS/`VF_WRITE_VALIDATED` em `SetBootProfile` (`WR-04`/`IN-04`); propagacao de erro de `num_fans()` (`WR-05`); `failsafe_auto_fallback` anti-tempestade de 1s (`WR-06`); watcher `login1` `PrepareForSleep(false)` e reconexao resiliente de `NameOwnerChanged` (`WR-07`); checagem de char device `0o006` para `/dev/nvidia-modeset` e normalizacao NvAPI sobre diferenca bruta (`WR-08`/`IN-05`); remocao do wildcard `send_destination` em `org.nvpanel.Daemon.conf` (`WR-19`).
     - `nvpanel-nvkms`: tolerancia a falha de `dpy_id` individual e contadores DRM compartilhados entre GPUs (`WR-18`); `probe_and_open()` em passagem unica e rejeicao de atributos nao-`RANGE` antes da escrita (`IN-03`).
     - `nvpanel-kde`: recuperacao de `ENOBUFS` no netlink DRM e reconexao com backoff no `login1` (`WR-10`); remocao do fallback inseguro em `/tmp/nvpanel` (`WR-11`); `color_lock` + `spawn_blocking` em `SetVibrance` (`WR-12`/`IN-08`); timeout de `10s` + `kill_on_drop(true)` em `kscreen-doctor` e bloqueio de caminhos relativos/symlinks ICC (`WR-13`); `probe_and_open()` + `get_all_vibrances()` em lote + propagacao de erros reais de NVKMS (`WR-14`); erro explicito `ReapplyFailed` em falha total (`IN-09`).
     - `nvpanel-cli`, `nvpanel-ui` e `scripts/`: `nvpanel-run` adquirindo lease antes de `Command::spawn` com liberacao em erro (`WR-15`); mensagens HDR usando `EDID` e dicas acionaveis de `ServiceUnknown` (`IN-11`); cache assincrono de conexoes `zbus` em `ipc.rs`, `daemon_epoch`, `pending_sync_in_flight` + transicao `Offline`, `vibrance_revision` e rotulo dinamico `"Restaurar sRGB"`/`"Restaurar EDID"` (`WR-16`/`WR-17`/`IN-12`); `libloading`/`libc` e lint `zruntime` expandido em `scripts/ci-check.sh` (`IN-13`).
8. **Fase 3B: PROXIMA (pre-requisitos travados)**:
   - Gate obrigatorio `./scripts/ci-check.sh` verde (0 warnings totais + testes de integracao D-Bus privado + lint `zruntime` expandido + isolamento de dependencias).
   - Implementacao completa das abas `Performance` (Power Limit, offsets, fan curve, grafico V/F somente leitura), `Perfis e Jogos` (gestao de perfis, perfil de boot e monitoramento de leases) e `Diagnostico` no `nvpanel-ui`, reaproveitando as conexoes cacheadas com timeout (`ipc.rs`), o tema flat 100% coberto (`theme.rs`) e o codec binario corrigido de `GpuProfile`.
   - Validacoes empiricas manuais em hardware real ainda pendentes (nao bloqueiam o desenvolvimento headless da Fase 3B): checagem visual da aplicacao de `vcgt` no KWin 6 (P1-1) e validacao em hardware real do resume pos-suspensao do `nvpanel-daemon` (P1-2, ja com watcher `PrepareForSleep(false)` implementado e coberto em mock).
9. **Fase 4: PLANEJADA**:
   - Validacao empirica dedicada de escrita V/F (`VF_WRITE_VALIDATED`), fallback condicional de bootloader/EDID/CVT-RB e empacotamento final.
