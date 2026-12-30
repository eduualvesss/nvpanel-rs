//! Ponto de entrada do `nvpanel-daemon` (root via systemd).

use anyhow::{bail, Context, Result};
use nvpanel_core::dbus::{DAEMON_BUS_NAME, DAEMON_OBJECT_PATH};
use nvpanel_core::GpuProfile;
use nvpanel_daemon::dbus_service::{
    spawn_login1_resume_watcher_with_address, spawn_name_owner_watcher_with_shutdown,
    DaemonService, DaemonState, DaemonStateConfig,
};
use nvpanel_daemon::edid_override::{EdidOverrideConfig, EdidOverrideManager};
use nvpanel_daemon::hw::backend::GpuBackend;
use nvpanel_daemon::hw::nvml::{RealGpuBackend, STOCK_TEMP_LIMIT_MAX_C, STOCK_TEMP_LIMIT_MIN_C};
use nvpanel_daemon::hw::worker::HardwareWorkerHandle;
use nvpanel_daemon::polkit::RealPolkitAuthorizer;
use nvpanel_daemon::process_watcher::spawn_process_watcher;
use nvpanel_daemon::profiles::ProfileStore;
use nvpanel_daemon::watchdog::{self, WatchdogConfig};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::watch;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;
use zbus::Connection;

