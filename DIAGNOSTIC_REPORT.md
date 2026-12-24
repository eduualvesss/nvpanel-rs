# Relatorio de Diagnostico Completo: `nvpanel-rs`

Data da auditoria: `2026-12-20`
Escopo: Auditoria somente leitura (backend, hardware, build/empacotamento e delta visual vs prototipo oficial).
Ambiente alvo real: CachyOS Linux (`linux-cachyos 7.3.9-1` / `linux-cachyos-lts 6.18.68-1`), KDE Plasma 6 (`kwin 6.8.4-2.1`, `libkscreen 6.8.4-1.1`, `plasma-workspace 6.8.4-1.1`), Wayland, `NVIDIA GeForce GTX 1060 6GB` (Pascal GP106, `0000:03:00.0`), driver proprietario `580.196.11` (`nvidia-580xx-dkms 580.196.11-1`, `nvidia-580xx-utils 580.196.11-1`), monitor `DP-1` Philips `24M2N3200L`.

---

## 1. Resumo Executivo e Matriz de Status por Funcionalidade

### Achados Mais Criticos

1. **Conflito de override systemd no `nvpanel-kde` (P0)**: O pacote `nvpanel-rs 0.1.0-1` esta instalado em `/usr/bin/*` e `/usr/lib/systemd/user/nvpanel-kde.service`, porem o usuario possui um override obsoleto em `/home/eduardo/.config/systemd/user/nvpanel-kde.service` (`Type=simple`) executando `/home/eduardo/Desktop/nvpanel-rs/target/debug/nvpanel-kde (deleted)`. Alem disso, existe uma unidade legada ativa `/home/eduardo/.config/systemd/user/nvpanel-vibrance.service` que aplica `DP-1 512` via binario `target/debug/nvpanel-cli` no login.
2. **Overclock e Fan Manual ESTAO aplicados no hardware (P0 de UX/Observabilidade)**: O `nvidia-smi` e probes diretos na `libnvidia-ml.so.1` confirmam `Power Limit = 140.00 W`, `Core Offset = +200 MHz`, `Mem Offset = +400 MHz` (`4201 MHz` real) e `Fan Manual = 80%` (`nvmlDeviceGetFanControlPolicy_v2 = 1`, `rc=0`). A percepcao de falha decorre de bugs de estado/observabilidade: `app.rs` envia `source_profile_name = "stock"` ao aplicar alteracoes ad-hoc (mantendo `Perfil ativo: stock`), `GpuTelemetry` nao expoe `fan_mode`/`fan_control_policy` (UI reinicia sempre em `Auto`), o daemon nao registra logs `info!` ao aplicar perfis e a NvAPI desloca `vf_tuple_base` junto com `freq_khz` (exibindo `offset_MHz = +0.0`).
3. **Resolucao personalizada `1280x1024@180Hz` e Scaling `Full` (P0/P1)**: O modo `1280x1024@179.91` **foi** inserido no KWin como ID `31`, porem com blanking `CVT Full` (`clock = 364250 kHz`, `H-freq = 205.095 kHz`), ultrapassando o limite horizontal do EDID do Philips `24M2N3200L` (`H=200..200 kHz`). O KWin rejeitou a camada com `GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT` e `Failed to find a working output layer configuration: preparing rendering failed`, enquanto `kscreen-doctor` retornou exit code `0`. Ja a opcao `Full` na UI (`TimingChoice::Full`) controla apenas **CVT blanking**, nao Display Scaling: `nvidia-drm` `580.196.11` nao expoe a propriedade DRM `scaling mode` em `DP-1`, e o KWin 6 Wayland nao oferece esticamento nao uniforme (stretched) nativo.
4. **Calibracao ICC quebrada apesar de arquivo `.icc` valido no `liblcms2` (P0)**: O `nvpanel-kde` roda corretamente na sessao do usuario (`WAYLAND_DISPLAY=wayland-1`, `DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus`), e os arquivos `DP-1_sdr.icc`/`DP-1_hdr.icc` (3604 bytes, `eduardo:eduardo`) passam no `liblcms2.so.2` com TRCs monotonicas/invertiveis e tabela `vcgt` preenchida. Contudo, `kscreen-doctor -o` exibe `Color profile source: sRGB` enquanto `ICC profile` lista `DP-1_sdr.icc`, `~/.config/kwinoutputconfig.json` grava `"colorProfileSource": "sRGB"` e `"iccProfilePath": ""`, e as LUTs do CRTC 58 estao vazias (`GAMMA_LUT`/`DEGAMMA_LUT`/`CTM`). Somam-se: sobrescrita no mesmo caminho (sem reload no KWin), ausencia de tag `chad` com `wtpt = D50`, e cegueira do parser `parse_kscreen_outputs` (que nao le `colorProfileSource` nem valida pos-aplicacao).
5. **Curva V/F read-only por trava deliberada, nao por bloqueio do driver (P1)**: `VF_WRITE_VALIDATED` permanece `false` (`nvapi.rs:15`) e apenas `GetInfo`/`GetStatus` estao implementados. O probe somente leitura confirma que `libnvidia-api.so.1` resolve `VfPointsGetControl` (`0x23f1b133`), `VfPointsSetControl` (`0x0733e009`) e `VoltRails*Control`. Ja `nvmlDeviceSetGpuLockedClocks` e um bloqueio real de hardware/driver em Pascal (`arch = 4`).
6. **Build e empacotamento sem otimizacoes de velocidade/automacao (P3)**: Falta `.cargo/config.toml` para usar `ld.lld` (ja instalado em `/usr/bin/ld.lld`), `target/` ocupa `15G`, `iced`/`tokio` puxam features em excesso (474 pacotes no `Cargo.lock`), o `PKGBUILD` baixa tarball remoto em vez de empacotar build local com cache incremental, e o `.install` nao ativa/reinicia servicos nem limpa units antigas.
7. **Conflito de governanca visual (`GEMINI.md` vs Prototipo Oficial) (P2)**: `GEMINI.md` Regra 5, testes em `crates/nvpanel-ui/src/theme.rs:444-702` e `scripts/ci-check.sh:220-235` impoem cantos retos (`border.radius = 0.0`) e SVG sem `rx`/`ry`, em conflito direto com a especificacao oficial do prototipo (`4px`/`5px`/`6px`/`9px`/`10px`, paleta `#76b900`, shell de 5 zonas e 10 telas).

### Matriz de Status por Funcionalidade

| Funcionalidade | Status | Evidencia / Causa Raiz Resumida |
| --- | --- | --- |
| Telemetria GPU (NVML) | `OK` | `nvml-wrapper 0.13.0` le temp, clocks, potencia, fan e P-State corretamente. Ressalva: `.unwrap_or(0)` mascara falhas individuais e `GpuTelemetry` omite `fan_mode`/`fan_control_policy`. |
| Power Limit + Core/Mem Offset (NVML) | `Parcial` | Hardware confirmado (`140.00 W`, `+200 Core`, `+400 Mem`, `rc=0`). UI/observabilidade deficiente: perfil ativo permanece `"stock"`, zero logs `info!` no daemon e V/F mostra `+0.0 MHz`. |
| Controle de Ventoinha Manual e Curva (NVML) | `Parcial` | Manual `80%` confirmado (`policy=1`, `speed=80`, `rc=0`). UI reinicializa sempre em `FanMode::Auto` em `PerformanceForm::from_telemetry`. |
| Locked Clocks (`nvmlDeviceSetGpuLockedClocks`) | `Bloqueio de Driver` | Pascal GP106 (`nvmlDeviceGetArchitecture = 4`); suportado somente a partir de Volta/Turing+. |
| Curva V/F Leitura (NvAPI) | `OK` | 80 pontos (`450.00..1243.75 mV`), divisor `2x` (`GPC2CLK -> GPCCLK`) normalizado corretamente. |
| Curva V/F Escrita / Undervolt (NvAPI) | `Stub` | Trava deliberada `VF_WRITE_VALIDATED = false`; `GetControl`/`SetControl` resolvem em `libnvidia-api.so.1`, mas nao estao implementados em `nvapi.rs`. Canvas na UI e read-only. |
| Resolucao Personalizada (`1280x1024@180Hz`) | `Quebrado` | Modo criado como ID `31` (`1280x1024@179.91`), mas `CVT Full` gera `205.095 kHz` (> `200 kHz` do EDID `24M2N3200L`). KWin falha com `GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT` e `preparing rendering failed`; `kscreen-doctor` sai com `0`. |
| Display Scaling (`Full` / Esticado no Wayland) | `Bloqueio de Driver` | `TimingChoice::Full` na UI e blanking CVT (bug de UX). Propriedade DRM `scaling mode` ausente em `DP-1` no `nvidia-drm 580.196.11`; KWin 6 Wayland nao expoe stretched scaling nativo. |
| Digital Vibrance (NVKMS `/dev/nvidia-modeset`) | `OK` | `DP-1 = 550` aplicado, persistido em `~/.config/nvpanel/kde-color.toml` e reaplicado via netlink DRM e `login1`. |
| Calibracao ICC (`vcgt` SDR/HDR via KScreen/KWin) | `Quebrado` | `kscreen-doctor -o` exibe `Color profile source: sRGB` com `DP-1_sdr.icc`; `kwinoutputconfig.json` grava `"colorProfileSource": "sRGB"` e `"iccProfilePath": ""`; LUTs DRM vazias; sobrescrita no mesmo path; sem tag `chad` + `wtpt=D50`; `HDR: disabled`. |
| Perfis de Jogos e Leases (`nvpanel-run`) | `OK` | Backend (`ProfileStore`, `LeaseManager`), CLI (`nvpanel-run`) e tela atual (`views/profiles.rs`) funcionais. `Parcial` vs Prototipo: sem watcher de executaveis, sem overrides de display/vibrance/gamescope por jogo e sem tela Configuracoes 3D. |
| Diagnostico e Watchdog | `OK` | Status D-Bus, parametros DRM, ABI NVKMS, guia de bootloader e relatorio copiavel funcionais. `Parcial` vs Prototipo: sem console de logs ao vivo com filtros e exportacao para arquivo. |
| Build Rapido e Empacotamento (`.pkg.tar.zst` + Menu Iniciar) | `Parcial` | `nvpanel-rs 0.1.0-1`, `.desktop` e `.svg` instalados, mas sem `.cargo/config.toml`, sem otimizacao de features, sem instalador 1-comando, sem restart automatico de units e com override obsoleto sombreando `/usr/bin/nvpanel-kde`. |
| Fidelidade Visual (`nvpanel-ui` vs Prototipo Oficial) | `Parcial` | Divergencia alta: shell 2 zonas vs 5 zonas, 5 abas vs 10 telas em arvore, cantos `0px` vs `4..10px`, `#5CB85C` vs `#76b900`, sem `Inter`/`JetBrains Mono`, sem rodape Applied vs Staged, sem graficos live 2x2 e sem preview de cor. |

