# Arquitetura Consolidada: nvpanel-rs (v2)

## 1. Visao Geral e Objetivos

`nvpanel-rs` e uma central nativa open-source escrita em Rust (Stable, Edition 2021) para ambientes Wayland no KDE Plasma 6 com GPUs NVIDIA, consolidando:
- Tuning de GPU (Power Limit, Core/Mem Offset, controle de ventoinhas com curva e histerese, e leitura/preparacao da curva V/F via NvAPI).
- Gerenciamento de display no KWin 6 Wayland (modos nativos e customizados, escala, HDR e rollback automatico de 15 segundos).
- Controle de cor nativo sem root: Digital Vibrance via ioctls NVKMS (`/dev/nvidia-modeset`) com trava estrita de ABI e perfis ICC SDR/HDR via KScreen/KWin 6.
- Perfis temporarios por aplicacao/jogo (`nvpanel-run` e pilha de leases no daemon).

## 2. Separacao de Privilegios e Processos

O projeto aplica isolamento estrito de privilegios entre tres fronteiras de processo:

1. **`nvpanel-daemon` (root, `systemd` system service)**
   - Expoe o servico System D-Bus `org.nvpanel.Daemon` em `/org/nvpanel/Daemon`.
   - Unit e arquivos de sistema em `system/systemd/nvpanel-daemon.service`, `system/dbus/org.nvpanel.Daemon.conf`, `system/polkit/org.nvpanel.daemon.policy` e `system/udev/99-nvpanel.rules`.
   - Thread dedicada de hardware (`hw/worker.rs`) para chamadas bloqueantes de NVML (`libnvidia-ml.so.1`) e NvAPI (`libnvidia-api.so.1`), com validacao previa contra limites da VBIOS, rollback atomico em caso de erro parcial e loop de fan curve de 1s com histerese e trava critica em 100%.
   - Leitura de parametros protegidos de kernel (`nvidia_drm.modeset` e `nvidia_drm.fbdev` em `/sys/module/nvidia_drm/parameters/`), inacessiveis para usuario comum.
   - Protecao anti-bootloop (`watchdog.rs`): flag de kernel `nvpanel.safe=1`, arquivo `/var/lib/nvpanel/applying.lock` criado de forma atomica antes de aplicar perfil e removido apos janela de estabilizacao de 20s, perfil exclusivo de boot `/etc/nvpanel/boot.toml` e `ExecStopPost=/usr/bin/nvpanel-daemon --reset`.
   - `ProfileStore` (`/etc/nvpanel/profiles/`) com validacao contra path traversal e escrita atomica.
   - `LeaseManager` com pilha de leases temporarios por aplicacao e limpeza automatica via watcher `NameOwnerChanged` (resiliente a `SIGKILL`).

