//! Pilar 1: testes E2E dos binarios reais `nvpanel-cli` e `nvpanel-run` contra
//! `DaemonService` real em barramento `dbus-daemon` privado efemero.

#![expect(
    clippy::expect_used,
    reason = "integration test harness; production code denies these lints"
)]

mod common;

use common::{
    make_profile, resolve_workspace_bin, wait_for_file_removed, AllowAllPolkit,
    IntegrationMockBackend, MockHwState, PrivateDbusBus, TempWorkDir,
};
use nvpanel_core::dbus::{DAEMON_BUS_NAME, DAEMON_OBJECT_PATH};
use nvpanel_core::{GpuProfile, LeaseInfo};
use nvpanel_daemon::dbus_service::{
    spawn_name_owner_watcher_with_shutdown, DaemonService, DaemonState, DaemonStateConfig,
};
use nvpanel_daemon::hw::worker::HardwareWorkerHandle;
use nvpanel_daemon::profiles::ProfileStore;
use nvpanel_daemon::watchdog::WatchdogConfig;
use std::future::poll_fn;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use zbus::export::futures_core::stream::Stream;
use zbus::object_server::SignalEmitter;
use zbus::Connection;

struct SanityService;

#[zbus::interface(name = "org.nvpanel.SanityTest")]
impl SanityService {
    async fn echo(&self, msg: String) -> String {
        format!("echo:{msg}")
    }

    async fn emit_ping(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        seq: u32,
    ) -> zbus::fdo::Result<()> {
        Self::ping_signal(&emitter, seq)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))
    }

    #[zbus(signal)]
    async fn ping_signal(emitter: &SignalEmitter<'_>, seq: u32) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.nvpanel.SanityTest",
    default_service = "org.nvpanel.SanityTest",
    default_path = "/org/nvpanel/SanityTest"
)]
trait SanityClient {
    fn echo(&self, msg: &str) -> zbus::Result<String>;
    fn emit_ping(&self, seq: u32) -> zbus::Result<()>;
    #[zbus(signal)]
    fn ping_signal(&self, seq: u32) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.nvpanel.Daemon",
    default_service = "org.nvpanel.Daemon",
    default_path = "/org/nvpanel/Daemon"
)]
trait DaemonClient {
    fn save_profile(&self, profile: &GpuProfile) -> zbus::Result<()>;
    fn list_leases(&self) -> zbus::Result<Vec<LeaseInfo>>;
}

struct DaemonHarness {
    bus: PrivateDbusBus,
    _workdir: TempWorkDir,
    lock_path: std::path::PathBuf,
    hw_state: Arc<Mutex<MockHwState>>,
    _server_conn: Connection,
    watcher_handle: tokio::task::JoinHandle<()>,
    shutdown_tx: watch::Sender<bool>,
    worker: HardwareWorkerHandle,
}

impl DaemonHarness {
    async fn start(label: &str) -> Self {
        let bus = PrivateDbusBus::start(label);
        let workdir = TempWorkDir::new(label);
        let lock_path = workdir.path().join("applying.lock");

        let (mock, hw_state) = IntegrationMockBackend::new();
        let worker = HardwareWorkerHandle::try_spawn_with_interval(mock, Duration::from_secs(60))
            .expect("falha ao iniciar worker de hardware mockado");
        let profiles = ProfileStore::new(
            workdir.path().join("profiles"),
            workdir.path().join("boot.toml"),
        );
        let watchdog = WatchdogConfig {
            cmdline_path: workdir.path().join("cmdline"),
            lock_path: lock_path.clone(),
            boot_profile_path: workdir.path().join("boot.toml"),
            stabilization_window: Duration::from_millis(40),
        };

        let state = Arc::new(DaemonState::new(DaemonStateConfig {
            worker: worker.clone(),
            base_profile: GpuProfile::stock_default(),
            profiles,
            watchdog,
            polkit: Arc::new(AllowAllPolkit),
            runtime: tokio::runtime::Handle::current(),
            safe_mode_active: false,
            safe_mode_reason: String::new(),
            vf_clock_divisor: 2,
        }));

        let server_conn = zbus::connection::Builder::address(bus.address())
            .serve_at(DAEMON_OBJECT_PATH, DaemonService::new(Arc::clone(&state)))
            .name(DAEMON_BUS_NAME)
            .build()
            .await
            .expect("falha ao registrar DaemonService no bus privado");

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let watcher_handle = spawn_name_owner_watcher_with_shutdown(
            server_conn.clone(),
            Arc::clone(&state),
            shutdown_rx,
        );

        Self {
            bus,
            _workdir: workdir,
            lock_path,
            hw_state,
            _server_conn: server_conn,
            watcher_handle,
            shutdown_tx,
            worker,
        }
    }

