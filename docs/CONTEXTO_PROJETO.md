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

## Hardware e Ambiente Validados (Fase 0)
- **OS**: CachyOS (`linux-cachyos-lts`), KDE Plasma 6 (Wayland), Fish shell.
- **GPU**: NVIDIA GeForce GTX 1060 6GB (Pascal, PCI `00000000:03:00.0`), driver `580.196.11` (GCC `16.2.1`).
- **Bibliotecas confirmadas no sistema**: `/usr/lib/libnvidia-ml.so.1` e `/usr/lib/libnvidia-api.so.1`.
- **VBIOS real (lida via NVML)**:
  - Power Limit padrão: `120.0 W` (faixa `60.0 W .. 140.0 W`).
  - Ventoinhas: `1` ventoinha (`Fan #0`).
  - Clock P0 de VRAM: `4006 MHz`.
  - Offsets disponíveis: `gpc_clock_vf_offset` e `mem_clock_vf_offset`.

## Decisões Arquiteturais Travadas (Fase 0)
- **`/dev/nvidia-modeset`**: permissão `crw-rw-rw-` (`0666`); `nvpanel-nvkms` roda no `nvpanel-kde` (sem root), com trava estrita de ABI contra a versão do driver `580xx`.
- **`nvidia_drm.modeset=Y` e `fbdev=Y`**: ambos em `/sys/module/nvidia_drm/parameters/` retornam `Permission denied` para usuário comum; o diagnóstico lê esses parâmetros via método D-Bus somente leitura no `nvpanel-daemon`.
- **Locked clocks (`nvidia-smi -lgc`)**: não suportado na GTX 1060. `CoreMode::NvmlOffset` fica restrito a Power Limit + Core/Mem Offset; undervolt e trava de frequência dependem do backend `NvApiVfCurve` (layouts MIT adaptados do LACT em `.ref/lact_nvapi.rs`: `Info` 6.188 bytes, `Status` 88.844 bytes no heap via `Box::new_zeroed()`, `Control` 9.248 bytes, `_lib: Library` como último campo, `Send` sem `Sync`, e trava `VF_WRITE_VALIDATED = false` até validação empírica).
- **`kscreen-doctor` (saída `DP-1`, `1920x1080@180.00*`)**:
  - `addCustomMode.<W>.<H>.<mHz>.<reduced|full>` e `removeCustomMode.<idx>` validados.
  - Sintaxe ICC confirmada: `output.<SAIDA>.iccprofile."<PATH>"` + `colorProfileSource.ICC` (SDR) e `hdrIccProfile` + `hdrColorProfileSource` (HDR).
  - `/usr/share/color/icc` não tem perfis pré-instalados.

## Crates e Stack Atual
- **Workspace com 6 crates**: `nvpanel-core`, `nvpanel-nvkms`, `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-ui`, `nvpanel-cli`.
- **Dependências resolvidas**: `zbus 6.7`, `nvml-wrapper 0.13`, `libloading 0.9`, `tokio 1.54`, `iced 0.13`, `serde 1.0`, `toml 0.8`.
- **Referências**: `LICENSE-LACT` (MIT) na raiz e `.ref/lact_nvapi.rs` disponível localmente (ignorado no Git).

## Próximos Passos Imediatos
1. **Finalizar Fase 0**:
   - Adicionar sleep de `400ms` no `--test-mem-offset` do `nvpanel-cli` para confirmar fator 1x vs 2x da VRAM.
   - Implementar leitor NvAPI somente leitura da curva V/F usando `.ref/lact_nvapi.rs` com testes unitários de tamanho em tempo de compilação e comparar com `nvidia-smi` sob carga.
2. **Implementar Fase 1**:
   - Expandir `nvpanel-core` (`GpuTelemetry`, `SystemDiagnostics`, `FanCurveConfig::interpolate`).
   - Implementar `nvpanel-daemon` completo (`hardware.rs`, `watchdog.rs`, `polkit.rs`, `dbus_service.rs`, `main.rs`).
   - Criar arquivos de integração em `system/{systemd,dbus,polkit,udev}`.
