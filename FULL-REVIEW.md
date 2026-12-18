---
phase: full-workspace
status: issues_found
depth: deep
mode: read_only
files_reviewed: 49
critical: 2
warning: 20
info: 14
total: 36
---

# FULL-REVIEW: Auditoria Deep Read-Only do Workspace `nvpanel-rs`

## Escopo e Pre-Check Automatizado

Auditoria estritamente **READ-ONLY** (nenhum arquivo de codigo alterado ou commitado) sobre os 6 crates (`nvpanel-core`, `nvpanel-nvkms`, `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-ui`, `nvpanel-cli`), arquivos `system/` (`dbus`, `polkit`, `systemd`, `udev`), `Cargo.toml` e `scripts/ci-check.sh`. Os diretorios `target/`, `.git/` e `.ref/` foram ignorados; `headers/nvidia-580.196.11/` foi consultado apenas para conferir layouts ABI de `NvKmsIoctlParams`, `NvKmsAllocDeviceRequest`, `NvKmsAllocDeviceStatus`, `NvKmsQueryDpyDynamicDataReply` e `NvKmsSetDpyAttributeParams`.

### Saida Real dos Pre-Checks

1. `cargo check --workspace --all-targets`: **Exit 0** (4.88s, sem erros).
2. `cargo clippy --workspace --all-targets -- -D warnings`: **Exit 0** (0.33s, 0 warnings).
3. `cargo test --workspace`: **Exit 0** (`116 passed / 0 failed / 1 ignored`, 0 doc-tests):
   - `nvpanel-cli`: 5 passed (unit)
   - `nvpanel-core`: 17 passed (unit)
   - `nvpanel-daemon`: 33 passed (unit) + 1 passed (`tests/dbus_zruntime_integration.rs`)
   - `nvpanel-kde`: 30 passed (unit) + 1 passed (`tests/dbus_zruntime_integration.rs`)
   - `nvpanel-nvkms`: 15 passed, 1 ignored (`real_hardware_readonly_probe_smoke_test`)
   - `nvpanel-ui`: 14 passed (unit)

### Invariantes de Arquitetura Verificados Positivamente

- **`VF_WRITE_VALIDATED`**: permanece `false` (`crates/nvpanel-daemon/src/hw/nvapi.rs:16`) com assercao em tempo de compilacao (`const { assert!(!VF_WRITE_VALIDATED); }`).
- **Isolamento de privilegios**: `nvpanel-ui` e `nvpanel-cli` nao linkam `nvpanel-daemon`, `nvpanel-kde`, `nvpanel-nvkms`, `nvml-wrapper`, `libloading` ou `libc`; `nvpanel-ui` aborta se UID real ou efetivo for `0` (`crates/nvpanel-ui/src/lib.rs:12-35`).
- **Contratos D-Bus planos**: todos os structs de fronteira IPC em `nvpanel-core` evitam `Option<T>` e enums heterogeneos; `CoreMode`/`FanMode` serializam como `u8` no formato binario D-Bus e strings no TOML.
- **Layout ABI NVKMS (`580.196.11`)**: `NvKmsIoctlParams` (16 bytes, align 8), `NVKMS_ALLOC_DEVICE_STATUS_SUCCESS == 0`, `VERSION_MISMATCH == 1`, `NvKmsSetDpyAttributeReply` contem apenas `padding`, e `encode_build_version_string()` usa apenas a constante compilada `NVKMS_HEADER_VERSION`.
- **Layout ABI NvAPI**: `ClockClientClkVfPointsInfoV1` (6.188 bytes) e `ClockClientClkVfPointsStatusV3` (88.844 bytes) alocados no heap; `_lib` e o ultimo campo de `NvApi` para `NvAPI_Unload` antes do `dlclose`; `Send` sem `Sync`.
- **Diretrizes visuais da UI**: cantos retos (`border.radius = 0.0`), dark mode sem branco puro, sem emojis nativos e sem travessoes.
- **Execucao de processos externos**: `kscreen-doctor` (`nvpanel-kde`) e `Command::new` (`nvpanel-run`) executam diretamente via `execve`, sem shell.

---

## Achados Critical

### CR-01 [nvpanel-daemon] DoS local sem autenticacao pode congelar o loop termico de fan curve
- **file**: `crates/nvpanel-daemon/src/hw/worker.rs`, `crates/nvpanel-daemon/src/dbus_service.rs`
- **line**: `crates/nvpanel-daemon/src/hw/worker.rs:72, 147-196` e `crates/nvpanel-daemon/src/dbus_service.rs:80-127, 357-367`
- **issue**: Os metodos D-Bus somente leitura `GetTelemetry`, `GetDiagnostics` e `GetVfCurve` nao exigem Polkit nem possuem rate limit/cache, e despacham comandos diretamente para um canal `std::sync::mpsc::channel()` **ilimitado** consumido pela unica thread `nvpanel-hw-worker`. Em `run_worker_loop`, `wait = next_tick.saturating_duration_since(Instant::now())` chega a `Duration::ZERO` quando chegam requisicoes continuamente; porem, `rx.recv_timeout(Duration::ZERO)` retorna `Ok(cmd)` sempre que ha itens na fila em vez de `Err(RecvTimeoutError::Timeout)`. Um processo local sem privilegios (ou cliente com bug) enviando chamadas `GetTelemetry`/`GetVfCurve` em loop impede indefinidamente a execucao de `step_fan_curve` quando `FanMode::Curve` esta ativo (risco de superaquecimento) e permite crescimento ilimitado de memoria na fila `mpsc`.
- **fix**:
  1. Usar canal limitado (`mpsc::sync_channel(64)`) e priorizar o tick termico quando `Instant::now() >= next_tick` (usando `rx.try_recv()` apenas enquanto antes do deadline e executando `step_fan_curve` antes de drenar o proximo comando caso o deadline tenha expirado).
  2. Adicionar cache TTL curto (ex.: 250ms) para `GetTelemetry`/`GetDiagnostics` e `GetVfCurve` no `DaemonState` para evitar saturacao da thread NVML/NvAPI.