2. **`nvpanel-kde` (usuario comum, `systemd --user`)**
   - Unit de sessao em `system/systemd/user/nvpanel-kde.service`.
   - Expoe o servico Session D-Bus `org.nvpanel.Kde` em `/org/nvpanel/Kde`.
   - Ponte segura para `kscreen-doctor` (`kscreen.rs`) usando `execve` direto (sem shell), limpeza de sequencias ANSI antes do parse JSON, conversao para mHz e validacao estrita de nomes de saida, IDs de modo e caminhos ICC (`.icc`/`.icm`, bloqueando `..`, `\0`, `\n` e aspas).
   - Gerenciador de rollback automatico de display (`rollback.rs`): no maximo 1 transacao pendente por vez, token unico de confirmacao, timeout padrao de 15s e reversao imediata tanto sob comando explicito quanto em `SIGTERM`/`SIGINT`.
   - Gerador leve de perfis ICC v2.4 em Rust puro (`icc.rs`): gera perfis RGB Display D50 com matriz sRGB Bradford, curvas EOTF sRGB (`rTRC`/`gTRC`/`bTRC`) e tabela `vcgt` (3 canais x 256 entradas u16 big-endian) aplicando brilho, contraste e gama por canal R/G/B, com gravacao atomica em `$XDG_DATA_HOME/nvpanel/icc` (`IccStore`).
   - Controle nativo de Digital Vibrance (`color.rs`) via `nvpanel-nvkms` diretamente sobre `/dev/nvidia-modeset` (permissao `0666`, sem root), encapsulado em `RealNvkmsBackend::probe_or_fallback()` com degradacao segura sem panico caso a ABI do driver divirja ou o dispositivo nao esteja acessivel.
   - Persistencia TOML por saida em `$XDG_CONFIG_HOME/nvpanel/kde-color.toml` (`color_state.rs`) e reaplicacao automatica com debounce (`DebouncedReapplier`, 800ms) acionada por watchers em background (`watchers.rs`): netlink `NETLINK_KOBJECT_UEVENT` em Rust puro via `libc` (`SUBSYSTEM=drm` com `ACTION=change` ou `HOTPLUG=1`) e System D-Bus `org.freedesktop.login1.Manager::PrepareForSleep(false)`, ambos com degradacao segura e cancelamento limpo em `SIGTERM`/`SIGINT`.

3. **`nvpanel-ui` (`iced 0.13`) e `nvpanel-cli` / `nvpanel-run` (usuario comum)**
   - Nunca executam como root e nunca acessam NVML, NvAPI ou `/dev/nvidia-modeset` diretamente.
   - Comunicam-se exclusivamente via System D-Bus (`org.nvpanel.Daemon`) e Session D-Bus (`org.nvpanel.Kde`).

## 3. Seguranca: Polkit e Fronteira de Perfis

O arquivo `system/polkit/org.nvpanel.daemon.policy` define exatamente 3 acoes em modo **fail-closed** (`allow_any=no`, `allow_inactive=no`):

| Acao Polkit | `allow_active` | Escopo autorizado |
| --- | --- | --- |
| `org.nvpanel.daemon.apply-profile` | `auth_admin_keep` | Aplicacao direta de `GpuProfile` arbitrario, perfil salvo ou `ResetToStock`. |
| `org.nvpanel.daemon.manage-profiles` | `auth_admin_keep` | Criar, atualizar ou remover perfis salvos e definir o perfil de boot (`/etc/nvpanel/boot.toml`). |
| `org.nvpanel.daemon.acquire-lease` | `yes` | Adquirir ou liberar lease temporario aceitando exclusivamente `profile_name` ja salvo em disco no `ProfileStore` do daemon (nunca parametros arbitrarios de overclock/tensao enviados pelo chamador sem privilegio). |

Todos os metodos mutaveis de `org.nvpanel.Daemon` consultam `org.freedesktop.PolicyKit1.Authority` antes de qualquer acao sobre o hardware ou sobre `/etc/nvpanel`.

## 4. Contratos IPC e Invariante `zbus` vs Tokio

### 4.1 Contratos D-Bus planos (`nvpanel-core`)
- Todas as structs e enums serializadas na fronteira D-Bus (`zvariant::Type`) sao planas: e proibido usar `Option<T>` ou enums heterogeneos.
- Enums de dominio (como `TimingStandard` e `ColorProfileTarget`) usam representacao escalar fixa (`#[repr(u8)]` com codec `u8` para `zbus::wire`).
- Validadores compartilhados (`validate_output_name`, `validate_vibrance`, `CustomModeRequest::validate`) garantem invariantes identicas no daemon, agente KDE, CLI e UI.