---

## 2. Arquitetura Real e Estado do Sistema

### 2.1 Estrutura do Workspace e Arquivos Principais

`Cargo.toml` raiz (`version = "0.1.0"`, `edition = "2021"`, `license = "MIT"`, `resolver = "2"`):
- `crates/nvpanel-core`: contratos planos D-Bus, validacoes, `cvt.rs`, `recovery.rs`
- `crates/nvpanel-nvkms`: bindings `bindgen` dos headers MIT `headers/nvidia-580.196.11/`, trava ABI e cliente `/dev/nvidia-modeset`
- `crates/nvpanel-daemon`: daemon root (`org.nvpanel.Daemon`), Polkit, worker NVML/NvAPI, watchdog, `profiles.rs`, `leases.rs`, `watchers.rs`
- `crates/nvpanel-kde`: agente da sessao do usuario (`org.nvpanel.Kde`), `kscreen.rs`, `rollback.rs`, `color.rs`, `color_state.rs`, `icc.rs`, `watchers.rs`
- `crates/nvpanel-ui`: interface grafica desprivilegiada em `iced 0.13.1` (`src/main.rs`, `src/lib.rs`, `src/app.rs`, `src/ipc.rs`, `src/theme.rs`, `src/views/*.rs`)
- `crates/nvpanel-cli`: dois binarios (`nvpanel-cli` e `nvpanel-run`)
- `system/`:
  - `system/applications/nvpanel.desktop`
  - `system/dbus/org.nvpanel.Daemon.conf`
  - `system/icons/nvpanel.svg`
  - `system/polkit/org.nvpanel.daemon.policy`
  - `system/systemd/nvpanel-daemon.service`
  - `system/systemd/user/nvpanel-kde.service`
  - `system/udev/99-nvpanel.rules`
- `packaging/arch/`: `PKGBUILD` e `nvpanel-rs.install`
- `scripts/`: `ci-check.sh` e `revendor-nvidia-headers.sh`
- `headers/nvidia-580.196.11/`: headers MIT vendorizados com `VERSION.txt`
- `.ref/lact_nvapi.rs`: referencia MIT local do LACT (sem `.ref/prototype.html` no repositorio)

Nota: nao existe diretorio `.cargo/` no repositorio.

### 2.2 Toolchain e Versoes Exatas (`Cargo.lock`, 474 pacotes)

- `rustc 1.100.1 (20ddd0171 2026-11-25)`
- `cargo 1.100.1 (3acc79c0c 2026-11-05)`
- `iced 0.13.1` (`iced_renderer 0.13.0`, `iced_tiny_skia 0.13.0`, `iced_wgpu 0.13.5`, `iced_winit 0.13.0`, `wgpu 0.19.4`)
- `zbus 6.7.0` (e `zbus 4.4.0` transitivo)
- `nvml-wrapper 0.13.0` (`nvml-wrapper-sys 0.10.0`)
- `tokio 1.54.2`
- `bindgen 0.71.1`

### 2.3 Estado do Git

```text
On branch main
Your branch is up to date with 'origin/main'.

nothing to commit, working tree clean
```

Ultimos 5 commits (`git log -n 5 --oneline`):

```text
a320271 (HEAD -> main, origin/main, origin/HEAD) Translate README.md from Portuguese to English
afee917 chore(workspace): limpar deps mortas, corrigir bordas e ampliar testes
7d04c4a feat(workspace): concluir Fases 3B e 4, packaging e certificacao E2E
ab381ef feat(phase-3a): add nvpanel-ui foundation, ICC reset fix, CI gate and full-review remediation
29b267c feat(phase-2c): add pure-Rust ICC v2.4 calibration, vibrance persistence and login1/DRM watchers
```

### 2.4 Ambiente Real e Servicos `systemd`

Driver e kernel:

```text
NVRM version: NVIDIA UNIX x86_64 Kernel Module  580.196.11  Sat Nov 14 01:55:18 UTC 2026
GCC version:  gcc version 16.2.1 20261122 (GCC)
kwin 6.8.4-2.1
libkscreen 6.8.4-1.1
plasma-workspace 6.8.4-1.1
nvidia-580xx-utils 580.196.11-1
nvidia-580xx-dkms 580.196.11-1
```

Pacote e binarios instalados:

```text
nvpanel-rs 0.1.0-1
/usr/bin/nvpanel-daemon
/usr/bin/nvpanel-kde
/usr/bin/nvpanel-ui
/usr/bin/nvpanel-cli
/usr/bin/nvpanel-run
```

Estado do `nvpanel-daemon.service`:

```text
● nvpanel-daemon.service - nvpanel-rs NVIDIA GPU Tuning Daemon
     Loaded: loaded (/usr/lib/systemd/system/nvpanel-daemon.service; enabled; preset: disabled)
     Active: active (running) since Sun 2026-12-20 15:28:06 -03; 1h 42min ago
   Main PID: 158177 (nvpanel-daemon)
     CGroup: /system.slice/nvpanel-daemon.service
             └─158177 /usr/bin/nvpanel-daemon
```

Estado do `nvpanel-kde.service` (**ACHADO CRITICO - OVERRIDE DE DEBUG DELETADO**):

```text
● nvpanel-kde.service - nvpanel KDE Session Agent
     Loaded: loaded (/home/eduardo/.config/systemd/user/nvpanel-kde.service; enabled; preset: enabled)
     Active: active (running) since Sun 2026-12-20 13:08:47 -03; 4h 2min ago
   Main PID: 3442 (nvpanel-kde)
     CGroup: /user.slice/user-1000.slice/user@1000.service/app.slice/nvpanel-kde.service
             └─3442 /home/eduardo/Desktop/nvpanel-rs/target/debug/nvpanel-kde
```

Confirmacao do binario em execucao:

```text
lrwxrwxrwx 1 eduardo eduardo 0 Dec 20 14:49 /proc/3442/exe -> '/home/eduardo/Desktop/nvpanel-rs/target/debug/nvpanel-kde (deleted)'
```