```rust
let now = Instant::now();
if now >= next_tick {
    next_tick = now + tick_interval;
    if let Some(ref mut curve) = active_fan_curve {
        step_fan_curve(&mut backend, &active_profile_name, curve);
    }
}
let wait = next_tick.saturating_duration_since(Instant::now());
match rx.recv_timeout(wait) { /* ... */ }
```

### CR-02 [nvpanel-daemon / system] `ExecStopPost --reset` apaga `applying.lock` apos crash do daemon, quebrando o anti-bootloop em falhas de userspace
- **file**: `system/systemd/nvpanel-daemon.service`, `crates/nvpanel-daemon/src/main.rs`
- **line**: `system/systemd/nvpanel-daemon.service:11-12`, `crates/nvpanel-daemon/src/main.rs:41-68`
- **issue**: Em falhas de hardware/kernel panic, `ExecStopPost` nao roda e `applying.lock` sobrevive (comportamento esperado). Porem, se um perfil em `/etc/nvpanel/boot.toml` provocar crash de userspace no proprio `nvpanel-daemon` (`SIGSEGV`, `SIGABRT`, `OOM` dentro de NVML/NvAPI) durante `apply_profile`, o systemd **ainda executa** `ExecStopPost=/usr/bin/nvpanel-daemon --reset`. A funcao `run_reset_mode()` remove `/var/lib/nvpanel/applying.lock` incondicionalmente (`main.rs:57`). Em seguida, `Restart=on-failure` reinicia o daemon, que nao encontra o lock e reaplica o mesmo `boot.toml`, causando loop de crash/reinicio.
- **fix**: No `run_reset_mode()`, inspecionar `std::env::var("SERVICE_RESULT")` fornecido pelo systemd no `ExecStopPost`: remover `applying.lock` apenas quando `SERVICE_RESULT == "success"` (ou ausente em invocacao manual explicita), preservando o arquivo quando o daemon terminou de forma anormal para que o proximo startup entre em `SafeMode`.
```rust
let service_result = std::env::var("SERVICE_RESULT").ok();
let should_clear_lock = matches!(service_result.as_deref(), None | Some("success"));
if should_clear_lock {
    if let Err(err) = watchdog::release_apply_lock(&watchdog_cfg.lock_path) {
        error!("falha ao remover lock {} em --reset: {err}", watchdog_cfg.lock_path.display());
    }
} else {
    warn!(
        service_result = ?service_result,
        "preservando applying.lock apos encerramento anormal para ativar modo seguro no proximo start"
    );
}
```

---

## Achados Warning

### WR-01 [nvpanel-daemon] Race condition entre timers de `schedule_lock_release_on` e vazamento de `applying.lock` em `PoisonError`
- **file**: `crates/nvpanel-daemon/src/dbus_service.rs`, `crates/nvpanel-daemon/src/watchdog.rs`
- **line**: `crates/nvpanel-daemon/src/dbus_service.rs:163-200`, `crates/nvpanel-daemon/src/watchdog.rs:216-241`
- **issue**: Cada chamada `apply_profile_authorized` que obtem sucesso agenda um novo `tokio::spawn` destacado para remover `applying.lock` apos 20s, sem cancelar a task anterior nem verificar geracao. Se uma chamada A tem sucesso em `t=0s` e uma chamada B aplica um perfil novo em `t=15s`, a task de A acorda em `t=20s` e apaga o lock de B apenas 5s depois. Alem disso, se `self.leases.lock()` retornar `Err(PoisonError)` na linha 167 apos `acquire_apply_lock` na linha 164, o lock nunca e removido e o proximo boot entra em modo seguro indevidamente.
- **fix**: Armazenar `lock_release_gen: u64` e `lock_release_task: Option<JoinHandle<()>>` em `DaemonState` (abortando a task anterior e checando a geracao antes de chamar `release_apply_lock`). Em `apply_profile_authorized`, mover `acquire_apply_lock` para depois de validar/travar `leases` ou liberar o lock no ramo de erro.

### WR-02 [nvpanel-daemon] `AcquireLease` confia no `pid: u32` enviado pelo cliente D-Bus
- **file**: `crates/nvpanel-daemon/src/dbus_service.rs`, `crates/nvpanel-daemon/src/leases.rs`
- **line**: `crates/nvpanel-daemon/src/dbus_service.rs:238-280, 437-447`, `crates/nvpanel-daemon/src/leases.rs:119-128`
- **issue**: A acao Polkit `org.nvpanel.daemon.acquire-lease` e `allow_active=yes`. O metodo `acquire_lease(profile_name, pid)` grava diretamente o `pid` fornecido pelo chamador em `LeaseInfo.pid` e em `lease_id` (`format!("lease-{}-{pid}", self.next_seq)`). Qualquer usuario ativo local pode forjar PIDs arbitrarios (ex.: `1` ou o PID de outro processo) no log/listagem de leases.
- **fix**: Resolver o PID real do remetente D-Bus via `DBusProxy::new(&conn).get_connection_unix_process_id(sender.try_into()?)` dentro do daemon, descartando (ou tratando apenas como metadado informativo nao confiavel separado) o `pid` informado pelo cliente.

### WR-03 [nvpanel-daemon] `release_lease_as` remove o lease antes de confirmar a reaplicacao no hardware
- **file**: `crates/nvpanel-daemon/src/dbus_service.rs`
- **line**: `crates/nvpanel-daemon/src/dbus_service.rs:282-301`
- **issue**: `mgr.release_by_id(lease_id, sender)` remove definitivamente o lease da pilha antes de `self.worker.apply_profile(profile).await`. Se a chamada NVML falhar ao restaurar o perfil anterior, o erro e retornado ao cliente, mas o lease ja foi perdido da memoria e `LeaseManager` fica dessincronizado com o estado real da GPU.
- **fix**: Calcular o proximo perfil efetivo sem remover o lease (ou guardar o `LeaseRecord` removido e reinseri-lo na mesma posicao caso `apply_profile` retorne `Err`).

