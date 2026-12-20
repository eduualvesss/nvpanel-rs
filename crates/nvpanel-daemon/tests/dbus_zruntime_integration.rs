//! Teste de integracao real com `dbus-daemon` privado efemero comprovando que
//! `DaemonService` (`#[zbus::interface]`) executa na thread `zruntime` real do
//! `zbus` sem panicos ao lidar com `HardwareWorkerHandle`, `watchdog`,
//! `ProfileStore`, `LeaseManager` e `NameOwnerChanged`.

use nvpanel_core::dbus::{DAEMON_BUS_NAME, DAEMON_OBJECT_PATH};
use nvpanel_core::{
    CoreMode, CoreTuning, FanCurveConfig, FanMode, FanTarget, GpuProfile, GpuTelemetry, LeaseInfo,
    SystemDiagnostics, VfPoint,
};
use nvpanel_daemon::dbus_service::{spawn_name_owner_watcher, DaemonService, DaemonState};
use nvpanel_daemon::hw::backend::{FanSnapshot, GpuBackend, GpuLimits, HardwareSnapshot, HwError};
use nvpanel_daemon::hw::nvapi::VfCurveReading;
use nvpanel_daemon::hw::worker::HardwareWorkerHandle;
use nvpanel_daemon::polkit::{PolkitAuthorizer, PolkitFuture};
use nvpanel_daemon::profiles::ProfileStore;
use nvpanel_daemon::watchdog::WatchdogConfig;
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct PrivateDbusDaemon {
    child: Child,
    address: String,
}

impl PrivateDbusDaemon {
    fn start() -> Self {
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile", "--print-address"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("dbus-daemon deve estar instalado no PATH para os testes de integracao");

        let stdout = child
            .stdout
            .take()
            .expect("stdout de dbus-daemon deve estar redirecionado");
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .expect("falha ao ler endereco do dbus-daemon efemero");
        assert!(
            bytes > 0 && !line.trim().is_empty(),
            "dbus-daemon encerrou sem publicar endereco D-Bus"
        );

        Self {
            child,
            address: line.trim().to_owned(),
        }
    }

    fn address(&self) -> &str {
        &self.address
    }
}

impl Drop for PrivateDbusDaemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct TempWorkDir {
    path: PathBuf,
}

impl TempWorkDir {
    fn new(label: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "nvpanel-daemon-it-{label}-{}-{seq}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("falha ao criar diretorio temporario de teste");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempWorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct MockHwState {
    limits: GpuLimits,
    power_limit_mw: u32,
    core_offset_mhz: i32,
    mem_offset_mhz: i32,
    fan_manual: bool,
    fan_speed_percent: u8,
    reset_calls: usize,
}

struct IntegrationMockBackend {
    state: Arc<Mutex<MockHwState>>,
}

impl IntegrationMockBackend {
    fn new() -> (Self, Arc<Mutex<MockHwState>>) {
        let state = Arc::new(Mutex::new(MockHwState {
            limits: GpuLimits {
                power_min_mw: 60_000,
                power_max_mw: 140_000,
                power_default_mw: 120_000,
                fan_count: 1,
                locked_clocks_supported: false,
            },
            power_limit_mw: 120_000,
            core_offset_mhz: 0,
            mem_offset_mhz: 0,
            fan_manual: false,
            fan_speed_percent: 35,
            reset_calls: 0,
        }));
        (
            Self {
                state: Arc::clone(&state),
            },
            state,
        )
    }
}

impl GpuBackend for IntegrationMockBackend {
    fn read_telemetry(
        &mut self,
        active_profile: &str,
        active_lease_count: u32,
    ) -> Result<GpuTelemetry, HwError> {
        let st = self.state.lock().unwrap();
        Ok(GpuTelemetry {
            gpu_index: 0,
            name: String::from("Mock GTX 1060 Integration"),
            pci_bus_id: String::from("0000:03:00.0"),
            driver_version: String::from("580.196.11"),
            pstate: 0,
            temp_c: 48,
            power_draw_mw: 42_000,
            power_limit_mw: st.power_limit_mw,
            power_min_mw: st.limits.power_min_mw,
            power_max_mw: st.limits.power_max_mw,
            power_default_mw: st.limits.power_default_mw,
            core_clock_mhz: 1650,
            mem_clock_mhz: 4006,
            core_offset_mhz: st.core_offset_mhz,
            mem_offset_mhz: st.mem_offset_mhz,
            fan_speeds_percent: vec![st.fan_speed_percent],
            active_profile: active_profile.to_owned(),
            active_lease_count,
        })
    }

