//! Camada IPC D-Bus assincrona do `nvpanel-ui`.
//! Comunica-se exclusivamente com `org.nvpanel.Daemon` (System D-Bus) e
//! `org.nvpanel.Kde` (Session D-Bus) sem acesso direto a NVML, NvAPI ou NVKMS.

use nvpanel_core::{
    ColorCalibration, ColorProfileTarget, ColorRangeKind, ColorSpaceKind, CustomModeRequest,
    DisplayOutputInfo, GpuProfile, GpuTelemetry, KdeDiagnostics, LeaseInfo, PendingDisplayChange,
    SystemDiagnostics, VfPoint,
};
use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Mutex as StdMutex, OnceLock};
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;
use zbus::Connection;

pub const READ_TIMEOUT: Duration = Duration::from_secs(5);
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(15);
pub const POLKIT_WRITE_TIMEOUT: Duration = Duration::from_secs(120);

const DAEMON_SERVICE: &str = "org.nvpanel.Daemon";
const DAEMON_UNIT_HINT: &str = "systemctl status nvpanel-daemon.service";
const KDE_SERVICE: &str = "org.nvpanel.Kde";
const KDE_UNIT_HINT: &str = "systemctl --user status nvpanel-kde.service";

static DEFAULT_IPC_CLIENT: OnceLock<IpcClient> = OnceLock::new();

fn default_client() -> &'static IpcClient {
    DEFAULT_IPC_CLIENT.get_or_init(IpcClient::new)
}

fn lock_conn_cache(cache: &StdMutex<Option<Connection>>) -> std::sync::MutexGuard<'_, Option<Connection>> {
    match cache.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Cliente IPC D-Bus com cache independente de conexoes System e Session.
/// Em producao utiliza `Connection::system()` / `Connection::session()`;
/// em testes permite injetar enderecos de barramentos privados via `with_addresses`.
pub struct IpcClient {
    system_cache: StdMutex<Option<Connection>>,
    session_cache: StdMutex<Option<Connection>>,
    system_connect_lock: AsyncMutex<()>,
    session_connect_lock: AsyncMutex<()>,
    system_address: Option<String>,
    session_address: Option<String>,
}

impl Default for IpcClient {
    fn default() -> Self {
        Self::new()
    }
}

impl IpcClient {
    pub fn new() -> Self {
        Self::with_addresses(None, None)
    }

    pub fn with_addresses(
        system_address: Option<String>,
        session_address: Option<String>,
    ) -> Self {
        Self {
            system_cache: StdMutex::new(None),
            session_cache: StdMutex::new(None),
            system_connect_lock: AsyncMutex::new(()),
            session_connect_lock: AsyncMutex::new(()),
            system_address,
            session_address,
        }
    }

    pub fn has_cached_system_connection(&self) -> bool {
        lock_conn_cache(&self.system_cache).is_some()
    }

    pub fn has_cached_session_connection(&self) -> bool {
        lock_conn_cache(&self.session_cache).is_some()
    }

    pub fn cached_system_unique_name(&self) -> Option<String> {
        lock_conn_cache(&self.system_cache)
            .as_ref()
            .and_then(|conn| conn.unique_name().map(|name| name.as_str().to_owned()))
    }

    pub fn cached_session_unique_name(&self) -> Option<String> {
        lock_conn_cache(&self.session_cache)
            .as_ref()
            .and_then(|conn| conn.unique_name().map(|name| name.as_str().to_owned()))
    }

    fn invalidate_system_connection(&self) {
        *lock_conn_cache(&self.system_cache) = None;
    }

    fn invalidate_session_connection(&self) {
        *lock_conn_cache(&self.session_cache) = None;
    }

    async fn get_cached_system_connection(&self) -> Result<Connection, IpcCallError> {
        if let Some(conn) = lock_conn_cache(&self.system_cache).clone() {
            return Ok(conn);
        }
        let _guard = self.system_connect_lock.lock().await;
        if let Some(conn) = lock_conn_cache(&self.system_cache).clone() {
            return Ok(conn);
        }
        let conn = open_bus_connection(self.system_address.as_deref(), true).await?;
        *lock_conn_cache(&self.system_cache) = Some(conn.clone());
        Ok(conn)
    }