### WR-04 [nvpanel-daemon / nvpanel-core] Validacao incompleta em `save_profile_as`, `set_boot_profile_as`, `ProfileStore` e `GpuProfile::from_toml_str`
- **file**: `crates/nvpanel-daemon/src/dbus_service.rs`, `crates/nvpanel-daemon/src/profiles.rs`, `crates/nvpanel-core/src/lib.rs`
- **line**: `crates/nvpanel-daemon/src/dbus_service.rs:219-236, 509-518`, `crates/nvpanel-daemon/src/profiles.rs:107-160`, `crates/nvpanel-core/src/lib.rs:282-306, 405-410`
- **issue**:
  - `save_profile_as`, `set_boot_profile_as`, `ProfileStore::save` e `GpuProfile::from_toml_str` validam apenas `fan_curve.validate()`. Nao verificam `fan.speed_percent <= 100`, nao limitam `fan_curve.points.len()` nem `core.point_offsets_khz.len()` (possibilitando gravacao de TOMLs gigantes em `/etc/nvpanel/`), e nao checam `VF_WRITE_VALIDATED` nem limites da VBIOS ao salvar/configurar `boot.toml`.
  - `ProfileStore::load(name)` nao verifica se `profile.name == name`, permitindo divergencia entre nome do arquivo e nome interno apos edicao/copia manual.
  - Offsets `core.offset_mhz` e `mem_offset_mhz` nao possuem verificacao de faixa razoavel antes de chamar NVML.
- **fix**: Centralizar `GpuProfile::validate()` em `nvpanel-core` (checando `fan.speed_percent <= 100`, `fan_curve.points.len() <= 32`, `point_offsets_khz.len() <= 255`, limites basicos de nome e curva). No `ProfileStore::load(name)`, rejeitar divergencia `profile.name != name`. Em `set_boot_profile_as`, aplicar `validate_profile_before_apply` e `validate_profile_against_limits`.

### WR-05 [nvpanel-daemon] `num_fans()` com `unwrap_or(0)` retorna `Ok(())` silenciosamente sem alterar a ventoinha
- **file**: `crates/nvpanel-daemon/src/hw/nvml.rs`
- **line**: `crates/nvpanel-daemon/src/hw/nvml.rs:206, 254-271`
- **issue**: Em `set_fan_manual`, `set_fan_auto` e `snapshot`, `let fan_count = dev.num_fans().unwrap_or(0);` mascara falhas transitorias da NVML. Se `num_fans()` falhar durante `apply_profile`, rollback ou fail-safe termico (100%), o laco executa 0 iteracoes e a funcao retorna **`Ok(())`** fazendo o worker acreditar que a ventoinha foi configurada.
- **fix**: Propagar o erro com `.map_err(|err| HwError::Nvml(err.to_string()))?` em `snapshot`, `set_fan_manual` e `set_fan_auto`.

### WR-06 [nvpanel-daemon] Tempestade de retentativas a cada 1s no fail-safe quando `set_fan_manual(100)` falha
- **file**: `crates/nvpanel-daemon/src/hw/worker.rs`
- **line**: `crates/nvpanel-daemon/src/hw/worker.rs:311-330`
- **issue**: Quando `consecutive_temp_errors >= 3` e `set_fan_manual(100)` falha, o codigo aciona `backend.set_fan_auto()` e marca `curve.failsafe_active = true`, mas nao altera `curve.last_speed_percent` (que continua diferente de `100`). No tick seguinte, a condicao `if !curve.failsafe_active || curve.last_speed_percent != 100` permanece verdadeira e o daemon executa `set_fan_manual(100)` + `set_fan_auto()` + `error!()` a cada 1 segundo indefinidamente.
- **fix**: Adicionar `failsafe_auto_fallback: bool` em `ActiveFanCurve` (resetado na recuperacao de temperatura) e checar `if !curve.failsafe_active && !curve.failsafe_auto_fallback`, ou aplicar backoff exponencial nas retentativas.

### WR-07 [nvpanel-daemon] Ausencia de listener `PrepareForSleep` (resume) e saida silenciosa do watcher `NameOwnerChanged`
- **file**: `crates/nvpanel-daemon/src/dbus_service.rs`, `crates/nvpanel-daemon/src/main.rs`
- **line**: `crates/nvpanel-daemon/src/dbus_service.rs:461-500`, `crates/nvpanel-daemon/src/main.rs:123-167`
- **issue**:
  - `nvpanel-daemon` nao assina `org.freedesktop.login1.Manager::PrepareForSleep(false)`. Apos suspensao/resume, o driver NVIDIA frequentemente restaura power limit, offsets e politica de ventoinha para stock enquanto `LeaseManager` e `active_fan_curve` mantem estado antigo em memoria (e `step_fan_curve` so reescreve a velocidade se `target_speed != last_speed_percent`).
  - Se o stream `NameOwnerChanged` retornar `None` (ex.: reinicio do barramento ou erro de stream), `spawn_name_owner_watcher` encerra silenciosamente sem log de erro nem reconexao, causando vazamento permanente de leases de clientes `nvpanel-run` encerrados abruptamente.
- **fix**: Adicionar watcher `PrepareForSleep(false)` em `nvpanel-daemon` que reaplica `effective_profile()` e reseta `last_applied_temp_c`/`last_speed_percent` da curva ativa; em `spawn_name_owner_watcher`, registrar `warn!`/`error!` ao fim do stream e reiniciar com backoff.