### 4.2 Invariante `zbus` (`zruntime`) vs Tokio
- Com `zbus 6.7`, metodos `#[zbus::interface]` executam na thread interna `zruntime` do `zbus`, onde **nao existe reactor Tokio ativo** (`tokio::runtime::Handle::try_current()` retorna erro).
- Consequentemente, qualquer chamada a `tokio::process::Command`, `tokio::spawn`, `tokio::time::{sleep, timeout}` ou `tokio::io::unix::AsyncFd` alcancavel a partir de um metodo D-Bus DEVE usar um `tokio::runtime::Handle` capturado na inicializacao (`#[tokio::main]`) e injetado explicitamente nas estruturas de estado:
  - Em `nvpanel-kde`: `RealKScreenRunner` (`runtime.spawn(...)` para `kscreen-doctor`), `DisplayRollbackManager` (`runtime.spawn(...)` para o timer de 15s), `DebouncedReapplier` (`runtime.spawn(...)` para debounce), `watchers` (`AsyncFd::register` e stream `login1` dentro do runtime Tokio) e `KdeState`.
  - Em `nvpanel-daemon`: `DaemonState` injeta `tokio::runtime::Handle` em `watchdog::schedule_lock_release_on(&handle, ...)` para o timer de 20s do `applying.lock`.
- Estruturas agnosticas de executor (`tokio::sync::Mutex`, `tokio::sync::oneshot`, `std::sync::mpsc`, `std::fs`) permanecem seguras em `zruntime`.

## 5. Layout do Workspace e Dependencias

### 5.1 Crates do workspace
- `crates/nvpanel-core`: tipos de dominio, validadores e contratos D-Bus planos.
- `crates/nvpanel-nvkms`: bindings `bindgen` dos headers MIT `580.196.11`, verificacao estrita de ABI e cliente de controle NVKMS sobre `/dev/nvidia-modeset`.
- `crates/nvpanel-daemon`: daemon privilegiado de tuning GPU, Polkit, watchdog, perfis e leases.
- `crates/nvpanel-kde`: agente de sessao Wayland/KDE (`kscreen-doctor`, rollback 15s e backend `RealNvkmsBackend`).
- `crates/nvpanel-cli`: cliente D-Bus puro (`nvpanel-cli` e `nvpanel-run`).
- `crates/nvpanel-ui`: interface grafica desktop em `iced 0.13` (Fase 3).

### 5.2 Dependencias e ativos vendorizados
- Stack Rust consolidada: `zbus 6.7`, `tokio 1.x` (`full`), `serde 1.0`, `serde_json 1.0`, `toml 0.8`, `thiserror 2.0`, `anyhow 1.0`, `tracing 0.1`, `nvml-wrapper 0.13`, `libloading 0.9`, `libc 0.2`, `bindgen`, `iced 0.13` (reservado para a Fase 3).
- Headers vendorizados em `headers/nvidia-580.196.11/` (subconjunto minimo extraido de `NVIDIA/open-gpu-kernel-modules`, tag `580.196.11`, commit `853787f5371efe9ddcaf02b139e68b5032045d7d`) com metadados em `headers/nvidia-580.196.11/VERSION.txt` e licenca MIT preservada em `LICENSE-NVIDIA-MIT` na raiz do repositorio.
- Referencia de layouts NvAPI MIT preservada com licenca em `LICENSE-LACT` na raiz.
- Unit de usuario em `system/systemd/user/nvpanel-kde.service`.

## 6. Arquitetura do `nvpanel-nvkms` e Trava de ABI

- **Fonte de verdade de ABI**: os headers MIT em `headers/nvidia-580.196.11/` sao processados em tempo de compilacao pelo `bindgen` (`crates/nvpanel-nvkms/build.rs` + `wrapper.h`), gerando layout FFI exato sem depender de `/usr/src` nem de `/tmp`.
- **Trava dupla de versao (userspace + kernel)**:
  1. Antes de abrir `/dev/nvidia-modeset`, `nvpanel-nvkms` le `/proc/driver/nvidia/version` (`parse_nvidia_version_file`) e valida igualdade estrita contra `NVKMS_HEADER_VERSION` (`"580.196.11"`). Divergencias falham imediatamente com `NvkmsError::AbiMismatch`.
  2. Na ioctl `NVKMS_IOCTL_ALLOC_DEVICE`, o campo `request.versionString` e preenchido exclusivamente pela constante compilada `NVKMS_HEADER_VERSION` (`encode_build_version_string()`), nunca copiado de `/proc/driver/nvidia/version`, garantindo que o handshake interno do modulo `nvidia-modeset` tambem rejeite qualquer divergencia com `NVKMS_ALLOC_DEVICE_STATUS_VERSION_MISMATCH`.
