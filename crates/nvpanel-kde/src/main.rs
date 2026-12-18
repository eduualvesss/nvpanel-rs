//! Ponto de entrada do agente de sessao `nvpanel-kde` (sem root, systemd --user).

use anyhow::{Context, Result};
use nvpanel_core::dbus::{KDE_BUS_NAME, KDE_OBJECT_PATH};
use nvpanel_kde::color::{ColorController, RealNvkmsBackend, VibranceBackend};
use nvpanel_kde::dbus_service::{KdeService, KdeState};
use nvpanel_kde::kscreen::{KScreenBridge, RealKScreenRunner};
use nvpanel_kde::rollback::{DisplayRollbackManager, DEFAULT_ROLLBACK_TIMEOUT};
use std::sync::Arc;
use tokio::signal::unix::{signal, SignalKind};
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;
use zbus::Connection;

#[tokio::main]
async fn main() -> Result<()> {
    init_tracing();

    let runtime = tokio::runtime::Handle::current();
    let runner = Arc::new(RealKScreenRunner::new(runtime.clone()));
    let bridge = Arc::new(KScreenBridge::new(runner));
    let rollback = Arc::new(DisplayRollbackManager::new(
        Arc::clone(&bridge),
        DEFAULT_ROLLBACK_TIMEOUT,
        runtime,
    ));
    let nvkms_backend = Arc::new(RealNvkmsBackend::probe_or_fallback());
    if nvkms_backend.is_available() {
        info!(
            abi_status = %nvkms_backend.abi_status(),
            driver_version = %nvkms_backend.driver_version(),
            "backend nativo nvpanel-nvkms inicializado"
        );
    } else {
        warn!(
            abi_status = %nvkms_backend.abi_status(),
            driver_version = %nvkms_backend.driver_version(),
            "backend nativo nvpanel-nvkms indisponivel; operando em modo fallback seguro"
        );
    }
    let color = ColorController::new(nvkms_backend);
    let state = Arc::new(KdeState::new(bridge, rollback, color));

    let connection = Connection::session()
        .await
        .context("falha ao conectar no Session D-Bus")?;

    let service = KdeService::new(Arc::clone(&state));
    connection
        .object_server()
        .at(KDE_OBJECT_PATH, service)
        .await
        .with_context(|| format!("falha ao registrar objeto D-Bus em {KDE_OBJECT_PATH}"))?;

    connection
        .request_name(KDE_BUS_NAME)
        .await
        .with_context(|| format!("falha ao adquirir nome Session D-Bus {KDE_BUS_NAME}"))?;

    info!("nvpanel-kde pronto em {KDE_BUS_NAME} ({KDE_OBJECT_PATH})");

    wait_for_shutdown_signal().await?;
    info!("sinal de encerramento recebido; finalizando nvpanel-kde");

    let pending = state.get_pending_change();
    if pending.active {
        warn!(
            output = %pending.output_name,
            token = %pending.token,
            "mudanca de display pendente ao encerrar nvpanel-kde; executando rollback imediato"
        );
        if let Err(err) = state.revert_display_change().await {
            error!("falha ao reverter mudanca pendente no encerramento: {err}");
        }
    }

    Ok(())
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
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