Timestamps comparativos:
- `/usr/bin/nvpanel-kde`: `2026-12-20 15:25:55` (`5898576` bytes, release do pacote)
- `/usr/lib/systemd/user/nvpanel-kde.service`: `2026-12-20 15:25` (`Type=dbus`, `ExecStart=/usr/bin/nvpanel-kde`)
- `/home/eduardo/.config/systemd/user/nvpanel-kde.service`: `2026-12-18 19:32` (`Type=simple`, `ExecStart=/home/eduardo/Desktop/nvpanel-rs/target/debug/nvpanel-kde`) - **sombreando a unit do pacote**
- `/home/eduardo/.config/systemd/user/nvpanel-vibrance.service`: `2026-12-18 19:32` (`ExecStart=/home/eduardo/Desktop/nvpanel-rs/target/debug/nvpanel-cli display set-vibrance DP-1 512`) - **ativo em `graphical-session.target.wants/`**

### 2.5 Introspeccao D-Bus Literal

`busctl introspect org.nvpanel.Daemon /org/nvpanel/Daemon`:

```text
org.nvpanel.Daemon                  interface -                            -                            -
.AcquireLease                       method    su                           (sssut)                      -
.ApplyProfile                       method    (sui(yiua{yi})(yy)(a(yy)yy)) -                            -
.ApplySavedProfile                  method    s                            -                            -
.DeleteProfile                      method    s                            -                            -
.GetBootProfile                     method    -                            (sui(yiua{yi})(yy)(a(yy)yy)) -
.GetDiagnostics                     method    -                            (bbbbubbbbss)                -
.GetProfile                         method    s                            (sui(yiua{yi})(yy)(a(yy)yy)) -
.GetTelemetry                       method    -                            (usssyuuuuuuuuiiaysu)        -
.GetVfCurve                         method    -                            a(yuuui)                     -
.ListLeases                         method    -                            a(sssut)                     -
.ListProfiles                       method    -                            as                           -
.ReleaseLease                       method    s                            -                            -
.ResetToStock                       method    -                            -                            -
.SaveProfile                        method    (sui(yiua{yi})(yy)(a(yy)yy)) -                            -
.SetBootProfile                     method    (sui(yiua{yi})(yy)(a(yy)yy)) -                            -
```

`busctl --user introspect org.nvpanel.Kde /org/nvpanel/Kde`:

```text
org.nvpanel.Kde                     interface -         -                       -
.AddCustomMode                      method    (suuuy)   -                       -
.ApplyColorCalibration              method    sy(iuuuu) s                       -
.ApplyMode                          method    ss        (bssst)                 -
.ConfirmDisplayChange               method    s         -                       -
.GetDiagnostics                     method    -         (bbsss)                 -
.GetPendingChange                   method    -         (bssst)                 -
.ListOutputs                        method    -         a(usbbsubssia(suuubbb)) -
.ReapplySavedColor                  method    -         u                       -
.RemoveCustomMode                   method    su        -                       -
.RevertDisplayChange                method    -         -                       -
.SetIccProfile                      method    sys       -                       -
.SetVibrance                        method    si        -                       -
```

### 2.6 Politicas Polkit, D-Bus e udev

- **`system/polkit/org.nvpanel.daemon.policy`**: 3 acoes fail-closed (`allow_any=no`, `allow_inactive=no`):
  - `org.nvpanel.daemon.apply-profile`: `allow_active=auth_admin_keep`
  - `org.nvpanel.daemon.manage-profiles`: `allow_active=auth_admin_keep`
  - `org.nvpanel.daemon.acquire-lease`: `allow_active=yes`
- **`system/dbus/org.nvpanel.Daemon.conf`**: apenas `user="root"` pode possuir `org.nvpanel.Daemon`; `context="default"` envia somente para interfaces explicitas (`org.nvpanel.Daemon`, `Introspectable`, `Peer`, `Properties`).
- **`system/udev/99-nvpanel.rules`**: adiciona `TAG+="systemd"` em `nvidia*`, `nvidia-modeset` e `nvidiactl`, preservando permissoes nativas do driver.

### 2.7 Fluxo Real de Dados e Pontos Onde Erros Sao Silenciados

```text
nvpanel-ui (usuario, iced 0.13.1)
  -> IpcClient (zbus 6.7.0, cache System/Session)
     |-- [System Bus] org.nvpanel.Daemon (/org/nvpanel/Daemon, root)
     |     -> RealPolkitAuthorizer (polkitd fail-closed em metodos mutaveis)
     |     -> HardwareWorkerHandle (sync_channel(64), thread dedicada 1s)
     |     -> RealGpuBackend (nvml-wrapper 0.13.0 -> libnvidia-ml.so.1; NvApi -> libnvidia-api.so.1)
     |
     |-- [Session Bus] org.nvpanel.Kde (/org/nvpanel/Kde, usuario)
           -> RealNvkmsBackend (nvpanel-nvkms -> /dev/nvidia-modeset ioctl)
           -> IccStore ($XDG_DATA_HOME/nvpanel/icc/*.icc v2.4 + vcgt)
           -> KScreenBridge (kscreen-doctor via execve sem shell, timeout 10s) -> KWin 6 / DRM
```

Mapa de erros silenciados ou mascarados em codigo de producao:

| Arquivo e Linha | Funcao | Comportamento Silenciado | Impacto |
| --- | --- | --- | --- |
| `crates/nvpanel-daemon/src/hw/nvml.rs:117-136` | `read_telemetry` | `unwrap_or(u8::MAX)` / `unwrap_or(0)` em P-State, potencia, limites, clocks, offsets, `num_fans` e `fan_speed` | Falhas NVML viram `0` na UI sem aviso |
| `crates/nvpanel-daemon/src/hw/nvml.rs:170-174` | `read_limits` | `num_fans().unwrap_or(0)` e `architecture().unwrap_or(false)` | Degrada capacidade sem logar erro |
| `crates/nvpanel-daemon/src/hw/nvml.rs:188-190` | `read_vf_curve` | `device().ok()` e `max_clock_info().ok()` | Cai para heuristica de fallback `3500 MHz` silenciosamente |
| `crates/nvpanel-daemon/src/hw/nvml.rs:203-215` | `snapshot` | `gpc/mem_clock_vf_offset().unwrap_or(0)`, `fan_speed().unwrap_or(0)` e erro de `fan_control_policy` tratado como `Auto` | Rollback pode restaurar `0` / `Auto` em vez do estado real |
| `crates/nvpanel-daemon/src/dbus_service.rs:150-163` | `get_diagnostics` | Converte `Err(_)` de `read_limits`/`read_vf_curve` em `false` sem texto de erro | UI nao sabe o motivo real da indisponibilidade |
| `crates/nvpanel-daemon/src/dbus_service.rs:249-286` | `apply_profile_authorized` | Nenhum `info!` em sucesso; rollback `let _ = mgr.set_base_profile(previous_base)` descarta erro | Journal do daemon fica mudo; diagnostico dificil |
| `crates/nvpanel-kde/src/dbus_service.rs:76-85` | `list_outputs` | Erros NVKMS rebaixados a `debug!`; retorna `vibrance = 0` | UI pode mostrar vibrance `0` durante falha de ioctl |
| `crates/nvpanel-kde/src/kscreen.rs:325-336` | `set_icc_profile` | Confia em exit code `0` do `kscreen-doctor` sem reler estado efetivo no KWin | Reporta sucesso mesmo com `Color profile source: sRGB` |
| `crates/nvpanel-kde/src/kscreen.rs:403-460` | `parse_kscreen_outputs` | Nao parseia `colorProfileSource` nem `hdrColorProfileSource` | UI e CLI ficam cegas sobre o perfil de cor realmente ativo |
| `crates/nvpanel-ui/src/views/performance.rs:98,107` | `PerformanceForm::from_telemetry` | Fixa `fan_mode: FanMode::Auto` e `unwrap_or(50)` | Mascara `Fan Manual 80%` ativo no hardware |

---

## 3. Diagnostico Tecnico por Bug Reportado

### 3.1 Display & Cor: Resolucao Personalizada (`1280x1024@180Hz`) e Scaling `Full`/Esticado

**Caminho completo no codigo:**
- UI: `crates/nvpanel-ui/src/views/display.rs:253-271` (`CustomModeForm`, `TimingChoice::Reduced | Full`) -> `crates/nvpanel-ui/src/app.rs:106-143` (`CustomModeForm::build_request`, `parse_hz_to_mhz`)
- IPC: `crates/nvpanel-ui/src/ipc.rs:413-421` (`add_custom_mode`)
- Agente KDE: `crates/nvpanel-kde/src/dbus_service.rs:109-114` -> `crates/nvpanel-kde/src/kscreen.rs:265-277` (`output.<OUT>.addCustomMode.<W>.<H>.<mHz>.<reduced|full>`)

**Evidencias literais coletadas:**

1. `kscreen-doctor -o` confirma que o modo **foi inserido** no KWin como ID `31`:

```text
Modes:  ... 8:1280x1024@75.03  9:1280x1024@60.02 ... 31:1280x1024@179.91
Custom modes:
    0: 1280x1024@179.91
```