### WR-08 [nvpanel-daemon] Checagem de acessibilidade de `/dev/nvidia-modeset` como root e indice NvAPI nao correlacionado por PCI Bus ID
- **file**: `crates/nvpanel-daemon/src/dbus_service.rs`, `crates/nvpanel-daemon/src/hw/nvml.rs`
- **line**: `crates/nvpanel-daemon/src/dbus_service.rs:549-551`, `crates/nvpanel-daemon/src/hw/nvml.rs:186-195`
- **issue**:
  - `is_nvkms_device_accessible` roda como **root** e apenas executa `std::fs::metadata(path).is_ok()`. Mesmo se `/dev/nvidia-modeset` estiver com permissao `0600` (inacessivel ao `nvpanel-kde` nao-root), o diagnostico reporta `nvkms_device_accessible = true`.
  - `RealGpuBackend::read_vf_curve` passa `self.gpu_index as usize` diretamente para `NvApi::read_vf_curve_with_reference`. Em sistemas multi-GPU, a ordem de enumeracao de NVML e `NvAPI_EnumPhysicalGPUs` nao e garantida como identica.
- **fix**: Inspecionar `MetadataExt::mode()` verificando `(mode & 0o006) == 0o006` (ou se e char device com permissao de leitura/escrita para usuario nao-root/grupo apropriado). Em `NvApi`, correlacionar o handle por PCI Bus ID ou documentar/restringir explicitamente para GPU unica ate implementar matching PCI.

### WR-09 [nvpanel-daemon] `acquire_lease_as` muta o hardware sem criar `applying.lock`
- **file**: `crates/nvpanel-daemon/src/dbus_service.rs`
- **line**: `crates/nvpanel-daemon/src/dbus_service.rs:238-280`
- **issue**: Diferente de `apply_profile_authorized`, `acquire_lease_as` aplica um perfil salvo (power limit, offsets, fan curve) sem adquirir nem agendar liberacao de `applying.lock`. Embora `AcquireLease` nao grave `boot.toml`, se um perfil de jogo travar o kernel durante a aplicacao, nao ha registro de `applying.lock` no watchdog.
- **fix**: Envolver a aplicacao efetiva em `acquire_lease_as` com o mesmo helper de `applying.lock` (com cancelamento/geracao conforme WR-01), liberando-o apos a janela de estabilizacao.

### WR-10 [nvpanel-kde] Watchers DRM netlink e `login1` morrem permanentemente em erros transitorios ou `ENOBUFS`
- **file**: `crates/nvpanel-kde/src/watchers.rs`
- **line**: `crates/nvpanel-kde/src/watchers.rs:100-156, 212-272`
- **issue**:
  - Se `Connection::system()`, `Login1ManagerProxy::new()` ou `receive_prepare_for_sleep()` falhar durante o boot da sessao grafica, `spawn_login1_sleep_watcher` faz `return` imediato sem retry. A reaplicacao pos-suspensao fica permanentemente desabilitada ate reiniciar o servico.
  - Em `spawn_drm_uevent_watcher`, qualquer erro de `recv_uevent_packet` (incluindo **`ENOBUFS`**, normal em rajadas de eventos `NETLINK_KOBJECT_UEVENT` no Linux) faz `return` imediato, matando o watcher permanentemente.
- **fix**: Tratar `ENOBUFS` com `warn!`, `reapplier.trigger("drm_uevent_enobufs")` e `continue`. No watcher `login1`, envolver conexao/assinatura em loop com backoff exponencial respeitando `shutdown_rx`.

### WR-11 [nvpanel-kde] Fallback inseguro para `/tmp/nvpanel/` quando `XDG_*` e `HOME` estao vazios
- **file**: `crates/nvpanel-kde/src/color_state.rs`, `crates/nvpanel-kde/src/icc.rs`
- **line**: `crates/nvpanel-kde/src/color_state.rs:75-90`, `crates/nvpanel-kde/src/icc.rs:237-253`
- **issue**: Se `XDG_CONFIG_HOME`/`XDG_DATA_HOME` e `HOME` estiverem ausentes ou vazios, `default_path()` e `default_dir()` retornam `/tmp/nvpanel/kde-color.toml` e `/tmp/nvpanel/icc`. Em sistemas multiusuario, `/tmp` e world-writable (`1777`); outro usuario local poderia pre-criar `/tmp/nvpanel` (ou um symlink) para interferir nos arquivos de cor/ICC ou ler configuracoes.
- **fix**: Remover o fallback fixo em `/tmp/nvpanel`. Retornar `Result<PathBuf, ...>` (ou usar `XDG_RUNTIME_DIR`, que e `0700` do usuario) e falhar fechado caso nenhum diretorio privado do usuario exista.

### WR-12 [nvpanel-kde] Race condition entre `set_vibrance`, `reapply_saved_color` e `apply_color_calibration`
- **file**: `crates/nvpanel-kde/src/dbus_service.rs`, `crates/nvpanel-kde/src/color_state.rs`
- **line**: `crates/nvpanel-kde/src/dbus_service.rs:199-257`, `crates/nvpanel-kde/src/color_state.rs:208-258`
- **issue**: `KdeState::apply_lock` protege apenas `apply_mode` e `revert_display_change`. `set_vibrance`, `reapply_saved_color` e `apply_color_calibration` rodam sem serializacao mutua. Uma reaplicacao automatica (debounce DRM/`login1`) pode ler um valor antigo de `kde-color.toml`, sofrer um `set_vibrance(0)` concorrente que grava no hardware e no TOML, e em seguida aplicar o valor antigo no hardware. De modo analogo, duas chamadas `apply_color_calibration` concorrentes podem sobrescrever `<output>_sdr.icc` fora de ordem em relacao a execucao do `kscreen-doctor`.
- **fix**: Adicionar um `color_lock: tokio::sync::Mutex<()>` (ou `std::sync::Mutex` fora de `await` + `tokio::sync::Mutex` para `kscreen-doctor`) serializando `set_vibrance`, `reapply_saved_color`, `apply_color_calibration` e `set_icc_profile`.