    async fn get_cached_session_connection(&self) -> Result<Connection, IpcCallError> {
        if let Some(conn) = lock_conn_cache(&self.session_cache).clone() {
            return Ok(conn);
        }
        let _guard = self.session_connect_lock.lock().await;
        if let Some(conn) = lock_conn_cache(&self.session_cache).clone() {
            return Ok(conn);
        }
        let conn = open_bus_connection(self.session_address.as_deref(), false).await?;
        *lock_conn_cache(&self.session_cache) = Some(conn.clone());
        Ok(conn)
    }

    async fn connect_daemon(&self) -> Result<(Connection, DaemonProxy<'static>), IpcCallError> {
        let conn = self.get_cached_system_connection().await?;
        let proxy = DaemonProxy::new(&conn).await.map_err(|err| {
            IpcCallError::transport(format!("falha ao criar proxy {DAEMON_SERVICE}: {err}"))
        })?;
        Ok((conn, proxy))
    }

    async fn connect_kde(&self) -> Result<(Connection, KdeProxy<'static>), IpcCallError> {
        let conn = self.get_cached_session_connection().await?;
        let proxy = KdeProxy::new(&conn).await.map_err(|err| {
            IpcCallError::transport(format!("falha ao criar proxy {KDE_SERVICE}: {err}"))
        })?;
        Ok((conn, proxy))
    }

    async fn run_daemon_call<T, F>(&self, duration: Duration, future: F) -> Result<T, String>
    where
        F: Future<Output = Result<T, IpcCallError>>,
    {
        match run_ipc_with_timeout(duration, DAEMON_SERVICE, future).await {
            Ok(value) => Ok(value),
            Err(err) => {
                if err.invalidate_connection {
                    self.invalidate_system_connection();
                }
                Err(err.message)
            }
        }
    }

    async fn run_kde_call<T, F>(&self, duration: Duration, future: F) -> Result<T, String>
    where
        F: Future<Output = Result<T, IpcCallError>>,
    {
        match run_ipc_with_timeout(duration, KDE_SERVICE, future).await {
            Ok(value) => Ok(value),
            Err(err) => {
                if err.invalidate_connection {
                    self.invalidate_session_connection();
                }
                Err(err.message)
            }
        }
    }

    // --- Daemon (`org.nvpanel.Daemon`) ---