    fn read_limits(&mut self) -> Result<GpuLimits, HwError> {
        Ok(self.state.lock().unwrap().limits)
    }

    fn read_vf_curve(&mut self) -> Result<VfCurveReading, HwError> {
        Ok(VfCurveReading {
            points: vec![VfPoint {
                index: 0,
                voltage_uv: 800_000,
                base_freq_khz: 1_500_000,
                effective_freq_khz: 1_500_000,
                offset_khz: 0,
            }],
            clock_domain_divisor: 2,
        })
    }

    fn snapshot(&mut self) -> Result<HardwareSnapshot, HwError> {
        let st = self.state.lock().unwrap();
        Ok(HardwareSnapshot {
            power_limit_mw: st.power_limit_mw,
            core_offset_mhz: st.core_offset_mhz,
            mem_offset_mhz: st.mem_offset_mhz,
            fans: vec![FanSnapshot {
                fan_index: 0,
                manual: st.fan_manual,
                speed_percent: st.fan_speed_percent,
            }],
        })
    }

    fn set_power_limit_mw(&mut self, mw: u32) -> Result<(), HwError> {
        self.state.lock().unwrap().power_limit_mw = mw;
        Ok(())
    }

    fn set_core_offset_mhz(&mut self, mhz: i32) -> Result<(), HwError> {
        self.state.lock().unwrap().core_offset_mhz = mhz;
        Ok(())
    }

    fn set_mem_offset_mhz(&mut self, mhz: i32) -> Result<(), HwError> {
        self.state.lock().unwrap().mem_offset_mhz = mhz;
        Ok(())
    }

    fn set_fan_manual(&mut self, speed_percent: u8) -> Result<(), HwError> {
        let mut st = self.state.lock().unwrap();
        st.fan_manual = true;
        st.fan_speed_percent = speed_percent;
        Ok(())
    }

    fn set_fan_auto(&mut self) -> Result<(), HwError> {
        self.state.lock().unwrap().fan_manual = false;
        Ok(())
    }

    fn restore_snapshot(&mut self, snap: &HardwareSnapshot) -> Result<(), HwError> {
        let mut st = self.state.lock().unwrap();
        st.power_limit_mw = snap.power_limit_mw;
        st.core_offset_mhz = snap.core_offset_mhz;
        st.mem_offset_mhz = snap.mem_offset_mhz;
        if let Some(fan) = snap.fans.first() {
            st.fan_manual = fan.manual;
            st.fan_speed_percent = fan.speed_percent;
        }
        Ok(())
    }

    fn reset_to_stock(&mut self) -> Result<(), HwError> {
        let mut st = self.state.lock().unwrap();
        st.reset_calls += 1;
        st.power_limit_mw = st.limits.power_default_mw;
        st.core_offset_mhz = 0;
        st.mem_offset_mhz = 0;
        st.fan_manual = false;
        Ok(())
    }
}

struct AllowAllPolkit;

impl PolkitAuthorizer for AllowAllPolkit {
    fn authorize<'a>(&'a self, _sender_bus_name: &'a str, _action_id: &'a str) -> PolkitFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}