- **Transporte e ciclo de vida**:
  - `NVKMS_IOCTL_IOWR = _IOWR('m', 0, struct NvKmsIoctlParams)` (`0xC0106D00` em x86_64 Linux) encapsulando `(cmd, size, address)`.
  - Trait `NvkmsTransport: Send + Sync` isola a syscall `ioctl`, permitindo cobertura unitaria completa via `MockNvkmsTransport` sem tocar no hardware real.
  - Descoberta sem root de `deviceId.rmDeviceId` via `/proc/driver/nvidia/gpus/*/information` (`Device Minor` com `GPU Excluded: No`, fallback `0`), usando `tryInferSliMosaicFromExistingDevice = 1`, `no3d = 1` e `enableConsoleHotplugHandling = 0`.
  - Guard RAII garantindo `NVKMS_IOCTL_FREE_DEVICE` no `Drop` sempre que `AllocDevice` teve sucesso.
- **Mapeamento de conectores e Digital Vibrance**:
  - Enumeracao fiel ao `nvidia-drm`: `QueryDisp` (`validDpys`) + `QueryDpyStaticData` (`connectorHandle`, `mobileInternal`, `dpAddress`) + `QueryConnectorStaticData` (`physicalIndex`, `type`, `typeIndex`) + `QueryConnectorDynamicData` (MST) + `QueryDpyDynamicData` (`connected`), deduplicando conectores fisicos compartilhados (como portas DP++ com protocolos DP/TMDS e DVI-I com VGA/TMDS) pela chave `(physicalIndex, type, mobileInternal, dpAddress)` para gerar nomes DRM/KScreen 1-based exatos (`DP-1`, `DP-2`, `DP-3`, `HDMI-A-1`, `DVI-D-1`, `DVI-I-1`, `eDP-1`, `VGA-1`, `LVDS-1`, `DSI-1`).
  - Controle de `NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE` na faixa `-1024..=1023` (validada tambem contra `GetDpyAttributeValidValues` quando disponivel) e leitura diagnostica opcional de `CURRENT_COLOR_RANGE` e `CURRENT_COLOR_SPACE`.

## 7. Resultados Empiricos Consolidados (Fase 0 - Hardware GTX 1060 6GB / Driver 580.196.11)

- **Locked clocks (`nvidia-smi -lgc`)**: nao suportado na GTX 1060 (Pascal, GP106). `CoreMode::NvmlOffset` cobre apenas Power Limit + Core/Mem Offset; undervolt e trava de frequencia dependem de `NvApiVfCurve`.
- **`mem_clock_vf_offset` (NVML)**: validado empiricamente em P0; `+50` elevou MCLK de `4006 MHz` para `4032 MHz` (`+26 MHz`, ~`0.5x`). Decisao cravada: `GpuProfile.mem_offset_mhz` armazena o valor bruto da API NVML (simetria `get == set`, alinhado ao LACT/`nvidia-settings`), documentando que o delta real em MCLK corresponde a aproximadamente `0.5x` em GDDR5/Pascal.
- **Curva V/F via NvAPI**: leitura validada (`80` pontos de `450.00 mV` a `1243.75 mV`). A NvAPI reporta `GPC2CLK` (`2x`) na Pascal; o leitor normaliza automaticamente para `GPCCLK` nominal (kHz) e expoe `clock_domain_divisor` (`2` para `GPC2CLK`, `1` para `GPCCLK`). **`VF_WRITE_VALIDATED` permanece `false`** ate teste empirico dedicado e autorizacao explicita.
- **`/dev/nvidia-modeset` (`0666`)**: acessivel pelo usuario comum, permitindo executar `nvpanel-nvkms` dentro do agente de sessao `nvpanel-kde` sem elevar privilegios.
- **`nvidia_drm.modeset` e `nvidia_drm.fbdev`**: protegidos em `/sys/module/nvidia_drm/parameters/` (negados para usuario comum), portanto lidos exclusivamente pelo `nvpanel-daemon` e expostos via `SystemDiagnostics`.
- **CVT-RB**: movido para escopo condicional da Fase 4 (ou preview opcional na UI), pois o KWin 6 (`kscreen-doctor addCustomMode.<W>.<H>.<mHz>.<reduced|full>`) ja calcula os timings internamente.