    pub async fn fetch_daemon_snapshot(&self) -> Result<DaemonSnapshot, String> {
        self.run_daemon_call(READ_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            let telemetry = proxy
                .get_telemetry()
                .await
                .map_err(|err| daemon_err("org.nvpanel.Daemon offline ou indisponivel", err))?;
            let diagnostics = proxy
                .get_diagnostics()
                .await
                .map_err(|err| daemon_err("falha em GetDiagnostics do daemon", err))?;
            let profiles = proxy
                .list_profiles()
                .await
                .map_err(|err| daemon_err("falha em ListProfiles do daemon", err))?;
            let boot_profile = proxy
                .get_boot_profile()
                .await
                .map_err(|err| daemon_err("falha em GetBootProfile do daemon", err))?;
            let leases = proxy
                .list_leases()
                .await
                .map_err(|err| daemon_err("falha em ListLeases do daemon", err))?;

            Ok(DaemonSnapshot {
                telemetry,
                diagnostics,
                profiles,
                boot_profile,
                leases,
            })
        })
        .await
    }

    pub async fn fetch_daemon_telemetry(&self) -> Result<GpuTelemetry, String> {
        self.run_daemon_call(READ_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy
                .get_telemetry()
                .await
                .map_err(|err| daemon_err("falha ao atualizar telemetria do daemon", err))
        })
        .await
    }

    pub async fn fetch_vf_curve(&self) -> Result<Vec<VfPoint>, String> {
        self.run_daemon_call(READ_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy
                .get_vf_curve()
                .await
                .map_err(|err| daemon_err("falha ao consultar curva V/F do daemon", err))
        })
        .await
    }

    pub async fn fetch_profile(&self, name: String) -> Result<GpuProfile, String> {
        self.run_daemon_call(READ_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy
                .get_profile(&name)
                .await
                .map_err(|err| daemon_err(&format!("falha ao carregar perfil '{name}'"), err))
        })
        .await
    }

    pub async fn fetch_boot_profile(&self) -> Result<GpuProfile, String> {
        self.run_daemon_call(READ_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy
                .get_boot_profile()
                .await
                .map_err(|err| daemon_err("falha ao carregar perfil de boot", err))
        })
        .await
    }

    pub async fn apply_profile(&self, profile: GpuProfile) -> Result<(), String> {
        self.run_daemon_call(POLKIT_WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy.apply_profile(&profile).await.map_err(|err| {
                daemon_err(&format!("falha ao aplicar perfil '{}'", profile.name), err)
            })
        })
        .await
    }

    pub async fn apply_saved_profile(&self, name: String) -> Result<(), String> {
        self.run_daemon_call(POLKIT_WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy
                .apply_saved_profile(&name)
                .await
                .map_err(|err| daemon_err(&format!("falha ao aplicar perfil salvo '{name}'"), err))
        })
        .await
    }

    pub async fn reset_to_stock(&self) -> Result<(), String> {
        self.run_daemon_call(POLKIT_WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy
                .reset_to_stock()
                .await
                .map_err(|err| daemon_err("falha ao restaurar GPU para stock", err))
        })
        .await
    }

    pub async fn save_profile(&self, profile: GpuProfile) -> Result<(), String> {
        self.run_daemon_call(POLKIT_WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy.save_profile(&profile).await.map_err(|err| {
                daemon_err(&format!("falha ao salvar perfil '{}'", profile.name), err)
            })
        })
        .await
    }

    pub async fn delete_profile(&self, name: String) -> Result<(), String> {
        self.run_daemon_call(POLKIT_WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy
                .delete_profile(&name)
                .await
                .map_err(|err| daemon_err(&format!("falha ao excluir perfil '{name}'"), err))
        })
        .await
    }

    pub async fn set_boot_profile(&self, profile: GpuProfile) -> Result<(), String> {
        self.run_daemon_call(POLKIT_WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy.set_boot_profile(&profile).await.map_err(|err| {
                daemon_err(
                    &format!("falha ao definir perfil de boot '{}'", profile.name),
                    err,
                )
            })
        })
        .await
    }

    pub async fn acquire_lease(&self, profile_name: String, pid: u32) -> Result<LeaseInfo, String> {
        self.run_daemon_call(POLKIT_WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy
                .acquire_lease(&profile_name, pid)
                .await
                .map_err(|err| {
                    daemon_err(
                        &format!("falha ao adquirir lease do perfil '{profile_name}'"),
                        err,
                    )
                })
        })
        .await
    }

    pub async fn release_lease(&self, lease_id: String) -> Result<(), String> {
        self.run_daemon_call(POLKIT_WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy
                .release_lease(&lease_id)
                .await
                .map_err(|err| daemon_err(&format!("falha ao liberar lease '{lease_id}'"), err))
        })
        .await
    }

    pub async fn fetch_daemon_logs(&self) -> Result<Vec<(u64, String, String)>, String> {
        self.run_daemon_call(READ_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy
                .get_recent_logs()
                .await
                .map_err(|err| daemon_err("falha ao consultar logs do daemon", err))
        })
        .await
    }

    pub async fn apply_vf_curve(
        &self,
        point_offsets_khz: BTreeMap<u8, i32>,
    ) -> Result<(), String> {
        self.run_daemon_call(POLKIT_WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_daemon().await?;
            proxy
                .apply_vf_curve(point_offsets_khz)
                .await
                .map_err(|err| daemon_err("falha ao aplicar curva V/F no daemon", err))
        })
        .await
    }

    // --- Agente KDE (`org.nvpanel.Kde`) ---

    pub async fn fetch_kde_snapshot(&self) -> Result<KdeSnapshot, String> {
        self.run_kde_call(READ_TIMEOUT, async {
            let (_conn, proxy) = self.connect_kde().await?;
            let diagnostics = proxy
                .get_diagnostics()
                .await
                .map_err(|err| kde_err("org.nvpanel.Kde offline ou indisponivel", err))?;
            let outputs = proxy
                .list_outputs()
                .await
                .map_err(|err| kde_err("falha em ListOutputs do agente KDE", err))?;
            let pending_change = proxy
                .get_pending_change()
                .await
                .map_err(|err| kde_err("falha em GetPendingChange do agente KDE", err))?;

            Ok(KdeSnapshot {
                diagnostics,
                outputs,
                pending_change,
            })
        })
        .await
    }

    pub async fn fetch_pending_change(&self) -> Result<PendingDisplayChange, String> {
        self.run_kde_call(READ_TIMEOUT, async {
            let (_conn, proxy) = self.connect_kde().await?;
            proxy
                .get_pending_change()
                .await
                .map_err(|err| kde_err("falha ao consultar pendencia de display", err))
        })
        .await
    }

    pub async fn apply_mode(
        &self,
        output_name: String,
        mode_id: String,
    ) -> Result<PendingDisplayChange, String> {
        self.run_kde_call(WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_kde().await?;
            proxy.apply_mode(&output_name, &mode_id).await.map_err(|err| {
                kde_err(
                    &format!("falha ao aplicar modo {mode_id} em {output_name}"),
                    err,
                )
            })
        })
        .await
    }

    pub async fn confirm_display_change(&self, token: String) -> Result<(), String> {
        self.run_kde_call(WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_kde().await?;
            proxy
                .confirm_display_change(&token)
                .await
                .map_err(|err| kde_err("falha ao confirmar alteracao de display", err))
        })
        .await
    }

    pub async fn revert_display_change(&self) -> Result<(), String> {
        self.run_kde_call(WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_kde().await?;
            proxy
                .revert_display_change()
                .await
                .map_err(|err| kde_err("falha ao reverter alteracao de display", err))
        })
        .await
    }

    pub async fn add_custom_mode(&self, req: CustomModeRequest) -> Result<(), String> {
        self.run_kde_call(WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_kde().await?;
            proxy
                .add_custom_mode(&req)
                .await
                .map_err(|err| kde_err("falha ao adicionar modo customizado", err))
        })
        .await
    }

    pub async fn remove_custom_mode(
        &self,
        output_name: String,
        mode_index: u32,
    ) -> Result<(), String> {
        self.run_kde_call(WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_kde().await?;
            proxy
                .remove_custom_mode(&output_name, mode_index)
                .await
                .map_err(|err| {
                    kde_err(
                        &format!("falha ao remover modo customizado #{mode_index}"),
                        err,
                    )
                })
        })
        .await
    }

    pub async fn set_vibrance(&self, output_name: String, value: i32) -> Result<i32, String> {
        self.run_kde_call(WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_kde().await?;
            proxy.set_vibrance(&output_name, value).await.map_err(|err| {
                kde_err(
                    &format!("falha ao aplicar Digital Vibrance em {output_name}"),
                    err,
                )
            })?;
            Ok(value)
        })
        .await
    }

    pub async fn apply_color_calibration(
        &self,
        output_name: String,
        target: ColorProfileTarget,
        calibration: ColorCalibration,
    ) -> Result<String, String> {
        self.run_kde_call(WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_kde().await?;
            proxy
                .apply_color_calibration(&output_name, target, &calibration)
                .await
                .map_err(|err| {
                    kde_err(
                        &format!("falha ao aplicar calibracao ICC em {output_name}"),
                        err,
                    )
                })
        })
        .await
    }

    pub async fn reapply_saved_color(&self) -> Result<u32, String> {
        self.run_kde_call(WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_kde().await?;
            proxy
                .reapply_saved_color()
                .await
                .map_err(|err| kde_err("falha ao reaplicar cor salva", err))
        })
        .await
    }

    pub async fn set_color_output(
        &self,
        output_name: String,
        color_space: ColorSpaceKind,
        color_range: ColorRangeKind,
    ) -> Result<(), String> {
        self.run_kde_call(WRITE_TIMEOUT, async {
            let (_conn, proxy) = self.connect_kde().await?;
            proxy
                .set_color_output(&output_name, color_space, color_range)
                .await
                .map_err(|err| {
                    kde_err(
                        &format!("falha ao configurar saida de cor em {output_name}"),
                        err,
                    )
                })
        })
        .await
    }

    pub async fn fetch_kde_logs(&self) -> Result<Vec<(u64, String, String)>, String> {
        self.run_kde_call(READ_TIMEOUT, async {
            let (_conn, proxy) = self.connect_kde().await?;
            proxy
                .get_recent_logs()
                .await
                .map_err(|err| kde_err("falha ao consultar logs do agente KDE", err))
        })
        .await
    }
}

