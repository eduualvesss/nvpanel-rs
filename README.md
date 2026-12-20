# nvpanel-rs

Central nativa e open-source em Rust para GPUs NVIDIA no KDE Plasma 6 (Wayland), substituindo o `nvidia-settings` com isolamento estrito de privilegios, tuning seguro de GPU, controle nativo de cor (Digital Vibrance + ICC), gerenciamento de display e perfis temporarios por jogo (`nvpanel-run`).

Alvo primario validado: Arch Linux / CachyOS (`linux-cachyos-lts`), KDE Plasma 6 (Wayland), NVIDIA GTX 1060 6GB (Pascal / GP106) e driver `580.196.11`.

## Arquitetura e Isolamento de Privilegios

O projeto separa responsabilidades em tres fronteiras de processo, comunicando-se exclusivamente por contratos D-Bus planos (`zbus 6.7`, sem `Option<T>` nem enums heterogeneos na fronteira IPC):

1. **`nvpanel-daemon` (root, `systemd` system service, `org.nvpanel.Daemon`)**
   - Controla NVML (`libnvidia-ml.so.1`) e NvAPI (`libnvidia-api.so.1`) em thread dedicada com fila limitada (`sync_channel(64)`), prioridade do tick termico de 1s (anti-starvation) e cache TTL de `250ms` invalidado em qualquer mutacao ou resume.
   - Autorizacao Polkit fail-closed (`allow_any=no`, `allow_inactive=no`) com 3 acoes:
     - `org.nvpanel.daemon.apply-profile` (`auth_admin_keep`)
     - `org.nvpanel.daemon.manage-profiles` (`auth_admin_keep`)
     - `org.nvpanel.daemon.acquire-lease` (`allow_active=yes`, restrito a perfis ja salvos em `/etc/nvpanel/profiles/`, com revalidacao live de VBIOS, limites anti-DoS e PID real resolvido via `GetConnectionUnixProcessID`).
   - Curva de ventoinha multi-fan com histerese, trava critica em 100% e fail-safe apos 3 erros consecutivos de leitura de temperatura.
   - Watchdog anti-bootloop (`/var/lib/nvpanel/applying.lock` gerenciado por geracao, flag de kernel `nvpanel.safe=1`, perfil exclusivo `/etc/nvpanel/boot.toml` e `ExecStopPost --reset` preservando o lock em crashes via `SERVICE_RESULT`).
   - Watchers resilientes para `NameOwnerChanged` (limpeza de leases apos `SIGKILL`) e `org.freedesktop.login1` `PrepareForSleep(false)` (reaplicacao pos-suspensao).

2. **`nvpanel-kde` (usuario comum, `systemd --user`, `org.nvpanel.Kde`)**
   - Ponte para `kscreen-doctor` via `execve` direto (sem shell), com timeout de 10s (`kill_on_drop`), suporte a modos customizados, calibracao ICC SDR/HDR e rollback automatico de display em 15s (inclusive em `SIGTERM`/`SIGINT`).
   - Controle nativo de Digital Vibrance (`-1024..=1023`) sobre `/dev/nvidia-modeset` sem root via `nvpanel-nvkms`, com trava dupla de ABI contra a versao compilada (`580.196.11`).
   - Gerador puro em Rust de perfis ICC v2.4 (D50, matriz sRGB Bradford, curvas TRC e `vcgt` 3x256 u16) e persistencia atomica privada em diretorios XDG (sem fallback em `/tmp`).
   - Reaplicacao automatica de cor com debounce (`800ms`) via netlink `NETLINK_KOBJECT_UEVENT` (recuperacao de `ENOBUFS`) e `login1` `PrepareForSleep(false)`.

3. **`nvpanel-ui` (`iced 0.13`) e `nvpanel-cli` / `nvpanel-run` (usuario comum)**
   - Nunca executam como root (`nvpanel-ui` verifica `/proc/self/status` no startup e aborta se UID/EUID for `0`) e nao dependem diretamente de bibliotecas privilegiadas ou de hardware (`nvpanel-daemon`, `nvpanel-kde`, `nvpanel-nvkms`, `nvml-wrapper`, `libloading`, `libc`; `libc` em ambos e `libloading` em `nvpanel-ui` via `iced`/`wgpu`/`wayland-sys` aparecem apenas transitivamente).
   - Interface grafica dark-mode flat com cantos retos (`border.radius = 0.0`), conexoes D-Bus cacheadas com timeout e degradacao independente entre `org.nvpanel.Daemon` e `org.nvpanel.Kde`.

## Estrutura do Workspace

