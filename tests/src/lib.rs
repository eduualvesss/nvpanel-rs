//! Harness compartilhado para testes E2E, fault injection e certificacao runtime
//! do `nvpanel-rs`.
//!
//! Convencoes:
//! - Nenhum `unwrap()`, `expect()`, `panic!()`, `todo!()` ou `unimplemented!()`.
//! - Nenhum `sleep` cego: toda espera usa `wait_until` / `wait_until_sync` com condicao real.
//! - Todo recurso externo (`TempDir`, `PrivateDbus`, `ManagedChild`) limpa no `Drop`.

use nvpanel_core::{
    ColorCalibration, ColorProfileTarget, ColorRangeKind, ColorSpaceKind, CustomModeRequest,
    DisplayOutputInfo, DisplayScalingCapabilities, GpuProfile, GpuTelemetry, KdeDiagnostics,
    LeaseInfo, PendingDisplayChange, SystemDiagnostics, VfPoint,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zbus::{Connection, Variant};

pub type DynError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult<T> = Result<T, DynError>;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
static FILE_SEQ: AtomicU64 = AtomicU64::new(0);

#[zbus::proxy(
    interface = "org.nvpanel.Daemon",
    default_service = "org.nvpanel.Daemon",
    default_path = "/org/nvpanel/Daemon"
)]
pub trait DaemonE2e {
    fn get_telemetry(&self) -> zbus::Result<GpuTelemetry>;
    fn get_diagnostics(&self) -> zbus::Result<SystemDiagnostics>;
    fn get_vf_curve(&self) -> zbus::Result<Vec<VfPoint>>;
    fn list_profiles(&self) -> zbus::Result<Vec<String>>;
    fn get_profile(&self, name: &str) -> zbus::Result<GpuProfile>;
    fn get_boot_profile(&self) -> zbus::Result<GpuProfile>;
    fn list_leases(&self) -> zbus::Result<Vec<LeaseInfo>>;
    fn get_recent_logs(&self) -> zbus::Result<Vec<(u64, String, String)>>;
    fn list_edid_custom_modes(&self, output_name: &str) -> zbus::Result<Vec<CustomModeRequest>>;
    fn get_display_scaling_capabilities(
        &self,
        output_name: &str,
    ) -> zbus::Result<DisplayScalingCapabilities>;

    fn apply_profile(&self, profile: &GpuProfile) -> zbus::Result<()>;
    fn apply_vf_curve(&self, point_offsets_khz: BTreeMap<u8, i32>) -> zbus::Result<()>;
    fn apply_saved_profile(&self, name: &str) -> zbus::Result<()>;
    fn reset_to_stock(&self) -> zbus::Result<()>;
    fn save_profile(&self, profile: &GpuProfile) -> zbus::Result<()>;
    fn delete_profile(&self, name: &str) -> zbus::Result<()>;
    fn set_boot_profile(&self, profile: &GpuProfile) -> zbus::Result<()>;
    fn acquire_lease(&self, profile_name: &str, pid: u32) -> zbus::Result<LeaseInfo>;
    fn release_lease(&self, lease_id: &str) -> zbus::Result<()>;
    fn add_edid_custom_mode(&self, req: &CustomModeRequest) -> zbus::Result<()>;
    fn remove_edid_custom_mode(&self, output_name: &str, mode_index: u32) -> zbus::Result<()>;
    fn reset_edid_override(&self, output_name: &str) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.nvpanel.Kde",
    default_service = "org.nvpanel.Kde",
    default_path = "/org/nvpanel/Kde"
)]
pub trait KdeE2e {
    fn list_outputs(&self) -> zbus::Result<Vec<DisplayOutputInfo>>;
    fn get_diagnostics(&self) -> zbus::Result<KdeDiagnostics>;
    fn get_pending_change(&self) -> zbus::Result<PendingDisplayChange>;
    fn add_custom_mode(&self, req: &CustomModeRequest) -> zbus::Result<()>;
    fn remove_custom_mode(&self, output_name: &str, mode_index: u32) -> zbus::Result<()>;
    fn apply_mode(&self, output_name: &str, mode_id: &str) -> zbus::Result<PendingDisplayChange>;
    fn confirm_display_change(&self, token: &str) -> zbus::Result<()>;
    fn revert_display_change(&self) -> zbus::Result<()>;
    fn set_icc_profile(
        &self,
        output_name: &str,
        target: ColorProfileTarget,
        icc_path: &str,
    ) -> zbus::Result<()>;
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

pub fn err_msg(msg: impl Into<String>) -> DynError {
    Box::new(std::io::Error::other(msg.into()))
}

pub fn workspace_root() -> TestResult<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| err_msg("nao foi possivel determinar raiz do workspace"))
}

