//! Pilar 2: testes no fio D-Bus real (`dbus-daemon` privado) cobrindo:
//! - `RealPolkitAuthorizer` contra mock de `org.freedesktop.PolicyKit1.Authority`
//!   (autorizado, negado, cancelado e servico ausente fail-closed);
//! - `spawn_login1_resume_watcher_with_address` contra mock de
//!   `org.freedesktop.login1.Manager` emitindo `PrepareForSleep(true|false)`;
//! - `spawn_name_owner_watcher_with_shutdown` limpando lease apos queda abrupta
//!   do cliente D-Bus.

#![expect(
    clippy::expect_used,
    reason = "integration test harness; production code denies these lints"
)]

mod common;

use common::{make_profile, AllowAllPolkit, IntegrationMockBackend, PrivateDbusBus, TempWorkDir};
use nvpanel_core::dbus::{DAEMON_BUS_NAME, DAEMON_OBJECT_PATH};
use nvpanel_core::{
    CoreTuning, FanCurveConfig, FanCurvePoint, FanMode, FanTarget, GpuProfile, LeaseInfo,
};
use nvpanel_daemon::dbus_service::{
    spawn_login1_resume_watcher_with_address, spawn_name_owner_watcher_with_shutdown,
    DaemonService, DaemonState, DaemonStateConfig,
};
use nvpanel_daemon::hw::worker::HardwareWorkerHandle;
use nvpanel_daemon::polkit::{
    PolkitAuthorizer, PolkitError, RealPolkitAuthorizer, ACTION_APPLY_PROFILE,
};
use nvpanel_daemon::profiles::ProfileStore;
use nvpanel_daemon::watchdog::WatchdogConfig;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use zbus::object_server::SignalEmitter;
use zbus::Variant;

struct MockPolkitAuthority {
    is_authorized: bool,
    is_challenge: bool,
    details: HashMap<String, String>,
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl MockPolkitAuthority {
    async fn check_authorization(
        &self,
        _subject: (&str, HashMap<String, Variant<'_>>),
        _action_id: &str,
        _details: HashMap<String, String>,
        _flags: u32,
        _cancellation_id: &str,
    ) -> (bool, bool, HashMap<String, String>) {
        (self.is_authorized, self.is_challenge, self.details.clone())
    }
}

struct MockLogin1Manager;

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl MockLogin1Manager {
    async fn emit_prepare_for_sleep(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        start: bool,
    ) -> zbus::fdo::Result<()> {
        Self::prepare_for_sleep(&emitter, start)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))
    }

    #[zbus(signal)]
    async fn prepare_for_sleep(emitter: &SignalEmitter<'_>, start: bool) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Login1TestControl {
    fn emit_prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.nvpanel.Daemon",
    default_service = "org.nvpanel.Daemon",
    default_path = "/org/nvpanel/Daemon"
)]
trait DaemonClient {
    fn save_profile(&self, profile: &GpuProfile) -> zbus::Result<()>;
    fn acquire_lease(&self, profile_name: &str, pid: u32) -> zbus::Result<LeaseInfo>;
    fn list_leases(&self) -> zbus::Result<Vec<LeaseInfo>>;
}

