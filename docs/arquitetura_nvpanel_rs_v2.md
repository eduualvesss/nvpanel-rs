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
   - Thread dedicada de hardware (`hw/worker.rs`) com fila limitada (`sync_channel(64)`), prioridade do tick termico anti-starvation e cache TTL de `250ms` para leituras (`GetTelemetry`/`GetDiagnostics`/`GetVfCurve`, invalidado em toda mutacao/resume), executando chamadas bloqueantes de NVML (`libnvidia-ml.so.1`) e NvAPI (`libnvidia-api.so.1`) com validacao previa contra limites da VBIOS, rollback atomico em caso de erro parcial e loop de fan curve de 1s com histerese, trava critica em 100% e fail-safe sem tempestade de retries.
   - Leitura de parametros protegidos de kernel (`nvidia_drm.modeset` e `nvidia_drm.fbdev` em `/sys/module/nvidia_drm/parameters/`), inacessiveis para usuario comum, e checagem de char device `0o006` para `/dev/nvidia-modeset`.
   - Protecao anti-bootloop (`watchdog.rs`): flag de kernel `nvpanel.safe=1`, arquivo `/var/lib/nvpanel/applying.lock` criado com `create_new(true)` antes de aplicar perfil (incluindo `AcquireLease`) e coordenado por geracao monotonica (`ApplyLockCoordinator`) que cancela o timer anterior antes de remover o lock apos janela de estabilizacao de 20s, perfil exclusivo de boot `/etc/nvpanel/boot.toml` (validado contra VBIOS e `VF_WRITE_VALIDATED` em `SetBootProfile`) e `ExecStopPost=/usr/bin/nvpanel-daemon --reset` que preserva `applying.lock` quando `SERVICE_RESULT` indica termino anormal (`signal`, `core-dump`, `oom-kill`, `exit-code`).
   - `ProfileStore` (`/etc/nvpanel/profiles/`) com validacao completa (`GpuProfile::validate`), verificacao de consistencia `profile.name == name`, protecao contra path traversal e escrita atomica com `create_new(true)`.
   - `LeaseManager` com pilha de leases temporarios por aplicacao, PID real do remetente resolvido no barramento via `GetConnectionUnixProcessID`, rollback transacional em `ReleaseLease` e watchers resilientes com reconexao por backoff (`watchers.rs`): `NameOwnerChanged` (resiliente a `SIGKILL`) e `org.freedesktop.login1.Manager::PrepareForSleep(false)` (reaplicacao pos-suspensao com reescrita forcada da fan curve).

2. **`nvpanel-kde` (usuario comum, `systemd --user`)**
   - Unit de sessao em `system/systemd/user/nvpanel-kde.service`.
   - Expoe o servico Session D-Bus `org.nvpanel.Kde` em `/org/nvpanel/Kde`, com `color_lock` serializando mutacoes de cor (`SetVibrance` via `spawn_blocking`, `ReapplySavedColor`, `ApplyColorCalibration`, `SetIccProfile`).
   - Ponte segura para `kscreen-doctor` (`kscreen.rs`) usando `execve` direto (sem shell), timeout de `10s` com `kill_on_drop(true)`, limpeza de sequencias ANSI antes do parse JSON, conversao para mHz e validacao estrita de nomes de saida (primeiro byte alfanumerico), IDs de modo e caminhos ICC (absoluto, arquivo regular nao-symlink, `.icc`/`.icm`, bloqueando `..`, `\0`, `\n` e aspas).
   - Gerenciador de rollback automatico de display (`rollback.rs`): no maximo 1 transacao pendente por vez, token unico de confirmacao, timeout padrao de 15s e reversao imediata tanto sob comando explicito quanto em `SIGTERM`/`SIGINT`.
   - Gerador leve de perfis ICC v2.4 em Rust puro (`icc.rs`): gera perfis RGB Display D50 com matriz sRGB Bradford, curvas EOTF sRGB (`rTRC`/`gTRC`/`bTRC`) e tabela `vcgt` (3 canais x 256 entradas u16 big-endian) aplicando brilho, contraste e gama por canal R/G/B, com gravacao atomica exclusivamente em diretorios privados do usuario (`$XDG_DATA_HOME` -> `$HOME/.local/share` -> `$XDG_RUNTIME_DIR`, fail-closed sem fallback em `/tmp`).
   - Controle nativo de Digital Vibrance (`color.rs`) via `nvpanel-nvkms` diretamente sobre `/dev/nvidia-modeset` (permissao `0666`, sem root), encapsulado em `RealNvkmsBackend::probe_or_fallback()` usando `NvkmsClient::probe_and_open()` em passagem unica e leitura em lote `get_all_vibrances()`, com degradacao segura sem panico caso a ABI do driver divirja ou o dispositivo nao esteja acessivel.
   - Persistencia TOML privada por saida (`$XDG_CONFIG_HOME` -> `$HOME/.config` -> `$XDG_RUNTIME_DIR`, fail-closed sem `/tmp`, `color_state.rs`) com erro explicito `ReapplyFailed` em falha total e reaplicacao automatica com debounce (`DebouncedReapplier`, 800ms) acionada por watchers resilientes em background (`watchers.rs`): netlink `NETLINK_KOBJECT_UEVENT` em Rust puro via `libc` (`SUBSYSTEM=drm` com recuperacao de `ENOBUFS`) e System D-Bus `org.freedesktop.login1.Manager::PrepareForSleep(false)` com loop de reconexao por backoff exponencial (1s..30s), ambos com degradacao segura e cancelamento limpo em `SIGTERM`/`SIGINT`.