pub fn resolve_test_daemon_bin() -> TestResult<PathBuf> {
    if let Ok(env_bin) = std::env::var("NVPANEL_TEST_DAEMON_BIN") {
        let trimmed = env_bin.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if path.is_file() {
                return Ok(path);
            }
            return Err(err_msg(format!(
                "NVPANEL_TEST_DAEMON_BIN aponta para arquivo inexistente: {}",
                path.display()
            )));
        }
    }
    let root = workspace_root()?;
    let fallback = root
        .join("target")
        .join("e2e-test-daemon")
        .join("debug")
        .join("nvpanel-daemon");
    if fallback.is_file() {
        return Ok(fallback);
    }
    Err(err_msg(format!(
        "nvpanel-daemon (test-backend) nao encontrado em '{}'; defina NVPANEL_TEST_DAEMON_BIN ou compile com --features test-backend",
        fallback.display()
    )))
}

pub fn resolve_debug_bin(bin_name: &str) -> TestResult<PathBuf> {
    if let Ok(bin_dir) = std::env::var("NVPANEL_BIN_DIR") {
        let trimmed = bin_dir.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed).join(bin_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    let root = workspace_root()?;
    let path = root.join("target").join("debug").join(bin_name);
    if path.is_file() {
        return Ok(path);
    }
    Err(err_msg(format!(
        "binario '{bin_name}' nao encontrado em '{}'",
        path.display()
    )))
}

/// Retorna `true` se UID real ou efetivo for 0, ou se `/proc/self/status` estiver
/// ilegivel/malformado (fail-closed).
pub fn current_euid_is_root() -> bool {
    let Ok(status) = fs::read_to_string("/proc/self/status") else {
        return true;
    };
    for line in status.lines() {
        let Some(rest) = line.strip_prefix("Uid:") else {
            continue;
        };
        let mut cols = rest.split_whitespace();
        let Some(real_uid) = cols.next().and_then(|v| v.parse::<u32>().ok()) else {
            return true;
        };
        let Some(eff_uid) = cols.next().and_then(|v| v.parse::<u32>().ok()) else {
            return true;
        };
        return real_uid == 0 || eff_uid == 0;
    }
    true
}

pub fn current_username() -> TestResult<String> {
    if let Ok(user) = std::env::var("USER") {
        let trimmed = user.trim();
        if is_safe_username(trimmed) {
            return Ok(trimmed.to_owned());
        }
    }
    let output = Command::new("id").arg("-un").output()?;
    if !output.status.success() {
        return Err(err_msg("falha ao descobrir usuario atual via `id -un`"));
    }
    let user = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if is_safe_username(&user) {
        Ok(user)
    } else {
        Err(err_msg(format!(
            "nome de usuario inseguro ou vazio: '{user}'"
        )))
    }
}

fn is_safe_username(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}

/// Diretorio temporario RAII estritamente confinado a `std::env::temp_dir()`.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(label: &str) -> TestResult<Self> {
        let base = std::env::temp_dir();
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let clean_label: String = label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = base.join(format!(
            "nvpanel-e2e-{clean_label}-{}-{seq}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let tmp_root = std::env::temp_dir();
        if self.path != tmp_root && self.path.starts_with(&tmp_root) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// Escrita atomica de arquivo via `.tmp` + `sync_all` + `rename`.
pub fn atomic_write_bytes(path: &Path, content: &[u8]) -> TestResult<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let seq = FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tmpfile");
    let tmp = path.with_file_name(format!(".{name}.tmp.{}.{seq}.{nanos}", std::process::id()));
    let write_res = (|| -> TestResult<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(content)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

/// Processo filho gerenciado com encerramento garantido (`SIGKILL` + `wait`) no `Drop`.
pub struct ManagedChild {
    child: Child,
    stderr_log: Option<PathBuf>,
}

impl ManagedChild {
    pub fn new(child: Child, stderr_log: Option<PathBuf>) -> Self {
        Self { child, stderr_log }
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn try_wait(&mut self) -> TestResult<Option<std::process::ExitStatus>> {
        Ok(self.child.try_wait()?)
    }

    pub fn wait(&mut self) -> TestResult<std::process::ExitStatus> {
        Ok(self.child.wait()?)
    }

    pub fn kill_and_wait(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    pub fn read_stderr(&self) -> String {
        let Some(ref path) = self.stderr_log else {
            return String::new();
        };
        fs::read_to_string(path).unwrap_or_default()
    }

    pub fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

impl Drop for ManagedChild {
    fn drop(&mut self) {
        self.kill_and_wait();
    }
}

pub fn send_sigkill(pid: u32) -> TestResult<()> {
    let status = Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status()?;
    if !status.success() {
        return Err(err_msg(format!(
            "falha ao enviar SIGKILL para pid {pid} (status={status})"
        )));
    }
    Ok(())
}

/// Espera deterministica baseada em condicao real (zero sleep cego).
pub async fn wait_until<F, Fut>(
    timeout: Duration,
    interval: Duration,
    mut pred: F,
) -> TestResult<()>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let start = Instant::now();
    let step = interval.max(Duration::from_millis(5));
    loop {
        if pred().await {
            return Ok(());
        }
        if start.elapsed() >= timeout {
            return Err(err_msg(format!(
                "timeout ({}ms) aguardando condicao real",
                timeout.as_millis()
            )));
        }
        tokio::time::sleep(step).await;
    }
}

/// Versao sincrona de `wait_until`.
pub fn wait_until_sync<F>(timeout: Duration, interval: Duration, mut pred: F) -> TestResult<()>
where
    F: FnMut() -> bool,
{
    let start = Instant::now();
    let step = interval.max(Duration::from_millis(5));
    loop {
        if pred() {
            return Ok(());
        }
        if start.elapsed() >= timeout {
            return Err(err_msg(format!(
                "timeout ({}ms) aguardando condicao sincrona real",
                timeout.as_millis()
            )));
        }
        std::thread::sleep(step);
    }
}

/// Barramento D-Bus privado (`system` usando policy real de `system/dbus/org.nvpanel.Daemon.conf`
/// ou `session` usando `dbus-daemon --session`).
///
/// Ordem dos campos: `child` e encerrado antes de `_workdir` ser removido.
pub struct PrivateDbus {
    child: Child,
    _workdir: TempDir,
    address: String,
}

impl PrivateDbus {
    pub fn start_system_bus(label: &str) -> TestResult<Self> {
        let workdir = TempDir::new(&format!("sysbus-{label}"))?;
        let socket_dir = workdir.path().join("sock");
        fs::create_dir_all(&socket_dir)?;

        let root = workspace_root()?;
        let policy_src = root
            .join("system")
            .join("dbus")
            .join("org.nvpanel.Daemon.conf");
        let raw_policy = fs::read_to_string(&policy_src)?;
        let current_user = current_username()?;
        let adapted_policies = extract_and_adapt_policy_blocks(&raw_policy, &current_user)?;

        let conf_path = workdir.path().join("system-private.conf");
        let conf_xml = format!(
            "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\"\n \
             \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n\
             <busconfig>\n  \
               <listen>unix:tmpdir={}</listen>\n  \
               <auth>EXTERNAL</auth>\n  \
               <policy context=\"default\">\n    \
                 <allow send_destination=\"org.freedesktop.DBus\"/>\n    \
                 <allow receive_sender=\"org.freedesktop.DBus\"/>\n    \
                 <allow own=\"org.freedesktop.PolicyKit1\"/>\n    \
                 <allow send_destination=\"org.freedesktop.PolicyKit1\"/>\n    \
                 <allow receive_sender=\"*\"/>\n    \
                 <allow send_type=\"method_return\"/>\n    \
                 <allow send_type=\"error\"/>\n    \
                 <allow send_type=\"signal\"/>\n  \
               </policy>\n\
               {adapted_policies}\n\
             </busconfig>\n",
            socket_dir.display()
        );
        fs::write(&conf_path, conf_xml)?;

        Self::spawn_dbus_daemon(
            workdir,
            vec![
                String::from("--config-file"),
                conf_path.to_string_lossy().into_owned(),
                String::from("--print-address"),
                String::from("--nofork"),
            ],
        )
    }

    pub fn start_session_bus(label: &str) -> TestResult<Self> {
        let workdir = TempDir::new(&format!("sessbus-{label}"))?;
        Self::spawn_dbus_daemon(
            workdir,
            vec![
                String::from("--session"),
                String::from("--print-address"),
                String::from("--nofork"),
            ],
        )
    }

    fn spawn_dbus_daemon(workdir: TempDir, args: Vec<String>) -> TestResult<Self> {
        let mut child = Command::new("dbus-daemon")
            .args(&args)
            .env_remove("DBUS_SYSTEM_BUS_ADDRESS")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        let stdout = match child.stdout.take() {
            Some(s) => s,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err_msg("stdout de dbus-daemon nao esta disponivel"));
            }
        };
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let read_res = reader.read_line(&mut line);
        let bytes = match read_res {
            Ok(n) => n,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Box::new(err));
            }
        };
        if bytes == 0 || line.trim().is_empty() {
            let mut stderr_buf = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                let _ = stderr.read_to_string(&mut stderr_buf);
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(err_msg(format!(
                "dbus-daemon encerrou sem publicar endereco (stderr: {})",
                stderr_buf.trim()
            )));
        }

        Ok(Self {
            child,
            _workdir: workdir,
            address: line.trim().to_owned(),
        })
    }

    pub fn address(&self) -> &str {
        &self.address
    }
}

impl Drop for PrivateDbus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn extract_and_adapt_policy_blocks(raw_conf: &str, current_user: &str) -> TestResult<String> {
    let mut blocks = Vec::new();
    let mut rest = raw_conf;
    while let Some(start) = rest.find("<policy ") {
        let from_start = &rest[start..];
        let Some(end_rel) = from_start.find("</policy>") else {
            return Err(err_msg(
                "bloco <policy> sem fechamento em org.nvpanel.Daemon.conf",
            ));
        };
        let end = end_rel + "</policy>".len();
        blocks.push(&from_start[..end]);
        rest = &from_start[end..];
    }
    if blocks.is_empty() {
        return Err(err_msg(
            "nenhum bloco <policy> encontrado em org.nvpanel.Daemon.conf",
        ));
    }
    let joined = blocks.join("\n");
    if !joined.contains(r#"user="root""#) {
        return Err(err_msg(
            r#"org.nvpanel.Daemon.conf nao contem policy esperada user="root""#,
        ));
    }
    if !joined.contains(r#"send_destination="org.nvpanel.Daemon""#) {
        return Err(err_msg(
            "org.nvpanel.Daemon.conf nao contem regra send_destination=\"org.nvpanel.Daemon\"",
        ));
    }
    Ok(joined.replace(r#"user="root""#, &format!(r#"user="{current_user}""#)))
}

pub async fn connect_bus(address: &str) -> TestResult<Connection> {
    Ok(zbus::connection::Builder::address(address).build().await?)
}

pub async fn introspect_xml(
    conn: &Connection,
    bus_name: &str,
    object_path: &str,
) -> TestResult<String> {
    let reply = conn
        .call_method(
            Some(bus_name),
            object_path,
            Some("org.freedesktop.DBus.Introspectable"),
            "Introspect",
            &(),
        )
        .await?;
    let xml: String = reply.body().deserialize()?;
    Ok(xml)
}

pub async fn bus_name_has_owner(conn: &Connection, bus_name: &str) -> bool {
    let Ok(reply) = conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "NameHasOwner",
            &(bus_name,),
        )
        .await
    else {
        return false;
    };
    reply.body().deserialize::<bool>().unwrap_or(false)
}

pub async fn wait_for_bus_name(
    conn: &Connection,
    bus_name: &str,
    timeout: Duration,
) -> TestResult<()> {
    wait_until(timeout, Duration::from_millis(20), || {
        let conn = conn.clone();
        let name = bus_name.to_owned();
        async move { bus_name_has_owner(&conn, &name).await }
    })
    .await
}

pub async fn wait_for_daemon_ready(conn: &Connection, timeout: Duration) -> TestResult<()> {
    wait_until(timeout, Duration::from_millis(25), || {
        let conn = conn.clone();
        async move {
            if !bus_name_has_owner(&conn, nvpanel_core::dbus::DAEMON_BUS_NAME).await {
                return false;
            }
            let Ok(proxy) = DaemonE2eProxy::new(&conn).await else {
                return false;
            };
            proxy.get_diagnostics().await.is_ok()
        }
    })
    .await
}

pub async fn wait_for_kde_ready(conn: &Connection, timeout: Duration) -> TestResult<()> {
    wait_until(timeout, Duration::from_millis(25), || {
        let conn = conn.clone();
        async move {
            if !bus_name_has_owner(&conn, nvpanel_core::dbus::KDE_BUS_NAME).await {
                return false;
            }
            let Ok(proxy) = KdeE2eProxy::new(&conn).await else {
                return false;
            };
            proxy.get_diagnostics().await.is_ok()
        }
    })
    .await
}

// --- FakePolkitService ---

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolkitCall {
    pub action_id: String,
    pub sender: String,
    pub allowed: bool,
}

#[derive(Debug)]
struct FakePolkitState {
    default_allow: bool,
    per_action: BTreeMap<String, bool>,
    is_challenge: bool,
    calls: Vec<PolkitCall>,
}

impl Default for FakePolkitState {
    fn default() -> Self {
        Self {
            default_allow: true,
            per_action: BTreeMap::new(),
            is_challenge: false,
            calls: Vec::new(),
        }
    }
}

#[derive(Clone)]
pub struct FakePolkitController {
    state: Arc<Mutex<FakePolkitState>>,
}

impl FakePolkitController {
    pub fn set_default_allow(&self, allow: bool) {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.default_allow = allow;
    }

    pub fn set_action_allow(&self, action_id: impl Into<String>, allow: bool) {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.per_action.insert(action_id.into(), allow);
    }

    pub fn clear_action_overrides(&self) {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.per_action.clear();
    }

    pub fn calls(&self) -> Vec<PolkitCall> {
        let st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.calls.clone()
    }

    pub fn clear_calls(&self) {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.calls.clear();
    }

    pub fn call_count(&self) -> usize {
        let st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.calls.len()
    }
}

struct FakePolkitInterface {
    state: Arc<Mutex<FakePolkitState>>,
}

fn extract_variant_str(variant: &Variant<'_>) -> String {
    match variant {
        Variant::Str(s) => s.as_str().to_owned(),
        Variant::Variant(inner) => extract_variant_str(inner),
        _ => String::new(),
    }
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl FakePolkitInterface {
    async fn check_authorization(
        &self,
        subject: (&str, HashMap<String, Variant<'_>>),
        action_id: &str,
        _details: HashMap<String, String>,
        _flags: u32,
        _cancellation_id: &str,
    ) -> (bool, bool, HashMap<String, String>) {
        let sender = subject
            .1
            .get("name")
            .map(extract_variant_str)
            .unwrap_or_default();
        let (allowed, is_challenge) = {
            let mut st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let allowed = st
                .per_action
                .get(action_id)
                .copied()
                .unwrap_or(st.default_allow);
            st.calls.push(PolkitCall {
                action_id: action_id.to_owned(),
                sender,
                allowed,
            });
            (allowed, st.is_challenge)
        };
        (allowed, is_challenge, HashMap::new())
    }
}

pub async fn start_fake_polkit(
    bus_address: &str,
    default_allow: bool,
) -> TestResult<(Connection, FakePolkitController)> {
    let state = Arc::new(Mutex::new(FakePolkitState {
        default_allow,
        ..FakePolkitState::default()
    }));
    let iface = FakePolkitInterface {
        state: Arc::clone(&state),
    };
    let conn = zbus::connection::Builder::address(bus_address)
        .serve_at("/org/freedesktop/PolicyKit1/Authority", iface)
        .name("org.freedesktop.PolicyKit1")
        .build()
        .await?;
    Ok((conn, FakePolkitController { state }))
}

// --- FaultInjectingBackend config & state dump ---

#[derive(Debug, Clone, Default, Serialize)]
pub struct BackendFaultConfig {
    pub fail_power_limit: bool,
    pub fail_core_offset: bool,
    pub fail_mem_offset: bool,
    pub fail_fan_manual: bool,
    pub fail_fan_auto: bool,
    pub fail_restore_snapshot: bool,
    pub fail_telemetry: bool,
    pub fail_vf_write: bool,
    #[serde(default)]
    pub fail_locked_clocks: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fan_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked_clocks_supported: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vf_clock_divisor: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temp_c: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_dump_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BackendStateDump {
    pub power_limit_mw: u32,
    pub core_offset_mhz: i32,
    pub mem_offset_mhz: i32,
    pub fan_manual: bool,
    pub fan_speed_percent: u8,
    #[serde(default)]
    pub fan_speeds_percent: Vec<u8>,
    #[serde(default)]
    pub fan_count: u32,
    #[serde(default)]
    pub locked_clocks_supported: bool,
    #[serde(default)]
    pub locked_max_clock_mhz: u32,
    #[serde(default)]
    pub vf_clock_divisor: u32,
    pub temp_c: u32,
    pub vf_offsets_khz: BTreeMap<String, i32>,
    pub ops_history: Vec<String>,
}

pub fn write_backend_config(path: &Path, cfg: &BackendFaultConfig) -> TestResult<()> {
    let json = serde_json::to_string_pretty(cfg)?;
    atomic_write_bytes(path, json.as_bytes())
}

pub fn read_backend_state(path: &Path) -> TestResult<BackendStateDump> {
    let raw = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

// --- Spawn helpers ---

pub struct DaemonLaunchConfig {
    pub bus_address: String,
    pub backend_config_path: PathBuf,
    pub profiles_dir: PathBuf,
    pub boot_profile_path: PathBuf,
    pub lock_path: PathBuf,
    pub safe_mode_force: Option<String>,
    pub stderr_log_path: Option<PathBuf>,
}

pub fn spawn_test_daemon(cfg: &DaemonLaunchConfig) -> TestResult<ManagedChild> {
    let bin = resolve_test_daemon_bin()?;
    let mut cmd = Command::new(&bin);
    cmd.env("NVPANEL_TEST_USE_FAKE_HW", "1")
        .env("NVPANEL_TEST_BACKEND_CONFIG", &cfg.backend_config_path)
        .env("NVPANEL_TEST_PROFILES_DIR", &cfg.profiles_dir)
        .env("NVPANEL_TEST_BOOT_PROFILE_PATH", &cfg.boot_profile_path)
        .env("NVPANEL_TEST_LOCK_PATH", &cfg.lock_path)
        .env("NVPANEL_TEST_BUS_ADDRESS", &cfg.bus_address)
        .env("DBUS_SYSTEM_BUS_ADDRESS", &cfg.bus_address)
        .stdin(Stdio::null())
        .stdout(Stdio::null());

    if let Some(ref force) = cfg.safe_mode_force {
        cmd.env("NVPANEL_TEST_SAFE_MODE_FORCE", force);
    } else {
        cmd.env_remove("NVPANEL_TEST_SAFE_MODE_FORCE");
    }

    if let Some(ref log_path) = cfg.stderr_log_path {
        let log_file = File::create(log_path)?;
        cmd.stderr(Stdio::from(log_file));
    } else {
        cmd.stderr(Stdio::null());
    }

    let child = cmd.spawn()?;
    Ok(ManagedChild::new(child, cfg.stderr_log_path.clone()))
}

// --- FakeKScreenDoctor ---

pub struct FakeKScreenDoctor {
    bin_dir: PathBuf,
    json_path: PathBuf,
    text_path: PathBuf,
    exit_code_path: PathBuf,
    calls_log_path: PathBuf,
}

impl FakeKScreenDoctor {
    pub fn create(base_dir: &Path, initial_json: &str, initial_text: &str) -> TestResult<Self> {
        let bin_dir = base_dir.join("fake-kscreen-bin");
        fs::create_dir_all(&bin_dir)?;

        let json_path = base_dir.join("kscreen_json.txt");
        let text_path = base_dir.join("kscreen_text.txt");
        let exit_code_path = base_dir.join("kscreen_exit_code.txt");
        let calls_log_path = base_dir.join("kscreen_calls.log");

        atomic_write_bytes(&json_path, initial_json.as_bytes())?;
        atomic_write_bytes(&text_path, initial_text.as_bytes())?;
        atomic_write_bytes(&exit_code_path, b"0\n")?;
        atomic_write_bytes(&calls_log_path, b"")?;

        let script_path = bin_dir.join("kscreen-doctor");
        let script = format!(
            "#!/bin/sh\n\
             printf '%s\\n' \"$*\" >> '{}'\n\
             code=\"$(cat '{}' 2>/dev/null || echo 0)\"\n\
             if [ \"$1\" = \"--json\" ]; then\n\
               cat '{}'\n\
               exit \"$code\"\n\
             fi\n\
             if [ \"$1\" = \"-o\" ]; then\n\
               cat '{}'\n\
               exit \"$code\"\n\
             fi\n\
             exit \"$code\"\n",
            calls_log_path.display(),
            exit_code_path.display(),
            json_path.display(),
            text_path.display()
        );
        fs::write(&script_path, script)?;
        let mut perms = fs::metadata(&script_path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script_path, perms)?;

        Ok(Self {
            bin_dir,
            json_path,
            text_path,
            exit_code_path,
            calls_log_path,
        })
    }

    pub fn set_json(&self, content: &str) -> TestResult<()> {
        atomic_write_bytes(&self.json_path, content.as_bytes())
    }

    pub fn set_text(&self, content: &str) -> TestResult<()> {
        atomic_write_bytes(&self.text_path, content.as_bytes())
    }

    pub fn set_exit_code(&self, code: i32) -> TestResult<()> {
        atomic_write_bytes(&self.exit_code_path, format!("{code}\n").as_bytes())
    }

    pub fn calls(&self) -> Vec<String> {
        fs::read_to_string(&self.calls_log_path)
            .map(|s| s.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    pub fn clear_calls(&self) -> TestResult<()> {
        atomic_write_bytes(&self.calls_log_path, b"")
    }

    pub fn path_env(&self) -> String {
        let existing = std::env::var("PATH").unwrap_or_default();
        if existing.is_empty() {
            self.bin_dir.to_string_lossy().into_owned()
        } else {
            format!("{}:{existing}", self.bin_dir.display())
        }
    }
}

pub struct KdeLaunchConfig {
    pub session_bus_address: String,
    pub path_env: String,
    pub xdg_config_home: PathBuf,
    pub xdg_data_home: PathBuf,
    pub stderr_log_path: Option<PathBuf>,
}

pub fn spawn_kde_daemon(cfg: &KdeLaunchConfig) -> TestResult<ManagedChild> {
    let bin = resolve_debug_bin("nvpanel-kde")?;
    fs::create_dir_all(&cfg.xdg_config_home)?;
    fs::create_dir_all(&cfg.xdg_data_home)?;

    let mut cmd = Command::new(&bin);
    cmd.env("DBUS_SESSION_BUS_ADDRESS", &cfg.session_bus_address)
        .env("PATH", &cfg.path_env)
        .env("XDG_CONFIG_HOME", &cfg.xdg_config_home)
        .env("XDG_DATA_HOME", &cfg.xdg_data_home)
        .stdin(Stdio::null())
        .stdout(Stdio::null());

    if let Some(ref log_path) = cfg.stderr_log_path {
        let log_file = File::create(log_path)?;
        cmd.stderr(Stdio::from(log_file));
    } else {
        cmd.stderr(Stdio::null());
    }

    let child = cmd.spawn()?;
    Ok(ManagedChild::new(child, cfg.stderr_log_path.clone()))
}
