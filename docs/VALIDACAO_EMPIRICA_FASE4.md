# Runbook de Validacao Empirica Manual (Fase 4 / Pre-Release)

Este documento descreve os procedimentos manuais, passo a passo e reversiveis, para as validacoes presenciais em hardware real pendentes apos a conclusao do escopo automatizavel da Fase 4 (`nvpanel-rs`).

Ambiente de referencia: CachyOS / Arch Linux (`linux-cachyos-lts`), KDE Plasma 6 (Wayland), Fish shell, NVIDIA GeForce GTX 1060 6GB (Pascal, GP106) e driver `580.196.11`.

## 0. Pre-requisitos Gerais

- Executar a partir da raiz do repositorio `nvpanel-rs`.
- Confirmar que o servico de sessao `nvpanel-kde` (ou o daemon `nvpanel-daemon`) esta ativo apenas durante o teste desejado.
- Ter em maos o guia de recuperacao de bootloader sem tocar em arquivos de sistema:

```fish
cargo run -p nvpanel-cli --bin nvpanel-cli -- recovery-guide
```

---

## 1. P1-1: Validacao Visual de `vcgt` no KWin 6

**Objetivo:** confirmar visualmente que o compositor KWin 6 aplica a tabela `vcgt` (3x256 u16) do perfil ICC v2.4 gerado em Rust puro pelo `nvpanel-kde`, e que o reset restaura a cor padrao sem residuo de caminho.

### Passo a passo (reversivel)

1. Inicie o agente de sessao `nvpanel-kde` (ou confirme que a unit de usuario esta ativa):

```fish
systemctl --user status nvpanel-kde.service
```

2. Liste as saidas de video e anote o nome exato da saida ativa (exemplo: `DP-1`) e o estado atual de `ICC SDR`:

```fish
cargo run -p nvpanel-cli --bin nvpanel-cli -- display list
```

3. Aplique uma calibracao temporaria claramente perceptivel (gamma SDR `1.35`):

```fish
cargo run -p nvpanel-cli --bin nvpanel-cli -- display calibrate DP-1 --target sdr --gamma 1.35
```

4. Observe visualmente a tela (cinzas medios devem ficar visivelmente mais escuros ou claros conforme o ajuste de `vcgt`) e confirme o caminho ICC gerado:

```fish
cargo run -p nvpanel-cli --bin nvpanel-cli -- display list
```

5. Restaure a calibracao SDR para o padrao (`sRGB`) e confirme que `ICC SDR` volta para `(nenhum / sRGB)`:

```fish
cargo run -p nvpanel-cli --bin nvpanel-cli -- display calibrate DP-1 --target sdr --reset
cargo run -p nvpanel-cli --bin nvpanel-cli -- display list
```

Caso prefira limpar explicitamente a propriedade ICC via `set-icc`:

```fish
cargo run -p nvpanel-cli --bin nvpanel-cli -- display set-icc DP-1 sdr --reset
```

### Criterios de aprovacao (P1-1)

- Alteracao visual imediata e inequivoca ao aplicar `--gamma 1.35`.
- Arquivo ICC criado dentro de `$XDG_DATA_HOME/nvpanel/icc/` (ou `~/.local/share/nvpanel/icc/`), nunca em `/tmp`.
- Reset restaura a imagem original e limpa o campo `ICC SDR` para `(nenhum / sRGB)`.
- Zero erros ou panicos nos logs de `nvpanel-kde` (`journalctl --user -u nvpanel-kde.service -n 50`).

### Evidencia empirica coletada (Fase A, 2026-12-20)

- Causa raiz anterior confirmada: o perfil ICC v2.4 legado nao continha tag `chad` (matriz Bradford D65->D50) e reutilizava sempre o mesmo caminho (`DP-1_sdr.icc`), fazendo o KWin 6.8.4 manter `Color profile source: sRGB`.
- Apos adicionar a tag `chad` alinhada ao `liblcms2` e versionar o caminho com hash curto (`DP-1_sdr_<hash8>.icc`), o probe real com `nvpanel_kde::icc::IccStore::write_calibration_profile("DP-1", Sdr, gamma=1.35)` em KWin 6.8.4 resultou em:
  - Arquivo gerado: `/tmp/nvpanel-icc-probe/DP-1_sdr_63ae2a45.icc`.
  - Apos `kscreen-doctor output.DP-1.iccprofile.<path> output.DP-1.colorProfileSource.ICC`: `Color profile source: ICC` e zero erros de ICC no `journalctl --user -u plasma-kwin_wayland`.
  - Apos reset (`iccprofile.` + `colorProfileSource.sRGB`): `ICC profile: none` e `Color profile source: sRGB`.
