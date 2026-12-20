//! Watchers de eventos do sistema para reaplicacao automatica de Digital Vibrance:
//! - Netlink `NETLINK_KOBJECT_UEVENT` em Rust puro via `libc` para `SUBSYSTEM=drm` (DPMS/hotplug).
//! - System D-Bus `org.freedesktop.login1.Manager::PrepareForSleep(false)` (pos-suspensao).

use crate::color_state::DebouncedReapplier;
use std::future::poll_fn;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::unix::AsyncFd;
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};
use zbus::export::futures_core::stream::Stream;
use zbus::Connection;

const UEVENT_RECV_BUF_LEN: usize = 8192;
const SHUTDOWN_WAIT_TIMEOUT: Duration = Duration::from_secs(2);
const LOGIN1_INITIAL_BACKOFF: Duration = Duration::from_secs(1);
const LOGIN1_MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Retorna `true` quando um `io::Error` de leitura netlink representa `ENOBUFS`
/// (overflow do buffer de socket durante rajada de uevents, recuperavel sem reiniciar o socket).
pub fn is_netlink_enobufs(err: &io::Error) -> bool {
    err.raw_os_error() == Some(libc::ENOBUFS)
}

fn next_backoff(current: Duration) -> Duration {
    current.saturating_mul(2).min(LOGIN1_MAX_BACKOFF)
}

async fn sleep_or_shutdown(duration: Duration, shutdown_rx: &mut watch::Receiver<bool>) -> bool {
    tokio::select! {
        changed = shutdown_rx.changed() => {
            changed.is_err() || *shutdown_rx.borrow()
        }
        _ = tokio::time::sleep(duration) => false,
    }
}

/// Parser puro de payload netlink `NETLINK_KOBJECT_UEVENT` (campos separados por `\0`).
/// Retorna `true` apenas quando `SUBSYSTEM=drm` e (`ACTION=change` ou `HOTPLUG=1`).
pub fn is_drm_reapply_uevent(payload: &[u8]) -> bool {
    if payload.is_empty() {
        return false;
    }

    let mut is_drm = false;
    let mut is_change_or_hotplug = false;

    for field in payload.split(|&b| b == 0) {
        if field == b"SUBSYSTEM=drm" {
            is_drm = true;
        } else if field == b"ACTION=change" || field == b"HOTPLUG=1" {
            is_change_or_hotplug = true;
        }
    }

    is_drm && is_change_or_hotplug
}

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

/// Controla o ciclo de vida dos watchers em background permitindo encerramento limpo.
pub struct WatcherHandles {
    shutdown_tx: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl WatcherHandles {
    pub async fn shutdown(self) {
        if self.shutdown_tx.send(true).is_err() {
            debug!("watchers ja haviam encerrado antes do shutdown");
        }
        for task in self.tasks {
            let abort_handle = task.abort_handle();
            if tokio::time::timeout(SHUTDOWN_WAIT_TIMEOUT, task)
                .await
                .is_err()
            {
                abort_handle.abort();
            }
        }
    }
}

/// Inicia os watchers DRM netlink e `login1` dentro do runtime Tokio fornecido.
/// Falhas na abertura do netlink ou conexao com System D-Bus/`login1` degradam
/// com `tracing::warn!` sem derrubar o agente `nvpanel-kde`.
pub fn spawn_watchers(runtime: Handle, reapplier: Arc<DebouncedReapplier>) -> WatcherHandles {
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let drm_task = spawn_drm_uevent_watcher(&runtime, Arc::clone(&reapplier), shutdown_rx.clone());
    let login1_task = spawn_login1_sleep_watcher(&runtime, reapplier, shutdown_rx);

    WatcherHandles {
        shutdown_tx,
        tasks: vec![drm_task, login1_task],
    }
}

fn spawn_drm_uevent_watcher(
    runtime: &Handle,
    reapplier: Arc<DebouncedReapplier>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    runtime.spawn(async move {
        let socket_fd = match open_drm_netlink_socket() {
            Ok(fd) => fd,
            Err(err) => {
                warn!("watcher DRM netlink indisponivel (open/bind falhou): {err}");
                return;
            }
        };

        // SAFETY: `socket_fd` e um `OwnedFd` exclusivo que permanece aberto e imutavel
        // enquanto o `AsyncFd` existir no reactor Tokio, sendo fechado somente no Drop.
        let async_fd = match unsafe { AsyncFd::register(socket_fd) } {
            Ok(afd) => afd,
            Err(err) => {
                warn!("watcher DRM netlink indisponivel (AsyncFd::register falhou): {err}");
                return;
            }
        };

        info!("watcher DRM netlink (NETLINK_KOBJECT_UEVENT) ativo");
        let mut buf = [0u8; UEVENT_RECV_BUF_LEN];

        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        debug!("encerrando watcher DRM netlink");
                        break;
                    }
                }
                ready = async_fd.readable() => {
                    let mut guard = match ready {
                        Ok(g) => g,
                        Err(err) => {
                            warn!("erro de readiness no watcher DRM netlink: {err}");
                            break;
                        }
                    };

                    loop {
                        match guard.try_io(|inner| recv_uevent_packet(inner.get_ref().as_raw_fd(), &mut buf)) {
                            Ok(Ok(n)) if n > 0 => {
                                if is_drm_reapply_uevent(&buf[..n]) {
                                    reapplier.trigger("drm_uevent");
                                }
                            }
                            Ok(Ok(_)) => break,
                            Ok(Err(err)) if is_netlink_enobufs(&err) => {
                                warn!(
                                    "overflow de buffer no socket DRM netlink (ENOBUFS); disparando reaplicacao e continuando"
                                );
                                reapplier.trigger("drm_uevent_enobufs");
                                continue;
                            }
                            Ok(Err(err)) => {
                                warn!("erro de leitura no socket DRM netlink: {err}");
                                return;
                            }
                            Err(_would_block) => break,
                        }
                    }
                }
            }
        }
    })
}