3. **`nvpanel-ui` (`iced 0.13`) e `nvpanel-cli` / `nvpanel-run` (usuario comum)**
   - Nunca executam como root (`nvpanel-ui` verifica `/proc/self/status` no startup via `is_effective_root_status` e encerra se UID/EUID for `0`) e nunca acessam NVML, NvAPI ou `/dev/nvidia-modeset` diretamente.
   - `nvpanel-ui` depende apenas de `nvpanel-core` (alem de `iced 0.13`, `tokio`, `zbus`, `tracing` e `tracing-subscriber`), reutiliza conexoes D-Bus cacheadas (invalidadas em erro/timeout), evita corridas de estado via `daemon_epoch`, `pending_sync_in_flight` e `vibrance_revision`, e degrada de forma independente quando `org.nvpanel.Daemon` ou `org.nvpanel.Kde` estiver offline.
   - `nvpanel-run` adquire o lease no daemon antes de `Command::spawn` (liberando-o imediatamente se o `spawn` falhar) e `nvpanel-cli` formata erros `ServiceUnknown` com dicas acionaveis de servico systemd.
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
- Enums de dominio (`CoreMode`, `FanMode`, `TimingStandard` e `ColorProfileTarget`) usam representacao escalar fixa (`#[repr(u8)]` com assinatura D-Bus `y`). Para `CoreMode` e `FanMode`, a serializacao adapta-se via `is_human_readable()` (nomes legiveis em TOML e `u8` puro na fronteira binaria `zbus::wire`).
- Validadores compartilhados (`validate_output_name` exigindo primeiro byte alfanumerico ASCII, `validate_profile_name`, `GpuProfile::validate` imposto em `from_toml_str`, `validate_vibrance`, `CustomModeRequest::validate`, `ColorCalibration::validate`) garantem invariantes identicas no daemon, agente KDE, CLI e UI.

### 4.2 Invariante `zbus` (`zruntime`) vs Tokio
- Com `zbus 6.7`, metodos `#[zbus::interface]` executam na thread interna `zruntime` do `zbus`, onde **nao existe reactor Tokio ativo** (`tokio::runtime::Handle::try_current()` retorna erro).
- Consequentemente, qualquer chamada a `tokio::process::Command`, `tokio::spawn`, `tokio::time::{sleep, timeout}` ou `tokio::io::unix::AsyncFd` alcancavel a partir de um metodo D-Bus DEVE usar um `tokio::runtime::Handle` capturado na inicializacao (`#[tokio::main]`) e injetado explicitamente nas estruturas de estado:
  - Em `nvpanel-kde`: `RealKScreenRunner` (`runtime.spawn(...)` com `timeout` e `kill_on_drop(true)` para `kscreen-doctor`), `DisplayRollbackManager` (`runtime.spawn(...)` para o timer de 15s), `DebouncedReapplier` (`runtime.spawn(...)` para debounce), `watchers` (`AsyncFd::register` e stream `login1` dentro do runtime Tokio) e `KdeState` (`runtime.spawn_blocking(...)` em `set_vibrance`).
  - Em `nvpanel-daemon`: `DaemonState` injeta `tokio::runtime::Handle` em `ApplyLockCoordinator` (`watchdog.rs`) para o timer geracional de 20s do `applying.lock`.