### WR-13 [nvpanel-kde] `kscreen-doctor` sem timeout pode travar `apply_lock`/rollback, e `validate_icc_path` aceita caminhos relativos e symlinks
- **file**: `crates/nvpanel-kde/src/kscreen.rs`
- **line**: `crates/nvpanel-kde/src/kscreen.rs:88-115, 331-361`
- **issue**:
  - `RealKScreenRunner::exec_command` aguarda `Command::output().await` sem timeout. Se `kscreen-doctor` travar (stall do KWin), `KdeState::apply_lock` fica retido indefinidamente, impedindo `revert_display_change()` e travando o rollback automatico de 15s.
  - `validate_icc_path` nao exige `path.is_absolute()` (caminhos relativos como `./cal.icc` sao resolvidos contra o CWD de `nvpanel-kde`, nao do cliente) e usa `std::fs::metadata` (segue symlinks terminando em `.icc` para qualquer arquivo regular no sistema).
- **fix**: Envolver `Command::output().await` em `tokio::time::timeout(Duration::from_secs(10), ...)` com `kill_on_drop(true)`. Em `validate_icc_path`, exigir `path.is_absolute()` e validar `symlink_metadata`/canonicalizacao dentro de diretorios permitidos (ou recusar symlinks conforme politica desejada).

### WR-14 [nvpanel-kde] `list_outputs` faz O(N) ciclos completos `AllocDevice`/`FreeDevice` e `get_vibrance` engole todos os erros NVKMS
- **file**: `crates/nvpanel-kde/src/dbus_service.rs`, `crates/nvpanel-kde/src/color.rs`
- **line**: `crates/nvpanel-kde/src/dbus_service.rs:59-81`, `crates/nvpanel-kde/src/color.rs:107-137`
- **issue**: Em `list_outputs`, para cada saida reportada pelo KScreen e chamado `self.color.get_vibrance(&output.name)`, que aloca o device NVKMS, enumera todas as saidas e atributos, e libera o device. Em setups com 2-3 monitores, cada `ListOutputs` faz 2-3x mais ioctls desnecessarios. Alem disso, `RealNvkmsBackend::get_vibrance` converte **qualquer** `NvkmsError` (incluindo `IoctlFailed`, `AbiMismatch` e `LockPoisoned`) em `Ok(0)`, ocultando falhas reais de ABI/driver.
- **fix**: Expor `get_all_vibrances()` / reutilizar `client.list_displays()` uma unica vez em `list_outputs`, mapeando `output_name -> vibrance` em `HashMap`. Em `RealNvkmsBackend::get_vibrance`, retornar fallback `Ok(0)` apenas para `OutputNotFound` e `AttributeUnsupported`, propagando `AbiMismatch`, `IoctlFailed` e `LockPoisoned`.

### WR-15 [nvpanel-cli] `nvpanel-run` inicia o processo filho antes de adquirir o lease da GPU
- **file**: `crates/nvpanel-cli/src/runner.rs`
- **line**: `crates/nvpanel-cli/src/runner.rs:60-85`
- **issue**: `Command::new(&args.command)...spawn()` executa na linha 63 e `proxy.acquire_lease` ocorre apenas na linha 73. Se o perfil nao existir, o daemon estiver parado ou Polkit negar, o jogo/app ja iniciou execucao (podendo abrir janela ou modificar arquivos) antes de receber `SIGKILL`. Quando tem sucesso, o processo filho pode inicializar com clocks stock antes do lease terminar de aplicar.
- **fix**: Adquirir o lease **antes** de chamar `Command::spawn()` (passando `std::process::id()`), e chamar `proxy.release_lease()` caso `spawn()` falhe.

### WR-16 [nvpanel-ui] Loop de polling sem guarda apos expiracao do rollback e nova conexao D-Bus a cada segundo
- **file**: `crates/nvpanel-ui/src/app.rs`, `crates/nvpanel-ui/src/ipc.rs`
- **line**: `crates/nvpanel-ui/src/app.rs:483-508, 557-579`, `crates/nvpanel-ui/src/ipc.rs:84-143`
- **issue**:
  - Em `Message::Tick`, quando `self.pending_change.active` e `remaining_rollback_secs == 0`, a UI dispara `ipc::fetch_pending_change()` a cada 1s sem flag `in_flight` e sem atualizar `kde_status` em caso de `ServiceUnknown`, podendo sobrescrever o banner de erro em loop caso `nvpanel-kde` caia durante o rollback.
  - Todas as funcoes de `ipc.rs` criam e autenticam uma nova `Connection::system()` ou `Connection::session()` por chamada (inclusive o polling de 1Hz), gerando overhead evitavel de sockets/SASL no D-Bus.
- **fix**: Adicionar `pending_sync_in_flight: bool` (com transicao para `ServiceStatus::Offline` ao falhar) e reutilizar conexoes D-Bus em `OnceCell`/cache (invalidando apenas em erro de transporte).

### WR-17 [nvpanel-ui] Race em `ReconnectDaemon` permite resposta antiga marcar daemon como `Offline`
- **file**: `crates/nvpanel-ui/src/app.rs`
- **line**: `crates/nvpanel-ui/src/app.rs:452-469, 509-539`
- **issue**: `ReconnectAll` e `ReconnectDaemon` resetam `self.telemetry_in_flight = false` enquanto uma chamada anterior `fetch_daemon_telemetry()` ainda pode estar pendente. Se a chamada antiga falhar apos o novo `DaemonSnapshotLoaded(Ok)` conectar, `TelemetryLoaded(Err)` rebaixa `self.daemon_status` de volta para `Offline`.
- **fix**: Manter um contador `daemon_epoch: u64` incrementado em `ReconnectDaemon`/`ReconnectAll` e descartar mensagens `TelemetryLoaded` / `DaemonSnapshotLoaded` cujo `epoch` nao coincida com o atual.

### WR-18 [nvpanel-nvkms] Colisao de `output_name` em multi-GPU e falha de um unico `dpy_id` aborta toda a enumeracao
- **file**: `crates/nvpanel-nvkms/src/client.rs`
- **line**: `crates/nvpanel-nvkms/src/client.rs:264-323, 352-370, 425-575`
- **issue**:
  - `drm_type_counters` e `physical_dedup` sao locais a `enumerate_device_displays` (por `rm_device_id`). Em sistemas com 2 GPUs NVIDIA, ambas produzem `DP-1` e `set_digital_vibrance("DP-1", ...)` sempre atinge a primeira GPU.
  - Um erro em `query_dpy_static_data` (`client.rs:428`) ou `NVKMS_IOCTL_QUERY_DPY_DYNAMIC_DATA` (`client.rs:492`) para qualquer `dpy_id` invalido ou desconectado interrompe toda a funcao com `?`, impedindo a listagem das demais saidas validas.
