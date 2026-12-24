//! Watchers assincronos resilientes do `nvpanel-daemon`:
//! - `NameOwnerChanged` (`org.freedesktop.DBus`) com reconexao por backoff para limpeza
//!   de leases quando clientes `nvpanel-run` encerram abruptamente.
//! - `PrepareForSleep` (`org.freedesktop.login1.Manager`) com reconexao por backoff
//!   para reaplicacao do perfil efetivo e reset de estado da curva de ventoinha apos resume.

use crate::dbus_service::DaemonState;
use std::future::poll_fn;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{debug, error, info, warn};
use zbus::export::futures_core::stream::Stream;
use zbus::fdo::DBusProxy;
use zbus::Connection;

const INITIAL_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Retorna `true` somente quando o sistema esta acordando da suspensao (`going_to_sleep == false`).
pub const fn should_reapply_on_prepare_for_sleep(going_to_sleep: bool) -> bool {
    !going_to_sleep
}

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Login1Manager {
    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

fn next_backoff(current: Duration) -> Duration {
    current.saturating_mul(2).min(MAX_BACKOFF)
}

async fn sleep_or_shutdown(
    duration: Duration,
    shutdown_rx: &mut Option<watch::Receiver<bool>>,
) -> bool {
    match shutdown_rx {
        Some(rx) => tokio::select! {
            changed = rx.changed() => changed.is_err() || *rx.borrow(),
            _ = tokio::time::sleep(duration) => false,
        },
        None => {
            tokio::time::sleep(duration).await;
            false
        }
    }
}

fn is_shutdown(shutdown_rx: &Option<watch::Receiver<bool>>) -> bool {
    shutdown_rx.as_ref().is_some_and(|rx| *rx.borrow())
}

async fn wait_for_shutdown_change(shutdown_rx: &mut Option<watch::Receiver<bool>>) -> bool {
    match shutdown_rx {
        Some(rx) => rx.changed().await.is_err() || *rx.borrow(),
        None => std::future::pending::<bool>().await,
    }
}

/// Assina `NameOwnerChanged` de `org.freedesktop.DBus` em uma task dedicada,
/// reiniciando automaticamente com backoff caso o stream termine inesperadamente.
pub fn spawn_name_owner_watcher(connection: Connection, state: Arc<DaemonState>) -> JoinHandle<()> {
    spawn_name_owner_watcher_inner(connection, state, None)
}

pub fn spawn_name_owner_watcher_with_shutdown(
    connection: Connection,
    state: Arc<DaemonState>,
    shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    spawn_name_owner_watcher_inner(connection, state, Some(shutdown_rx))
}

fn spawn_name_owner_watcher_inner(
    connection: Connection,
    state: Arc<DaemonState>,
    mut shutdown_rx: Option<watch::Receiver<bool>>,
) -> JoinHandle<()> {
    let runtime = state.runtime_handle();
    runtime.spawn(async move {
        let mut backoff = INITIAL_BACKOFF;

        loop {
            if is_shutdown(&shutdown_rx) {
                debug!("encerrando watcher NameOwnerChanged");
                break;
            }

            let proxy = match DBusProxy::new(&connection).await {
                Ok(p) => p,
                Err(err) => {
                    warn!(
                        backoff_secs = backoff.as_secs(),
                        "falha ao criar org.freedesktop.DBus proxy para NameOwnerChanged: {err}"
                    );
                    if sleep_or_shutdown(backoff, &mut shutdown_rx).await {
                        break;
                    }
                    backoff = next_backoff(backoff);
                    continue;
                }
            };

            let mut stream = match proxy.receive_name_owner_changed().await {
                Ok(s) => {
                    backoff = INITIAL_BACKOFF;
                    s
                }
                Err(err) => {
                    warn!(
                        backoff_secs = backoff.as_secs(),
                        "falha ao assinar sinal NameOwnerChanged: {err}"
                    );
                    if sleep_or_shutdown(backoff, &mut shutdown_rx).await {
                        break;
                    }
                    backoff = next_backoff(backoff);
                    continue;
                }
            };

            let mut shutdown_requested = false;
            loop {
                tokio::select! {
                    stop = wait_for_shutdown_change(&mut shutdown_rx) => {
                        if stop {
                            shutdown_requested = true;
                            break;
                        }
                    }
                    maybe_signal = poll_fn(|cx| std::pin::Pin::new(&mut stream).poll_next(cx)) => {
                        let Some(signal) = maybe_signal else {
                            warn!(
                                backoff_secs = backoff.as_secs(),
                                "stream NameOwnerChanged encerrado inesperadamente; tentando reassinar"
                            );
                            break;
                        };

                        match signal.args() {
                            Ok(args) => {
                                let name = args.name().as_str();
                                let new_owner = args
                                    .new_owner()
                                    .as_ref()
                                    .map(|owner| owner.as_str())
                                    .unwrap_or("");
                                state.handle_name_owner_changed(name, new_owner).await;
                            }
                            Err(err) => {
                                warn!("erro ao decodificar sinal NameOwnerChanged: {err}");
                            }
                        }
                    }
                }
            }

            if shutdown_requested {
                debug!("watcher NameOwnerChanged finalizado por shutdown");
                break;
            }

            if sleep_or_shutdown(backoff, &mut shutdown_rx).await {
                break;
            }
            backoff = next_backoff(backoff);
        }
    })
}

/// Assina `org.freedesktop.login1.Manager::PrepareForSleep` no System D-Bus com
/// loop de reconexao por backoff e cancelamento limpo via `shutdown_rx`.
/// Degrada com `tracing::warn!` sem derrubar o daemon caso `login1` esteja indisponivel.
pub fn spawn_login1_resume_watcher(
    state: Arc<DaemonState>,
    shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    spawn_login1_resume_watcher_with_address(state, shutdown_rx, None)
}

/// Variante de `spawn_login1_resume_watcher` que aceita um endereco D-Bus explicito
/// (`Some(addr)`) para testes de integracao em barramento privado efemero.
/// Quando `system_bus_address` e `None`, conecta em `Connection::system()`.
pub fn spawn_login1_resume_watcher_with_address(
    state: Arc<DaemonState>,
    shutdown_rx: watch::Receiver<bool>,
    system_bus_address: Option<String>,
) -> JoinHandle<()> {
    let runtime = state.runtime_handle();
    runtime.spawn(async move {
        let mut shutdown_rx = Some(shutdown_rx);
        let mut backoff = INITIAL_BACKOFF;

        loop {
            if is_shutdown(&shutdown_rx) {
                debug!("encerrando watcher login1 (daemon)");
                break;
            }

            let conn_result = match system_bus_address.as_deref() {
                Some(addr) => zbus::connection::Builder::address(addr).build().await,
                None => Connection::system().await,
            };

            let system_conn = match conn_result {
                Ok(conn) => conn,
                Err(err) => {
                    warn!(
                        backoff_secs = backoff.as_secs(),
                        "watcher login1 do daemon indisponivel (System D-Bus): {err}"
                    );
                    if sleep_or_shutdown(backoff, &mut shutdown_rx).await {
                        break;
                    }
                    backoff = next_backoff(backoff);
                    continue;
                }
            };

            let proxy = match Login1ManagerProxy::new(&system_conn).await {
                Ok(p) => p,
                Err(err) => {
                    warn!(
                        backoff_secs = backoff.as_secs(),
                        "watcher login1 do daemon indisponivel (proxy): {err}"
                    );
                    if sleep_or_shutdown(backoff, &mut shutdown_rx).await {
                        break;
                    }
                    backoff = next_backoff(backoff);
                    continue;
                }
            };

            let mut stream = match proxy.receive_prepare_for_sleep().await {
                Ok(s) => {
                    backoff = INITIAL_BACKOFF;
                    info!("watcher login1 (PrepareForSleep) ativo no nvpanel-daemon");
                    s
                }
                Err(err) => {
                    warn!(
                        backoff_secs = backoff.as_secs(),
                        "watcher login1 do daemon indisponivel (PrepareForSleep): {err}"
                    );
                    if sleep_or_shutdown(backoff, &mut shutdown_rx).await {
                        break;
                    }
                    backoff = next_backoff(backoff);
                    continue;
                }
            };

            let mut shutdown_requested = false;
            loop {
                tokio::select! {
                    stop = wait_for_shutdown_change(&mut shutdown_rx) => {
                        if stop {
                            shutdown_requested = true;
                            break;
                        }
                    }
                    maybe_signal = poll_fn(|cx| std::pin::Pin::new(&mut stream).poll_next(cx)) => {
                        let Some(signal) = maybe_signal else {
                            warn!(
                                backoff_secs = backoff.as_secs(),
                                "stream PrepareForSleep do login1 encerrado; tentando reconectar"
                            );
                            break;
                        };

                        match signal.args() {
                            Ok(args) => {
                                if should_reapply_on_prepare_for_sleep(*args.start()) {
                                    info!("sistema retornou da suspensao (PrepareForSleep(false)); reaplicando perfil efetivo da GPU");
                                    if let Err(err) = state.handle_system_resume().await {
                                        error!("falha ao reaplicar perfil da GPU apos suspensao: {err}");
                                    }
                                }
                            }
                            Err(err) => {
                                warn!("erro ao decodificar sinal PrepareForSleep do login1: {err}");
                            }
                        }
                    }
                }
            }

            if shutdown_requested {
                debug!("watcher login1 (daemon) finalizado por shutdown");
                break;
            }

            if sleep_or_shutdown(backoff, &mut shutdown_rx).await {
                break;
            }
            backoff = next_backoff(backoff);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_for_sleep_triggers_only_on_resume() {
        assert!(!should_reapply_on_prepare_for_sleep(true));
        assert!(should_reapply_on_prepare_for_sleep(false));
    }

    #[test]
    fn backoff_doubles_and_caps_at_max() {
        assert_eq!(next_backoff(Duration::from_secs(1)), Duration::from_secs(2));
        assert_eq!(
            next_backoff(Duration::from_secs(16)),
            Duration::from_secs(30)
        );
        assert_eq!(
            next_backoff(Duration::from_secs(30)),
            Duration::from_secs(30)
        );
    }
}