- Estruturas agnosticas de executor (`tokio::sync::Mutex`, `tokio::sync::oneshot`, `std::sync::mpsc`, `std::fs`) permanecem seguras em `zruntime`.
- A invariante e validada continuamente em CI local (`scripts/ci-check.sh`) por lint estatico em `crates/*/src/dbus_service.rs` e nos modulos alcancaveis via D-Bus (`watchdog.rs`, `kscreen.rs`, `rollback.rs`, `color_state.rs`), alem de testes de integracao reais com `dbus-daemon` privado efemero em `nvpanel-kde` e `nvpanel-daemon`.

## 5. Layout do Workspace e Dependencias

### 5.1 Crates do workspace
- `crates/nvpanel-core`: tipos de dominio, validadores e contratos D-Bus planos.
- `crates/nvpanel-nvkms`: bindings `bindgen` dos headers MIT `580.196.11`, verificacao estrita de ABI e cliente de controle NVKMS sobre `/dev/nvidia-modeset`.
- `crates/nvpanel-daemon`: daemon privilegiado de tuning GPU, Polkit, watchdog, perfis e leases.
- `crates/nvpanel-kde`: agente de sessao Wayland/KDE (`kscreen-doctor`, rollback 15s e backend `RealNvkmsBackend`).
- `crates/nvpanel-cli`: cliente D-Bus puro (`nvpanel-cli` e `nvpanel-run`).
- `crates/nvpanel-ui`: interface grafica desktop em `iced 0.13` (dark mode flat, cantos retos `border.radius = 0.0`, contraste WCAG AA >= 4.5:1, degradacao independente Daemon/KDE, todas as 5 abas entregues na Fase 3A + 3B: `Visao Geral`, `Display e Cor`, `Performance`, `Perfis e Jogos` e `Diagnostico`, com graficos vetoriais flat em `iced::widget::canvas` e `clipboard::write`).

### 5.2 Dependencias e ativos vendorizados
- Stack Rust consolidada: `zbus 6.7`, `tokio 1.x` (`full`), `serde 1.0`, `serde_json 1.0`, `toml 0.8`, `thiserror 2.0`, `anyhow 1.0`, `tracing 0.1`, `nvml-wrapper 0.13`, `libloading 0.9`, `libc 0.2`, `bindgen`, `iced 0.13` em uso desde a Fase 3A (`0.13.1`, features `canvas` e `tokio`).
- Headers vendorizados em `headers/nvidia-580.196.11/` (subconjunto minimo extraido de `NVIDIA/open-gpu-kernel-modules`, tag `580.196.11`, commit `853787f5371efe9ddcaf02b139e68b5032045d7d`) com metadados em `headers/nvidia-580.196.11/VERSION.txt` e licenca MIT preservada em `LICENSE-NVIDIA-MIT` na raiz do repositorio. Script utilitario de atualizacao disponivel em `scripts/revendor-nvidia-headers.sh`.
- Gate de CI local consolidado em `scripts/ci-check.sh` (5 etapas: lint `zruntime`, verificacao de isolamento de linkagem em `nvpanel-ui`/`nvpanel-cli`, validacao estatica de scripts/`PKGBUILD`/`.install`/`.desktop`/`.svg`, `cargo clippy --workspace --all-targets -- -D warnings` e `cargo test --workspace --no-fail-fast`).
- Referencia de layouts NvAPI MIT preservada com licenca em `LICENSE-LACT` na raiz e licenca principal do projeto em `LICENSE` (MIT).
- Unit de usuario em `system/systemd/user/nvpanel-kde.service`, entrada desktop em `system/applications/nvpanel.desktop`, icone vetorial flat em `system/icons/nvpanel.svg` e empacotamento Arch Linux/CachyOS em `packaging/arch/PKGBUILD` + `packaging/arch/nvpanel-rs.install`.

## 6. Modelo de Ameaca

1. **Isolamento de processos e nao execucao como root**:
   - `nvpanel-ui` e `nvpanel-cli` / `nvpanel-run` nunca elevam privilegios nem linkam contra `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-nvkms`, `nvml-wrapper`, `libloading` ou `libc` (verificado automaticamente em `scripts/ci-check.sh`).
   - `nvpanel-ui` inspeciona `/proc/self/status` no startup (`is_effective_root_status`) e aborta sem abrir janela caso o UID real ou efetivo seja `0`.
   - Toda chamada D-Bus da UI reutiliza conexoes cacheadas com invalidacao em erro e timeout explicito (`5s` leitura / `15s` escrita) para impedir travamento de interface quando um servico estiver congestionado ou indisponivel.