- Pendente apenas confirmacao visual subjetiva presencial pelo usuario apos instalar o pacote via `./install.sh`.

---

## 2. P1-2: Resume Pos-Suspensao (`S3` / `s2idle`)

**Objetivo:** confirmar que o watcher `org.freedesktop.login1.Manager::PrepareForSleep(false)` reaplica o perfil efetivo e reescreve a curva de ventoinhas no `nvpanel-daemon` (e reaplica cor no `nvpanel-kde`) ao acordar da suspensao.

### Passo a passo (reversivel)

1. Registre o estado antes da suspensao (ajuste um valor seguro e facil de observar, como `Digital Vibrance` moderado ou perfil salvo com Power Limit dentro da faixa da VBIOS):

```fish
nvpanel-cli status
nvpanel-cli display list
```

2. Suspenda o sistema pelo menu do KDE Plasma 6 (ou comando de suspensao do sistema) e aguarde ao menos 10 segundos antes de acordar.

3. Apos retornar da suspensao, inspecione o estado e os logs dos dois servicos:

```fish
nvpanel-cli status
nvpanel-cli display list
journalctl -u nvpanel-daemon.service -n 50 --no-pager
journalctl --user -u nvpanel-kde.service -n 50 --no-pager
```

4. Restaure os valores originais de teste:

```fish
nvpanel-cli display set-vibrance DP-1 0
nvpanel-cli reset
```

### Criterios de aprovacao (P1-2)

- Log do `nvpanel-daemon` registra evento de retorno de suspensao (`PrepareForSleep(false)`) e reaplicacao do perfil efetivo + reescrita da fan curve.
- `nvpanel-cli status` exibe o mesmo Power Limit, offsets e perfil ativo anteriores a suspensao.
- Log do `nvpanel-kde` confirma reaplicacao de cor salva sem panico nem erro persistente.
- Zero `applying.lock.crashed` gerado em `/var/lib/nvpanel/`.

---

## 3. P1-3: Validacao Empirica Dedicada de Escrita V/F via NvAPI (GTX 1060)

**Status atual:** `VF_WRITE_VALIDATED = false` em `crates/nvpanel-daemon/src/hw/nvapi.rs`. Nenhuma rotina de escrita V/F esta exposta no build atual.

### Pre-requisitos obrigatorios

1. Saber ativar modo seguro no bootloader (`nvpanel.safe=1` no `systemd-boot` ou `GRUB`) antes de qualquer experimento de escrita em tensao/frequencia. Consulte `nvpanel-cli recovery-guide`.
2. Garantir que `/etc/nvpanel/boot.toml` NAO existe durante os testes (nenhum experimento sera reaplicado no boot).
3. Executar primeiro a sonda somente leitura contra `libnvidia-api.so.1`:

```fish
cargo test -p nvpanel-daemon real_hardware_nvapi_vf_readonly_smoke_test -- --ignored --nocapture
```

4. Executar tambem a sonda somente leitura NVKMS como referencia de saude:

```fish
cargo test -p nvpanel-nvkms -- --ignored --nocapture
```

### Protocolo seguro para um futuro incremento dedicado

1. Validar primeiro o tamanho/versao da struct `Control` (9.248 bytes, referencia MIT em `.ref/lact_nvapi.rs` / `LICENSE-LACT`) com testes de ABI em tempo de compilacao.
2. Em bancada controlada (sessao TTY/SSH disponivel e `nvpanel.safe=1` preparado no bootloader):
   - Ler a curva V/F atual via `GetInfo` + `GetStatus` e salvar o snapshot em texto para comparacao.
   - Enviar primeiro um comando `SetControl` com **delta 0** (nenhuma alteracao de frequencia) e confirmar retorno `status == 0` e leitura identica.
   - Aplicar um delta minimo positivo e reversivel (ex.: `+15 MHz` em um unico ponto intermediario, respeitando `GPC2CLK` 2x na Pascal).
   - Confirmar via `GetStatus` que apenas o ponto esperado mudou, respeitando a escala nominal `GPCCLK` (1x).
   - Restaurar imediatamente para delta `0` e confirmar retorno identico ao snapshot original.
   - Testar recuperacao apos `nvidia-smi` / `nvpanel-daemon --reset` e apos suspensao.

