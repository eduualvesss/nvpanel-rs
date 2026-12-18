# Contexto do Projeto: nvpanel-rs

## Visão Geral
- **Projeto**: `nvpanel-rs`, central nativa open-source em Rust (Stable, Edition 2021) para Wayland no KDE Plasma 6, unificando tuning de GPU, cor nativa (Digital Vibrance + ICC), gerenciamento de display e perfis por jogo (`nvpanel-run`).

## Arquitetura e Privilégios
- **Isolamento estrito**: `nvpanel-ui` (`iced 0.13`) nunca roda como root.
- **`nvpanel-daemon` (root, `systemd`)**:
  - System D-Bus `org.nvpanel.Daemon` com verificação Polkit (`org.freedesktop.PolicyKit1.Authority`) em todos os métodos mutáveis.
  - Thread dedicada para chamadas bloqueantes de NVML/NvAPI.
  - Validação prévia com rollback atômico.
  - Fan curve com ciclo de 1s, histerese e trava crítica em 100%.
  - `ExecStopPost --reset`.
  - Watchdog anti-bootloop: `/var/lib/nvpanel/applying.lock` (removido após 20s), flag de kernel `nvpanel.safe=1` e perfil de boot exclusivo em `/etc/nvpanel/boot.toml`.
- **`nvpanel-kde` (sessão do usuário, `systemd --user`)**:
  - Session D-Bus `org.nvpanel.Kde`.
  - Ponte `kscreen-doctor`, perfis ICC, rollback de vídeo de 15s e `nvpanel-nvkms`.
- **`nvpanel-core`**:
  - Contratos D-Bus planos compatíveis com `zvariant::Type` (sem `Option<T>` e sem enums heterogêneos na fronteira IPC).

## Hardware e Ambiente Validados (Fase 0 — CONCLUÍDA)
- **OS**: CachyOS (`linux-cachyos-lts`), KDE Plasma 6 (Wayland), Fish shell.
- **GPU**: NVIDIA GeForce GTX 1060 6GB (Pascal, GP106, PCI `00000000:03:00.0`), driver `580.196.11` (GCC `16.2.1`).
- **Bibliotecas confirmadas no sistema**: `/usr/lib/libnvidia-ml.so.1` e `/usr/lib/libnvidia-api.so.1`.
- **VBIOS real (lida via NVML)**:
  - Power Limit padrão: `120.0 W` (faixa `60.0 W .. 140.0 W`).
  - Ventoinhas: `1` ventoinha (`Fan #0`).
  - Clock P0 de VRAM: `4006 MHz`.
  - Offsets disponíveis: `gpc_clock_vf_offset` e `mem_clock_vf_offset`.
- **Validação empírica NvAPI V/F (leitura validada)**:
  - `80` pontos V/F válidos na faixa de tensão `450.00 mV` a `1243.75 mV`.
  - Confirmado que na Pascal (GP106) a NvAPI reporta `GPC2CLK` (fator **2x** sobre `GPCCLK` nominal: `278..3822 MHz` corresponde a `139..1911 MHz`; cruzamento exato com `nvidia-smi` em P0: `873 MHz` == ponto `idx 15` `1746.0 MHz / 2`).
  - O leitor NvAPI normaliza os pontos retornados para `GPCCLK` nominal (kHz) e expõe `clock_domain_divisor` (`2` para `GPC2CLK`, `1` para `GPCCLK`).
- **Validação empírica `mem_clock_vf_offset` (em P0 com sleep de 400ms)**:
  - `+50` na API NVML elevou o clock de memória de `4006 MHz` para `4032 MHz` (`+26 MHz`, razão `0.52x` pela quantização do PLL).
  - **Decisão registrada**: `GpuProfile.mem_offset_mhz` armazena o valor exato da API NVML (convenção de taxa efetiva, alinhada ao LACT/`nvidia-settings`, preservando simetria `get == set`), com delta real em MCLK equivalente a `~0.5x` na GDDR5/Pascal.