async fn open_bus_connection(
    address: Option<&str>,
    is_system: bool,
) -> Result<Connection, IpcCallError> {
    let label = if is_system { "System" } else { "Session" };
    match address {
        Some(addr) => zbus::connection::Builder::address(addr)
            .build()
            .await
            .map_err(|err| {
                IpcCallError::transport(format!("{label} D-Bus indisponivel: {err}"))
            }),
        None => {
            let res = if is_system {
                Connection::system().await
            } else {
                Connection::session().await
            };
            res.map_err(|err| {
                IpcCallError::transport(format!("{label} D-Bus indisponivel: {err}"))
            })
        }
    }
}

#[derive(Debug, Clone)]
struct IpcCallError {
    message: String,
    invalidate_connection: bool,
}

impl IpcCallError {
    fn transport(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            invalidate_connection: true,
        }
    }

    fn from_zbus(service_label: &str, unit_hint: &str, action: &str, err: zbus::Error) -> Self {
        let (message, invalidate_connection) =
            classify_zbus_error(service_label, unit_hint, action, err);
        Self {
            message,
            invalidate_connection,
        }
    }
}

pub(crate) fn classify_zbus_error(
    service_label: &str,
    unit_hint: &str,
    action: &str,
    err: zbus::Error,
) -> (String, bool) {
    let raw = err.to_string();
    let is_transport = match &err {
        zbus::Error::InputOutput(_) => true,
        zbus::Error::FDO(fdo_err) => matches!(
            fdo_err.as_ref(),
            zbus::fdo::Error::ServiceUnknown(_)
                | zbus::fdo::Error::NameHasNoOwner(_)
                | zbus::fdo::Error::Disconnected(_)
                | zbus::fdo::Error::NoReply(_)
                | zbus::fdo::Error::Timeout(_)
                | zbus::fdo::Error::TimedOut(_)
        ),
        _ => {
            raw.contains("ServiceUnknown")
                || raw.contains("NameHasNoOwner")
                || raw.contains("Disconnected")
                || raw.contains("NoReply")
        }
    };

    if matches!(&err, zbus::Error::FDO(fdo_err) if matches!(
        fdo_err.as_ref(),
        zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_)
    )) || raw.contains("ServiceUnknown")
        || raw.contains("NameHasNoOwner")
    {
        return (
            format!("{action}: servico {service_label} indisponivel (verifique '{unit_hint}'): {raw}"),
            true,
        );
    }

    if matches!(&err, zbus::Error::FDO(fdo_err) if matches!(
        fdo_err.as_ref(),
        zbus::fdo::Error::AccessDenied(_) | zbus::fdo::Error::AuthFailed(_)
    )) {
        if service_label == DAEMON_SERVICE {
            return (
                format!(
                    "{action}: Autorizacao Polkit negada ou cancelada pelo usuario ({raw})"
                ),
                false,
            );
        }
        return (format!("{action}: acesso negado ({raw})"), false);
    }

    (format!("{action}: {raw}"), is_transport)
}