- **fix**: Compartilhar contadores/dedup ou qualificar saidas quando `rm_device_ids.len() > 1`; registrar `debug!` e usar `continue` caso um `dpy_id` individual falhe em `query_dpy_static_data`/`QUERY_DPY_DYNAMIC_DATA`.

### WR-19 [system/dbus] Regra `<allow send_destination="org.nvpanel.Daemon"/>` excessivamente permissiva
- **file**: `system/dbus/org.nvpanel.Daemon.conf`
- **line**: `system/dbus/org.nvpanel.Daemon.conf:12-22`
- **issue**: A linha 13 (`<allow send_destination="org.nvpanel.Daemon"/>` sem `send_interface`) libera envio para **qualquer** interface do servico por qualquer usuario local, tornando redundantes as regras especificas das linhas 14–21 (`org.nvpanel.Daemon`, `Introspectable`, `Peer`, `Properties`) e expondo automaticamente interfaces futuras nao listadas.
- **fix**: Remover a linha 13 generica e manter apenas as regras explicitas com `send_interface` (linhas 14–21).

### WR-20 [nvpanel-core] `validate_output_name` aceita `'-'` como primeiro caractere
- **file**: `crates/nvpanel-core/src/lib.rs`
- **line**: `crates/nvpanel-core/src/lib.rs:478-488`
- **issue**: A validacao permite strings iniciando com `'-'` (ex.: `"--help"` ou `"-x"`). Embora `kscreen-doctor` atualmente prefixe com `"output."`, aceitar nomes iniciando com hifen enfraquece a defesa em profundidade da fronteira IPC.
- **fix**: Exigir que o primeiro byte seja alfanumerico ASCII (`output_name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)`).

---

## Achados Info

### IN-01 [nvpanel-core] Cast `as i32` sem checagem em `enforce_monotonic_vf` e inconsistencia serde entre enums
- **file**: `crates/nvpanel-core/src/lib.rs`
- **line**: `crates/nvpanel-core/src/lib.rs:497-556, 706-717`
- **issue**: `let diff = (floor_freq - p.effective_freq_khz) as i32;` pode sofrer wrap se a diferenca exceder `i32::MAX` (improvavel em kHz reais, mas facil de blindar com `i32::try_from(...).unwrap_or(i32::MAX)`). Alem disso, `TimingStandard` e `ColorProfileTarget` usam `#[serde(try_from = "u8", into = "u8")]` (sempre numericos mesmo em JSON/TOML), diferente de `CoreMode` e `FanMode` (strings em formatos legiveis).
- **fix**: Substituir `as i32` por `i32::try_from(...).unwrap_or(i32::MAX)` e padronizar se `TimingStandard`/`ColorProfileTarget` forem persistidos em TOML no futuro.

### IN-02 [nvpanel-core] `FanCurveConfig::validate` nao restringe ordem nao-decrescente de `speed_percent`
- **file**: `crates/nvpanel-core/src/lib.rs`
- **line**: `crates/nvpanel-core/src/lib.rs:282-306`
- **issue**: Uma curva como `[(40°C, 80%), (70°C, 20%)]` e aceita pela validacao. Pode ser intencional para casos raros, mas normalmente indica erro de configuracao.
- **fix**: Documentar explicitamente a politica ou emitir validacao/alerta na UI ao permitir velocidades decrescentes com aumento de temperatura.

### IN-03 [nvpanel-nvkms] Sondas redundantes no startup, validacao condicional de `RANGE` e erros descartados em atributos
- **file**: `crates/nvpanel-nvkms/src/client.rs`, `crates/nvpanel-kde/src/color.rs`
- **line**: `crates/nvpanel-nvkms/src/client.rs:96-179, 294-305, 517-545`, `crates/nvpanel-kde/src/color.rs:44-55`
- **issue**: `RealNvkmsBackend::probe_or_fallback()` chama `NvkmsClient::probe()` e logo em seguida `NvkmsClient::open()`, executando leitura de `/proc/driver/nvidia/version` e ciclos `AllocDevice`/`QueryDisp`/`FreeDevice` redundantes (com pequena janela TOCTOU entre probe e open). Em `set_digital_vibrance`, se `valid.type_ != NV_KMS_ATTRIBUTE_TYPE_RANGE`, o range nao e checado antes do `SET_DPY_ATTRIBUTE`. Em `enumerate_device_displays`, erros de `query_dpy_attribute_value` sao descartados silenciosamente com `.ok()`.
- **fix**: Adicionar um helper `probe_and_open()` que retorna `(NvkmsProbeResult, Option<NvkmsClient>)` em uma unica passagem; rejeitar `valid.type_ != RANGE` em `set_digital_vibrance` com `AttributeUnsupported`; logar falhas de atributo em `debug!`.

### IN-04 [nvpanel-daemon] `File::create` em arquivos `.tmp` e ausencia de `fsync` do diretorio pai apos `rename`
- **file**: `crates/nvpanel-daemon/src/profiles.rs`, `crates/nvpanel-daemon/src/watchdog.rs`
- **line**: `crates/nvpanel-daemon/src/profiles.rs:178-208`, `crates/nvpanel-daemon/src/watchdog.rs:165-197`
- **issue**: Diferente de `color_state.rs` e `icc.rs` (que usam `OpenOptions::create_new(true)`), `profiles.rs` e `watchdog.rs` usam `File::create(&tmp_path)`. Alem disso, nenhum dos 4 escritores atomicos executa `sync_all()` no diretorio pai apos `fs::rename()` (durabilidade total em queda de energia).
- **fix**: Padronizar com `OpenOptions::new().write(true).create_new(true)` e opcionalmente sincronizar o descritor do diretorio pai apos `rename`.