#[tokio::main]
async fn main() -> Result<()> {
    init_tracing();

    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => run_daemon().await,
        [flag] if flag == "--reset" => {
            run_reset_mode();
            Ok(())
        }
        _ => bail!("uso: nvpanel-daemon [--reset]"),
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

/// Interpreta `/proc/self/status` em modo fail-closed: retorna `true` se o UID real
/// ou efetivo for `0`, ou se a linha `Uid:` estiver ausente/ilegivel.
fn is_effective_root_status(status: &str) -> bool {
    for line in status.lines() {
        let Some(rest) = line.strip_prefix("Uid:") else {
            continue;
        };
        let mut uids = rest.split_whitespace();
        let Some(real_uid) = uids.next().and_then(|v| v.parse::<u32>().ok()) else {
            return true;
        };
        let Some(effective_uid) = uids.next().and_then(|v| v.parse::<u32>().ok()) else {
            return true;
        };
        return real_uid == 0 || effective_uid == 0;
    }
    true
}

/// Resolve o caminho de `applying.lock` usado por `--reset`.
/// Como root, ignora qualquer variavel de ambiente e usa sempre `DEFAULT_LOCK_PATH`.
fn resolve_reset_lock_path(is_root: bool, env_override: Option<&str>) -> PathBuf {
    if is_root {
        return PathBuf::from(watchdog::DEFAULT_LOCK_PATH);
    }
    match env_override.map(str::trim) {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => PathBuf::from(watchdog::DEFAULT_LOCK_PATH),
    }
}

/// Permite ignorar o reset fisico de GPU em testes automatizados somente quando
/// o processo NAO esta rodando como root e `NVPANEL_TEST_SKIP_HW_RESET=1`.
fn should_skip_hw_reset_for_test(is_root: bool, env_skip: Option<&str>) -> bool {
    !is_root && env_skip == Some("1")
}

/// Normaliza a identidade estavel da GPU (UUID ou fallback PCI/nome),
/// rejeitando strings vazias ou com caracteres de controle.
fn normalize_gpu_identity(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Faz parse do arquivo `stock_temp_limit_c` associado a identidade da GPU.
/// Formato oficial:
/// ```text
/// gpu_id=<identificador>
/// temp_limit_c=<valor>
/// ```
/// Arquivos legados sem identidade ou pertencentes a outra GPU retornam `None`
/// para forcar recaptura atomica com identidade vinculada.
fn parse_persisted_stock_temp_limit(raw: &str, expected_gpu_id: &str) -> Option<u32> {
    let expected = normalize_gpu_identity(expected_gpu_id)?;
    let mut gpu_id: Option<&str> = None;
    let mut temp_limit_c: Option<u32> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(val) = trimmed.strip_prefix("gpu_id=") {
            if gpu_id.is_some() {
                return None;
            }
            gpu_id = Some(val.trim());
        } else {
            let val = trimmed.strip_prefix("temp_limit_c=")?;
            if temp_limit_c.is_some() {
                return None;
            }
            temp_limit_c = Some(val.trim().parse::<u32>().ok()?);
        }
    }

    if gpu_id != Some(expected.as_str()) {
        return None;
    }
    let parsed = temp_limit_c?;
    (STOCK_TEMP_LIMIT_MIN_C..=STOCK_TEMP_LIMIT_MAX_C)
        .contains(&parsed)
        .then_some(parsed)
}

/// Le o baseline persistido de `stock_temp_limit_c` apenas quando pertence a
/// GPU identificada por `expected_gpu_id` e esta dentro da faixa sanitaria `40..=110` C.
fn read_persisted_stock_temp_limit(path: &Path, expected_gpu_id: &str) -> Option<u32> {
    let raw = std::fs::read_to_string(path).ok()?;
    parse_persisted_stock_temp_limit(&raw, expected_gpu_id)
}

/// Le e valida o baseline persistido contra a identidade da GPU, a faixa
/// sanitaria e a faixa suportada pela VBIOS (`min_c..=max_c`).
fn read_validated_stock_temp_limit(
    path: &Path,
    expected_gpu_id: &str,
    min_c: u32,
    max_c: u32,
) -> Option<u32> {
    if min_c == 0 || max_c == 0 || min_c > max_c {
        return None;
    }
    let val = read_persisted_stock_temp_limit(path, expected_gpu_id)?;
    (min_c..=max_c).contains(&val).then_some(val)
}

/// Carrega o baseline termico persistido somente se corresponder a GPU atual
/// e o aplica no cache em memoria do backend.
fn load_matching_persisted_temp_limit(backend: &mut RealGpuBackend, stock_temp_path: &Path) {
    let Some(gpu_id) = backend.gpu_identity().map(str::to_owned) else {
        return;
    };
    if let Some(persisted) = read_persisted_stock_temp_limit(stock_temp_path, &gpu_id) {
        let _ = backend.apply_persisted_stock_temp_limit_c(persisted);
    }
}

/// Garante que `stock_temp_limit_c` contenha um baseline valido vinculado a
/// `gpu_id`, persistido atomicamente. Retorna `Ok(true)` quando o arquivo foi
/// criado/substituido, `Ok(false)` quando um baseline valido para a mesma GPU
/// ja existia ou o limite/identidade nao e suportado, e `Err` em falha de E/S.
fn ensure_stock_temp_limit_persisted(
    path: &Path,
    gpu_id: &str,
    stock_temp_c: u32,
    min_c: u32,
    max_c: u32,
) -> std::io::Result<bool> {
    let Some(normalized_id) = normalize_gpu_identity(gpu_id) else {
        return Ok(false);
    };
    if min_c == 0 || max_c == 0 || min_c > max_c {
        return Ok(false);
    }
    if read_validated_stock_temp_limit(path, &normalized_id, min_c, max_c).is_some() {
        return Ok(false);
    }
    if !(STOCK_TEMP_LIMIT_MIN_C..=STOCK_TEMP_LIMIT_MAX_C).contains(&stock_temp_c)
        || !(min_c..=max_c).contains(&stock_temp_c)
    {
        return Ok(false);
    }

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("stock_temp_limit_c");
    let tmp_path = path.with_file_name(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
    let payload = format!("gpu_id={normalized_id}\ntemp_limit_c={stock_temp_c}\n");

    let write_res = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(payload.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        if let Err(rm_err) = std::fs::remove_file(&tmp_path) {
            if rm_err.kind() != std::io::ErrorKind::NotFound {
                warn!(
                    tmp_path = %tmp_path.display(),
                    "falha ao limpar arquivo temporario de stock_temp_limit_c: {rm_err}"
                );
            }
        }
        return Err(err);
    }

    Ok(true)
}

fn using_fake_test_backend() -> bool {
    #[cfg(feature = "test-backend")]
    {
        use nvpanel_daemon::hw::test_backend::{ENV_TEST_BACKEND_CONFIG, ENV_TEST_USE_FAKE_HW};
        let use_fake_flag = std::env::var(ENV_TEST_USE_FAKE_HW).ok().as_deref() == Some("1");
        let has_config = std::env::var(ENV_TEST_BACKEND_CONFIG)
            .ok()
            .is_some_and(|v| !v.trim().is_empty());
        use_fake_flag || has_config
    }
    #[cfg(not(feature = "test-backend"))]
    {
        false
    }
}

/// Modo `ExecStopPost` (`--reset`): restaura a GPU para stock e remove
/// `/var/lib/nvpanel/applying.lock` sem subir o servidor D-Bus.
fn run_reset_mode() {
    let is_root = std::fs::read_to_string("/proc/self/status")
        .map(|status| is_effective_root_status(&status))
        .unwrap_or(true);
    let env_lock_override = std::env::var("NVPANEL_TEST_LOCK_PATH").ok();
    let env_skip_hw = std::env::var("NVPANEL_TEST_SKIP_HW_RESET").ok();

    let lock_path = resolve_reset_lock_path(is_root, env_lock_override.as_deref());

    if should_skip_hw_reset_for_test(is_root, env_skip_hw.as_deref()) {
        info!(
            "reset de hardware ignorado em modo de teste nao-root (NVPANEL_TEST_SKIP_HW_RESET=1)"
        );
    } else {
        let stock_temp_path = lock_path.with_file_name("stock_temp_limit_c");
        match RealGpuBackend::new(0, None) {
            Ok(mut backend) => {
                load_matching_persisted_temp_limit(&mut backend, &stock_temp_path);
                if let Err(err) = backend.reset_to_stock() {
                    error!("falha ao restaurar GPU para stock em --reset: {err}");
                } else {
                    info!("GPU restaurada para stock via nvpanel-daemon --reset");
                }
            }
            Err(err) => {
                error!("falha ao inicializar backend da GPU em --reset: {err}");
            }
        }
        let edid_reset_count = EdidOverrideManager::new(EdidOverrideConfig::default())
            .reset_all_persisted_kernel_overrides();
        if edid_reset_count > 0 {
            info!(
                outputs = edid_reset_count,
                "edid_override(s) restaurado(s) para hardware original em --reset"
            );
        }
    }

    let service_result = std::env::var("SERVICE_RESULT").ok();
    if watchdog::should_clear_lock_on_reset(service_result.as_deref()) {
        if let Err(err) = watchdog::release_apply_lock(&lock_path) {
            error!(
                "falha ao remover lock {} em --reset: {err}",
                lock_path.display()
            );
        } else {
            info!(
                "lock {} verificado/removido em --reset",
                lock_path.display()
            );
        }
    } else {
        warn!(
            service_result = ?service_result,
            lock = %lock_path.display(),
            "preservando applying.lock apos encerramento anormal para ativar modo seguro no proximo start"
        );
    }
}

async fn run_daemon() -> Result<()> {
    let runtime = tokio::runtime::Handle::current();

    #[cfg(feature = "test-backend")]
    let (watchdog_cfg, profiles, test_bus_address): (
        WatchdogConfig,
        ProfileStore,
        Option<String>,
    ) = {
        let mut watchdog_cfg = WatchdogConfig::default();
        let mut profiles = ProfileStore::default();
        if let Ok(lock_path) = std::env::var("NVPANEL_TEST_LOCK_PATH") {
            if !lock_path.trim().is_empty() {
                watchdog_cfg.lock_path = PathBuf::from(lock_path);
            }
        }
        let test_boot_path = std::env::var("NVPANEL_TEST_BOOT_PROFILE_PATH")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from);
        let test_profiles_dir = std::env::var("NVPANEL_TEST_PROFILES_DIR")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from);
        if let Some(ref boot_path) = test_boot_path {
            watchdog_cfg.boot_profile_path = boot_path.clone();
        }
        if test_boot_path.is_some() || test_profiles_dir.is_some() {
            let profiles_dir = test_profiles_dir
                .unwrap_or_else(|| PathBuf::from(nvpanel_daemon::profiles::DEFAULT_PROFILES_DIR));
            profiles = ProfileStore::new(profiles_dir, watchdog_cfg.boot_profile_path.clone());
        }
        let bus_addr = std::env::var("NVPANEL_TEST_BUS_ADDRESS")
            .ok()
            .filter(|v| !v.trim().is_empty());
        (watchdog_cfg, profiles, bus_addr)
    };
    #[cfg(not(feature = "test-backend"))]
    let (watchdog_cfg, profiles, test_bus_address): (
        WatchdogConfig,
        ProfileStore,
        Option<String>,
    ) = (WatchdogConfig::default(), ProfileStore::default(), None);

    let boot_plan = watchdog::resolve_boot_startup(&watchdog_cfg, &profiles);
    #[cfg(feature = "test-backend")]
    let (safe_mode_active, safe_mode_reason) = {
        let mut active = boot_plan.safe_mode_active;
        let mut reason = boot_plan.safe_mode_reason;
        if let Ok(force_val) = std::env::var("NVPANEL_TEST_SAFE_MODE_FORCE") {
            let trimmed = force_val.trim();
            if !trimmed.is_empty() && trimmed != "0" && !trimmed.eq_ignore_ascii_case("false") {
                active = true;
                reason = if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") {
                    String::from("forcado via NVPANEL_TEST_SAFE_MODE_FORCE")
                } else {
                    trimmed.to_owned()
                };
            }
        }
        (active, reason)
    };
    #[cfg(not(feature = "test-backend"))]
    let (safe_mode_active, safe_mode_reason) =
        (boot_plan.safe_mode_active, boot_plan.safe_mode_reason);

    let stock_temp_path = watchdog_cfg
        .lock_path
        .parent()
        .map(|parent| parent.join("stock_temp_limit_c"));

    let (worker, gpu_identity) = spawn_hw_worker(stock_temp_path.as_deref())?;

    if !using_fake_test_backend() {
        if let (Some(ref stock_temp_path), Some(ref gpu_id)) = (&stock_temp_path, &gpu_identity) {
            match worker.read_limits().await {
                Ok(limits) => match ensure_stock_temp_limit_persisted(
                    stock_temp_path,
                    gpu_id,
                    limits.temp_default_c,
                    limits.temp_min_c,
                    limits.temp_max_c,
                ) {
                    Ok(true) => {
                        info!(
                            path = %stock_temp_path.display(),
                            gpu_id = %gpu_id,
                            temp_c = limits.temp_default_c,
                            "baseline stock_temp_limit_c persistido atomicamente"
                        );
                    }
                    Ok(false) => {}
                    Err(err) => {
                        warn!(
                            path = %stock_temp_path.display(),
                            "falha ao persistir stock_temp_limit_c: {err}"
                        );
                    }
                },
                Err(err) => {
                    warn!("falha ao ler limites da GPU para persistir stock_temp_limit_c: {err}");
                }
            }
        }
    }

    let vf_clock_divisor = match worker.read_vf_curve().await {
        Ok(reading) => reading.clock_domain_divisor,
        Err(err) => {
            warn!("leitura inicial da curva V/F indisponivel ({err}); usando divisor padrao 1");
            1
        }
    };

    let mut initial_base_profile = GpuProfile::stock_default();
    let mut boot_lock_active = false;

    if let Some(boot_profile) = boot_plan.boot_profile_to_apply {
        info!("aplicando perfil de boot '{}'", boot_profile.name);
        match watchdog::acquire_apply_lock(&watchdog_cfg.lock_path) {
            Ok(()) => match worker.apply_profile(boot_profile.clone()).await {
                Ok(()) => {
                    initial_base_profile = boot_profile;
                    boot_lock_active = true;
                    info!("perfil de boot aplicado; lock sera liberado apos estabilizacao");
                }
                Err(err) => {
                    error!(
                        "falha ao aplicar perfil de boot '{}': {err}; mantendo stock",
                        boot_profile.name
                    );
                    if let Err(lock_err) = watchdog::release_apply_lock(&watchdog_cfg.lock_path) {
                        warn!("falha ao liberar applying.lock apos erro no boot: {lock_err}");
                    }
                }
            },
            Err(err) => {
                error!(
                    "falha ao criar applying.lock antes do perfil de boot: {err}; mantendo stock"
                );
            }
        }
    }

    let connection = match test_bus_address.as_deref() {
        Some(addr) => zbus::connection::Builder::address(addr)
            .build()
            .await
            .with_context(|| format!("falha ao conectar no D-Bus privado {addr}"))?,
        None => Connection::system()
            .await
            .context("falha ao conectar no System D-Bus")?,
    };
    let polkit = Arc::new(RealPolkitAuthorizer::new(connection.clone()));

    let edid_override = Arc::new(EdidOverrideManager::new(EdidOverrideConfig::default()));
    if !safe_mode_active && !using_fake_test_backend() {
        let edid_has_modes = edid_override.has_persisted_modes();
        let mut acquired_edid_lock = false;
        if edid_has_modes && !boot_lock_active {
            match watchdog::acquire_apply_lock(&watchdog_cfg.lock_path) {
                Ok(()) => {
                    boot_lock_active = true;
                    acquired_edid_lock = true;
                }
                Err(err) => {
                    warn!("falha ao criar applying.lock antes de reaplicar modos EDID no startup: {err}");
                }
            }
        }
        let edid_startup = Arc::clone(&edid_override);
        match runtime
            .spawn_blocking(move || edid_startup.reapply_persisted_on_startup())
            .await
        {
            Ok(applied_outputs) => {
                if acquired_edid_lock && applied_outputs == 0 {
                    if let Err(lock_err) = watchdog::release_apply_lock(&watchdog_cfg.lock_path) {
                        warn!(
                            "falha ao liberar applying.lock apos startup sem EDID aplicado: {lock_err}"
                        );
                    } else {
                        boot_lock_active = false;
                    }
                }
            }
            Err(err) => {
                warn!("falha ao reaplicar modos customizados EDID no startup: {err}");
                if acquired_edid_lock {
                    if let Err(lock_err) = watchdog::release_apply_lock(&watchdog_cfg.lock_path) {
                        warn!(
                            "falha ao liberar applying.lock apos erro no startup EDID: {lock_err}"
                        );
                    } else {
                        boot_lock_active = false;
                    }
                }
            }
        }
    }

    let state = Arc::new(
        DaemonState::new(DaemonStateConfig {
            worker: worker.clone(),
            base_profile: initial_base_profile,
            profiles,
            watchdog: watchdog_cfg,
            polkit,
            runtime,
            safe_mode_active,
            safe_mode_reason,
            vf_clock_divisor,
        })
        .with_edid_override(edid_override),
    );

    if boot_lock_active {
        state.schedule_boot_lock_release();
    }

    let service = DaemonService::new(Arc::clone(&state));
    connection
        .object_server()
        .at(DAEMON_OBJECT_PATH, service)
        .await
        .with_context(|| format!("falha ao registrar objeto D-Bus em {DAEMON_OBJECT_PATH}"))?;

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let watcher_handle = spawn_name_owner_watcher_with_shutdown(
        connection.clone(),
        Arc::clone(&state),
        shutdown_rx.clone(),
    );
    let resume_watcher_handle = spawn_login1_resume_watcher_with_address(
        Arc::clone(&state),
        shutdown_rx.clone(),
        test_bus_address,
    );
    let mut process_watcher_handle = spawn_process_watcher(Arc::clone(&state), shutdown_rx);

    connection
        .request_name(DAEMON_BUS_NAME)
        .await
        .with_context(|| format!("falha ao adquirir nome D-Bus {DAEMON_BUS_NAME}"))?;

    info!(
        "nvpanel-daemon pronto em {DAEMON_BUS_NAME} ({DAEMON_OBJECT_PATH}), safe_mode={safe_mode_active}"
    );

    wait_for_shutdown_signal().await?;
    info!("sinal de encerramento recebido; finalizando nvpanel-daemon");

    let _ = shutdown_tx.send(true);
    let shutdown_timeout = std::time::Duration::from_secs(3);
    let waited = tokio::time::timeout(shutdown_timeout, &mut process_watcher_handle).await;
    if waited.is_err() {
        warn!("timeout ao aguardar encerramento do watcher auto_switch; abortando task");
        process_watcher_handle.abort();
    }
    watcher_handle.abort();
    resume_watcher_handle.abort();
    if let Err(err) = worker.shutdown().await {
        error!("erro ao encerrar thread dedicada de hardware: {err}");
    }

    Ok(())
}