#[zbus::proxy(
    interface = "org.nvpanel.Daemon",
    default_service = "org.nvpanel.Daemon",
    default_path = "/org/nvpanel/Daemon"
)]
trait Daemon {
    // Metodos somente leitura
    fn get_telemetry(&self) -> zbus::Result<GpuTelemetry>;
    fn get_diagnostics(&self) -> zbus::Result<SystemDiagnostics>;
    fn get_vf_curve(&self) -> zbus::Result<Vec<VfPoint>>;
    fn list_profiles(&self) -> zbus::Result<Vec<String>>;
    fn get_profile(&self, name: &str) -> zbus::Result<GpuProfile>;
    fn get_boot_profile(&self) -> zbus::Result<GpuProfile>;
    fn list_leases(&self) -> zbus::Result<Vec<LeaseInfo>>;
    fn get_recent_logs(&self) -> zbus::Result<Vec<(u64, String, String)>>;

    // Metodos mutaveis (protegidos por Polkit no daemon)
    #[zbus(allow_interactive_auth)]
    fn apply_profile(&self, profile: &GpuProfile) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn apply_vf_curve(&self, point_offsets_khz: BTreeMap<u8, i32>) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn apply_saved_profile(&self, name: &str) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn reset_to_stock(&self) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn save_profile(&self, profile: &GpuProfile) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn delete_profile(&self, name: &str) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn set_boot_profile(&self, profile: &GpuProfile) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn acquire_lease(&self, profile_name: &str, pid: u32) -> zbus::Result<LeaseInfo>;