## 8. Roadmap Sincronizado

- **Fase 0 (CONCLUIDA - Incrementos 1 e 2)**: validacao empirica em hardware (GTX 1060 + `580.196.11`), leitor NvAPI normalizado (`GPC2CLK -> GPCCLK`) e contratos planos completos em `nvpanel-core`.
- **Fase 1A (CONCLUIDA - Incremento 3)**: motor interno do `nvpanel-daemon` (`GpuBackend`, `RealGpuBackend`, `HardwareWorkerHandle`, fan curve 1s com histerese, `watchdog`, `ProfileStore`, `LeaseManager`).
- **Fase 1B (CONCLUIDA - Incremento 4)**: servidor System D-Bus `org.nvpanel.Daemon`, Polkit fail-closed (3 acoes), watcher `NameOwnerChanged`, integracao `system/`, migracao da `nvpanel-cli` para cliente D-Bus puro e binario `nvpanel-run`.
- **Fase 2A (CONCLUIDA - Incremento 5 + Hotfixes 5.1 e 5.2)**: contratos de display/cor, agente de sessao `nvpanel-kde` (`kscreen-doctor`, rollback automatico 15s, `ColorController`), subcomando `nvpanel-cli display` e correcao definitiva da invariante `zruntime` vs Tokio tanto no `nvpanel-kde` quanto no `nvpanel-daemon`.
- **Fase 2B (CONCLUIDA - Incremento 6)**: vendorizacao minima dos headers MIT `580.196.11` (`LICENSE-NVIDIA-MIT` + `headers/nvidia-580.196.11/`), implementacao de `nvpanel-nvkms` com `bindgen` e trava estrita de ABI, integracao de `RealNvkmsBackend::probe_or_fallback()` no `nvpanel-kde` e ordenacao numerica dos modos em `nvpanel-cli display list`.
- **Fase 2C (CONCLUIDA - Incremento 7)**: contrato plano `ColorCalibration` em `nvpanel-core`, gerador ICC v2.4 puro em Rust (`icc.rs` com `vcgt` + `IccStore`), persistencia atomica TOML (`color_state.rs`), reaplicacao automatica com debounce pos-suspensao (`login1` `PrepareForSleep(false)`) e pos-DPMS/hotplug (`NETLINK_KOBJECT_UEVENT` via `libc` em `watchers.rs`), metodos `ApplyColorCalibration` e `ReapplySavedColor` no `org.nvpanel.Kde`, e subcomandos `nvpanel-cli display calibrate` e `display reapply-color`.
- **Fase 3 (PROXIMA)**: interface grafica desktop `nvpanel-ui` em `iced 0.13` (dark mode minimalista, alto contraste, cantos retos `border.radius = 0.0`, sem gradientes fortes, sem emojis).
- **Fase 4**: validacao empirica dedicada para habilitar `VF_WRITE_VALIDATED`, recursos condicionais de fallback bootloader/EDID/CVT-RB e empacotamento final (PKGBUILD / systemd).
