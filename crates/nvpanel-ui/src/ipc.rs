//! Camada IPC D-Bus assincrona do `nvpanel-ui`.
//! Comunica-se exclusivamente com `org.nvpanel.Daemon` (System D-Bus) e
//! `org.nvpanel.Kde` (Session D-Bus) sem acesso direto a NVML, NvAPI ou NVKMS.

use nvpanel_core::{
    ColorCalibration, ColorProfileTarget, CustomModeRequest, DisplayOutputInfo, GpuTelemetry,
    KdeDiagnostics, LeaseInfo, PendingDisplayChange, SystemDiagnostics,
};
use std::future::Future;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::Mutex;
use zbus::Connection;

pub const READ_TIMEOUT: Duration = Duration::from_secs(5);
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(15);

static SYSTEM_CONN_CACHE: OnceLock<Mutex<Option<Connection>>> = OnceLock::new();
static SESSION_CONN_CACHE: OnceLock<Mutex<Option<Connection>>> = OnceLock::new();

fn system_conn_cache() -> &'static Mutex<Option<Connection>> {
    SYSTEM_CONN_CACHE.get_or_init(|| Mutex::new(None))
}

fn session_conn_cache() -> &'static Mutex<Option<Connection>> {
    SESSION_CONN_CACHE.get_or_init(|| Mutex::new(None))
}

async fn invalidate_system_connection() {
    *system_conn_cache().lock().await = None;
}

async fn invalidate_session_connection() {
    *session_conn_cache().lock().await = None;
}

#[zbus::proxy(
    interface = "org.nvpanel.Daemon",
    default_service = "org.nvpanel.Daemon",
    default_path = "/org/nvpanel/Daemon"
)]
trait Daemon {
    fn get_telemetry(&self) -> zbus::Result<GpuTelemetry>;
    fn get_diagnostics(&self) -> zbus::Result<SystemDiagnostics>;
    fn list_profiles(&self) -> zbus::Result<Vec<String>>;
    fn list_leases(&self) -> zbus::Result<Vec<LeaseInfo>>;
}

#[zbus::proxy(
    interface = "org.nvpanel.Kde",
    default_service = "org.nvpanel.Kde",
    default_path = "/org/nvpanel/Kde"
)]
trait Kde {
    fn get_diagnostics(&self) -> zbus::Result<KdeDiagnostics>;
    fn list_outputs(&self) -> zbus::Result<Vec<DisplayOutputInfo>>;
    fn get_pending_change(&self) -> zbus::Result<PendingDisplayChange>;
    fn apply_mode(&self, output_name: &str, mode_id: &str) -> zbus::Result<PendingDisplayChange>;
    fn confirm_display_change(&self, token: &str) -> zbus::Result<()>;
    fn revert_display_change(&self) -> zbus::Result<()>;
    fn add_custom_mode(&self, req: &CustomModeRequest) -> zbus::Result<()>;
    fn remove_custom_mode(&self, output_name: &str, mode_index: u32) -> zbus::Result<()>;
    fn set_vibrance(&self, output_name: &str, value: i32) -> zbus::Result<()>;
    fn apply_color_calibration(
        &self,
        output_name: &str,
        target: ColorProfileTarget,
        calibration: &ColorCalibration,
    ) -> zbus::Result<String>;
    fn reapply_saved_color(&self) -> zbus::Result<u32>;
}

#[derive(Debug, Clone)]
pub struct DaemonSnapshot {
    pub telemetry: GpuTelemetry,
    pub diagnostics: SystemDiagnostics,
    pub profiles: Vec<String>,
    pub leases: Vec<LeaseInfo>,
}

#[derive(Debug, Clone)]
pub struct KdeSnapshot {
    pub diagnostics: KdeDiagnostics,
    pub outputs: Vec<DisplayOutputInfo>,
    pub pending_change: PendingDisplayChange,
}

pub(crate) async fn run_with_timeout<T, F>(
    duration: Duration,
    target: &str,
    future: F,
) -> Result<T, String>
where
    F: Future<Output = Result<T, String>>,
{
    match tokio::time::timeout(duration, future).await {
        Ok(result) => result,
        Err(_) => Err(format!(
            "Tempo limite excedido ao comunicar com {target} ({}s).",
            duration.as_secs()
        )),
    }
}