async fn start_polkit_mock(
    bus: &PrivateDbusBus,
    is_authorized: bool,
    is_challenge: bool,
    details: HashMap<String, String>,
) -> zbus::Connection {
    let mock = MockPolkitAuthority {
        is_authorized,
        is_challenge,
        details,
    };
    zbus::connection::Builder::address(bus.address())
        .serve_at("/org/freedesktop/PolicyKit1/Authority", mock)
        .name("org.freedesktop.PolicyKit1")
        .build()
        .await
        .expect("falha ao registrar mock org.freedesktop.PolicyKit1.Authority")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn polkit_wire_authorized() {
    let bus = PrivateDbusBus::start("polkit-auth");
    let _authority = start_polkit_mock(&bus, true, false, HashMap::new()).await;

    let conn = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar cliente Polkit");
    let sender = conn.unique_name().unwrap().as_str().to_owned();
    let authorizer = RealPolkitAuthorizer::new(conn);

    authorizer
        .authorize(&sender, ACTION_APPLY_PROFILE)
        .await
        .expect("Polkit mock autorizado deve retornar Ok(())");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn polkit_wire_denied() {
    let bus = PrivateDbusBus::start("polkit-deny");
    let _authority = start_polkit_mock(&bus, false, false, HashMap::new()).await;

    let conn = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar cliente Polkit");
    let sender = conn.unique_name().unwrap().as_str().to_owned();
    let authorizer = RealPolkitAuthorizer::new(conn);

    let err = authorizer
        .authorize(&sender, ACTION_APPLY_PROFILE)
        .await
        .expect_err("Polkit mock negado deve retornar erro");
    assert!(
        matches!(err, PolkitError::Denied { ref action_id, .. } if action_id == ACTION_APPLY_PROFILE),
        "erro inesperado: {err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn polkit_wire_cancelled() {
    let bus = PrivateDbusBus::start("polkit-cancel");
    let details = HashMap::from([(String::from("polkit.dismissed"), String::from("true"))]);
    let _authority = start_polkit_mock(&bus, false, true, details).await;

    let conn = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar cliente Polkit");
    let sender = conn.unique_name().unwrap().as_str().to_owned();
    let authorizer = RealPolkitAuthorizer::new(conn);

    let err = authorizer
        .authorize(&sender, ACTION_APPLY_PROFILE)
        .await
        .expect_err("cancelamento de dialogo Polkit deve falhar em modo fail-closed");
    assert!(
        matches!(err, PolkitError::Denied { ref action_id, .. } if action_id == ACTION_APPLY_PROFILE),
        "erro inesperado: {err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn polkit_wire_service_missing_fails_closed() {
    let bus = PrivateDbusBus::start("polkit-missing");

    let conn = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar cliente Polkit");
    let sender = conn.unique_name().unwrap().as_str().to_owned();
    let authorizer = RealPolkitAuthorizer::new(conn);

    let err = authorizer
        .authorize(&sender, ACTION_APPLY_PROFILE)
        .await
        .expect_err("ausencia de org.freedesktop.PolicyKit1 deve falhar em modo fail-closed");
    assert!(
        matches!(err, PolkitError::AuthorityUnavailable(_)),
        "esperado AuthorityUnavailable, obtido: {err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn polkit_wire_empty_sender_rejected() {
    let bus = PrivateDbusBus::start("polkit-empty-sender");

    let conn = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar cliente Polkit");
    let authorizer = RealPolkitAuthorizer::new(conn);

    let err = authorizer
        .authorize("   ", ACTION_APPLY_PROFILE)
        .await
        .expect_err("remetente vazio deve ser rejeitado com InvalidSender");
    assert_eq!(err, PolkitError::InvalidSender);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login1_wire_prepare_for_sleep_ignores_true_and_reapplies_on_false() {
    let bus = PrivateDbusBus::start("login1-resume");
    let workdir = TempWorkDir::new("login1-resume");

    let _login1 = zbus::connection::Builder::address(bus.address())
        .serve_at("/org/freedesktop/login1", MockLogin1Manager)
        .name("org.freedesktop.login1")
        .build()
        .await
        .expect("falha ao registrar mock org.freedesktop.login1.Manager");

    let (mock, hw_state) = IntegrationMockBackend::new();
    let worker = HardwareWorkerHandle::try_spawn_with_interval(mock, Duration::from_secs(60))
        .expect("falha ao iniciar worker mockado");
    let profiles = ProfileStore::new(
        workdir.path().join("profiles"),
        workdir.path().join("boot.toml"),
    );
    let watchdog = WatchdogConfig {
        cmdline_path: workdir.path().join("cmdline"),
        lock_path: workdir.path().join("applying.lock"),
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

    let curve_profile = GpuProfile {
        name: String::from("resume-curve"),
        power_limit_mw: 132_000,
        mem_offset_mhz: 120,
        core: CoreTuning::default(),
        fan: FanTarget {
            mode: FanMode::Curve,
            speed_percent: 0,
        },
        fan_curve: FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 40,
                    speed_percent: 40,
                },
                FanCurvePoint {
                    temp_c: 70,
                    speed_percent: 80,
                },
            ],
            hysteresis_c: 4,
            critical_temp_c: 85,
        },
        ..Default::default()
    };
    state
        .apply_profile_as(":1.1", curve_profile)
        .await
        .expect("aplicacao inicial deve funcionar");

    let (baseline_apply, baseline_fan) = {
        let st = hw_state.lock().unwrap();
        (st.apply_calls, st.resume_note_fan_manual_calls)
    };

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let watcher_handle = spawn_login1_resume_watcher_with_address(
        Arc::clone(&state),
        shutdown_rx,
        Some(bus.address().to_owned()),
    );

    // Aguarda watcher se conectar e assinar o sinal PrepareForSleep
    tokio::time::sleep(Duration::from_millis(200)).await;

    let ctrl_conn = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar controlador login1");
    let ctrl_proxy = Login1TestControlProxy::new(&ctrl_conn)
        .await
        .expect("falha ao criar proxy de controle login1");

    // 1. PrepareForSleep(true) deve ser ignorado
    ctrl_proxy
        .emit_prepare_for_sleep(true)
        .await
        .expect("falha ao emitir PrepareForSleep(true)");
    tokio::time::sleep(Duration::from_millis(200)).await;
    {
        let st = hw_state.lock().unwrap();
        assert_eq!(
            st.apply_calls, baseline_apply,
            "PrepareForSleep(true) nao deve reaplicar perfil"
        );
        assert_eq!(st.resume_note_fan_manual_calls, baseline_fan);
    }

    // 2. PrepareForSleep(false) deve reaplicar perfil efetivo e curva de ventoinha
    ctrl_proxy
        .emit_prepare_for_sleep(false)
        .await
        .expect("falha ao emitir PrepareForSleep(false)");

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut reapplied = false;
    while Instant::now() < deadline {
        let (applies, fans) = {
            let st = hw_state.lock().unwrap();
            (st.apply_calls, st.resume_note_fan_manual_calls)
        };
        if applies > baseline_apply && fans > baseline_fan {
            reapplied = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        reapplied,
        "PrepareForSleep(false) deve acionar reaplicacao do perfil e reescrita da curva de fan"
    );

    let _ = shutdown_tx.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(2), watcher_handle).await;
    let _ = worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn name_owner_changed_wire_cleans_lease_on_abrupt_client_disconnect() {
    let bus = PrivateDbusBus::start("noc-disconnect");
    let workdir = TempWorkDir::new("noc-disconnect");

    let (mock, hw_state) = IntegrationMockBackend::new();
    let worker = HardwareWorkerHandle::try_spawn_with_interval(mock, Duration::from_secs(60))
        .expect("falha ao iniciar worker mockado");
    let profiles = ProfileStore::new(
        workdir.path().join("profiles"),
        workdir.path().join("boot.toml"),
    );
    let watchdog = WatchdogConfig {
        cmdline_path: workdir.path().join("cmdline"),
        lock_path: workdir.path().join("applying.lock"),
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
        .expect("falha ao subir DaemonService");

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let watcher = spawn_name_owner_watcher_with_shutdown(
        server_conn.clone(),
        Arc::clone(&state),
        shutdown_rx,
    );

    let observer_conn = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar observador");
    let observer = DaemonClientProxy::new(&observer_conn)
        .await
        .expect("falha ao criar proxy observador");

    observer
        .save_profile(&make_profile("disconnect-lease", 139_000, 90, 210))
        .await
        .expect("SaveProfile deve ter sucesso");

    let client_conn = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar cliente efemero");
    let client = DaemonClientProxy::new(&client_conn)
        .await
        .expect("falha ao criar proxy cliente efemero");

    let _lease = client
        .acquire_lease("disconnect-lease", 12345)
        .await
        .expect("AcquireLease deve ter sucesso");
    assert_eq!(observer.list_leases().await.unwrap().len(), 1);
    assert_eq!(hw_state.lock().unwrap().power_limit_mw, 139_000);

    // Simula queda abrupta do cliente
    drop(client);
    drop(client_conn);

    let deadline = Instant::now() + Duration::from_secs(3);
    while !observer.list_leases().await.unwrap().is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert!(
        observer.list_leases().await.unwrap().is_empty(),
        "NameOwnerChanged no fio deve limpar lease de cliente desconectado abruptamente"
    );
    assert_eq!(
        hw_state.lock().unwrap().power_limit_mw,
        120_000,
        "apos desconexao abrupta, perfil base stock deve ser restaurado no hardware"
    );

    let _ = shutdown_tx.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(2), watcher).await;
    let _ = worker.shutdown().await;
}