## Decisões Arquiteturais Travadas (Fase 0)
- **`/dev/nvidia-modeset`**: permissão `crw-rw-rw-` (`0666`); `nvpanel-nvkms` roda no `nvpanel-kde` (sem root), com trava estrita de ABI contra a versão do driver `580xx`.
- **`nvidia_drm.modeset=Y` e `fbdev=Y`**: ambos em `/sys/module/nvidia_drm/parameters/` retornam `Permission denied` para usuário comum; o diagnóstico lê esses parâmetros via método D-Bus somente leitura no `nvpanel-daemon`.
- **Locked clocks (`nvidia-smi -lgc`)**: não suportado na GTX 1060. `CoreMode::NvmlOffset` fica restrito a Power Limit + Core/Mem Offset; undervolt e trava de frequência dependem do backend `NvApiVfCurve` (layouts MIT adaptados do LACT em `.ref/lact_nvapi.rs`: `Info` 6.188 bytes, `Status` 88.844 bytes no heap via `Box::new_zeroed()`, `Control` 9.248 bytes, `_lib: Library` como último campo, `Send` sem `Sync`). **`VF_WRITE_VALIDATED` continua `false`** até validação empírica dedicada posterior.
- **`kscreen-doctor` (saída `DP-1`, `1920x1080@180.00*`)**:
  - `addCustomMode.<W>.<H>.<mHz>.<reduced|full>` e `removeCustomMode.<idx>` validados.
  - Sintaxe ICC confirmada: `output.<SAIDA>.iccprofile."<PATH>"` + `colorProfileSource.ICC` (SDR) e `hdrIccProfile` + `hdrColorProfileSource` (HDR).
  - `/usr/share/color/icc` não tem perfis pré-instalados.

## Crates e Stack Atual
- **Workspace com 6 crates**: `nvpanel-core`, `nvpanel-nvkms`, `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-ui`, `nvpanel-cli`.
- **Dependências resolvidas**: `zbus 6.7`, `nvml-wrapper 0.13`, `libloading 0.9`, `tokio 1.54`, `iced 0.13`, `serde 1.0`, `serde_json 1.0`, `toml 0.8`.
- **Referências**: `LICENSE-LACT` (MIT) na raiz e `.ref/lact_nvapi.rs` disponível localmente (ignorado no Git).

## Próximos Passos Imediatos
1. **Fase 0 — CONCLUÍDA (Incrementos 1 e 2 finalizados)**:
   - Leitor NvAPI somente leitura com normalização automática `GPC2CLK -> GPCCLK` e exposição de `clock_domain_divisor` em `crates/nvpanel-daemon/src/hw/nvapi.rs`.
   - Contratos completos de `nvpanel-core` finalizados (`dbus`, `GpuTelemetry`, `SystemDiagnostics`, `LeaseInfo`, `FanCurveConfig::interpolate`, serialização TOML de `GpuProfile`, `GpuProfile::stock_default`, e suíte de testes unitários).
   - `nvpanel-cli probe --vf-curve` atualizado para exibir o divisor detectado e frequências normalizadas.