    async fn stop(self) {
        let _ = self.shutdown_tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(2), self.watcher_handle).await;
        let _ = self.worker.shutdown().await;
    }

    async fn client_proxy(&self) -> (Connection, DaemonClientProxy<'static>) {
        let conn = zbus::connection::Builder::address(self.bus.address())
            .build()
            .await
            .expect("falha ao conectar cliente D-Bus no bus privado");
        let proxy = DaemonClientProxy::new(&conn)
            .await
            .expect("falha ao criar proxy org.nvpanel.Daemon");
        (conn, proxy)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dbus_helper_sanity_method_and_broadcast_signal() {
    let bus = PrivateDbusBus::start("sanity");

    let _server = zbus::connection::Builder::address(bus.address())
        .serve_at("/org/nvpanel/SanityTest", SanityService)
        .name("org.nvpanel.SanityTest")
        .build()
        .await
        .expect("falha ao subir servico de sanidade");

    let client = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar cliente de sanidade");
    let proxy = SanityClientProxy::new(&client)
        .await
        .expect("falha ao criar proxy de sanidade");

    let reply = proxy.echo("ok").await.expect("chamada echo deve responder");
    assert_eq!(reply, "echo:ok");

    let mut signals = proxy
        .receive_ping_signal()
        .await
        .expect("assinatura de sinal broadcast deve funcionar");

    proxy
        .emit_ping(77)
        .await
        .expect("emissao de sinal broadcast deve funcionar");

    let received = tokio::time::timeout(
        Duration::from_secs(2),
        poll_fn(|cx| std::pin::Pin::new(&mut signals).poll_next(cx)),
    )
    .await
    .expect("timeout aguardando sinal broadcast")
    .expect("stream de sinal nao deve fechar");

    let args = received.args().expect("args do sinal devem decodificar");
    assert_eq!(*args.seq(), 77);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_cli_daemon_status_profiles_apply_and_reset() {
    let harness = DaemonHarness::start("e2e-cli").await;
    let cli_bin = resolve_workspace_bin("nvpanel-cli");

    let (_conn, proxy) = harness.client_proxy().await;
    let game_profile = make_profile("gaming-e2e", 136_000, 75, 180);
    proxy
        .save_profile(&game_profile)
        .await
        .expect("SaveProfile inicial deve ter sucesso");

    let bus_addr = harness.bus.address().to_owned();

    // 1. status
    let cli_bin_1 = cli_bin.clone();
    let addr_1 = bus_addr.clone();
    let status_out = tokio::task::spawn_blocking(move || {
        Command::new(cli_bin_1)
            .arg("status")
            .env("DBUS_SYSTEM_BUS_ADDRESS", addr_1)
            .output()
            .expect("falha ao executar nvpanel-cli status")
    })
    .await
    .unwrap();
    assert!(
        status_out.status.success(),
        "nvpanel-cli status falhou: {}",
        String::from_utf8_lossy(&status_out.stderr)
    );
    let status_stdout = String::from_utf8_lossy(&status_out.stdout);
    assert!(status_stdout.contains("Mock GTX 1060 Integration"));
    assert!(status_stdout.contains("Perfil ativo:     stock"));

    // 2. profiles list
    let cli_bin_2 = cli_bin.clone();
    let addr_2 = bus_addr.clone();
    let list_out = tokio::task::spawn_blocking(move || {
        Command::new(cli_bin_2)
            .args(["profiles", "list"])
            .env("DBUS_SYSTEM_BUS_ADDRESS", addr_2)
            .output()
            .expect("falha ao executar nvpanel-cli profiles list")
    })
    .await
    .unwrap();
    assert!(
        list_out.status.success(),
        "nvpanel-cli profiles list falhou: {}",
        String::from_utf8_lossy(&list_out.stderr)
    );
    assert!(String::from_utf8_lossy(&list_out.stdout).contains("gaming-e2e"));

    // 3. profiles show
    let cli_bin_3 = cli_bin.clone();
    let addr_3 = bus_addr.clone();
    let show_out = tokio::task::spawn_blocking(move || {
        Command::new(cli_bin_3)
            .args(["profiles", "show", "gaming-e2e"])
            .env("DBUS_SYSTEM_BUS_ADDRESS", addr_3)
            .output()
            .expect("falha ao executar nvpanel-cli profiles show")
    })
    .await
    .unwrap();
    assert!(show_out.status.success());
    let show_stdout = String::from_utf8_lossy(&show_out.stdout);
    assert!(show_stdout.contains("name = \"gaming-e2e\""));
    assert!(show_stdout.contains("power_limit_mw = 136000"));

    // 4. profiles apply
    let cli_bin_4 = cli_bin.clone();
    let addr_4 = bus_addr.clone();
    let apply_out = tokio::task::spawn_blocking(move || {
        Command::new(cli_bin_4)
            .args(["profiles", "apply", "gaming-e2e"])
            .env("DBUS_SYSTEM_BUS_ADDRESS", addr_4)
            .output()
            .expect("falha ao executar nvpanel-cli profiles apply")
    })
    .await
    .unwrap();
    assert!(
        apply_out.status.success(),
        "nvpanel-cli profiles apply falhou: {}",
        String::from_utf8_lossy(&apply_out.stderr)
    );
    assert!(wait_for_file_removed(&harness.lock_path, Duration::from_secs(2)).await);
    {
        let st = harness.hw_state.lock().unwrap();
        assert_eq!(st.power_limit_mw, 136_000);
        assert_eq!(st.core_offset_mhz, 75);
        assert_eq!(st.mem_offset_mhz, 180);
    }

    // 5. reset
    let cli_bin_5 = cli_bin.clone();
    let addr_5 = bus_addr.clone();
    let reset_out = tokio::task::spawn_blocking(move || {
        Command::new(cli_bin_5)
            .arg("reset")
            .env("DBUS_SYSTEM_BUS_ADDRESS", addr_5)
            .output()
            .expect("falha ao executar nvpanel-cli reset")
    })
    .await
    .unwrap();
    assert!(
        reset_out.status.success(),
        "nvpanel-cli reset falhou: {}",
        String::from_utf8_lossy(&reset_out.stderr)
    );
    {
        let st = harness.hw_state.lock().unwrap();
        assert_eq!(st.power_limit_mw, 120_000);
        assert_eq!(st.core_offset_mhz, 0);
        assert_eq!(st.mem_offset_mhz, 0);
        assert!(st.reset_calls >= 1);
    }

    harness.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_nvpanel_run_acquires_propagates_exit_code_and_releases() {
    let harness = DaemonHarness::start("e2e-run-ok").await;
    let run_bin = resolve_workspace_bin("nvpanel-run");

    let (_conn, proxy) = harness.client_proxy().await;
    let game_profile = make_profile("gaming-lease", 138_000, 80, 200);
    proxy
        .save_profile(&game_profile)
        .await
        .expect("SaveProfile do lease deve ter sucesso");

    let bus_addr = harness.bus.address().to_owned();
    let child = Command::new(&run_bin)
        .args([
            "--profile",
            "gaming-lease",
            "--",
            "python3",
            "-c",
            "import sys, time; time.sleep(0.25); sys.exit(42)",
        ])
        .env("DBUS_SYSTEM_BUS_ADDRESS", &bus_addr)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("falha ao iniciar nvpanel-run");

    // Confirma que o lease foi adquirido e aplicado enquanto o filho estava rodando
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut saw_active_lease = false;
    while Instant::now() < deadline {
        if let Ok(leases) = proxy.list_leases().await {
            if !leases.is_empty() {
                assert_eq!(leases.len(), 1);
                assert_eq!(leases[0].profile_name, "gaming-lease");
                assert_eq!(leases[0].pid, child.id());
                saw_active_lease = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(
        saw_active_lease,
        "nvpanel-run deve manter lease ativo durante a execucao do comando filho"
    );

    let output = tokio::task::spawn_blocking(move || child.wait_with_output())
        .await
        .unwrap()
        .expect("falha ao aguardar nvpanel-run");

    assert_eq!(
        output.status.code(),
        Some(42),
        "nvpanel-run deve propagar exatamente o exit code 42 (stderr: {})",
        String::from_utf8_lossy(&output.stderr)
    );

    let leases_after = proxy.list_leases().await.expect("ListLeases pos-execucao");
    assert!(
        leases_after.is_empty(),
        "nvpanel-run deve liberar lease ao finalizar comando filho"
    );
    assert_eq!(harness.hw_state.lock().unwrap().power_limit_mw, 120_000);

    harness.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_nvpanel_run_releases_lease_when_spawn_fails() {
    let harness = DaemonHarness::start("e2e-run-spawn-fail").await;
    let run_bin = resolve_workspace_bin("nvpanel-run");

    let (_conn, proxy) = harness.client_proxy().await;
    let game_profile = make_profile("gaming-spawn-fail", 134_000, 50, 100);
    proxy
        .save_profile(&game_profile)
        .await
        .expect("SaveProfile deve ter sucesso");

    let bus_addr = harness.bus.address().to_owned();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(run_bin)
            .args([
                "--profile",
                "gaming-spawn-fail",
                "--",
                "/nonexistent/nvpanel-missing-binary-e2e",
            ])
            .env("DBUS_SYSTEM_BUS_ADDRESS", bus_addr)
            .output()
            .expect("falha ao executar nvpanel-run")
    })
    .await
    .unwrap();

    assert!(
        !output.status.success(),
        "nvpanel-run deve falhar quando o binario filho nao existe"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("falha ao iniciar comando"),
        "stderr inesperado: {stderr}"
    );

    let leases_after = proxy.list_leases().await.expect("ListLeases pos-erro");
    assert!(
        leases_after.is_empty(),
        "lease deve ser liberado imediatamente quando o spawn falha"
    );
    assert_eq!(harness.hw_state.lock().unwrap().power_limit_mw, 120_000);

    harness.stop().await;
}