#[zbus::proxy(
    interface = "org.nvpanel.Daemon",
    default_service = "org.nvpanel.Daemon",
    default_path = "/org/nvpanel/Daemon"
)]
trait DaemonClient {
    fn get_telemetry(&self) -> zbus::Result<GpuTelemetry>;
    fn get_diagnostics(&self) -> zbus::Result<SystemDiagnostics>;
    fn save_profile(&self, profile: &GpuProfile) -> zbus::Result<()>;
    fn apply_profile(&self, profile: &GpuProfile) -> zbus::Result<()>;
    fn apply_saved_profile(&self, name: &str) -> zbus::Result<()>;
    fn acquire_lease(&self, profile_name: &str, pid: u32) -> zbus::Result<LeaseInfo>;
    fn list_leases(&self) -> zbus::Result<Vec<LeaseInfo>>;
    fn release_lease(&self, lease_id: &str) -> zbus::Result<()>;
    fn reset_to_stock(&self) -> zbus::Result<()>;
}

fn make_profile(name: &str, power_mw: u32, core_mhz: i32, mem_mhz: i32) -> GpuProfile {
    GpuProfile {
        name: name.to_owned(),
        power_limit_mw: power_mw,
        mem_offset_mhz: mem_mhz,
        core: CoreTuning {
            mode: CoreMode::NvmlOffset,
            offset_mhz: core_mhz,
            locked_max_clock_mhz: 0,
            point_offsets_khz: BTreeMap::new(),
        },
        fan: FanTarget {
            mode: FanMode::Auto,
            speed_percent: 0,
        },
        fan_curve: FanCurveConfig::default(),
    }
}