2. **Fase 1 — CONCLUÍDA (Incrementos 3 e 4 finalizados)**:
   - **Fase 1A (Incremento 3 — Motor Interno do `nvpanel-daemon`)**:
     - `SystemDiagnostics` expandido em `nvpanel-core` com `drm_modeset`, `drm_fbdev`, `safe_mode_active` e `safe_mode_reason` (planos, sem `Option<T>`).
     - Camada `hw/` em `nvpanel-daemon`: `GpuBackend` + `HwError` (`backend.rs`), `RealGpuBackend` integrando NVML + `Option<NvApi>` + `read_sysfs_bool` (`nvml.rs`), e `HardwareWorkerHandle` (`Send + Sync`, thread dedicada com rollback atômico, travas `VF_WRITE_VALIDATED`/`locked_clocks_supported`/VBIOS e loop de fan curve de 1s com histerese em `worker.rs`).
     - Implementados `watchdog.rs` (`nvpanel.safe=1`, `applying.lock` atômico e liberação após 20s), `profiles.rs` (`ProfileStore` com bloqueio de path traversal e escrita atômica) e `leases.rs` (`LeaseManager` com pilha de leases e limpeza por `owner_bus_name`).
   - **Fase 1B (Incremento 4 — Servidor D-Bus, Polkit, Integração de Sistema e Migração da CLI)**:
     - Autorização Polkit fail-closed (`polkit.rs`) consultando `org.freedesktop.PolicyKit1.Authority` com ações `apply-profile`, `manage-profiles` e `acquire-lease`.
     - Serviço System D-Bus `org.nvpanel.Daemon` (`/org/nvpanel/Daemon`) em `dbus_service.rs`, validação Polkit em todos os 8 métodos mutáveis, 7 métodos somente leitura e watcher `NameOwnerChanged` para liberação automática de leases após `SIGKILL`.
     - Binário `nvpanel-daemon` em `src/main.rs` com suporte a `--reset` (`ExecStopPost`), fluxo de boot seguro (`boot.toml` + watchdog `applying.lock`) e encerramento limpo em `SIGTERM`/`SIGINT`.
     - Arquivos de integração de sistema criados em `system/systemd/nvpanel-daemon.service`, `system/dbus/org.nvpanel.Daemon.conf`, `system/polkit/org.nvpanel.daemon.policy` e `system/udev/99-nvpanel.rules`.
     - `nvpanel-cli` migrado para cliente D-Bus puro (removidas dependências diretas `nvpanel-daemon` e `nvml-wrapper`) com subcomandos `status`, `vf-curve`, `profiles`, `leases`, `reset` e `run`, além do binário dedicado `nvpanel-run`.
3. **Fase 2A — CONCLUÍDA (Incremento 5 finalizado — Contratos de Display/Cor + Agente de Sessão `nvpanel-kde`)**:
   - Contratos D-Bus planos de Display e Cor em `nvpanel-core` (sem `Option<T>`): `TimingStandard`, `ColorProfileTarget` (`#[repr(u8)]` com codec `u8` para `zbus::wire`), `DisplayModeInfo`, `DisplayOutputInfo`, `CustomModeRequest` (com `validate()`), `PendingDisplayChange`, `KdeDiagnostics`, validadores `validate_output_name`/`validate_vibrance` e novos erros em `CoreError`.
   - Agente de sessão `nvpanel-kde` (sem root) implementado:
     - Ponte `kscreen-doctor` (`kscreen.rs`) via `execve` direto (sem shell), limpeza de ANSI antes do parse JSON, conversão para mHz, validação estrita de saída/modo/ICC (bloqueando `..`, `\0`, `\n`, aspas e extensões fora de `.icc`/`.icm`) e suporte a SDR/HDR + reset `sRGB`.
     - Gerenciador de rollback automático de 15s (`rollback.rs`): no máximo 1 transação pendente, token único, cancelamento por `confirm(token)`, reversão imediata por `revert_now()` e reversão automática em timeout ou no encerramento do serviço (`SIGTERM`/`SIGINT`).
     - Abstração de Digital Vibrance (`color.rs`): trait `VibranceBackend: Send + Sync`, validação obrigatória da faixa `-1024..=1023` em `ColorController` e `StubNvkmsBackend` (`abi_status = "pending_phase_2b_headers"`).
     - Serviço Session D-Bus `org.nvpanel.Kde` (`/org/nvpanel/Kde`) em `dbus_service.rs` e binário `nvpanel-kde` em `main.rs`, além da unit `system/systemd/user/nvpanel-kde.service`.
   - `nvpanel-cli` expandido com proxy Session D-Bus `org.nvpanel.Kde` (`kde_proxy.rs`) e subcomando `display` (`list`, `diagnostics`, `pending`, `add-mode`, `remove-mode`, `apply-mode`, `confirm`, `revert`, `set-icc`, `set-vibrance`).
4. **Próximo passo — Fase 2B (`nvpanel-nvkms` com headers `580xx` + trava de ABI)**:
   - Implementar controle nativo de cor / Digital Vibrance em `nvpanel-nvkms` sobre `/dev/nvidia-modeset` (sem root) com structs FFI derivadas dos headers exatos do ramo `580xx` e trava estrita de versão/ABI do driver.
   - Integrar o backend real `nvpanel-nvkms` na trait `VibranceBackend` do `nvpanel-kde` substituindo `StubNvkmsBackend` (com fallback seguro caso a ABI não corresponda).