    #[zbus(allow_interactive_auth)]
    fn release_lease(&self, lease_id: &str) -> zbus::Result<()>;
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
    fn set_color_output(
        &self,
        output_name: &str,
        color_space: ColorSpaceKind,
        color_range: ColorRangeKind,
    ) -> zbus::Result<()>;
    fn get_recent_logs(&self) -> zbus::Result<Vec<(u64, String, String)>>;
}

#[derive(Debug, Clone)]
pub struct DaemonSnapshot {
    pub telemetry: GpuTelemetry,
    pub diagnostics: SystemDiagnostics,
    pub profiles: Vec<String>,
    pub boot_profile: GpuProfile,
    pub leases: Vec<LeaseInfo>,
}

#[derive(Debug, Clone)]
pub struct KdeSnapshot {
    pub diagnostics: KdeDiagnostics,
    pub outputs: Vec<DisplayOutputInfo>,
    pub pending_change: PendingDisplayChange,
}

async fn run_ipc_with_timeout<T, F>(
    duration: Duration,
    target: &str,
    future: F,
) -> Result<T, IpcCallError>
where
    F: Future<Output = Result<T, IpcCallError>>,
{
    match tokio::time::timeout(duration, future).await {
        Ok(result) => result,
        Err(_) => Err(IpcCallError::transport(format!(
            "Tempo limite excedido ao comunicar com {target} ({}s).",
            duration.as_secs()
        ))),
    }
}

fn daemon_err(action: &str, err: zbus::Error) -> IpcCallError {
    IpcCallError::from_zbus(DAEMON_SERVICE, DAEMON_UNIT_HINT, action, err)
}

fn kde_err(action: &str, err: zbus::Error) -> IpcCallError {
    IpcCallError::from_zbus(KDE_SERVICE, KDE_UNIT_HINT, action, err)
}

// --- Daemon (`org.nvpanel.Daemon`) ---

pub async fn fetch_daemon_snapshot() -> Result<DaemonSnapshot, String> {
    default_client().fetch_daemon_snapshot().await
}

pub async fn fetch_daemon_telemetry() -> Result<GpuTelemetry, String> {
    default_client().fetch_daemon_telemetry().await
}

pub async fn fetch_vf_curve() -> Result<Vec<VfPoint>, String> {
    default_client().fetch_vf_curve().await
}

pub async fn fetch_profile(name: String) -> Result<GpuProfile, String> {
    default_client().fetch_profile(name).await
}

pub async fn fetch_boot_profile() -> Result<GpuProfile, String> {
    default_client().fetch_boot_profile().await
}

pub async fn apply_profile(profile: GpuProfile) -> Result<(), String> {
    default_client().apply_profile(profile).await
}

pub async fn apply_saved_profile(name: String) -> Result<(), String> {
    default_client().apply_saved_profile(name).await
}

pub async fn reset_to_stock() -> Result<(), String> {
    default_client().reset_to_stock().await
}

pub async fn save_profile(profile: GpuProfile) -> Result<(), String> {
    default_client().save_profile(profile).await
}

pub async fn delete_profile(name: String) -> Result<(), String> {
    default_client().delete_profile(name).await
}

pub async fn set_boot_profile(profile: GpuProfile) -> Result<(), String> {
    default_client().set_boot_profile(profile).await
}

pub async fn release_lease(lease_id: String) -> Result<(), String> {
    default_client().release_lease(lease_id).await
}

#[allow(dead_code)]
pub async fn fetch_daemon_logs() -> Result<Vec<(u64, String, String)>, String> {
    default_client().fetch_daemon_logs().await
}

#[allow(dead_code)]
pub async fn apply_vf_curve(point_offsets_khz: BTreeMap<u8, i32>) -> Result<(), String> {
    default_client().apply_vf_curve(point_offsets_khz).await
}

// --- Agente KDE (`org.nvpanel.Kde`) ---

pub async fn fetch_kde_snapshot() -> Result<KdeSnapshot, String> {
    default_client().fetch_kde_snapshot().await
}