2. **Autorizacao Polkit fail-closed (3 acoes) e politica D-Bus restritiva**:
   - Todos os metodos mutaveis de `org.nvpanel.Daemon` consultam `org.freedesktop.PolicyKit1.Authority` com `allow_any=no` e `allow_inactive=no`; qualquer indisponibilidade do `polkitd` nega a operacao.
   - `system/dbus/org.nvpanel.Daemon.conf` permite apenas chamadas com `send_interface` explicito (`org.nvpanel.Daemon`, `org.freedesktop.DBus.Introspectable`, `org.freedesktop.DBus.Peer`, `org.freedesktop.DBus.Properties`), sem regra generica de destino.
   - `apply-profile` e `manage-profiles` exigem `auth_admin_keep` para criar, alterar ou aplicar configuracoes arbitrarias de tuning.
3. **Superficie e mitigacoes de `acquire-lease` (`allow_active=yes`)**:
   - Como jogos e lancadores (`nvpanel-run`) precisam adquirir leases sem prompt interativo de senha, `acquire-lease` usa `allow_active=yes` exclusivamente para sessoes locais ativas.
   - Mitigacao de escalacao de parametros e spoofing de PID: o metodo aceita apenas `profile_name` ja persistido em `/etc/nvpanel/profiles/` por um administrador, rejeitando path traversal (`..`, `/`, `\0`), nomes inexistentes ou divergencia `profile.name != name`, e resolve o PID real do remetente no barramento via `GetConnectionUnixProcessID` (ignorando o PID fornecido pelo cliente).
   - Revalidacao live de VBIOS e protecao anti-bootloop: na aquisicao do lease, o daemon revalida o perfil carregado contra os limites reais atuais da VBIOS (`power_min_mw..=power_max_mw`, `locked_clocks_supported`, `VF_WRITE_VALIDATED` e curva de ventoinhas) e protege a aplicacao no hardware com `applying.lock` gerenciado por `ApplyLockCoordinator` antes de empilhar ou mutar hardware.
   - Protecao contra DoS na pilha de leases: `LeaseManager` impoe limites defensivos (`16` leases por dono D-Bus e `64` leases globais, retornando `LimitsExceeded`), `ReleaseLease` executa rollback transacional se a restauracao de hardware falhar e o watcher `NameOwnerChanged` (com reconexao por backoff) limpa leases imediatamente em caso de `SIGKILL` ou desconexao abrupta.
4. **Exposicao local de `/dev/nvidia-modeset` (`0666`) e protecao de ABI**:
   - O dispositivo `/dev/nvidia-modeset` e `0666` no host, expondo ioctls de display a usuarios locais. O `nvpanel-kde` limita seu uso a consultas de display e escrita restrita ao atributo `DIGITAL_VIBRANCE` (`-1024..=1023`, exigindo `NV_KMS_ATTRIBUTE_TYPE_RANGE` antes de escrever).
   - A trava dupla de ABI (comparacao estrita de `/proc/driver/nvidia/version` contra `NVKMS_HEADER_VERSION` antes de `open()` + envio exclusivo da constante compilada em `AllocDevice::versionString`) impede corrupcao silenciosa de memoria por divergencia de layout de struct apos atualizacao do driver.
5. **Validacao de caminhos ICC, diretorios privados, nomes de saida e execucao sem shell**:
   - `KScreenBridge` e `IccStore` validam nomes de saida (`[a-zA-Z0-9_-]`, 1..=32 bytes, primeiro byte alfanumerico ASCII), bloqueiam path traversal (`..`, `\0`, `\n`, `\r`, aspas), exigem caminho absoluto, extensao `.icc`/`.icm` e arquivo regular nao-symlink (`symlink_metadata`), nunca recorrem a `/tmp` para persistencia privada e invocam `kscreen-doctor` exclusivamente via `execve` (sem shell) com timeout de `10s` e `kill_on_drop(true)`.
