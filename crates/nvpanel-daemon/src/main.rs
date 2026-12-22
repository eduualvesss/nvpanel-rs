//! Ponto de entrada do `nvpanel-daemon` (root via systemd).

use anyhow::{bail, Context, Result};
use nvpanel_core::dbus::{DAEMON_BUS_NAME, DAEMON_OBJECT_PATH};
use nvpanel_core::GpuProfile;
use nvpanel_daemon::dbus_service::{
    spawn_login1_resume_watcher_with_address, spawn_name_owner_watcher_with_shutdown,
    DaemonService, DaemonState, DaemonStateConfig,
};
use nvpanel_daemon::hw::backend::GpuBackend;
use nvpanel_daemon::hw::nvml::RealGpuBackend;
use nvpanel_daemon::hw::worker::HardwareWorkerHandle;
use nvpanel_daemon::polkit::RealPolkitAuthorizer;
use nvpanel_daemon::profiles::ProfileStore;
use nvpanel_daemon::watchdog::{self, WatchdogConfig};
use std::path::PathBuf;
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
        match RealGpuBackend::new(0) {
            Ok(mut backend) => {
                if let Err(err) = backend.reset_to_stock() {
                    error!("falha ao restaurar GPU para stock em --reset: {err}");
                } else {
                    info!("GPU restaurada para stock via nvpanel-daemon --reset");
                }
                let stock_temp_path = lock_path.with_file_name("stock_temp_limit_c");
                if let Ok(raw) = std::fs::read_to_string(&stock_temp_path) {
                    if let Ok(stock_c) = raw.trim().parse::<u32>() {
                        if (40..=110).contains(&stock_c) {
                            if let Err(err) = backend.set_temp_limit_c(stock_c) {
                                warn!("falha ao restaurar Temp Limit padrao ({stock_c} C) em --reset: {err}");
                            }
                        }
                    }
                }
            }
            Err(err) => {
                error!("falha ao inicializar backend da GPU em --reset: {err}");
            }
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

    let worker = spawn_hw_worker()?;

    #[cfg(not(feature = "test-backend"))]
    if let Some(parent) = watchdog_cfg.lock_path.parent() {
        let stock_temp_path = parent.join("stock_temp_limit_c");
        if !stock_temp_path.exists() {
            if let Ok(limits) = worker.read_limits().await {
                if (40..=110).contains(&limits.temp_default_c) && limits.temp_max_c > 0 {
                    let _ = std::fs::create_dir_all(parent);
                    let _ = std::fs::write(&stock_temp_path, limits.temp_default_c.to_string());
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

    let state = Arc::new(DaemonState::new(DaemonStateConfig {
        worker: worker.clone(),
        base_profile: initial_base_profile,
        profiles,
        watchdog: watchdog_cfg,
        polkit,
        runtime,
        safe_mode_active,
        safe_mode_reason,
        vf_clock_divisor,
    }));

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
    let resume_watcher_handle =
        spawn_login1_resume_watcher_with_address(Arc::clone(&state), shutdown_rx, test_bus_address);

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
    watcher_handle.abort();
    resume_watcher_handle.abort();
    if let Err(err) = worker.shutdown().await {
        error!("erro ao encerrar thread dedicada de hardware: {err}");
    }

    Ok(())
}

fn spawn_hw_worker() -> Result<HardwareWorkerHandle> {
    #[cfg(feature = "test-backend")]
    {
        use nvpanel_daemon::hw::test_backend::{
            FaultInjectingBackend, ENV_TEST_BACKEND_CONFIG, ENV_TEST_USE_FAKE_HW,
        };
        let use_fake_flag = std::env::var(ENV_TEST_USE_FAKE_HW).ok().as_deref() == Some("1");
        let has_config = std::env::var(ENV_TEST_BACKEND_CONFIG)
            .ok()
            .is_some_and(|v| !v.trim().is_empty());
        if use_fake_flag || has_config {
            info!("iniciando FaultInjectingBackend (feature = test-backend)");
            let backend = FaultInjectingBackend::from_env();
            return HardwareWorkerHandle::try_spawn(backend)
                .context("falha ao iniciar thread dedicada nvpanel-hw-worker (test-backend)");
        }
    }

    let backend = RealGpuBackend::new(0).context("falha ao inicializar RealGpuBackend na GPU 0")?;
    HardwareWorkerHandle::try_spawn(backend)
        .context("falha ao iniciar thread dedicada nvpanel-hw-worker")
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
}