2. `~/.config/kwinoutputconfig.json` mostra exatamente o timing gerado em modo `full` (flags `6`/`10`, `vscan: 1`):

```json
"customModes": [
    {
        "cvt": {
            "clock": 364250,
            "flags": 6,
            "hdisplay": 1280,
            "hskew": 0,
            "hsyncEnd": 1528,
            "hsyncStart": 1392,
            "htotal": 1776,
            "vdisplay": 1024,
            "vscan": 1,
            "vsyncEnd": 1034,
            "vsyncStart": 1027,
            "vtotal": 1140
        },
        "flags": 10
    }
]
```

3. Limites do EDID real do monitor Philips `24M2N3200L` (`/sys/class/drm/card1-DP-1/edid`) vs calculo CVT do `nvpanel-cli`:

```text
Monitor name: 24M2N3200L
Range limits: V=48..180 Hz, H=200..200 kHz, MaxPClk=600 MHz, flags=0x01

CVT 1.2 (full)   1280x1024@180: Pixel Clock=364.250 MHz | H-freq=205.095 kHz | Refresh=179.908 Hz
CVT-RB (reduced) 1280x1024@180: Pixel Clock=289.500 MHz | H-freq=201.041 kHz | Refresh=179.983 Hz
```

4. Log literal do `kwin_wayland[2192]` exatamente quando `kscreen-doctor` aplicou o modo `31` (`15:31:07`):

```text
Dec 20 15:31:07 computador kscreen-doctor[158773]: Taddaaa! Found mode "31" "1280x1024@180"
Dec 20 15:31:07 computador kscreen-doctor[158773]: Output 1 set mode "31"
Dec 20 15:31:07 computador kwin_wayland[2192]: Invalid framebuffer status:  "GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT"
Dec 20 15:31:07 computador kwin_wayland[2192]: 1 instead of 0 arguments to message "The driver rejected ..." supplied before conversion
Dec 20 15:31:07 computador kwin_wayland[2192]: Failed to find a working output layer configuration: preparing rendering failed
Dec 20 15:31:07 computador kwin_wayland[2192]: Enabled layers:
Dec 20 15:31:07 computador kwin_wayland[2192]: src KWin::RectF(0,0 1920x1080) -> dst KWin::Rect(0,0 1920x1080)
Dec 20 15:31:08 computador nvpanel-kde[3442]: mudanca de display confirmada; rollback cancelado output=DP-1 token=disp-18f309d07e08cf7a-3
```

5. Propriedades DRM reais (`modetest -M nvidia-drm -c`, conector `98 DP-1`):
   - Presentes: `EDID`, `DPMS`, `link-status`, `non-desktop`, `TILE`, `Colorspace` (`Default=0`, `BT2020_RGB=9`, `BT2020_YCC=10`), `HDR_OUTPUT_METADATA`, `vrr_capable` (`1`).
   - **Ausente**: `scaling mode` (nao existe no `nvidia-drm 580.196.11` para este conector).
   - `kscreen-doctor --help` expoe apenas `output.<name>.scale.<float>` (escala HiDPI uniforme), sem nenhum parametro de stretch/aspect/full-panel scaling.
   - `headers/nvidia-580.196.11/nvkms-api.h` tambem nao expoe atributo de scaling esticado.

**Respostas diretas:**
1. **Por que `1280x1024@180Hz` nao foi aplicada**: O modo **foi** criado no KWin (ID `31`), mas usando `CVT Full` (`H-freq = 205.095 kHz` > `200 kHz` do EDID, e ate `CVT-RB` gera `201.041 kHz`). Quando o usuario tentou aplicar o modo `31`, o driver NVIDIA/KWin rejeitou a configuracao de framebuffer/layer (`GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT`, `The driver rejected ...`, `Failed to find a working output layer configuration`), mantendo a geometria `1920x1080`. Como `kscreen-doctor` saiu com codigo `0`, o `nvpanel-kde` tratou a aplicacao como bem-sucedida.
2. **Por que o modo `Full` nao esticou a tela**: Ha um duplo fator:
   - **Bug de UX/nomenclatura**: `TimingChoice::Full` (`views/display.rs:270`) significa **CVT Full Blanking**, nao Display Scaling "Tela Inteira / Esticado".
   - **Limitacao real do stack Wayland**: Nem o driver `nvidia-drm 580.196.11` (sem prop DRM `scaling mode`) nem o KWin 6 (`kscreen-doctor` sem non-uniform scaling) suportam esticar `1280x1024` para `1920x1080` no desktop global. Para jogos competitivos (ex.: CS2), o caminho funcional no Wayland e `gamescope -w 1280 -h 1024 -W 1920 -H 1080 -S stretch -r 180 -- %command%`.

---

### 3.2 Display & Cor: Calibracao ICC (quebrada) vs Digital Vibrance (funcionando)

**Comparacao direta dos dois pipelines:**

| Aspecto | Digital Vibrance (OK) | Calibracao ICC (Quebrada) |
| --- | --- | --- |
| Camada de execucao | `nvpanel-kde` -> `color.rs` -> `nvpanel-nvkms` (`ioctl` em `/dev/nvidia-modeset`) | `nvpanel-kde` -> `icc.rs` -> `kscreen.rs` -> `kscreen-doctor` -> KWin 6 |
| Persistencia | `~/.config/nvpanel/kde-color.toml` (`[vibrance]\nDP-1 = 550`) | Nenhuma (apenas grava `.icc` em `~/.local/share/nvpanel/icc/`) |
| Reaplicacao automatica | Netlink DRM + `login1` (`color_state.rs`) | Inexistente |
| Verificacao pos-escrita | Leitura em lote `get_all_vibrances()` via NVKMS | Nenhuma (`kscreen-doctor --json` omite `colorProfileSource`) |

**Hipoteses descartadas com evidencia:**
- **Contexto de sessao/root**: `/proc/3442/environ` confirma `nvpanel-kde` rodando como `eduardo` com `WAYLAND_DISPLAY=wayland-1`, `DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus` e `XDG_SESSION_TYPE=wayland`.
- **Permissoes de arquivo**: `~/.local/share/nvpanel/icc/DP-1_sdr.icc` e `DP-1_hdr.icc` tem `-rw-r--r--`, `3604` bytes, dono `eduardo:eduardo`.
- **Sintaxe `kscreen-doctor`**: `libkscreen 6.8.4` confirma suporte a `output.<name>.iccprofile.<PATH>` e `colorProfileSource.<sRGB|ICC|EDID>` (e variantes `hdrIccProfile`/`hdrColorProfileSource`).
- **Corrupcao basica do ICC**: validacao via `liblcms2.so.2` (`cmsOpenProfileFromFile`) aprovou ambos os arquivos:
  - `version: 2.4`, todas as 10 tags presentes e legiveis (`desc`, `cprt`, `wtpt`, `rXYZ`, `gXYZ`, `bXYZ`, `rTRC`, `gTRC`, `bTRC`, `vcgt`).
  - `rTRC`/`gTRC`/`bTRC`: `monotonic=1`, `reverse_ok=True`.
  - `vcgt[R/G/B]`: `monotonic=1`, com valores nao-lineares reais (`DP-1_sdr.icc: R[0,64,128,192,255]=[0, 33930, 47199, 57252, 65535]`; `DP-1_hdr.icc: [30801, 47249, 63697, 65535, 65535]`).

**Causas raiz reais comprovadas:**

1. **KWin manteve `colorProfileSource = sRGB` e descartou `iccProfilePath`**:
   - Saida literal de `kscreen-doctor -o`:
     ```text
     HDR: disabled
     ICC profile: /home/eduardo/.local/share/nvpanel/icc/DP-1_sdr.icc
     Color profile source: sRGB
     ```
   - Conteudo literal de `~/.config/kwinoutputconfig.json` (atualizado em `17:09:35`):
     ```json
     "colorProfileSource": "sRGB",
     "hdrColorProfileSource": "ICC",
     "hdrIccProfilePath": "/home/eduardo/.local/share/nvpanel/icc/DP-1_hdr.icc",
     "highDynamicRange": false,
     "iccProfilePath": ""
     ```
   - `modetest -M nvidia-drm -p` no CRTC `58` confirma blobs vazios em `NV_CRTC_REGAMMA_LUT`, `DEGAMMA_LUT`, `CTM` e `GAMMA_LUT`.
   - O `hdrIccProfilePath` esta ativo no JSON, porem **inerte** porque `HDR: disabled` (`highDynamicRange: false`).