6. **Seguranca termica, anti-starvation e anti-bootloop no daemon**:
   - A thread de hardware usa fila limitada (`sync_channel(64)`), prioriza o tick termico de 1s antes de drenar novos comandos e combina cache TTL de `250ms` para impedir starvation do loop de ventoinha por rajadas D-Bus.
   - No loop de fan curve (1s), 3 falhas consecutivas na leitura de temperatura acionam fail-safe explicito (forcar ventoinhas para `100%`, com fallback unico para `set_fan_auto` caso a escrita manual falhe, evitando tempestade de retries a cada 1s), retomando a curva automaticamente ao restaurar leituras validas.
   - `applying.lock` orfao de boot anterior (ou preservado por `ExecStopPost --reset` quando `SERVICE_RESULT` indica crash de userspace) ativa `safe_mode_active = true` antes de carregar `boot.toml` (arquivando evidencia em `applying.lock.crashed`), e `boot.toml` ausente ou corrompido faz fallback seguro para stock sem panico.

## 7. Arquitetura do `nvpanel-nvkms` e Trava de ABI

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
  - Enumeracao fiel ao `nvidia-drm`: `QueryDisp` (`validDpys`) + `QueryDpyStaticData` (`connectorHandle`, `mobileInternal`, `dpAddress`) + `QueryConnectorStaticData` (`physicalIndex`, `type`, `typeIndex`) + `QueryConnectorDynamicData` (MST) + `QueryDpyDynamicData` (`connected`), tolerando falha individual de `dpy_id` com skip diagnostico, compartilhando contadores DRM entre multiplas GPUs e deduplicando conectores fisicos compartilhados (como portas DP++ com protocolos DP/TMDS e DVI-I com VGA/TMDS) pela chave `(physicalIndex, type, mobileInternal, dpAddress)` para gerar nomes DRM/KScreen 1-based exatos (`DP-1`, `DP-2`, `DP-3`, `HDMI-A-1`, `DVI-D-1`, `DVI-I-1`, `eDP-1`, `VGA-1`, `LVDS-1`, `DSI-1`).
  - Controle de `NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE` na faixa `-1024..=1023` (validada contra `GetDpyAttributeValidValues` exigindo `NV_KMS_ATTRIBUTE_TYPE_RANGE` antes de escrever), `NvkmsClient::probe_and_open()` em passagem unica e leitura diagnostica opcional de `CURRENT_COLOR_RANGE` e `CURRENT_COLOR_SPACE`.

## 8. Resultados Empiricos Consolidados (Fase 0 - Hardware GTX 1060 6GB / Driver 580.196.11)

- **Locked clocks (`nvidia-smi -lgc`)**: nao suportado na GTX 1060 (Pascal, GP106). `CoreMode::NvmlOffset` cobre apenas Power Limit + Core/Mem Offset; undervolt e trava de frequencia dependem de `NvApiVfCurve`.
- **`mem_clock_vf_offset` (NVML)**: validado empiricamente em P0; `+50` elevou MCLK de `4006 MHz` para `4032 MHz` (`+26 MHz`, ~`0.5x`). Decisao cravada: `GpuProfile.mem_offset_mhz` armazena o valor bruto da API NVML (simetria `get == set`, alinhado ao LACT/`nvidia-settings`), documentando que o delta real em MCLK corresponde a aproximadamente `0.5x` em GDDR5/Pascal.
- **Curva V/F via NvAPI**: leitura validada (`80` pontos de `450.00 mV` a `1243.75 mV`). A NvAPI reporta `GPC2CLK` (`2x`) na Pascal; o leitor normaliza automaticamente para `GPCCLK` nominal (kHz) e expoe `clock_domain_divisor` (`2` para `GPC2CLK`, `1` para `GPCCLK`). **`VF_WRITE_VALIDATED` permanece `false`** ate teste empirico dedicado e autorizacao explicita.
- **`/dev/nvidia-modeset` (`0666`)**: acessivel pelo usuario comum, permitindo executar `nvpanel-nvkms` dentro do agente de sessao `nvpanel-kde` sem elevar privilegios.
- **`nvidia_drm.modeset` e `nvidia_drm.fbdev`**: protegidos em `/sys/module/nvidia_drm/parameters/` (negados para usuario comum), portanto lidos exclusivamente pelo `nvpanel-daemon` e expostos via `SystemDiagnostics`.
- **CVT-RB**: movido para escopo condicional da Fase 4 (ou preview opcional na UI), pois o KWin 6 (`kscreen-doctor addCustomMode.<W>.<H>.<mHz>.<reduced|full>`) ja calcula os timings internamente.
- **Validacoes empiricas manuais pendentes em hardware real**:
  - **P1-1 (`vcgt` no KWin 6)**: a integridade estrutural ICC v2.4 e a monotonia `vcgt` estao cobertas por parser independente em testes automatizados, mas a confirmacao visual da aplicacao de `vcgt` pelo compositor KWin 6 aguarda checagem empirica manual em monitor real.
  - **P1-2 (resume pos-suspensao no `nvpanel-daemon`)**: o watcher `org.freedesktop.login1.Manager::PrepareForSleep(false)` com reaplicacao do perfil efetivo e reescrita forcada da fan curve esta implementado e coberto por testes automatizados, restando apenas a confirmacao empirica manual em hardware real apos `S3`/`s2idle`.