```text
nvpanel-rs/
├── crates/
│   ├── nvpanel-core/       # Contratos D-Bus planos, schemas TOML e validadores
│   ├── nvpanel-nvkms/      # Bindings bindgen (headers MIT 580.196.11) e ioctl NVKMS
│   ├── nvpanel-daemon/     # Servico privilegiado: NVML, NvAPI, fan curve, watchdog, Polkit, leases
│   ├── nvpanel-kde/        # Agente de sessao: kscreen-doctor, rollback 15s, ICC v2.4, NVKMS, watchers
│   ├── nvpanel-ui/         # Interface desktop em iced 0.13 (desprivilegiada)
│   └── nvpanel-cli/        # Cliente D-Bus puro (nvpanel-cli) e lancador por jogo (nvpanel-run)
├── headers/nvidia-580.196.11/  # Subconjunto minimo MIT de NVIDIA/open-gpu-kernel-modules
├── system/                 # Units systemd, politica D-Bus, politica Polkit, regras udev, .desktop e icone SVG
├── packaging/arch/         # Empacotamento Arch Linux / CachyOS (PKGBUILD e nvpanel-rs.install)
├── scripts/                # Gate de CI local (ci-check.sh) e revendorizacao de headers
└── docs/                   # Arquitetura consolidada (v2), contexto, runbook empirico e historico de alteracoes
```

## Status do Roadmap

- [x] **Fase 0:** validacao empirica em hardware (GTX 1060 6GB + driver `580.196.11`), normalizacao `GPC2CLK -> GPCCLK` na NvAPI e contratos base em `nvpanel-core`.
- [x] **Fase 1 (1A + 1B):** motor interno do `nvpanel-daemon`, servidor System D-Bus, Polkit fail-closed, watchdog anti-bootloop, `nvpanel-cli` puro e `nvpanel-run`.
- [x] **Fase 2 (2A + 2B + 2C):** agente de sessao `nvpanel-kde`, rollback 15s, `nvpanel-nvkms` (`580.196.11`, trava dupla de ABI), gerador ICC v2.4 e watchers `login1`/DRM netlink.
- [x] **Fase 3A + Hardening (Incrementos 8, 8.1, 8.2 e Check Pre-Fase 3B):** fundacao da `nvpanel-ui` (`Visao Geral` e `Display e Cor`), testes de integracao reais com `dbus-daemon` privado, remediacao integral da auditoria de seguranca/concorrencia e refinamento WCAG AA (`155 passed / 0 failed / 1 ignored`, 0 warnings).
- [x] **Fase 3B (Incremento 9 + Gate Pre-Fase 4):** abas `Performance` (Power Limit, offsets, editor de fan curve, grafico V/F somente leitura), `Perfis e Jogos` (gestao de perfis, boot, leases e `nvpanel-run`) e `Diagnostico` na `nvpanel-ui` com graficos vetoriais flat em `iced::widget::canvas` (`168 passed / 0 failed / 1 ignored`, 0 warnings).
- [x] **Fase 4 (Incremento 10 - Escopo Automatizavel):** calculadora deterministica CVT 1.2 / CVT-RB (`nvpanel-core`, preview na UI e `nvpanel-cli cvt`), guia de recuperacao de bootloader somente leitura (`nvpanel-core`, card na aba `Diagnostico` e `nvpanel-cli recovery-guide`), sonda somente leitura NvAPI (`--ignored`), `LICENSE` raiz, `.desktop`, icone SVG flat, empacotamento Arch/CachyOS (`packaging/arch/PKGBUILD` + `nvpanel-rs.install`), validacao de empacotamento em `scripts/ci-check.sh` (5 etapas) e runbook `docs/VALIDACAO_EMPIRICA_FASE4.md` (`178 passed / 0 failed / 2 ignored`, 0 warnings).
- [x] **Certificacao Final E2E e Auditoria Profunda Automatizada:** suites E2E reais em `dbus-daemon` privado (`system` e `session`), rajadas concorrentes (cache TTL, invalidacao em mutacao, `color_lock`, limites `16`/`64` e rollback transacional), wire Polkit/`login1`/`NameOwnerChanged`, testes de subprocesso (`nvpanel-cli`, `nvpanel-run`, `nvpanel-daemon --reset` seguro para nao-root), cobertura headless das 89 variantes `Message::*` e funcoes puras de graficos/tema (`249 passed / 0 failed / 2 ignored` em debug e release, 0 warnings, 3 rodadas anti-flake em `--release` verdes e `0 PARCIAL` no inventario de cobertura por inspecao). Unica ressalva de ferramenta: `cargo-llvm-cov` ausente no ambiente.
- [ ] **Checklist Presencial Pre-Release (`docs/VALIDACAO_EMPIRICA_FASE4.md`):** validacao visual `vcgt` no KWin 6 (P1-1), resume pos-suspensao `S3`/`s2idle` no daemon (P1-2) e validacao empirica dedicada de escrita V/F na GTX 1060 (P1-3; `VF_WRITE_VALIDATED` mantido `false`).

