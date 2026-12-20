//! Ponto de entrada do agente de sessao `nvpanel-kde` (sem root, systemd --user).

use anyhow::{Context, Result};
use nvpanel_core::dbus::{KDE_BUS_NAME, KDE_OBJECT_PATH};
use nvpanel_kde::color::{ColorController, RealNvkmsBackend, VibranceBackend};
use nvpanel_kde::color_state::{
    reapply_saved_color_on, ColorStateStore, DebouncedReapplier, DEFAULT_REAPPLY_DEBOUNCE,
};
use nvpanel_kde::dbus_service::{KdeService, KdeState};
use nvpanel_kde::icc::IccStore;
use nvpanel_kde::kscreen::{KScreenBridge, RealKScreenRunner};
use nvpanel_kde::rollback::{DisplayRollbackManager, DEFAULT_ROLLBACK_TIMEOUT};
use nvpanel_kde::watchers;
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
        runtime.clone(),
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
    let color = Arc::new(ColorController::new(nvkms_backend));
    let color_store_path =
        ColorStateStore::default_path().context("falha ao resolver caminho de kde-color.toml")?;
    let icc_store_dir =
        IccStore::default_dir().context("falha ao resolver diretorio de perfis ICC")?;
    let color_store = Arc::new(ColorStateStore::new(color_store_path));
    let icc_store = Arc::new(IccStore::new(icc_store_dir));

    if color_store.exists() {
        match reapply_saved_color_on(
            &runtime,
            Arc::clone(&color_store),
            Arc::clone(&icc_store),
            &bridge,
            Arc::clone(&color),
        )
        .await
        {
            Ok(count) if count > 0 => {
                info!(
                    count,
                    path = %color_store.path().display(),
                    "configuracoes de cor salvas reaplicadas no startup"
                );
            }
            Ok(_) => {}
            Err(err) => {
                warn!(
                    path = %color_store.path().display(),
                    "falha ao reaplicar configuracoes de cor salvas no startup: {err}"
                );
            }
        }
    }

    let state = Arc::new(KdeState::new(
        Arc::clone(&bridge),
        rollback,
        Arc::clone(&color),
        Arc::clone(&color_store),
        icc_store,
        runtime.clone(),
    ));

    let state_for_reapply = Arc::clone(&state);
    let reapplier = Arc::new(DebouncedReapplier::new(
        runtime.clone(),
        DEFAULT_REAPPLY_DEBOUNCE,
        move || {
            let st = Arc::clone(&state_for_reapply);
            async move {
                match st.reapply_saved_color().await {
                    Ok(count) if count > 0 => {
                        info!(
                            count,
                            "configuracoes de cor salvas reaplicadas apos evento do sistema"
                        );
                    }
                    Ok(_) => {}
                    Err(err) => {
                        warn!("falha na reaplicacao automatica de configuracoes de cor: {err}");
                    }
                }
            }
        },
    ));
    let watcher_handles = watchers::spawn_watchers(runtime, Arc::clone(&reapplier));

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

    reapplier.cancel();
    watcher_handles.shutdown().await;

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