## 9. Roadmap Sincronizado

- **Fase 0 (CONCLUIDA - Incrementos 1 e 2)**: validacao empirica em hardware (GTX 1060 + `580.196.11`), leitor NvAPI normalizado (`GPC2CLK -> GPCCLK`) e contratos planos completos em `nvpanel-core`.
- **Fase 1A (CONCLUIDA - Incremento 3)**: motor interno do `nvpanel-daemon` (`GpuBackend`, `RealGpuBackend`, `HardwareWorkerHandle`, fan curve 1s com histerese, `watchdog`, `ProfileStore`, `LeaseManager`).
- **Fase 1B (CONCLUIDA - Incremento 4)**: servidor System D-Bus `org.nvpanel.Daemon`, Polkit fail-closed (3 acoes), watcher `NameOwnerChanged`, integracao `system/`, migracao da `nvpanel-cli` para cliente D-Bus puro e binario `nvpanel-run`.
- **Fase 2A (CONCLUIDA - Incremento 5 + Hotfixes 5.1 e 5.2)**: contratos de display/cor, agente de sessao `nvpanel-kde` (`kscreen-doctor`, rollback automatico 15s, `ColorController`), subcomando `nvpanel-cli display` e correcao definitiva da invariante `zruntime` vs Tokio tanto no `nvpanel-kde` quanto no `nvpanel-daemon`.
- **Fase 2B (CONCLUIDA - Incremento 6)**: vendorizacao minima dos headers MIT `580.196.11` (`LICENSE-NVIDIA-MIT` + `headers/nvidia-580.196.11/`), implementacao de `nvpanel-nvkms` com `bindgen` e trava estrita de ABI, integracao de `RealNvkmsBackend::probe_or_fallback()` no `nvpanel-kde` e ordenacao numerica dos modos em `nvpanel-cli display list`.
- **Fase 2C (CONCLUIDA - Incremento 7)**: contrato plano `ColorCalibration` em `nvpanel-core`, gerador ICC v2.4 puro em Rust (`icc.rs` com `vcgt` + `IccStore`), persistencia atomica TOML (`color_state.rs`), reaplicacao automatica com debounce pos-suspensao (`login1` `PrepareForSleep(false)`) e pos-DPMS/hotplug (`NETLINK_KOBJECT_UEVENT` via `libc` em `watchers.rs`), metodos `ApplyColorCalibration` e `ReapplySavedColor` no `org.nvpanel.Kde`, e subcomandos `nvpanel-cli display calibrate` e `display reapply-color`.
- **Fase 3A + Hardening 8.1 e 8.2 (CONCLUIDA - Incrementos 8, 8.1 e 8.2)**: fix cirurgico de limpeza de `iccprofile.` / `hdrIccProfile.` no reset de cor em `nvpanel-kde`, fundacao da interface grafica `nvpanel-ui` em `iced 0.13.1`, fechamento do teste de reset ICC, correcao do codec binario `u8` de `CoreMode`/`FanMode` detectada por testes de integracao D-Bus privado real (`zruntime`), hardening de ICC/fan fail-safe/watchdog/leases/NVKMS ABI/UI, remediacao completa da auditoria `FULL-REVIEW.md` (CR-01/02, WR-01..20 e IN selecionados: anti-starvation termico, `SERVICE_RESULT`, PID real via D-Bus, `ApplyLockCoordinator`, `PrepareForSleep` no daemon, `color_lock`, timeout `kscreen-doctor`, `nvpanel-run` lease-before-spawn e cache de conexoes na UI), `repository.workspace = true` (0 warnings totais) e gate local expandido `scripts/ci-check.sh`.
- **Fase 3B (CONCLUIDA - Incremento 9 + Gate Pre-Fase 4)**: `views/placeholders.rs` removido; implementadas as abas `Performance` (`Power Limit` W/mW contra VBIOS, `Stock`/`NvmlOffset`, `Auto`/`Manual`/`Curve`, canvas flat de curva de fan e curva V/F somente leitura com `VF_WRITE_VALIDATED=false`), `Perfis e Jogos` (CRUD de perfis com exclusao em 2 passos, perfil de boot, pilha de leases ativos e comandos `nvpanel-run --profile ...` copiaveis) e `Diagnostico` (status D-Bus, watchdog, DRM, ABI NVKMS, capacidades VBIOS, telemetria, saidas e `build_diagnostics_report` copiavel), mantendo `168 passed / 0 failed / 1 ignored` e `0 warnings`.
- **Fase 4 (Incremento 10 - Escopo Automatizavel CONCLUIDO)**: calculadora deterministica CVT 1.2 / CVT-RB (`nvpanel-core/src/cvt.rs`, preview em `views/display.rs`, `nvpanel-cli cvt`), parser `parse_hz_to_mhz` centralizado em `nvpanel-core`, guia somente leitura de recuperacao de bootloader (`nvpanel-core/src/recovery.rs`, card copiavel em `views/diagnostics.rs`, `nvpanel-cli recovery-guide`), sonda somente leitura NvAPI (`#[ignore]` em `nvapi.rs`, `VF_WRITE_VALIDATED = false`), `LICENSE` raiz, `system/applications/nvpanel.desktop`, `system/icons/nvpanel.svg`, `packaging/arch/PKGBUILD` + `nvpanel-rs.install`, gate de 5 etapas em `scripts/ci-check.sh` e runbook `docs/VALIDACAO_EMPIRICA_FASE4.md` (`178 passed / 0 failed / 2 ignored`, `0 warnings`). Validacoes presenciais em hardware real documentadas no runbook: `P1-1` (`vcgt` no KWin 6), `P1-2` (resume pos-suspensao `S3`/`s2idle`) e `P1-3` (escrita V/F dedicada na GTX 1060).
- **Certificacao Final E2E Automatizada (CONCLUIDA)**: suites E2E em `dbus-daemon` privado (`system` e `session`), wire Polkit/`login1`/`NameOwnerChanged`, testes de subprocesso (`nvpanel-cli`, `nvpanel-run`, `nvpanel-daemon --reset` seguro para nao-root), injecao de endereco D-Bus nos watchers `login1` e `IpcClient`, paridade estatica D-Bus (`15/15` Daemon, `11/12` KDE), otimizacoes medidas em `views/charts.rs` e `DaemonState::get_telemetry`, e `240 passed / 0 failed / 2 ignored` (242 totais) em debug e release com `0 warnings`.
- **Varredura de Arquivos, Auditoria Profunda e Testes de Concorrencia (CONCLUIDA - `2026-12-20_1510`)**: remocao das dependencias mortas `serde`/`toml` de `nvpanel-daemon`, endurecimento fail-closed de `is_effective_root_status` em `nvpanel-ui`, validacao XDG absoluta sem `..` em `icc.rs`/`color_state.rs`, `validate_output_name` em `nvpanel-nvkms`, `char::is_control` em `kscreen.rs`, guarda `is_finite()` em `CalibrationForm`, limite `>= u64::MAX as f64` em `cvt.rs`, limpeza de `.tmp` em falhas de `write_all`/`sync_all` (`profiles.rs`/`watchdog.rs`), comentario `SAFETY`/`.get()` em `nvapi.rs` e cast `u32::try_from` em `dbus_service.rs`. Fechamento das 3 funcoes `PARCIAL` (`658 COBERTA_POR_INSPECAO`, `59 HARDWARE_SO_ONLY`, `0 PARCIAL` em `docs/alteracoes/inventario-cobertura-funcoes.csv`), novos testes concorrentes/adversariais (`249 passed / 0 failed / 2 ignored` - 251 totais em debug e release, `0 warnings`, 3 rodadas anti-flake em `--release` verdes). Unica ressalva de ferramenta: `cargo-llvm-cov` ausente (`NAO VERIFICAVEL`).