### IN-05 [nvpanel-daemon] Perda de 1 kHz na normalizacao de `offset_khz` em `GPC2CLK`
- **file**: `crates/nvpanel-daemon/src/hw/nvapi.rs`
- **line**: `crates/nvpanel-daemon/src/hw/nvapi.rs:341-352`
- **issue**: `normalize_vf_points` divide `base_freq_khz` e `effective_freq_khz` por `divisor` antes de subtrair para calcular `offset_khz`, podendo perder 1 kHz por truncamento inteiro em offsets impares de `GPC2CLK`.
- **fix**: Calcular `offset_khz = (raw_effective - raw_base) / divisor` usando `i64`.

### IN-06 [nvpanel-daemon] `expect()` no spawn do worker, `active_lease_count = 0` no fan loop e helper `schedule_lock_release` propenso a panico
- **file**: `crates/nvpanel-daemon/src/hw/worker.rs`, `crates/nvpanel-daemon/src/watchdog.rs`
- **line**: `crates/nvpanel-daemon/src/hw/worker.rs:75-78, 302`, `crates/nvpanel-daemon/src/watchdog.rs:232-241`
- **issue**: `HardwareWorkerHandle::spawn_with_interval` usa `.expect(...)` ao criar a thread (aceitavel no boot, mas menos limpo que retornar `io::Result`); `step_fan_curve` passa `0` como `active_lease_count` para `read_telemetry` (inofensivo hoje pois so le `temp_c`); `watchdog::schedule_lock_release` usa `Handle::current()` diretamente (mantido por compatibilidade, podendo causar panico se alguem chama-lo acidentalmente de `zruntime`).
- **fix**: Considerar `try_spawn` e marcar `schedule_lock_release` como `#[deprecated]` em favor de `schedule_lock_release_on` (ou `#[cfg(test)]` se sem chamadores de producao).

### IN-07 [nvpanel-daemon] `RealPolkitAuthorizer` recria proxy a cada chamada mutavel sem timeout explicito
- **file**: `crates/nvpanel-daemon/src/polkit.rs`
- **line**: `crates/nvpanel-daemon/src/polkit.rs:69-96`
- **issue**: `PolkitAuthorityProxy::new(&self.connection)` e instanciado em toda requisicao mutavel, e nao ha timeout de seguranca caso `polkitd` trave (lembrando que prompts interativos de senha legitimamente aguardam o usuario, entao um timeout deve ser alto, ex.: 120s).
- **fix**: Cachear o `PolkitAuthorityProxy` em `RealPolkitAuthorizer` e avaliar timeout generoso em `check_authorization`.

### IN-08 [nvpanel-kde] `set_vibrance` executa ioctl NVKMS e `fsync` bloqueantes diretamente na thread `zruntime`
- **file**: `crates/nvpanel-kde/src/dbus_service.rs`
- **line**: `crates/nvpanel-kde/src/dbus_service.rs:199-214`
- **issue**: `set_vibrance` e sincrono e executa `open`/`ioctl`/`close` em `/dev/nvidia-modeset` e gravacao + `sync_all()` em disco diretamente na thread do executor `zbus`, podendo atrasar outras chamadas D-Bus concorrentes caso o disco esteja sob carga.
- **fix**: Despachar a operacao bloqueante via `self.runtime.spawn_blocking(...)` (com o lock de cor de WR-12).

### IN-09 [nvpanel-kde] `reapply_saved_vibrance` retorna `Ok(0)` mesmo quando todas as aplicacoes falham
- **file**: `crates/nvpanel-kde/src/color_state.rs`
- **line**: `crates/nvpanel-kde/src/color_state.rs:233-257`
- **issue**: Falhas em `color.set_vibrance` durante a reaplicacao geram apenas `warn!` e retornam `Ok(reapplied)`. Chamadores como `nvpanel-cli display reapply-color` exibem sucesso (`0 saida(s)`) mesmo com erro em todas as saidas conectadas.
- **fix**: Contabilizar falhas e retornar erro resumido quando `attempted > 0 && reapplied == 0`.

### IN-10 [nvpanel-kde] `expires_unix_secs` baseado em `SystemTime` e `revert_now` limpa transacao antes de confirmar sucesso
- **file**: `crates/nvpanel-kde/src/rollback.rs`
- **line**: `crates/nvpanel-kde/src/rollback.rs:93-105, 199-218`
- **issue**: Embora o timer real use `tokio::time::sleep` (monotonico), `expires_unix_secs` usa `SystemTime::now()`, sujeito a saltos de NTP na exibicao do countdown. Em `revert_now`, `guard.take()` limpa a transacao antes de `self.bridge.apply_mode` concluir; se o revert falhar, o estado pendente desaparece.
- **fix**: Expor `remaining_secs` calculado com `Instant` se desejado, ou manter `SystemTime` sabendo do limite; em `revert_now`, manter/restaurar o estado em caso de falha ou registrar erro de recuperacao manual.

### IN-11 [nvpanel-cli] Mensagens HDR exibem `sRGB` em vez de `EDID`, prazo fixo de 15s e falta de timeout/hints `ServiceUnknown`
- **file**: `crates/nvpanel-cli/src/display.rs`, `crates/nvpanel-cli/src/main.rs`
- **line**: `crates/nvpanel-cli/src/display.rs:359, 482, 522, 552`, `crates/nvpanel-cli/src/main.rs:71-80`
- **issue**: Para o alvo HDR, o CLI imprime `"(nenhum / sRGB)"` e `"restaurado para sRGB"` (em vez de `EDID`, que e o que `kscreen.rs` aplica no Plasma 6). A linha 482 fixa `"em 15 segundos"`. Chamadas D-Bus no CLI nao tem timeout e imprimem erros brutos como `ServiceUnknown` sem orientar `systemctl status nvpanel-daemon` / `systemctl --user status nvpanel-kde`.
- **fix**: Diferenciar `"EDID"` para `ColorProfileTarget::Hdr` nas mensagens e formatar erros `ServiceUnknown` com dica de servico.