2. **Caminho fixo sobrescrito in-place (`crates/nvpanel-kde/src/icc.rs:274`)**: `format!("{output_name}_{suffix}.icc")` sempre grava no mesmo caminho; o KWin ignora recarregamento quando a string de `iccProfilePath` nao altera.
3. **Ausencia de tag `chad` e `wtpt = D50` (`crates/nvpanel-kde/src/icc.rs:17-20, 48-68`)**: O perfil gerado tem `wtpt = (0.96420, 1.00000, 0.82491)` (D50) e **nenhuma tag `chad`** (`present=0`), diferindo do padrao ICC v2 display sRGB (`wtpt = D65` ou `chad` Bradford D65->D50 explicita), o que pode induzir comportamento incorreto/rejeicao silenciosa no `KWin::IccProfile::load`.
4. **Cegueira de retorno no `nvpanel-kde` (`crates/nvpanel-kde/src/kscreen.rs:403-460`)**: `kscreen-doctor --json` nao emite `colorProfileSource`, entao a UI reporta o ICC como aplicado mesmo quando o KWin esta em `sRGB`.
5. **Override obsoleto de debug** (`~/.config/systemd/user/nvpanel-kde.service` -> binario deletado) e ausencia de persistencia/reaplicacao de calibracao ICC em `color_state.rs`.

---

### 3.3 Performance: Overclock (`+200` Core, `+400` Mem, `140W`, Fan Manual `80%`)

**Provas literais do hardware (todos os 4 parametros foram aplicados e estao ativos):**

`nvpanel-cli status`:

```text
GPU #0:           NVIDIA GeForce GTX 1060 6GB (00000000:03:00.0)
Driver:           580.196.11
Perfil ativo:     stock
Leases ativos:    0
P-State:          P0
Temperatura:      45 C
Consumo / Limite: 25.5 W / 140.0 W (padrao 120.0 W | faixa 60.0 W .. 140.0 W)
Clocks:           Core 1075 MHz (+200 MHz) | Mem 4201 MHz (+400 MHz)
Ventoinhas:       #0=80%
```

`nvidia-smi -q -d POWER,CLOCK,PERFORMANCE,TEMPERATURE` (excerto literal):

```text
Performance State          : P0
Current Power Limit        : 140.00 W  (Default 120.00 W, Min 60.00 W, Max 140.00 W)
Graphics Clock             : 1075 MHz  (Max 2100 MHz)
Memory Clock               : 4201 MHz  (Max 4204 MHz; baseline P0 = 4006 MHz -> delta real +195 MHz ~= 0.5x GDDR5)
```

Autenticacao Polkit confirmada no journal (`15:31:24..15:31:28`):

```text
Dec 20 15:31:28 computador polkit-kde-authentication-agent-1[3220]: Finish obtain authorization: true
```

**Tabela exata de chamadas NVML (`crates/nvpanel-daemon/src/hw/nvml.rs` -> `nvml-wrapper 0.13.0` -> `libnvidia-ml.so.1`):**

| Metodo Rust (`nvml.rs`) | Simbolo C (`libnvidia-ml.so.1`) | Probe / Retorno Real (`nvmlReturn_t`) |
| --- | --- | --- |
| `set_power_management_limit` | `nvmlDeviceSetPowerManagementLimit` | Simbolo presente; leitura `rc=0` (`val=140000 mW`) |
| `set_gpc_clock_vf_offset` | `nvmlDeviceSetGpcClkVfOffset` | Simbolo presente; leitura `rc=0` (`val=200 MHz`) |
| `set_mem_clock_vf_offset` | `nvmlDeviceSetMemClkVfOffset` | Simbolo presente; leitura `rc=0` (`val=400 MHz`) |
| `set_fan_speed` | `nvmlDeviceSetFanSpeed_v2` | Simbolo presente; leitura `rc=0` (`val=80%`, muda policy para Manual) |
| `set_default_fan_speed` | `nvmlDeviceSetDefaultFanSpeed_v2` | Simbolo presente |
| `fan_control_policy` | `nvmlDeviceGetFanControlPolicy_v2` | `rc=0`, `val=1` (`Manual`) |
| `architecture` | `nvmlDeviceGetArchitecture` | `rc=0`, `val=4` (`Pascal`) |
| `set_gpu_locked_clocks` | `nvmlDeviceSetGpuLockedClocks` | Simbolo presente, porem bloqueado em Pascal por `arch_supports_locked_clocks` (`nvml.rs:90-100`) |

**Causa raiz da percepcao de falha / bugs reais de estado e observabilidade:**
1. **Perfil exibido como `"stock"` apos OC**: `crates/nvpanel-ui/src/app.rs:1063-1071` reaproveita `self.performance_form.source_profile_name` (que vem como `"stock"` da telemetria inicial). Assim, `ApplyPerformanceProfile` envia um perfil com OC/Fan Manual mas `name = "stock"`.
2. **Ventoinha sempre exibida como `Auto (VBIOS)`**: `GpuTelemetry` (`crates/nvpanel-core/src/lib.rs:365-384`) nao possui campo para `fan_mode`/`fan_control_policy`; `PerformanceForm::from_telemetry` (`crates/nvpanel-ui/src/views/performance.rs:107`) fixa `fan_mode: FanMode::Auto`.
3. **Journal do daemon mudo apos o boot**: `journalctl -u nvpanel-daemon -b` exibe apenas 4 linhas de startup (`15:28:04..15:28:06`). Nem `apply_profile_authorized` (`dbus_service.rs:249-286`) nem `apply_profile_atomic` (`worker.rs:281-351`) emitem logs `info!` de sucesso.
4. **Curva V/F esconde o `+200 MHz`**: `nvpanel-cli vf-curve` mostra `idx 0 = 329.0 MHz` (antes `139.0 MHz`) e `idx 79 = 2100.5 MHz` (antes `1911.0 MHz`), ambos deslocados em `+190..+200 MHz`, mas com `offset_MHz = +0.0` em todos os 80 pontos porque o driver desloca `vf_tuple_base` junto com `freq_khz` quando `nvmlDeviceSetGpcClkVfOffset` e aplicado.

---

### 3.4 Performance: Curva Tensao/Frequencia (V/F) Somente Leitura

**Diagnostico no codigo:**
- `crates/nvpanel-daemon/src/hw/nvapi.rs:15`: `pub const VF_WRITE_VALIDATED: bool = false;`
- Apenas consultas de leitura estao implementadas em `nvapi.rs`:
  - `QUERY_NVAPI_GPU_CLOCK_CLIENT_CLK_VF_POINTS_GET_INFO` (`0x507b_4b59`)
  - `QUERY_NVAPI_GPU_CLOCK_CLIENT_CLK_VF_POINTS_GET_STATUS` (`0x2153_7ad4`)
- `GetControl` (`0x23f1b133`) e `SetControl` (`0x0733e009`) existem apenas em `.ref/lact_nvapi.rs` e nao foram portados para `nvapi.rs`.
- Travas ativas em `crates/nvpanel-daemon/src/hw/worker.rs:285` e `crates/nvpanel-daemon/src/dbus_service.rs:627`.
- UI (`crates/nvpanel-ui/src/views/performance.rs:859-923` e `charts.rs:347-487`): `VfCurveChart` usa `type State = ();`, sem `update()`, sem hit-testing e sem drag.

**Capacidades reais GTX 1060 (Pascal) + driver `580.196.11`:**
- **Bloqueio real do driver**: `nvmlDeviceSetGpuLockedClocks` nao e suportado em Pascal (`arch = 4`).
- **Disponivel via `libnvidia-api.so.1` (probe read-only)**:

```text
NvAPI Initialize (0x0150e828): resolved=True
NvAPI EnumPhysicalGPUs (0xe5ac921f): resolved=True
NvAPI VfPointsGetInfo (0x507b4b59): resolved=True
NvAPI VfPointsGetStatus (0x21537ad4): resolved=True
NvAPI VfPointsGetControl (0x23f1b133): resolved=True
NvAPI VfPointsSetControl (0x0733e009): resolved=True
NvAPI VoltRailsGetStatus (0x465f9bcf): resolved=True
NvAPI VoltRailsGetControl (0x9df23ca1): resolved=True
NvAPI VoltRailsSetControl (0xb9306d9b): resolved=True
```

- **Conclusao**: A curva V/F ser somente leitura hoje **nao** e bloqueio comprovado do driver 580xx na GTX 1060, e sim trava deliberada de seguranca (`VF_WRITE_VALIDATED = false`) + ausencia de implementacao de `GetControl`/`SetControl` ate validacao empirica dedicada (conforme Regra 4 de `GEMINI.md` e `docs/VALIDACAO_EMPIRICA_FASE4.md` P1-3).
- `NVKMS` atua apenas em modesetting/display/cor e nao controla V/F.

---

### 3.5 Perfis de Jogos e Diagnostico