pub async fn fetch_pending_change() -> Result<PendingDisplayChange, String> {
    default_client().fetch_pending_change().await
}

pub async fn apply_mode(
    output_name: String,
    mode_id: String,
) -> Result<PendingDisplayChange, String> {
    default_client().apply_mode(output_name, mode_id).await
}

pub async fn confirm_display_change(token: String) -> Result<(), String> {
    default_client().confirm_display_change(token).await
}

pub async fn revert_display_change() -> Result<(), String> {
    default_client().revert_display_change().await
}

pub async fn add_custom_mode(req: CustomModeRequest) -> Result<(), String> {
    default_client().add_custom_mode(req).await
}

pub async fn remove_custom_mode(output_name: String, mode_index: u32) -> Result<(), String> {
    default_client()
        .remove_custom_mode(output_name, mode_index)
        .await
}

pub async fn set_vibrance(output_name: String, value: i32) -> Result<i32, String> {
    default_client().set_vibrance(output_name, value).await
}

pub async fn apply_color_calibration(
    output_name: String,
    target: ColorProfileTarget,
    calibration: ColorCalibration,
) -> Result<String, String> {
    default_client()
        .apply_color_calibration(output_name, target, calibration)
        .await
}

pub async fn reapply_saved_color() -> Result<u32, String> {
    default_client().reapply_saved_color().await
}

#[allow(dead_code)]
pub async fn set_color_output(
    output_name: String,
    color_space: ColorSpaceKind,
    color_range: ColorRangeKind,
) -> Result<(), String> {
    default_client()
        .set_color_output(output_name, color_space, color_range)
        .await
}

#[allow(dead_code)]
pub async fn fetch_kde_logs() -> Result<Vec<(u64, String, String)>, String> {
    default_client().fetch_kde_logs().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn run_ipc_with_timeout_returns_friendly_error_on_pending_future() {
        let err = run_ipc_with_timeout(
            Duration::from_millis(20),
            "org.nvpanel.Daemon",
            std::future::pending::<Result<(), IpcCallError>>(),
        )
        .await
        .unwrap_err();

        assert!(err.invalidate_connection);
        assert!(
            err.message
                .starts_with("Tempo limite excedido ao comunicar com org.nvpanel.Daemon"),
            "mensagem de timeout inesperada: {}",
            err.message
        );
    }

    #[tokio::test]
    async fn run_ipc_with_timeout_preserves_inner_result_when_completed_in_time() {
        let ok = run_ipc_with_timeout(READ_TIMEOUT, "org.nvpanel.Kde", async {
            Ok::<u32, IpcCallError>(42)
        })
        .await
        .unwrap();
        assert_eq!(ok, 42);
    }

    #[test]
    fn classify_zbus_error_distinguishes_transport_polkit_and_domain_errors() {
        let service_unknown = zbus::Error::FDO(Box::new(zbus::fdo::Error::ServiceUnknown(
            String::from("name not provided"),
        )));
        let (msg, invalidate) = classify_zbus_error(
            DAEMON_SERVICE,
            DAEMON_UNIT_HINT,
            "falha em GetTelemetry",
            service_unknown,
        );
        assert!(invalidate);
        assert!(msg.contains(DAEMON_UNIT_HINT));

        let access_denied = zbus::Error::FDO(Box::new(zbus::fdo::Error::AccessDenied(
            String::from("not authorized"),
        )));
        let (msg, invalidate) = classify_zbus_error(
            DAEMON_SERVICE,
            DAEMON_UNIT_HINT,
            "falha em ApplyProfile",
            access_denied,
        );
        assert!(!invalidate);
        assert!(msg.contains("Autorizacao Polkit negada"));

        let invalid_args = zbus::Error::FDO(Box::new(zbus::fdo::Error::InvalidArgs(
            String::from("power out of range"),
        )));
        let (msg, invalidate) = classify_zbus_error(
            KDE_SERVICE,
            KDE_UNIT_HINT,
            "falha em ApplyMode",
            invalid_args,
        );
        assert!(!invalidate);
        assert!(msg.contains("power out of range"));
    }

    #[test]
    fn timeout_constants_preserve_polkit_hierarchy() {
        assert!(READ_TIMEOUT < WRITE_TIMEOUT);
        assert!(WRITE_TIMEOUT < POLKIT_WRITE_TIMEOUT);
    }
}