async fn get_cached_system_connection() -> Result<Connection, String> {
    let mut guard = system_conn_cache().lock().await;
    if let Some(conn) = guard.as_ref() {
        return Ok(conn.clone());
    }
    let conn = Connection::system()
        .await
        .map_err(|err| format!("System D-Bus indisponivel: {err}"))?;
    *guard = Some(conn.clone());
    Ok(conn)
}

async fn get_cached_session_connection() -> Result<Connection, String> {
    let mut guard = session_conn_cache().lock().await;
    if let Some(conn) = guard.as_ref() {
        return Ok(conn.clone());
    }
    let conn = Connection::session()
        .await
        .map_err(|err| format!("Session D-Bus indisponivel: {err}"))?;
    *guard = Some(conn.clone());
    Ok(conn)
}

async fn connect_daemon() -> Result<(Connection, DaemonProxy<'static>), String> {
    let conn = get_cached_system_connection().await?;
    let proxy = DaemonProxy::new(&conn)
        .await
        .map_err(|err| format!("falha ao criar proxy org.nvpanel.Daemon: {err}"))?;
    Ok((conn, proxy))
}

async fn connect_kde() -> Result<(Connection, KdeProxy<'static>), String> {
    let conn = get_cached_session_connection().await?;
    let proxy = KdeProxy::new(&conn)
        .await
        .map_err(|err| format!("falha ao criar proxy org.nvpanel.Kde: {err}"))?;
    Ok((conn, proxy))
}

async fn run_daemon_call<T, F>(duration: Duration, future: F) -> Result<T, String>
where
    F: Future<Output = Result<T, String>>,
{
    let res = run_with_timeout(duration, "org.nvpanel.Daemon", future).await;
    if res.is_err() {
        invalidate_system_connection().await;
    }
    res
}

async fn run_kde_call<T, F>(duration: Duration, future: F) -> Result<T, String>
where
    F: Future<Output = Result<T, String>>,
{
    let res = run_with_timeout(duration, "org.nvpanel.Kde", future).await;
    if res.is_err() {
        invalidate_session_connection().await;
    }
    res
}

pub async fn fetch_daemon_snapshot() -> Result<DaemonSnapshot, String> {
    run_daemon_call(READ_TIMEOUT, async {
        let (_conn, proxy) = connect_daemon().await?;
        let telemetry = proxy
            .get_telemetry()
            .await
            .map_err(|err| format!("org.nvpanel.Daemon offline ou indisponivel: {err}"))?;
        let diagnostics = proxy
            .get_diagnostics()
            .await
            .map_err(|err| format!("falha em GetDiagnostics do daemon: {err}"))?;
        let profiles = proxy
            .list_profiles()
            .await
            .map_err(|err| format!("falha em ListProfiles do daemon: {err}"))?;
        let leases = proxy
            .list_leases()
            .await
            .map_err(|err| format!("falha em ListLeases do daemon: {err}"))?;

        Ok(DaemonSnapshot {
            telemetry,
            diagnostics,
            profiles,
            leases,
        })
    })
    .await
}

pub async fn fetch_daemon_telemetry() -> Result<GpuTelemetry, String> {
    run_daemon_call(READ_TIMEOUT, async {
        let (_conn, proxy) = connect_daemon().await?;
        proxy
            .get_telemetry()
            .await
            .map_err(|err| format!("falha ao atualizar telemetria do daemon: {err}"))
    })
    .await
}

pub async fn fetch_kde_snapshot() -> Result<KdeSnapshot, String> {
    run_kde_call(READ_TIMEOUT, async {
        let (_conn, proxy) = connect_kde().await?;
        let diagnostics = proxy
            .get_diagnostics()
            .await
            .map_err(|err| format!("org.nvpanel.Kde offline ou indisponivel: {err}"))?;
        let outputs = proxy
            .list_outputs()
            .await
            .map_err(|err| format!("falha em ListOutputs do agente KDE: {err}"))?;
        let pending_change = proxy
            .get_pending_change()
            .await
            .map_err(|err| format!("falha em GetPendingChange do agente KDE: {err}"))?;

        Ok(KdeSnapshot {
            diagnostics,
            outputs,
            pending_change,
        })
    })
    .await
}