- **Perfis e Jogos (`crates/nvpanel-ui/src/views/profiles.rs`, `daemon/src/profiles.rs`, `daemon/src/leases.rs`, `crates/nvpanel-cli/src/bin/nvpanel_run.rs`)**:
  - **Operacional hoje (zero stubs no escopo atual)**: listar, inspecionar, salvar, aplicar, definir como boot, excluir (confirmacao em 2 passos), liberar leases e copiar comando `nvpanel-run --profile <perfil> -- %command%`.
  - Estado atual no host: `/etc/nvpanel/` vazio (`Nenhum perfil salvo.`) e `0` leases ativos.
  - **Faltando vs Prototipo**: monitoramento automatico de executaveis (troca automatica por processo), modal `+ Novo Perfil`, overrides por perfil de Digital Vibrance/display/`gamescope`, e toda a tela **Gerenciar Configuracoes 3D**.
- **Diagnostico (`crates/nvpanel-ui/src/views/diagnostics.rs`)**:
  - **Operacional hoje**: status dos 2 servicos D-Bus, botoes de reconexao, watchdog/modo seguro, parametros DRM (`modeset`/`fbdev`), `/dev/nvidia-modeset`, ABI NVKMS, VBIOS/capacidades, guia de bootloader e copia de relatorio texto plano.
  - **Faltando vs Prototipo**: console de logs em tempo real (do `nvpanel-daemon` e `nvpanel-kde`), filtros `Todos`/`IPC`/`NVML`/`Aviso`, botao `Limpar Logs` e exportacao para arquivo `.log`/`.txt`.

---

## 4. Diagnostico de Build Rapido e Plano de Empacotamento `.pkg.tar.zst` + Menu Iniciar

### 4.1 Ferramentas Disponiveis no Host

| Ferramenta | Status | Caminho / Observacao |
| --- | --- | --- |
| `ld.lld` / `lld` | Presente | `/usr/bin/ld.lld`, `/usr/bin/lld` (pronto para uso imediato) |
| `mold` | Ausente | `NOT FOUND` (opcional, mais rapido que `lld`: `sudo pacman -S mold`) |
| `sccache` | Ausente | `NOT FOUND` (opcional para cache cross-build: `sudo pacman -S sccache`) |
| `makepkg` / `pacman` | Presente | `/usr/bin/makepkg`, `/usr/bin/pacman` |
| `cargo` / `rustc` | Presente | `1.100.1` |
| `clang` / `gcc` | Presente | `/usr/bin/clang`, `/usr/bin/gcc` |

### 4.2 Gargalos de Compilacao Diagnosticados

1. **Ausencia de `.cargo/config.toml`**: o Cargo usa GNU `ld` padrao em vez de `ld.lld` (ja instalado) ou `mold`.
2. **Sem `[profile.dev]` / `[profile.release]` no `Cargo.toml` raiz**: `target/` ja ocupa **`15G`** (`target/debug/nvpanel-kde` sozinho tem `91.9 MB`, contra `5.9 MB` em `/usr/bin/nvpanel-kde`). Falta `split-debuginfo = "unpacked"` e `debug = "line-tables-only"` (ou `0` para deps em dev).
3. **Features superdimensionadas no `Cargo.toml` raiz**:
   - Linha 35: `iced = { version = "0.13", features = ["canvas", "tokio"] }` mantem `default-features = true`, puxando **`wgpu 0.19.4` + `iced_wgpu 0.13.5` + `iced_tiny_skia 0.13.0` + X11 + Wayland** juntos (474 crates no `Cargo.lock`; binario release `nvpanel-ui` = `16.8 MB`).
   - Linha 28: `tokio = { version = "1.42", features = ["full"] }` ativa subsistemas desnecessarios em todos os crates.
4. **Empacotamento atual (`packaging/arch/PKGBUILD` e `nvpanel-rs.install`)**:
   - `PKGBUILD` baixa tarball remoto (`$url/archive/refs/tags/v$pkgver.tar.gz`) e compila do zero sem reaproveitar `CARGO_TARGET_DIR` incremental.
   - `/etc/makepkg.conf` define `OPTIONS=(... lto ...)` e `COMPRESSZST=(zstd -c -T0 -9 -)` (o `PKGBUILD` ja usa `options=('!lto')`, evitando LTO lento no `rustc`/`gcc`).
   - `nvpanel-rs.install` apenas imprime mensagens (`echo`/`cat`); nao habilita/reinicia `nvpanel-daemon.service` nem `nvpanel-kde.service`, nao remove os overrides antigos em `~/.config/systemd/user/` e nao executa `update-desktop-database`/`gtk-update-icon-cache`/`kbuildsycoca6`.

### 4.3 Arquitetura Recomendada de Build Rapido + Instalador 1-Comando

1. **`.cargo/config.toml`**:
   - Configurar `rustflags = ["-C", "link-arg=-fuse-ld=lld"]` (ou `mold` quando detectado).
   - Usar `split-debuginfo = "unpacked"` em Linux e `RUSTC_WRAPPER=sccache` apenas se `sccache` estiver instalado.
2. **Perfis no `Cargo.toml` raiz e poda de features**:
   - `[profile.dev] debug = "line-tables-only"` e `[profile.dev.package."*"] opt-level = 1` (ou `debug = false` para deps pesadas como `wgpu`/`syn`).
   - Podar `tokio` para apenas `["rt-multi-thread", "macros", "sync", "time", "process", "signal", "io-util", "net"]`.
   - Avaliar `iced` com `default-features = false` e apenas `["canvas", "tokio", "wayland", "tiny-skia"]` (vs `wgpu` caso shaders GPU sejam necessarios), reduzindo drasticamente compilacao e tamanho do binario.
3. **Instalador nativo 1-comando (`./install.sh`)**:
   - Script `bash` executavel diretamente pelo Fish shell (`./install.sh`), que:
     1. Reaproveita cache incremental local (`CARGO_TARGET_DIR`) e usa `ld.lld`/`mold`.
     2. Gera pacote local `.pkg.tar.zst` via `makepkg -f` (com flag/PKGBUILD local apontando para a arvore atual em vez de tarball remoto).
     3. Instala via `sudo pacman -U --noconfirm <pkg>.pkg.tar.zst` (mantendo gerenciamento 100% pelo `pacman`).
     4. Executa `sudo systemctl daemon-reload`, `sudo systemctl reload dbus`, `sudo udevadm control --reload-rules && sudo udevadm trigger` e `sudo systemctl enable --now nvpanel-daemon.service` / `restart`.
     5. Remove/faz backup dos units obsoletos `~/.config/systemd/user/nvpanel-kde.service` e `nvpanel-vibrance.service`, executa `systemctl --user daemon-reload && systemctl --user enable --now nvpanel-kde.service` (usando `/usr/lib/systemd/user/nvpanel-kde.service`).
     6. Atualiza caches do Menu Iniciar do KDE Plasma 6 (`update-desktop-database`, `gtk-update-icon-cache` e `kbuildsycoca6 --noincremental`).
   - Nota: `system/applications/nvpanel.desktop` e `system/icons/nvpanel.svg` ja existem e estao instalados em `/usr/share/applications/nvpanel.desktop` e `/usr/share/icons/hicolor/scalable/apps/nvpanel.svg`.

---

## 5. Auditoria Visual e Tabela de Divergencias (`nvpanel-ui` vs Prototipo Oficial)

### 5.1 Inventario Atual de `nvpanel-ui`

- Biblioteca GUI: **`iced 0.13.1`** (`iced_wgpu 0.13.5`, `iced_tiny_skia 0.13.0`, `iced_winit 0.13.0`).
- Arquivos em `crates/nvpanel-ui/src/` (12 arquivos): `lib.rs`, `main.rs`, `app.rs` (3523 linhas), `ipc.rs` (894 linhas), `theme.rs` (769 linhas), `views/mod.rs`, `views/overview.rs`, `views/display.rs`, `views/performance.rs`, `views/profiles.rs`, `views/diagnostics.rs`, `views/charts.rs`.
- Nota: `.ref/prototype.html` **nao existe** neste repositorio; a auditoria foi feita ponto a ponto contra a Especificacao Oficial do Prototipo.
- Fontes no host: `Inter` (`Inter`, `Inter Display`, `Inter Variable`) e `JetBrainsMono Nerd Font` (`JetBrainsMono NF`/`NFM`) estao instaladas, mas **nao sao carregadas** pelo `nvpanel-ui` (`main.rs` nao chama `.font(...)` nem `.default_font(...)`).

### 5.2 Conflito de Governanca Obrigatorio (Antes do Redesign)