## Requisitos de Build e Execucao

- Rust Stable (Edition 2021)
- `clang` e `llvm` (para `bindgen` no crate `nvpanel-nvkms`)
- `dbus-daemon` (para os testes de integracao D-Bus privado)
- KDE Plasma 6 com `kscreen-doctor` (para recursos de display e ICC)
- Driver NVIDIA `580.196.11` com `/dev/nvidia-modeset` acessivel (para Digital Vibrance nativo; caso a versao divirja, o agente degrada de forma segura sem crashar)

## Validacao e Testes Locais

O projeto possui um gate automatizado em `scripts/ci-check.sh` (5 etapas) que executa lint da invariante `zruntime`, checagem de isolamento de linkagem em `nvpanel-ui`/`nvpanel-cli`, validacao estatica de scripts/empacotamento Arch/`.desktop`/`.svg`, `clippy -D warnings` e toda a suite sem tocar em hardware real:

```fish
./scripts/ci-check.sh
```

Para executar as sondas somente leitura de hardware contra `/dev/nvidia-modeset` e `libnvidia-api.so.1`:

```fish
cargo test -p nvpanel-nvkms -- --ignored --nocapture
cargo test -p nvpanel-daemon real_hardware_nvapi_vf_readonly_smoke_test -- --ignored --nocapture
```

Para usar os utilitarios puros somente leitura (sem D-Bus nem acesso ao sistema):

```fish
cargo run -p nvpanel-cli --bin nvpanel-cli -- cvt 1920 1080 180
cargo run -p nvpanel-cli --bin nvpanel-cli -- cvt 1920 1080 180 --timing full
cargo run -p nvpanel-cli --bin nvpanel-cli -- recovery-guide
```

## Uso em Desenvolvimento (sem instalar no sistema)

Subir o agente de sessao `nvpanel-kde` em um terminal:

```fish
cargo run -p nvpanel-kde
```

Consultar diagnostico, listar saidas, ajustar Digital Vibrance ou calibracao ICC em outro terminal:

```fish
cargo run -p nvpanel-cli --bin nvpanel-cli -- display diagnostics
cargo run -p nvpanel-cli --bin nvpanel-cli -- display list
cargo run -p nvpanel-cli --bin nvpanel-cli -- display set-vibrance DP-1 400
cargo run -p nvpanel-cli --bin nvpanel-cli -- display set-vibrance DP-1 0
cargo run -p nvpanel-cli --bin nvpanel-cli -- display calibrate DP-1 --gamma 1.05
cargo run -p nvpanel-cli --bin nvpanel-cli -- display calibrate DP-1 --reset
```

Abrir a interface grafica `nvpanel-ui` (degrada normalmente caso `nvpanel-daemon` esteja offline):

```fish
cargo run -p nvpanel-ui
```

Execucao por jogo com lease temporario (ex.: opcoes de inicializacao da Steam quando o daemon estiver ativo):

```text
nvpanel-run --profile <nome-do-perfil> -- %command%
```

## Notas de Seguranca e Hardware

- **`VF_WRITE_VALIDATED`:** permanece `false` em tempo de compilacao ate validacao empirica dedicada de escrita na tabela V/F da arquitetura Pascal.
- **Trava de ABI NVKMS:** `nvpanel-nvkms` compara `/proc/driver/nvidia/version` com a constante compilada `NVKMS_HEADER_VERSION` (`580.196.11`) e nunca copia `/proc/driver/nvidia/version` para `AllocDevice::versionString`. Ao atualizar o driver, utilize `scripts/revendor-nvidia-headers.sh <versao> <checkout>` e recompile.
- **Scale de VRAM em Pascal:** `GpuProfile.mem_offset_mhz` armazena o valor bruto da API NVML (mantendo simetria `get == set`), onde o delta real em MCLK corresponde a aproximadamente `0.5x` na GDDR5/Pascal.

## Documentacao Tecnica

- Arquitetura consolidada e modelo de ameaca: `docs/arquitetura_nvpanel_rs_v2.md`
- Contexto tecnico e estado atual: `docs/CONTEXTO_PROJETO.md`
- Runbook de validacoes presenciais e empacotamento local: `docs/VALIDACAO_EMPIRICA_FASE4.md`
- Historico detalhado por incremento: `docs/alteracoes/`

## Licencas

- Codigo do projeto: MIT (`LICENSE`)
- Structs e IDs NvAPI adaptados do LACT: MIT (`LICENSE-LACT`)
- Headers NVKMS vendorizados de `NVIDIA/open-gpu-kernel-modules` (`580.196.11`): MIT (`LICENSE-NVIDIA-MIT`)