pub async fn fetch_pending_change() -> Result<PendingDisplayChange, String> {
    run_kde_call(READ_TIMEOUT, async {
        let (_conn, proxy) = connect_kde().await?;
        proxy
            .get_pending_change()
            .await
            .map_err(|err| format!("falha ao consultar pendencia de display: {err}"))
    })
    .await
}

pub async fn apply_mode(
    output_name: String,
    mode_id: String,
) -> Result<PendingDisplayChange, String> {
    run_kde_call(WRITE_TIMEOUT, async {
        let (_conn, proxy) = connect_kde().await?;
        proxy
            .apply_mode(&output_name, &mode_id)
            .await
            .map_err(|err| format!("falha ao aplicar modo {mode_id} em {output_name}: {err}"))
    })
    .await
}

pub async fn confirm_display_change(token: String) -> Result<(), String> {
    run_kde_call(WRITE_TIMEOUT, async {
        let (_conn, proxy) = connect_kde().await?;
        proxy
            .confirm_display_change(&token)
            .await
            .map_err(|err| format!("falha ao confirmar alteracao de display: {err}"))
    })
    .await
}

pub async fn revert_display_change() -> Result<(), String> {
    run_kde_call(WRITE_TIMEOUT, async {
        let (_conn, proxy) = connect_kde().await?;
        proxy
            .revert_display_change()
            .await
            .map_err(|err| format!("falha ao reverter alteracao de display: {err}"))
    })
    .await
}

pub async fn add_custom_mode(req: CustomModeRequest) -> Result<(), String> {
    run_kde_call(WRITE_TIMEOUT, async {
        let (_conn, proxy) = connect_kde().await?;
        proxy
            .add_custom_mode(&req)
            .await
            .map_err(|err| format!("falha ao adicionar modo customizado: {err}"))
    })
    .await
}

pub async fn remove_custom_mode(output_name: String, mode_index: u32) -> Result<(), String> {
    run_kde_call(WRITE_TIMEOUT, async {
        let (_conn, proxy) = connect_kde().await?;
        proxy
            .remove_custom_mode(&output_name, mode_index)
            .await
            .map_err(|err| format!("falha ao remover modo customizado #{mode_index}: {err}"))
    })
    .await
}

pub async fn set_vibrance(output_name: String, value: i32) -> Result<i32, String> {
    run_kde_call(WRITE_TIMEOUT, async {
        let (_conn, proxy) = connect_kde().await?;
        proxy
            .set_vibrance(&output_name, value)
            .await
            .map_err(|err| format!("falha ao aplicar Digital Vibrance em {output_name}: {err}"))?;
        Ok(value)
    })
    .await
}

pub async fn apply_color_calibration(
    output_name: String,
    target: ColorProfileTarget,
    calibration: ColorCalibration,
) -> Result<String, String> {
    run_kde_call(WRITE_TIMEOUT, async {
        let (_conn, proxy) = connect_kde().await?;
        proxy
            .apply_color_calibration(&output_name, target, &calibration)
            .await
            .map_err(|err| format!("falha ao aplicar calibracao ICC em {output_name}: {err}"))
    })
    .await
}

pub async fn reapply_saved_color() -> Result<u32, String> {
    run_kde_call(WRITE_TIMEOUT, async {
        let (_conn, proxy) = connect_kde().await?;
        proxy
            .reapply_saved_color()
            .await
            .map_err(|err| format!("falha ao reaplicar cor salva: {err}"))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn run_with_timeout_returns_friendly_error_on_pending_future() {
        let err = run_with_timeout(
            Duration::from_millis(20),
            "org.nvpanel.Daemon",
            std::future::pending::<Result<(), String>>(),
        )
        .await
        .unwrap_err();

        assert!(
            err.starts_with("Tempo limite excedido ao comunicar com org.nvpanel.Daemon"),
            "mensagem de timeout inesperada: {err}"
        );
    }

    #[tokio::test]
    async fn run_with_timeout_preserves_inner_result_when_completed_in_time() {
        let ok = run_with_timeout(READ_TIMEOUT, "org.nvpanel.Kde", async { Ok::<u32, String>(42) })
            .await
            .unwrap();
        assert_eq!(ok, 42);
    }
}