Tres travas atuais **proibem** cantos arredondados e exigem revisao explicita antes de migrar para o prototipo:
1. `GEMINI.md` Regra 5 exige `border.radius = 0.0`.
2. `crates/nvpanel-ui/src/theme.rs:444-702` possui testes unitarios (`assert_zero_radius`) falhando se qualquer widget usar `radius > 0.0`.
3. `scripts/ci-check.sh:220-235` bloqueia atributos `rx`/`ry` diferentes de `0` em `system/icons/nvpanel.svg`.

A paleta atual (`#5CB85C` verde musgo suave) e os raios retos foram adotados no MVP; a migracao 1:1 para o prototipo exige atualizar a Regra 5 do `GEMINI.md` e os testes de `theme.rs`/`ci-check.sh` com aprovacao do usuario.

### 5.3 Comparativo de Design Tokens

| Token | Atual (`theme.rs`) | Prototipo Oficial | Acao Necessaria |
| --- | --- | --- | --- |
| Backdrop / texto botao primario | `#121417` (`BG_MAIN`) | `#0b0d10` | Adicionar token `BG_BACKDROP` |
| Fundo principal (`app`) | `#121417` (`BG_MAIN`) | `#121417` | OK |
| Superficie (`surface`) | `#181B20` (`BG_SURFACE`) | `#171a1f` | Ajustar hex |
| Painel / Card (`panel`) | `#20242B` (`BG_ELEVATED`) | `#1d2128` | Ajustar hex |
| Hover (`hover`) | `#282E38` (`BG_HOVER`) | `#242933` | Ajustar hex |
| Borda (`borderc`) | `#2E3540` (`BORDER_SUBTLE`) | `#2a303a` (grid `#222730`, ref `#3b4452`) | Ajustar e criar tokens de grafico |
| Acento NVIDIA (`nv`) | `#5CB85C` (`ACCENT_PRIMARY`) | `#76b900` (hover `#84cc08`, tint `rgba(118,185,0,0.14)`) | Substituir acento e adicionar tint alpha |
| Texto primario | `#E6E9EF` (`TEXT_PRIMARY`) | `#e8edf2` | Ajustar hex |
| Texto secundario | `#9DA7B6` (`TEXT_SECONDARY`) | `#98a2b3` | Ajustar hex |
| Texto muted | `#7D8796` (`TEXT_MUTED`) | `#667085` | Ajustar (validar contraste WCAG em texto >= 12px) |
| OK / Sincronizado | `#5CB85C` (reusa primario) | `#3ecf8e` | Criar token `SEMANTIC_OK` |
| Pendente / Aviso | `#E0AC48` (`ACCENT_WARNING`) | `#f59e0b` | Ajustar hex |
| Tipografia | Fonte padrao do sistema (`12..22px`) | `Inter` (`10..16px`) + `JetBrains Mono` em todos os numeros | Embutir fontes `.ttf` ou carregar por nome |
| Raios de borda | `0.0px` em tudo | janela `10px`, cards `6px`, botoes/inputs `5px`, badges/nav `4px`, pill `9px`, slider thumb `13x13` (`3px`) | Atualizar tokens apos revisao da Regra 5 |

**Recomendacao KDE Plasma 6 (SSD vs CSD):** manter decoracoes nativas do KWin (Server-Side Decorations) e renderizar o Top Header de `38px` como barra interna enxuta com logo `N`, `nvpanel-rs`, pilula da GPU e pilula clicavel do daemon. CSD via `winit`/`iced` no Wayland frequentemente degrada resize, sombras e tiling nativo do KWin.

### 5.4 Tabela de Divergencias UI/UX

| Zona / Tela | Estado Atual no nvpanel-ui | Especificacao do Prototipo | Arquivo/Linha | Complexidade de Migracao no Iced |
| --- | --- | --- | --- | --- |
| Design Tokens & Tipografia | Paleta `#5CB85C`/`#181B20`/`#20242B`, sem `Inter`/`JetBrains Mono`, tamanhos `12..22px` | Paleta `#76b900`/`#171a1f`/`#1d2128`/`#3ecf8e`/`#f59e0b`, `Inter` `10..16px` + `JetBrains Mono` nos numeros | `theme.rs:10-769`, `main.rs:18-22` | Baixa |
| Geometria & Controles | `border.radius = 0.0`, `checkbox` quadrado, slider thumb `12px` reto | Raios `4/5/6/9/10px`, toggle pill `34x18px` (`9px`), slider `4px` com thumb `13x13px` (`3px`, borda `#121417`) | `theme.rs:88-438` | Baixa (exige atualizar Regra 5 e testes) |
| Zona 1: Top Header (`38px`) | Inexistente (titulo e status ficam na sidebar) | Barra `38px` `#171a1f` com logo `N`, titulo `nvpanel-rs`, pilula mono GPU e pilula clicavel do daemon | `app.rs:1656-1680` | Baixa |
| Zona 2: Barra Utilitaria (`34px`) | Inexistente | Barra `34px` com menus (`Arquivo`, `Visualizar`, `Perfis`) e seletor rapido `Perfil Ativo` | `app.rs:1656-1725` | Media (`stack!` + menus customizados) |
| Zona 3: Sidebar Arvore (`255px`) | Lista plana `224px` com 5 botoes e rodape de status | Arvore expansivel `255px` com chevrons (5 categorias, 10 telas), item ativo tint `14%` + borda esquerda `2px #76b900` | `app.rs:1727-1797` | Media (borda esquerda via `row!` com `container` `2px`) |
| Zona 4: Area Principal | Titulo `22px`, sem breadcrumb, sem `max-width` | Breadcrumb (`Categoria > Tela`), titulo `16px`, badge tecnico a direita, subtitulo `12px`, `padding 20px`, `max-width 900-980px` | `app.rs:1656-1725` | Baixa |
| Zona 5: Rodape Persistente (`48px`) + Toast | Sem barra de rodape; banner inline no topo para feedback | Barra fixa `48px` (Applied vs Staged com contagem pendente + `Restaurar Padroes` / `Descartar` / `Aplicar`) + Toast canto inferior direito | `app.rs:1680-1710` | Media (`stack!` para toast + modelo staged/applied) |
| Tela 1: Visao Geral do Sistema | 6 tiles em 2 linhas + cards genericos | 5 KPI cards (Core `#76b900`) + 2 tabelas tecnicas (*Placa de Video*, *Ambiente Linux*) + card 3 colunas *Arquitetura de Processos* | `views/overview.rs:1-237` | Baixa |
| Tela 2: Monitoramento em Tempo Real | Inexistente | Toolbar (Pausar/Retomar, Limpar, Polling `500ms/1s/2s`) + grid 2x2 graficos live (Temp, Core, Consumo W, VRAM MB) com Min/Max | Inexistente | Media (buffer circular + `Canvas` + polling configuravel) |
| Tela 3: Clocks & Limite de Energia | Formulario vertical unico dentro da aba `Performance` | Presets rapidos + 2/3 sliders com inputs (Core, Mem, Power %/W, Temp Limit + toggle systemd) + 1/3 card **Aplicado vs Pendente** | `views/performance.rs:425-607` | Media (Temp Limit depende de suporte NVML/API) |
| Tela 4: Curva Tensao / Frequencia (V/F) | Canvas read-only `220px`, sem interacao | Toolbar (*Achatar 900 mV*, *±15 MHz*, *Resetar*) + 3/4 canvas interativo (stock tracejada + ativa `#76b900` + crosshair/tooltip/drag) + 1/4 *Inspetor do Ponto* (`±13 MHz`) | `views/performance.rs:859-923`, `views/charts.rs:347-487` | Alta (UI `Canvas` + backend `GetControl`/`SetControl` travado por `VF_WRITE_VALIDATED=false`) |
| Tela 5: Controle de Ventoinhas | Modo + lista textual de inputs + canvas estatico | Segmentado (`Auto` | `Manual` | `Curva`) + leitura live + canvas 5 nos arrastaveis + linha temp atual + painel Histerese `2-8 C`/Intervalo/Zero RPM | `views/performance.rs:609-798`, `views/charts.rs:195-345` | Media (`Program::update` para drag de nos) |
| Tela 6: Mudar Resolucao | Lista vertical simples + form inline CVT | Diagrama visual do monitor (`1 · DP-1` borda `#76b900`) + 2/3 lista/form inline + 1/3 controles (Refresh, Modo de Escala, Executar em) | `views/display.rs:178-340` | Media (scaling exige fallback honesto `gamescope`) |
| Tela 7: Ajustar Cor da Area de Trabalho | Sliders Vibrance + ICC sem preview visual | Preview em tempo real (paisagem + 12 swatches RGBCMY/cinzas) + 2/3 sliders (Vibrance, Gama, Brilho, Contraste) + 1/3 *Saida de Cor* (Formato, Intervalo, Canal) | `views/display.rs:342-569` | Media-Alta (preview via `Canvas`/RGBA buffer + exposicao `ColorSpace`/`ColorRange` do NVKMS) |
| Tela 8: Gerenciar Configuracoes 3D | Inexistente | Abas *Globais* / *Programa* + tabela densa 2 colunas (Recurso x Dropdown) + caixa de descricao contextual no rodape | Inexistente | Media (no Wayland vira gerador de env vars OpenGL/Vulkan para `nvpanel-run`) |
| Tela 9: Perfis por Aplicativo | Lista de perfis TOML + leases + copia Steam | Lista 5/12 executaveis + modal `+ Novo Perfil` + inspetor 7/12 (Troca Automatica, Preset Tuning, Ventoinha, Override Vibrance) | `views/profiles.rs:1-422` | Alta (exige daemon/watcher de processos + extensao do schema de perfil) |
| Tela 10: Servico `nvpaneld` & Logs | Cards de status + guia bootloader + copiar texto | Faixa 3 camadas + filtros (`Todos`, `IPC`, `NVML`, `Aviso`) + acoes (`Reconectar IPC`, `Exportar Diagnostico`, `Limpar Logs`) + console monospace rolavel | `views/diagnostics.rs:1-674` | Media (exige ring-buffer de logs via D-Bus ou leitura `journalctl`) |