async fn wait_for_file_removed(path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while path.exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    !path.exists()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn daemon_service_executes_all_methods_on_real_zbus_zruntime_without_panic() {
    let bus = PrivateDbusDaemon::start();
    let workdir = TempWorkDir::new("zruntime");
    let lock_path = workdir.path().join("applying.lock");

    let (mock, hw_state) = IntegrationMockBackend::new();
    let worker = HardwareWorkerHandle::try_spawn_with_interval(mock, Duration::from_secs(60))
        .expect("falha ao iniciar thread dedicada nvpanel-hw-worker");
    let profiles = ProfileStore::new(
        workdir.path().join("profiles"),
        workdir.path().join("boot.toml"),
    );
    let watchdog = WatchdogConfig {
        cmdline_path: workdir.path().join("cmdline"),
        lock_path: lock_path.clone(),
        boot_profile_path: workdir.path().join("boot.toml"),
        stabilization_window: Duration::from_millis(50),
    };

    let state = Arc::new(DaemonState::new(
        worker.clone(),
        GpuProfile::stock_default(),
        profiles,
        watchdog,
        Arc::new(AllowAllPolkit),
        tokio::runtime::Handle::current(),
        false,
        String::new(),
        2,
    ));

    let server_conn = zbus::connection::Builder::address(bus.address())
        .serve_at(DAEMON_OBJECT_PATH, DaemonService::new(Arc::clone(&state)))
        .name(DAEMON_BUS_NAME)
        .build()
        .await
        .expect("falha ao conectar servidor DaemonService no bus privado");

    let watcher = spawn_name_owner_watcher(server_conn.clone(), Arc::clone(&state));

    let client_conn = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar cliente D-Bus no bus privado");
    let proxy = DaemonClientProxy::new(&client_conn)
        .await
        .expect("falha ao criar proxy org.nvpanel.Daemon");

    // 1. GetTelemetry + GetDiagnostics
    let telemetry = proxy
        .get_telemetry()
        .await
        .expect("GetTelemetry deve responder");
    assert_eq!(telemetry.name, "Mock GTX 1060 Integration");
    assert_eq!(telemetry.active_profile, "stock");

    let diag = proxy
        .get_diagnostics()
        .await
        .expect("GetDiagnostics deve responder");
    assert!(diag.nvml_available);
    assert!(diag.nvapi_available);
    assert_eq!(diag.vf_clock_divisor, 2);

    // 2. SaveProfile + ApplyProfile (exercita schedule_lock_release_on a partir do zruntime)
    let saved_game = make_profile("gaming-it", 136_000, 75, 180);
    proxy
        .save_profile(&saved_game)
        .await
        .expect("SaveProfile deve salvar perfil");

    let direct = make_profile("direct-it", 128_000, 45, 90);
    proxy
        .apply_profile(&direct)
        .await
        .expect("ApplyProfile deve executar sem panico na thread zruntime");
    assert!(
        wait_for_file_removed(&lock_path, Duration::from_secs(1)).await,
        "applying.lock deve ser removido automaticamente apos ApplyProfile"
    );

    // 3. ApplySavedProfile
    proxy
        .apply_saved_profile("gaming-it")
        .await
        .expect("ApplySavedProfile deve executar sem panico na thread zruntime");
    assert!(
        wait_for_file_removed(&lock_path, Duration::from_secs(1)).await,
        "applying.lock deve ser removido automaticamente apos ApplySavedProfile"
    );
    {
        let st = hw_state.lock().unwrap();
        assert_eq!(st.power_limit_mw, 136_000);
        assert_eq!(st.core_offset_mhz, 75);
        assert_eq!(st.mem_offset_mhz, 180);
    }

    // 4. AcquireLease -> ListLeases -> ReleaseLease (com PID forjado = 1, daemon deve gravar PID real)
    let lease_profile = make_profile("boost-lease", 140_000, 90, 220);
    proxy
        .save_profile(&lease_profile)
        .await
        .expect("SaveProfile do lease deve salvar perfil");

    let real_pid = std::process::id();
    let lease = proxy
        .acquire_lease("boost-lease", 1)
        .await
        .expect("AcquireLease deve adquirir lease");
    assert_eq!(lease.profile_name, "boost-lease");
    assert_eq!(
        lease.pid, real_pid,
        "AcquireLease deve gravar o PID real resolvido pelo D-Bus e ignorar o PID forjado"
    );
    assert_ne!(lease.pid, 1);

    let leases = proxy.list_leases().await.expect("ListLeases deve listar");
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].lease_id, lease.lease_id);
    assert_eq!(leases[0].pid, real_pid);

    proxy
        .release_lease(&lease.lease_id)
        .await
        .expect("ReleaseLease deve liberar lease");
    assert!(
        proxy
            .list_leases()
            .await
            .expect("ListLeases pos-release deve responder")
            .is_empty()
    );

    // 5. Desconexao abrupta de um cliente com lease ativo dispara NameOwnerChanged
    let ephemeral_conn = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar cliente efemero");
    let ephemeral_proxy = DaemonClientProxy::new(&ephemeral_conn)
        .await
        .expect("falha ao criar proxy efemero");
    let _ephemeral_lease = ephemeral_proxy
        .acquire_lease("boost-lease", 9999)
        .await
        .expect("cliente efemero deve adquirir lease");
    assert_eq!(proxy.list_leases().await.unwrap().len(), 1);
    drop(ephemeral_proxy);
    drop(ephemeral_conn);

    let deadline = Instant::now() + Duration::from_secs(2);
    while !proxy.list_leases().await.unwrap().is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        proxy.list_leases().await.unwrap().is_empty(),
        "NameOwnerChanged no bus privado deve limpar lease de cliente desconectado"
    );

    // 6. ResetToStock
    proxy
        .reset_to_stock()
        .await
        .expect("ResetToStock deve restaurar stock e limpar lock");
    assert!(!lock_path.exists());
    {
        let st = hw_state.lock().unwrap();
        assert_eq!(st.power_limit_mw, 120_000);
        assert_eq!(st.core_offset_mhz, 0);
        assert_eq!(st.mem_offset_mhz, 0);
        assert!(st.reset_calls >= 1);
    }

    watcher.abort();
    worker.shutdown().await.unwrap();
}