fn open_drm_netlink_socket() -> io::Result<OwnedFd> {
    // SAFETY: syscall Linux padrao criando socket AF_NETLINK nao-bloqueante com CLOEXEC.
    let raw_fd = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            libc::NETLINK_KOBJECT_UEVENT,
        )
    };
    if raw_fd < 0 {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: `raw_fd` e um descritor valido recem-criado por `socket`.
    let owned = unsafe { OwnedFd::from_raw_fd(raw_fd) };

    // SAFETY: `sockaddr_nl` e uma struct C POD valida quando zerada.
    let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    addr.nl_pid = 0; // autobind no kernel
    addr.nl_groups = 1; // grupo multicast 1 (kernel kobject uevents)

    // SAFETY: `owned` e um socket AF_NETLINK valido e `addr` esta completamente inicializado.
    let rc = unsafe {
        libc::bind(
            owned.as_raw_fd(),
            (&addr as *const libc::sockaddr_nl).cast::<libc::sockaddr>(),
            std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
        )
    };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(owned)
}

fn recv_uevent_packet(fd: libc::c_int, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        // SAFETY: `fd` e um socket valido e `buf` e um buffer gravavel de `buf.len()` bytes.
        let rc = unsafe { libc::recv(fd, buf.as_mut_ptr().cast::<libc::c_void>(), buf.len(), 0) };
        if rc >= 0 {
            return Ok(rc as usize);
        }

        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
}