### 5.5 Limitacoes do `iced 0.13.1` e Abordagens Nativas Recomendadas

- **Canvas interativo (V/F e Ventoinha)**: suportado nativamente via `canvas::Program::update` com hit-testing, drag, `canvas::Cache` e `Stroke::line_dash` (nao requer crate externa).
- **Borda esquerda `2px solid #76b900`**: `iced::Border` aplica largura uniforme nos 4 lados; implementar com `row![container(Space::new(2.0, Fill)).style(...), content]`.
- **Preview de cor em tempo real**: `iced` nao possui filtros CSS (`saturate`/`brightness`/`contrast`); gerar `iced::widget::image::Handle::from_rgba` em buffer CPU pequeno (ou desenhar swatches + gradiente geometrico via `Canvas`) aplicando a mesma matematica `vcgt` + saturacao.
- **Modais, Toasts e Menus Dropdown**: usar `iced::widget::stack!` com camada semitransparente/backdrop e posicionamento explicito.
- **Toggle switch pill (`34x18px`)**: usar `iced::widget::toggler` customizado com `toggler::Style`.
- **Fontes `Inter` e `JetBrains Mono`**: embutir apenas os pesos necessarios (`Regular`, `Medium`, `SemiBold`, `Mono Regular/Medium`) via `include_bytes!` em `iced::application(...).font(...)` para garantir fidelidade independente das fontes instaladas no sistema.

---

## 6. Roadmap Priorizado para o Proximo Prompt de Execucao

### P0 - Correcoes Criticas de Backend, IPC e Servicos

1. **Corrigir override systemd do `nvpanel-kde`**: remover/arquivar `~/.config/systemd/user/nvpanel-kde.service` e `~/.config/systemd/user/nvpanel-vibrance.service`, habilitando e iniciando `/usr/lib/systemd/user/nvpanel-kde.service` (`/usr/bin/nvpanel-kde`).
2. **Corrigir pipeline ICC (`crates/nvpanel-kde/src/icc.rs`, `kscreen.rs`, `color_state.rs`)**:
   - Gerar nome de arquivo versionado/hash por configuracao (limpando o anterior) para forcar reload no KWin.
   - Gerar perfil ICC v2 display sRGB valido com tag `chad` (Bradford D65->D50) ou `wtpt = D65` e validar com `liblcms2`/KWin.
   - Estender `parse_kscreen_outputs` e o contrato `DisplayOutputInfo` para verificar `colorProfileSource` efetivo pos-`kscreen-doctor` (retornando erro se o KWin reverter para `sRGB`).
   - Persistir e reaplicar calibracao ICC em `color_state.rs`.
3. **Corrigir observabilidade e estado no `nvpanel-daemon` e `nvpanel-ui`**:
   - Adicionar `fan_mode`/`fan_control_policy` em `GpuTelemetry` (`nvpanel-core/src/lib.rs`, `nvml.rs`) e parar de forcar `FanMode::Auto` em `PerformanceForm::from_telemetry`.
   - Em `app.rs`, usar `"custom"` (nao `"stock"`) ao aplicar tuning ad-hoc modificado.
   - Emitir logs `info!` estruturados em `apply_profile_authorized`, `reset_to_stock_as` e `acquire_lease_as` e adicionar ring-buffer de logs em memoria consultavel via D-Bus.
   - Parar de silenciar falhas criticas de `nvml.rs` (`read_telemetry`, `snapshot`).
4. **Corrigir resolucao personalizada (`kscreen.rs` + `views/display.rs`)**:
   - Validar H-freq/V-freq/PClk contra o EDID antes de disparar `addCustomMode` e avisar quando o modo exceder o limite do monitor (`24M2N3200L`: `200 kHz`).
   - Verificar `currentModeId` efetivo apos `apply_mode` para nao confirmar silenciosamente uma rejeicao do KWin.
   - Renomear `TimingChoice::Reduced` / `Full` na UI para `CVT-RB (Reduzido)` / `CVT Padrao (Full Blanking)`.

### P1 - Hardware, Capacidades e Fallbacks Honestos

1. **Display Scaling honesto no Wayland**: exibir aviso claro sobre a ausencia de `scaling mode` no `nvidia-drm 580xx`/KWin 6 e integrar geracao de comando `gamescope -w <W> -h <H> -W <NW> -H <NH> -S stretch -r <Hz> -- %command%` nos perfis de jogo (`nvpanel-run`).
2. **Saida de Cor via NVKMS**: expor `ColorSpace` (`RGB`/`YCbCr422`/`YCbCr444`) e `ColorRange` (`Full`/`Limited`) ja mapeados em `headers/nvidia-580.196.11/nvkms-api.h` e `nvpanel-nvkms`.
3. **Curva V/F**: manter `VF_WRITE_VALIDATED = false` ate autorizacao empirica; opcionalmente portar `GetControl`/`SetControl` em modo experimental atras de flag, e exibir baseline stock em cache quando `nvmlDeviceSetGpcClkVfOffset != 0`.
4. **Configuracoes 3D pragmaticas para Wayland**: modelar como gerador de variaveis de ambiente OpenGL/Vulkan/PowerMizer injetadas pelo `nvpanel-run` por jogo/global.

### P2 - Redesign 1:1 com o Prototipo Oficial (`nvpanel-ui`)

1. **Alinhar governanca**: com aprovacao do usuario, atualizar `GEMINI.md` Regra 5, testes de raio em `theme.rs` e validacao SVG em `scripts/ci-check.sh`.
2. **Migrar `theme.rs` e embutir fontes**: aplicar paleta oficial (`#76b900`, `#171a1f`, `#1d2128`, `#3ecf8e`, `#f59e0b`), raios `4/5/6/9/10px` e fontes `Inter` + `JetBrains Mono`.
3. **Reestruturar shell em 5 zonas**: Top Header `38px` (mantendo SSD nativo do KWin), Barra Utilitaria `34px`, Sidebar Arvore `255px` expansivel, Area Principal com Breadcrumb + `max-width 960px`, Rodape Persistente `48px` (*Applied vs Staged*) + Toast.
4. **Modularizar `app.rs` (3523 linhas) e implementar as 10 telas**: incluindo Monitoramento 2x2, Canvas interativos (V/F e Ventoinha), Preview de cor em tempo real, Configuracoes 3D, Perfis por Aplicativo com modal e Console de Logs com filtros.

### P3 - Build Rapido e Instalador 1-Comando (`.pkg.tar.zst` + Menu Iniciar)

1. **Acelerar compilacao**: criar `.cargo/config.toml` com `-C link-arg=-fuse-ld=lld` (ou `mold`), adicionar `[profile.dev]`/`[profile.release]` enxutos no `Cargo.toml` raiz e podar features de `tokio` e `iced` (avaliando `default-features = false`).
2. **Instalador `./install.sh` + empacotamento local**: suportar build local no `PKGBUILD` reusando `CARGO_TARGET_DIR`, gerar e instalar `.pkg.tar.zst` via `pacman -U`, ativar/reiniciar `nvpanel-daemon.service` e `nvpanel-kde.service`, limpar overrides legados em `~/.config/systemd/user/` e atualizar o Menu Iniciar do KDE Plasma 6 (`update-desktop-database`, `gtk-update-icon-cache`, `kbuildsycoca6 --noincremental`).
