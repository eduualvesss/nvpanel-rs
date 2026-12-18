//! Ponto de entrada do `nvpanel-daemon` (root via systemd).

use anyhow::{bail, Context, Result};
use nvpanel_core::dbus::{DAEMON_BUS_NAME, DAEMON_OBJECT_PATH};
use nvpanel_core::GpuProfile;
use nvpanel_daemon::dbus_service::{spawn_name_owner_watcher, DaemonService, DaemonState};
use nvpanel_daemon::hw::backend::GpuBackend;
use nvpanel_daemon::hw::nvml::RealGpuBackend;
use nvpanel_daemon::hw::worker::HardwareWorkerHandle;
use nvpanel_daemon::polkit::RealPolkitAuthorizer;
use nvpanel_daemon::profiles::ProfileStore;
use nvpanel_daemon::watchdog::{self, BootDecision, WatchdogConfig};
use std::sync::Arc;
use tokio::signal::unix::{signal, SignalKind};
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

/// Modo `ExecStopPost` (`--reset`): restaura a GPU para stock e remove
/// `/var/lib/nvpanel/applying.lock` sem subir o servidor D-Bus.
fn run_reset_mode() {
    let watchdog_cfg = WatchdogConfig::default();

    match RealGpuBackend::new(0) {
        Ok(mut backend) => {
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

    if let Err(err) = watchdog::release_apply_lock(&watchdog_cfg.lock_path) {
        error!(
            "falha ao remover lock {} em --reset: {err}",
            watchdog_cfg.lock_path.display()
        );
    } else {
        info!(
            "lock {} verificado/removido em --reset",
            watchdog_cfg.lock_path.display()
        );
    }
}

async fn run_daemon() -> Result<()> {
    let runtime = tokio::runtime::Handle::current();
    let watchdog_cfg = WatchdogConfig::default();
    let profiles = ProfileStore::default();

    let boot_decision = watchdog::evaluate_boot_safety(&watchdog_cfg);
    let (safe_mode_active, safe_mode_reason) = match &boot_decision {
        BootDecision::Normal => (false, String::new()),
        BootDecision::SafeMode { reason } => {
            warn!("modo seguro ativado no boot: {reason}");
            (true, reason.clone())
        }
    };

    let backend = RealGpuBackend::new(0).context("falha ao inicializar RealGpuBackend na GPU 0")?;
    let worker = HardwareWorkerHandle::spawn(backend);

    let vf_clock_divisor = match worker.read_vf_curve().await {
        Ok(reading) => reading.clock_domain_divisor,
        Err(err) => {
            warn!("leitura inicial da curva V/F indisponivel ({err}); usando divisor padrao 1");
            1
        }
    };

    let mut initial_base_profile = GpuProfile::stock_default();

    if matches!(boot_decision, BootDecision::Normal) {
        match profiles.load_boot_profile() {
            Ok(Some(boot_profile)) => {
                info!("aplicando perfil de boot '{}'", boot_profile.name);
                match watchdog::acquire_apply_lock(&watchdog_cfg.lock_path) {
                    Ok(()) => {
                        match worker.apply_profile(boot_profile.clone()).await {
                            Ok(()) => {
                                initial_base_profile = boot_profile;
                                drop(watchdog::schedule_lock_release_on(
                                    &runtime,
                                    watchdog_cfg.lock_path.clone(),
                                    watchdog_cfg.stabilization_window,
                                ));
                                info!("perfil de boot aplicado; lock sera liberado apos estabilizacao");
                            }
                            Err(err) => {
                                error!(
                                    "falha ao aplicar perfil de boot '{}': {err}; mantendo stock",
                                    boot_profile.name
                                );
                                if let Err(lock_err) =
                                    watchdog::release_apply_lock(&watchdog_cfg.lock_path)
                                {
                                    warn!("falha ao liberar applying.lock apos erro no boot: {lock_err}");
                                }
                            }
                        }
                    }
                    Err(err) => {
                        error!(
                            "falha ao criar applying.lock antes do perfil de boot: {err}; mantendo stock"
                        );
                    }
                }
            }
            Ok(None) => {
                info!("nenhum perfil de boot configurado; iniciando em stock");
            }
            Err(err) => {
                error!("falha ao carregar boot.toml: {err}; mantendo stock");
            }
        }
    } else {
        info!("boot.toml ignorado devido ao modo seguro ativo; mantendo stock");
    }

    let connection = Connection::system()
        .await
        .context("falha ao conectar no System D-Bus")?;
    let polkit = Arc::new(RealPolkitAuthorizer::new(connection.clone()));

    let state = Arc::new(DaemonState::new(
        worker.clone(),
        initial_base_profile,
        profiles,
        watchdog_cfg,
        polkit,
        runtime,
        safe_mode_active,
        safe_mode_reason,
        vf_clock_divisor,
    ));

    let service = DaemonService::new(Arc::clone(&state));
    connection
        .object_server()
        .at(DAEMON_OBJECT_PATH, service)
        .await
        .with_context(|| format!("falha ao registrar objeto D-Bus em {DAEMON_OBJECT_PATH}"))?;

    let watcher_handle = spawn_name_owner_watcher(connection.clone(), Arc::clone(&state));

    connection
        .request_name(DAEMON_BUS_NAME)
        .await
        .with_context(|| format!("falha ao adquirir nome D-Bus {DAEMON_BUS_NAME}"))?;

    info!(
        "nvpanel-daemon pronto em {DAEMON_BUS_NAME} ({DAEMON_OBJECT_PATH}), safe_mode={safe_mode_active}"
    );

    wait_for_shutdown_signal().await?;
    info!("sinal de encerramento recebido; finalizando nvpanel-daemon");

    watcher_handle.abort();
    if let Err(err) = worker.shutdown().await {
        error!("erro ao encerrar thread dedicada de hardware: {err}");
    }

    Ok(())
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