### IN-12 [nvpanel-ui / nvpanel-cli] Duplicacao de proxies D-Bus, rotulo `"Restaurar sRGB"` no alvo HDR e sobrescrita do slider em `VibranceApplied`
- **file**: `crates/nvpanel-ui/src/ipc.rs`, `crates/nvpanel-cli/src/proxy.rs`, `crates/nvpanel-cli/src/kde_proxy.rs`, `crates/nvpanel-ui/src/views/display.rs`, `crates/nvpanel-ui/src/app.rs`
- **line**: `crates/nvpanel-ui/src/ipc.rs:16-50`, `crates/nvpanel-ui/src/views/display.rs:527`, `crates/nvpanel-ui/src/app.rs:801-814`
- **issue**: Traits `#[zbus::proxy]` estao duplicadas em `nvpanel-cli`, `nvpanel-ui` e testes com strings literais em vez de `nvpanel_core::dbus::*`. O botao `"Restaurar sRGB"` nao altera o rotulo para `"Restaurar EDID"` quando HDR esta selecionado. Se o usuario arrastar o slider de Vibrance enquanto `ApplyVibrance` esta em voo, `VibranceApplied(Ok(old_val))` sobrescreve o slider para o valor antigo.
- **fix**: Reaproveitar constantes de `nvpanel_core::dbus` (ou feature opcional `dbus-client` em `nvpanel-core`? Apenas evitar dependencias extras desnecessarias), ajustar rotulo do botao conforme `form.target` e so atualizar `vibrance_slider` se nao houver novo arraste pendente.

### IN-13 [scripts / Cargo.toml] Cobertura parcial em `scripts/ci-check.sh` e feature `tokio/full` nos clientes
- **file**: `scripts/ci-check.sh`, `Cargo.toml`
- **line**: `scripts/ci-check.sh:14, 21`, `Cargo.toml:30`
- **issue**: `ci-check.sh` verifica chamadas `tokio::(spawn|time|process)|AsyncFd` apenas em `crates/*/src/dbus_service.rs` (nao nos helpers chamados por ele) e a lista `FORBIDDEN_DEPS` nao inclui `libloading` nem `libc`. Alem disso, `tokio = { version = "1.42", features = ["full"] }` no workspace compila features desnecessarias nos binarios leves `nvpanel-ui` e `nvpanel-cli`.
- **fix**: Incluir `libloading|libc` em `FORBIDDEN_DEPS`, estender o lint para `watchdog.rs`/`rollback.rs`/`kscreen.rs`/`color_state.rs` (com allowlist explicita para `Handle` injetado), e considerar granularidade de features do `tokio`.

### IN-14 [nvpanel-daemon] `restore_snapshot` usa leitura de tacometro como alvo manual da ventoinha
- **file**: `crates/nvpanel-daemon/src/hw/nvml.rs`
- **line**: `crates/nvpanel-daemon/src/hw/nvml.rs:206-219, 288-297`
- **issue**: `snapshot()` coleta `dev.fan_speed(fan_index)`, que em algumas GPUs/drivers representa a velocidade instantanea atual e nao necessariamente o duty cycle manual anteriormente configurado. No rollback de um `apply_profile` que falhou, a ventoinha manual pode voltar com leve desvio em relacao ao setpoint anterior.
- **fix**: Rastrear o ultimo setpoint manual aplicado no `HardwareWorkerHandle` (usando-o como prioridade no rollback quando em modo manual/curva).

---

## Resumo por Crate e Severidade

| Crate / Area | Critical | Warning | Info | Total |
| :--- | :---: | :---: | :---: | :---: |
| `nvpanel-daemon` | 2 (CR-01, CR-02) | 9 (WR-01..WR-09) | 5 (IN-04..IN-07, IN-14) | 16 |
| `nvpanel-kde` | 0 | 5 (WR-10..WR-14) | 3 (IN-08..IN-10) | 8 |
| `nvpanel-ui` | 0 | 2 (WR-16, WR-17) | 1 (IN-12) | 3 |
| `nvpanel-cli` | 0 | 1 (WR-15) | 1 (IN-11) | 2 |
| `nvpanel-nvkms` | 0 | 1 (WR-18) | 1 (IN-03) | 2 |
| `nvpanel-core` | 0 | 1 (WR-20) | 2 (IN-01, IN-02) | 3 |
| `system/` & `scripts/` | 0 | 1 (WR-19) | 1 (IN-13) | 2 |
| **Total** | **2** | **20** | **14** | **36** |

## Bloqueadores Prioritarios (Recomendacao Pre-Fix / Pre-Fase 3B)

1. **CR-01 (`nvpanel-daemon`)**: Blindar o worker de hardware com canal limitado + execucao prioritaria de `step_fan_curve` + cache TTL de telemetria para eliminar o risco de starvation termico via D-Bus nao autenticado.
2. **CR-02 (`system/systemd` + `nvpanel-daemon`)**: Condicionar a remocao de `applying.lock` em `nvpanel-daemon --reset` a `SERVICE_RESULT == "success"` para preservar o anti-bootloop em crashes de userspace.
3. **WR-01 / WR-02 / WR-03 (`nvpanel-daemon`)**: Corrigir geracao do timer de `applying.lock`, resolver `pid` real via `GetConnectionUnixProcessID` em `AcquireLease`, e evitar perda do lease quando `release_lease_as` falha ao restaurar o perfil anterior.
4. **WR-10 / WR-11 / WR-12 / WR-13 (`nvpanel-kde`)**: Retry/recuperacao nos watchers (`ENOBUFS` e `login1`), remover fallback `/tmp/nvpanel`, serializar `set_vibrance`/`reapply_saved_color`/`apply_color_calibration` e adicionar timeout no `kscreen-doctor` + exigir caminho absoluto em `validate_icc_path`.
5. **WR-15 (`nvpanel-cli`)**: Adquirir lease **antes** de executar `Command::spawn()` no `nvpanel-run`.