fn spawn_hw_worker(
    stock_temp_path: Option<&Path>,
) -> Result<(HardwareWorkerHandle, Option<String>)> {
    #[cfg(feature = "test-backend")]
    if using_fake_test_backend() {
        use nvpanel_daemon::hw::test_backend::FaultInjectingBackend;
        info!("iniciando FaultInjectingBackend (feature = test-backend)");
        let backend = FaultInjectingBackend::from_env();
        let handle = HardwareWorkerHandle::try_spawn(backend)
            .context("falha ao iniciar thread dedicada nvpanel-hw-worker (test-backend)")?;
        return Ok((handle, None));
    }

    let mut backend =
        RealGpuBackend::new(0, None).context("falha ao inicializar RealGpuBackend na GPU 0")?;
    if let Some(path) = stock_temp_path {
        load_matching_persisted_temp_limit(&mut backend, path);
    }
    let gpu_identity = backend.gpu_identity().map(str::to_owned);
    let handle = HardwareWorkerHandle::try_spawn(backend)
        .context("falha ao iniciar thread dedicada nvpanel-hw-worker")?;
    Ok((handle, gpu_identity))
}

async fn wait_for_shutdown_signal() -> Result<()> {
    let mut sigterm =
        signal(SignalKind::terminate()).context("falha ao registrar handler SIGTERM")?;
    let mut sigint =
        signal(SignalKind::interrupt()).context("falha ao registrar handler SIGINT")?;

    tokio::select! {
        _ = sigterm.recv() => info!("recebido SIGTERM"),
        _ = sigint.recv() => info!("recebido SIGINT"),
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_effective_root_status_is_fail_closed() {
        assert!(!is_effective_root_status(
            "Name:\tnvpanel-daemon\nUid:\t1000\t1000\t1000\t1000\n"
        ));
        assert!(is_effective_root_status(
            "Name:\tnvpanel-daemon\nUid:\t0\t0\t0\t0\n"
        ));
        assert!(is_effective_root_status(
            "Name:\tnvpanel-daemon\nUid:\t1000\t0\t1000\t1000\n"
        ));
        assert!(is_effective_root_status(
            "Name:\tnvpanel-daemon\nUid:\t0\t1000\t1000\t1000\n"
        ));
        // Fail-closed quando ausente ou corrompido
        assert!(is_effective_root_status(""));
        assert!(is_effective_root_status(
            "Name:\tnvpanel-daemon\nPid:\t42\n"
        ));
        assert!(is_effective_root_status("Uid:\tabc\t1000\n"));
        assert!(is_effective_root_status("Uid:\t1000\n"));
    }

    #[test]
    fn resolve_reset_lock_path_ignores_env_override_when_root() {
        let default = PathBuf::from(watchdog::DEFAULT_LOCK_PATH);
        assert_eq!(
            resolve_reset_lock_path(true, Some("/tmp/fake.lock")),
            default
        );
        assert_eq!(resolve_reset_lock_path(true, None), default);
        assert_eq!(resolve_reset_lock_path(false, None), default);
        assert_eq!(resolve_reset_lock_path(false, Some("")), default);
        assert_eq!(resolve_reset_lock_path(false, Some("   ")), default);
        assert_eq!(
            resolve_reset_lock_path(false, Some("/tmp/test-applying.lock")),
            PathBuf::from("/tmp/test-applying.lock")
        );
    }

    #[test]
    fn should_skip_hw_reset_for_test_only_when_non_root_and_flag_is_one() {
        assert!(!should_skip_hw_reset_for_test(true, Some("1")));
        assert!(!should_skip_hw_reset_for_test(true, None));
        assert!(!should_skip_hw_reset_for_test(false, None));
        assert!(!should_skip_hw_reset_for_test(false, Some("0")));
        assert!(!should_skip_hw_reset_for_test(false, Some("true")));
        assert!(should_skip_hw_reset_for_test(false, Some("1")));
    }

    struct TempTestDir(PathBuf);

    impl TempTestDir {
        fn new(label: &str) -> Self {
            static DIR_SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("nvpanel_main_{label}_{}_{seq}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn has_tmp_files(dir: &Path) -> bool {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.ends_with(".tmp"))
            })
    }

    #[test]
    fn ensure_stock_temp_limit_persisted_creates_preserves_replaces_and_handles_errors_atomically()
    {
        let root = TempTestDir::new("stock_temp");
        let path = root.0.join("nested").join("stock_temp_limit_c");
        let gpu_a = "GPU-11111111-1111-1111-1111-111111111111";
        let gpu_b = "GPU-22222222-2222-2222-2222-222222222222";

        // 1. Arquivo ausente: cria diretorio pai e persiste atomicamente com identidade
        assert!(ensure_stock_temp_limit_persisted(&path, gpu_a, 83, 60, 92).unwrap());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("gpu_id={gpu_a}\ntemp_limit_c=83\n")
        );
        assert_eq!(
            read_validated_stock_temp_limit(&path, gpu_a, 60, 92),
            Some(83)
        );
        assert!(!has_tmp_files(path.parent().unwrap()));

        // 2. Mesma GPU com arquivo valido existente: preserva sem sobrescrever
        assert!(!ensure_stock_temp_limit_persisted(&path, gpu_a, 87, 60, 92).unwrap());
        assert_eq!(read_persisted_stock_temp_limit(&path, gpu_a), Some(83));
        assert!(!has_tmp_files(path.parent().unwrap()));

        // 3. GPU diferente: leitura rejeita baseline anterior e recaptura atomicamente
        assert_eq!(read_persisted_stock_temp_limit(&path, gpu_b), None);
        assert_eq!(read_validated_stock_temp_limit(&path, gpu_b, 60, 92), None);
        assert!(ensure_stock_temp_limit_persisted(&path, gpu_b, 85, 60, 92).unwrap());
        assert_eq!(
            read_validated_stock_temp_limit(&path, gpu_b, 60, 92),
            Some(85)
        );
        assert_eq!(read_persisted_stock_temp_limit(&path, gpu_a), None);
        assert!(!has_tmp_files(path.parent().unwrap()));

        // 4. Arquivo legado sem identidade, vazio, corrompido ou fora da faixa:
        // substitui atomicamente.
        for bad_content in [
            "83",
            "83\n",
            "",
            "   \n",
            "not-a-number",
            "gpu_id=\ntemp_limit_c=83\n",
            "gpu_id=GPU-11111111-1111-1111-1111-111111111111\ntemp_limit_c=39\n",
            "gpu_id=GPU-11111111-1111-1111-1111-111111111111\ntemp_limit_c=111\n",
            "gpu_id=GPU-11111111-1111-1111-1111-111111111111\ntemp_limit_c=55\n",
            "gpu_id=GPU-11111111-1111-1111-1111-111111111111\ntemp_limit_c=95\n",
            "gpu_id=GPU-11111111-1111-1111-1111-111111111111\ntemp_limit_c=83\nextra=1\n",
        ] {
            std::fs::write(&path, bad_content).unwrap();
            assert_eq!(
                read_validated_stock_temp_limit(&path, gpu_a, 60, 92),
                None,
                "esperado rejeitar conteudo invalido {bad_content:?}"
            );
            assert!(
                ensure_stock_temp_limit_persisted(&path, gpu_a, 83, 60, 92).unwrap(),
                "esperado substituir conteudo invalido {bad_content:?}"
            );
            assert_eq!(
                read_validated_stock_temp_limit(&path, gpu_a, 60, 92),
                Some(83)
            );
            assert!(!has_tmp_files(path.parent().unwrap()));
        }

        // 5. Identidade invalida, faixa VBIOS ausente ou stock_temp_c fora da faixa nao grava
        let unsupported_path = root.0.join("unsupported_temp");
        assert!(!ensure_stock_temp_limit_persisted(&unsupported_path, "", 83, 60, 92).unwrap());
        assert!(
            !ensure_stock_temp_limit_persisted(&unsupported_path, "gpu\nid", 83, 60, 92).unwrap()
        );
        assert!(!ensure_stock_temp_limit_persisted(&unsupported_path, gpu_a, 83, 0, 0).unwrap());
        assert!(!unsupported_path.exists());
        assert!(!ensure_stock_temp_limit_persisted(&unsupported_path, gpu_a, 95, 60, 92).unwrap());
        assert!(!unsupported_path.exists());

        // 6. Erro no rename (destino e diretorio existente): retorna Err e remove arquivo .tmp
        let dir_as_target = root.0.join("target_is_dir");
        std::fs::create_dir_all(&dir_as_target).unwrap();
        let rename_err = ensure_stock_temp_limit_persisted(&dir_as_target, gpu_a, 83, 60, 92);
        assert!(rename_err.is_err());
        assert!(!has_tmp_files(&root.0));

        // 7. Erro de diretorio pai (pai e arquivo regular): retorna Err sem lixo .tmp
        let file_as_parent = root.0.join("file_parent");
        std::fs::write(&file_as_parent, "blocker").unwrap();
        let blocked_target = file_as_parent.join("stock_temp_limit_c");
        let dir_err = ensure_stock_temp_limit_persisted(&blocked_target, gpu_a, 83, 60, 92);
        assert!(dir_err.is_err());
        assert!(!has_tmp_files(&root.0));
    }
}