### Criterios para destravar `VF_WRITE_VALIDATED`

- Todos os passos acima concluidos sem travamento de driver (`Xid`), sem reinicializacao forcada e sem divergencia de escala `GPC2CLK`/`GPCCLK`.
- Rollback automatico confirmado em caso de erro parcial.
- Autorizacao explicita do mantenedor em incremento dedicado antes de alterar `VF_WRITE_VALIDATED` para `true`.

### Evidencia empirica coletada (Fase A, 2026-12-20)

- As chamadas `NvAPI_GPU_ClockClientClkVfPointsGetControl` (`0x23f1b133`, struct 9.248 bytes) e `NvAPI_GPU_ClockClientClkVfPointsSetControl` (`0x0733e009`) foram portadas com validacao de faixa (`-500_000..=300_000` kHz), snapshot e rollback automatico em `crates/nvpanel-daemon/src/hw/nvapi.rs`.
- Execucao de `cargo test -p nvpanel-daemon real_hardware_nvapi_vf_write_safe_smoke_test -- --ignored --nocapture` como usuario nao-root (`eduardo`) em GTX 1060 6GB (`580.196.11`):
  - `GetControl`: sucesso (`divisor=2x target_idx=25 orig_raw_offset_khz=0`).
  - `SetControl` (escrita no-op `+0 kHz`): `status: -137` (`0xffffff77`, `NVAPI_INVALID_USER_PRIVILEGE`).
- **Decisao:** `VF_WRITE_VALIDATED` permanece `false` ate execucao validada como `root` (mesmo contexto do `nvpanel-daemon`).
- Comando para teste controlado interativo como `root` (no Fish shell):

```fish
sudo target/debug/build/nvpanel-daemon/14d5ce90db611a2e/out/nvpanel_daemon-14d5ce90db611a2e real_hardware_nvapi_vf_write_safe_smoke_test --ignored --nocapture
```

---

## 4. Build e Instalacao Local do Pacote Arch / CachyOS

Estes comandos sao para execucao manual posterior pelo usuario quando desejar empacotar e instalar localmente via `makepkg`.

1. Gerar o tarball da tag ou commit desejado para a pasta `packaging/arch/` (ajuste o caminho/tag conforme a release):

```fish
set -l ver (rg -m1 '^version = ' Cargo.toml | sed -n 's/.*"\(.*\)".*/\1/p')
git archive --format=tar.gz --prefix="nvpanel-rs-$ver/" -o "packaging/arch/nvpanel-rs-$ver.tar.gz" HEAD
```

2. Conferir os metadados `.SRCINFO` sem construir:

```fish
bash -c 'cd packaging/arch && makepkg --printsrcinfo'
```

3. Construir e instalar localmente (opcionalmente ajustando `sha256sums` no `PKGBUILD` com `updpkgsums` ao publicar uma tag oficial):

```fish
bash -c 'cd packaging/arch && makepkg -si'
```

4. Ativar manualmente os servicos (o script `nvpanel-rs.install` nunca executa `systemctl`):

```fish
sudo systemctl daemon-reload
sudo systemctl enable --now nvpanel-daemon.service
systemctl --user daemon-reload
systemctl --user enable --now nvpanel-kde.service
```

5. Remocao limpa, se necessario:

```fish
systemctl --user disable --now nvpanel-kde.service
sudo systemctl disable --now nvpanel-daemon.service
sudo pacman -Rns nvpanel-rs
```

Nota: `/etc/nvpanel` e `/var/lib/nvpanel` sao gerenciados em runtime pelas diretivas `ConfigurationDirectory=nvpanel` e `StateDirectory=nvpanel` de `system/systemd/nvpanel-daemon.service`.