pub fn spawn_login1_sleep_watcher_with_address(
    runtime: Handle,
    reapplier: Arc<DebouncedReapplier>,
    mut shutdown_rx: watch::Receiver<bool>,
    system_bus_address: Option<String>,
) -> JoinHandle<()> {
    runtime.spawn(async move {
        let mut backoff = LOGIN1_INITIAL_BACKOFF;

        loop {
            if *shutdown_rx.borrow() {
                debug!("encerrando watcher login1");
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
                        "watcher login1 indisponivel (falha no System D-Bus): {err}"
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
                        "watcher login1 indisponivel (falha ao criar proxy): {err}"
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
                    backoff = LOGIN1_INITIAL_BACKOFF;
                    info!("watcher login1 (PrepareForSleep) ativo");
                    s
                }
                Err(err) => {
                    warn!(
                        backoff_secs = backoff.as_secs(),
                        "watcher login1 indisponivel (falha ao assinar PrepareForSleep): {err}"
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
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            debug!("encerrando watcher login1");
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
                                    reapplier.trigger("login1_resume");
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
                break;
            }

            if sleep_or_shutdown(backoff, &mut shutdown_rx).await {
                break;
            }
            backoff = next_backoff(backoff);
        }
    })
}

fn spawn_login1_sleep_watcher(
    runtime: &Handle,
    reapplier: Arc<DebouncedReapplier>,
    shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    spawn_login1_sleep_watcher_with_address(runtime.clone(), reapplier, shutdown_rx, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_drm_reapply_uevent_accepts_drm_change_and_hotplug() {
        let drm_change = b"change@/devices/pci0000:00/0000:00:03.0/0000:03:00.0/drm/card1\0\
ACTION=change\0\
DEVPATH=/devices/pci0000:00/0000:00:03.0/0000:03:00.0/drm/card1\0\
SUBSYSTEM=drm\0\
HOTPLUG=1\0";
        assert!(is_drm_reapply_uevent(drm_change));

        let drm_change_only = b"change@/devices/drm/card1\0ACTION=change\0SUBSYSTEM=drm\0";
        assert!(is_drm_reapply_uevent(drm_change_only));

        let drm_hotplug_only = b"uevent\0SUBSYSTEM=drm\0HOTPLUG=1\0";
        assert!(is_drm_reapply_uevent(drm_hotplug_only));
    }

    #[test]
    fn is_drm_reapply_uevent_rejects_irrelevant_or_truncated_payloads() {
        let usb_change = b"change@/devices/usb1\0ACTION=change\0SUBSYSTEM=usb\0HOTPLUG=1\0";
        assert!(!is_drm_reapply_uevent(usb_change));

        let drm_add = b"add@/devices/drm/card1\0ACTION=add\0SUBSYSTEM=drm\0";
        assert!(!is_drm_reapply_uevent(drm_add));

        let drm_remove = b"remove@/devices/drm/card1\0ACTION=remove\0SUBSYSTEM=drm\0";
        assert!(!is_drm_reapply_uevent(drm_remove));

        let truncated = b"SUBSYSTEM=dr";
        assert!(!is_drm_reapply_uevent(truncated));

        assert!(!is_drm_reapply_uevent(b""));
        assert!(!is_drm_reapply_uevent(b"\0\0\0"));
    }

    #[test]
    fn prepare_for_sleep_only_triggers_on_resume() {
        assert!(!should_reapply_on_prepare_for_sleep(true));
        assert!(should_reapply_on_prepare_for_sleep(false));
    }

    #[test]
    fn is_netlink_enobufs_classifies_only_enobufs_errors() {
        let enobufs = io::Error::from_raw_os_error(libc::ENOBUFS);
        let eagain = io::Error::from_raw_os_error(libc::EAGAIN);
        let ebadf = io::Error::from_raw_os_error(libc::EBADF);
        let custom = io::Error::other("custom");

        assert!(is_netlink_enobufs(&enobufs));
        assert!(!is_netlink_enobufs(&eagain));
        assert!(!is_netlink_enobufs(&ebadf));
        assert!(!is_netlink_enobufs(&custom));
    }

    #[tokio::test]
    async fn watcher_sleep_or_shutdown_exits_promptly_on_shutdown_signal() {
        let (tx, mut rx) = watch::channel(false);
        let waiter =
            tokio::spawn(async move { sleep_or_shutdown(Duration::from_secs(30), &mut rx).await });
        tx.send(true).unwrap();
        let stopped = tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("shutdown nao deve aguardar o backoff de 30s")
            .unwrap();
        assert!(stopped);
        assert_eq!(next_backoff(Duration::from_secs(1)), Duration::from_secs(2));
        assert_eq!(
            next_backoff(Duration::from_secs(20)),
            Duration::from_secs(30)
        );
    }

    #[test]
    fn exponential_backoff_sequence_doubles_and_caps_at_30s() {
        let mut current = LOGIN1_INITIAL_BACKOFF;
        let mut seen = Vec::new();
        for _ in 0..7 {
            seen.push(current);
            current = next_backoff(current);
        }
        assert_eq!(
            seen,
            vec![
                Duration::from_secs(1),
                Duration::from_secs(2),
                Duration::from_secs(4),
                Duration::from_secs(8),
                Duration::from_secs(16),
                Duration::from_secs(30),
                Duration::from_secs(30),
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn login1_watcher_with_unreachable_address_backs_off_and_shuts_down_cleanly() {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls_cb = Arc::clone(&calls);
        let reapplier = Arc::new(DebouncedReapplier::new(
            Handle::current(),
            Duration::from_millis(20),
            move || {
                let counter = Arc::clone(&calls_cb);
                async move {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            },
        ));

        let missing_path = std::env::temp_dir().join(format!(
            "nvpanel-nonexistent-login1-{}.sock",
            std::process::id()
        ));
        let missing_socket = format!("unix:path={}", missing_path.display());
        let handle = spawn_login1_sleep_watcher_with_address(
            Handle::current(),
            reapplier,
            shutdown_rx,
            Some(missing_socket),
        );

        tokio::time::sleep(Duration::from_millis(100)).await;
        shutdown_tx.send(true).unwrap();

        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("watcher login1 deve encerrar sem aguardar backoff completo")
            .expect("task do watcher nao deve entrar em panico");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
}
