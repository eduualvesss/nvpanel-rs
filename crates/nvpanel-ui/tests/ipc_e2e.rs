//! Testes E2E da camada IPC de `nvpanel-ui` sobre barramentos D-Bus privados
//! e verificacao estatica de paridade contra `nvpanel-daemon` e `nvpanel-kde`.

#![expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "integration test harness; production code denies these lints"
)]

mod common;

use common::PrivateDbusBus;
use nvpanel_core::dbus::{DAEMON_BUS_NAME, DAEMON_OBJECT_PATH, KDE_BUS_NAME, KDE_OBJECT_PATH};
use nvpanel_core::{
    ColorCalibration, ColorProfileTarget, CustomModeRequest, DisplayModeInfo, DisplayOutputInfo,
    GpuProfile, GpuTelemetry, KdeDiagnostics, LeaseInfo, PendingDisplayChange, SystemDiagnostics,
    TimingStandard, VfPoint,
};
use nvpanel_ui::ipc::IpcClient;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zbus::fdo;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::{Connection, MatchRule, MessageStream};

// --- Sanidade do helper PrivateDbusBus ---

struct SanityService;

#[zbus::interface(name = "org.nvpanel.Sanity")]
impl SanityService {
    async fn echo_and_broadcast(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        payload: String,
    ) -> fdo::Result<String> {
        Self::broadcast(&emitter, &payload)
            .await
            .map_err(|err| fdo::Error::Failed(err.to_string()))?;
        Ok(format!("ok:{payload}"))
    }

    #[zbus(signal)]
    async fn broadcast(emitter: &SignalEmitter<'_>, payload: &str) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.nvpanel.Sanity",
    default_service = "org.nvpanel.Sanity",
    default_path = "/org/nvpanel/Sanity"
)]
trait Sanity {
    fn echo_and_broadcast(&self, payload: &str) -> zbus::Result<String>;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dbus_helper_sanity_method_and_broadcast_signal() {
    let bus = PrivateDbusBus::start("sanity");

    let _server = zbus::connection::Builder::address(bus.address())
        .name("org.nvpanel.Sanity")
        .serve_at("/org/nvpanel/Sanity", SanityService)
        .build()
        .await
        .expect("servidor D-Bus privado deve iniciar");

    let subscriber = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("assinante deve conectar");

    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.nvpanel.Sanity")
        .member("Broadcast")
        .path("/org/nvpanel/Sanity")
        .build()
        .expect("match rule valido");
    let mut stream =
        MessageStream::for_match_rule(rule, &subscriber, std::num::NonZeroUsize::new(8))
            .await
            .expect("MessageStream deve registrar match rule");

    let caller = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("cliente deve conectar");
    let proxy = SanityProxy::new(&caller)
        .await
        .expect("proxy deve ser criado");

    let reply = proxy
        .echo_and_broadcast("nvpanel-ping")
        .await
        .expect("chamada de metodo deve ter sucesso");
    assert_eq!(reply, "ok:nvpanel-ping");

    let signal_msg =
        tokio::time::timeout(Duration::from_secs(3), next_matching_signal(&mut stream))
            .await
            .expect("sinal broadcast deve chegar em ate 3s");
    let payload: String = signal_msg
        .body()
        .deserialize()
        .expect("payload do sinal deve desserializar como String");
    assert_eq!(payload, "nvpanel-ping");
}

async fn next_matching_signal(stream: &mut MessageStream) -> zbus::Message {
    let waker_fut = std::future::poll_fn(|cx| {
        use std::pin::Pin;
        use zbus::export::ordered_stream::OrderedStream;
        match Pin::new(&mut *stream).poll_next_before(cx, None) {
            std::task::Poll::Ready(zbus::export::ordered_stream::PollResult::Item {
                data: Ok(msg),
                ..
            }) => std::task::Poll::Ready(msg),
            std::task::Poll::Ready(zbus::export::ordered_stream::PollResult::Item {
                data: Err(err),
                ..
            }) => panic!("erro no MessageStream: {err}"),
            std::task::Poll::Ready(
                zbus::export::ordered_stream::PollResult::NoneBefore
                | zbus::export::ordered_stream::PollResult::Terminated,
            ) => panic!("MessageStream encerrou antes do sinal broadcast"),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    });
    waker_fut.await
}

// --- Mocks de producao para org.nvpanel.Daemon e org.nvpanel.Kde ---

#[derive(Default)]
struct MockDaemonState {
    calls: Vec<String>,
    saved_profiles: BTreeMap<String, GpuProfile>,
    boot_profile: Option<GpuProfile>,
    leases: Vec<LeaseInfo>,
    next_error: Option<fdo::Error>,
}

struct MockDaemonService {
    state: Arc<Mutex<MockDaemonState>>,
}

impl MockDaemonService {
    fn new(state: Arc<Mutex<MockDaemonState>>) -> Self {
        Self { state }
    }

    fn take_err(&self, method: &str) -> fdo::Result<()> {
        let mut st = self.state.lock().unwrap();
        st.calls.push(method.to_owned());
        if let Some(err) = st.next_error.take() {
            return Err(err);
        }
        Ok(())
    }
}

#[zbus::interface(name = "org.nvpanel.Daemon")]
impl MockDaemonService {
    async fn get_telemetry(&self) -> fdo::Result<GpuTelemetry> {
        self.take_err("get_telemetry")?;
        let st = self.state.lock().unwrap();
        Ok(GpuTelemetry {
            gpu_index: 0,
            name: String::from("Mock GTX 1060"),
            pci_bus_id: String::from("0000:03:00.0"),
            driver_version: String::from("580.196.11"),
            pstate: 0,
            temp_c: 48,
            power_draw_mw: 42_000,
            power_limit_mw: 120_000,
            power_min_mw: 60_000,
            power_max_mw: 140_000,
            power_default_mw: 120_000,
            core_clock_mhz: 1650,
            mem_clock_mhz: 4006,
            core_offset_mhz: 50,
            mem_offset_mhz: 100,
            fan_speeds_percent: vec![45],
            fan_control_policy: nvpanel_core::FanMode::Auto,
            fan_rpm: Vec::new(),
            temp_limit_c: 83,
            default_temp_limit_c: 83,
            temp_min_limit_c: 60,
            temp_max_limit_c: 92,
            vram_used_mb: 512,
            vram_total_mb: 6144,
            active_profile: String::from("stock"),
            active_lease_count: st.leases.len() as u32,
            ..Default::default()
        })
    }

    async fn get_diagnostics(&self) -> fdo::Result<SystemDiagnostics> {
        self.take_err("get_diagnostics")?;
        Ok(SystemDiagnostics {
            nvml_available: true,
            nvapi_available: true,
            vf_write_validated: false,
            locked_clocks_supported: false,
            vf_clock_divisor: 2,
            nvkms_device_accessible: true,
            drm_modeset: true,
            drm_fbdev: true,
            safe_mode_active: false,
            safe_mode_reason: String::new(),
            daemon_version: String::from("0.1.0"),
        })
    }

    async fn get_vf_curve(&self) -> fdo::Result<Vec<VfPoint>> {
        self.take_err("get_vf_curve")?;
        Ok(vec![VfPoint {
            index: 0,
            voltage_uv: 800_000,
            base_freq_khz: 1_500_000,
            effective_freq_khz: 1_550_000,
            offset_khz: 50_000,
        }])
    }

    async fn list_profiles(&self) -> fdo::Result<Vec<String>> {
        self.take_err("list_profiles")?;
        let st = self.state.lock().unwrap();
        Ok(st.saved_profiles.keys().cloned().collect())
    }

    async fn get_profile(&self, name: String) -> fdo::Result<GpuProfile> {
        self.take_err("get_profile")?;
        let st = self.state.lock().unwrap();
        st.saved_profiles
            .get(&name)
            .cloned()
            .ok_or_else(|| fdo::Error::FileNotFound(format!("perfil '{name}' ausente")))
    }

    async fn get_boot_profile(&self) -> fdo::Result<GpuProfile> {
        self.take_err("get_boot_profile")?;
        let st = self.state.lock().unwrap();
        Ok(st
            .boot_profile
            .clone()
            .unwrap_or_else(GpuProfile::stock_default))
    }

    async fn list_leases(&self) -> fdo::Result<Vec<LeaseInfo>> {
        self.take_err("list_leases")?;
        let st = self.state.lock().unwrap();
        Ok(st.leases.clone())
    }

    async fn get_recent_logs(&self) -> fdo::Result<Vec<(u64, String, String)>> {
        self.take_err("get_recent_logs")?;
        Ok(vec![(
            1_700_000_000_000,
            String::from("IPC"),
            String::from("ok"),
        )])
    }

    async fn apply_profile(
        &self,
        #[zbus(header)] _header: Header<'_>,
        profile: GpuProfile,
    ) -> fdo::Result<()> {
        self.take_err("apply_profile")?;
        profile
            .validate()
            .map_err(|err| fdo::Error::InvalidArgs(err.to_string()))
    }

    async fn apply_vf_curve(
        &self,
        #[zbus(header)] _header: Header<'_>,
        _point_offsets_khz: BTreeMap<u8, i32>,
    ) -> fdo::Result<()> {
        self.take_err("apply_vf_curve")
    }

    async fn apply_saved_profile(
        &self,
        #[zbus(header)] _header: Header<'_>,
        name: String,
    ) -> fdo::Result<()> {
        self.take_err("apply_saved_profile")?;
        let st = self.state.lock().unwrap();
        if !st.saved_profiles.contains_key(&name) {
            return Err(fdo::Error::FileNotFound(format!("perfil '{name}' ausente")));
        }
        Ok(())
    }

    async fn reset_to_stock(&self, #[zbus(header)] _header: Header<'_>) -> fdo::Result<()> {
        self.take_err("reset_to_stock")
    }

    async fn save_profile(
        &self,
        #[zbus(header)] _header: Header<'_>,
        profile: GpuProfile,
    ) -> fdo::Result<()> {
        self.take_err("save_profile")?;
        let mut st = self.state.lock().unwrap();
        st.saved_profiles.insert(profile.name.clone(), profile);
        Ok(())
    }

    async fn delete_profile(
        &self,
        #[zbus(header)] _header: Header<'_>,
        name: String,
    ) -> fdo::Result<()> {
        self.take_err("delete_profile")?;
        let mut st = self.state.lock().unwrap();
        st.saved_profiles.remove(&name);
        Ok(())
    }

    async fn set_boot_profile(
        &self,
        #[zbus(header)] _header: Header<'_>,
        profile: GpuProfile,
    ) -> fdo::Result<()> {
        self.take_err("set_boot_profile")?;
        let mut st = self.state.lock().unwrap();
        st.boot_profile = Some(profile);
        Ok(())
    }

    async fn acquire_lease(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] _conn: &Connection,
        profile_name: String,
        client_pid: u32,
    ) -> fdo::Result<LeaseInfo> {
        self.take_err("acquire_lease")?;
        let owner = header
            .sender()
            .map(|s| s.as_str().to_owned())
            .unwrap_or_default();
        let lease = LeaseInfo {
            lease_id: format!("lease-{client_pid}"),
            owner_bus_name: owner,
            profile_name,
            pid: client_pid,
            acquired_unix_secs: 1_700_000_000,
        };
        let mut st = self.state.lock().unwrap();
        st.leases.push(lease.clone());
        Ok(lease)
    }

    async fn release_lease(
        &self,
        #[zbus(header)] _header: Header<'_>,
        lease_id: String,
    ) -> fdo::Result<()> {
        self.take_err("release_lease")?;
        let mut st = self.state.lock().unwrap();
        st.leases.retain(|l| l.lease_id != lease_id);
        Ok(())
    }
}

#[derive(Default)]
struct MockKdeState {
    calls: Vec<String>,
    pending: PendingDisplayChange,
    vibrance: i32,
    next_error: Option<fdo::Error>,
}

struct MockKdeService {
    state: Arc<Mutex<MockKdeState>>,
}

impl MockKdeService {
    fn new(state: Arc<Mutex<MockKdeState>>) -> Self {
        Self { state }
    }

    fn take_err(&self, method: &str) -> fdo::Result<()> {
        let mut st = self.state.lock().unwrap();
        st.calls.push(method.to_owned());
        if let Some(err) = st.next_error.take() {
            return Err(err);
        }
        Ok(())
    }
}

#[zbus::interface(name = "org.nvpanel.Kde")]
impl MockKdeService {
    async fn list_outputs(&self) -> fdo::Result<Vec<DisplayOutputInfo>> {
        self.take_err("list_outputs")?;
        let st = self.state.lock().unwrap();
        Ok(vec![DisplayOutputInfo {
            id: 1,
            name: String::from("DP-1"),
            enabled: true,
            connected: true,
            current_mode_id: String::from("1"),
            scale_percent: 100,
            hdr_enabled: false,
            sdr_icc_path: String::new(),
            hdr_icc_path: String::new(),
            color_profile_source: String::from("sRGB"),
            hdr_color_profile_source: String::from("EDID"),
            color_space: nvpanel_core::ColorSpaceKind::Rgb,
            color_range: nvpanel_core::ColorRangeKind::Full,
            vibrance: st.vibrance,
            modes: vec![DisplayModeInfo {
                id: String::from("1"),
                width: 1920,
                height: 1080,
                refresh_mhz: 180_000,
                is_current: true,
                is_preferred: true,
                is_custom: false,
            }],
        }])
    }

    async fn get_diagnostics(&self) -> fdo::Result<KdeDiagnostics> {
        self.take_err("get_diagnostics")?;
        Ok(KdeDiagnostics {
            kscreen_available: true,
            nvkms_available: true,
            nvkms_abi_status: String::from("matched_580xx"),
            nvkms_driver_version: String::from("580.196.11"),
            session_type: String::from("wayland"),
        })
    }

    async fn get_pending_change(&self) -> fdo::Result<PendingDisplayChange> {
        self.take_err("get_pending_change")?;
        let st = self.state.lock().unwrap();
        Ok(st.pending.clone())
    }

    async fn add_custom_mode(&self, req: CustomModeRequest) -> fdo::Result<()> {
        self.take_err("add_custom_mode")?;
        req.validate()
            .map_err(|err| fdo::Error::InvalidArgs(err.to_string()))
    }

    async fn remove_custom_mode(&self, _output_name: String, _mode_index: u32) -> fdo::Result<()> {
        self.take_err("remove_custom_mode")
    }

    async fn apply_mode(
        &self,
        output_name: String,
        mode_id: String,
    ) -> fdo::Result<PendingDisplayChange> {
        self.take_err("apply_mode")?;
        let pending = PendingDisplayChange {
            active: true,
            token: String::from("tok-e2e"),
            output_name: output_name.clone(),
            summary: format!("{output_name}: 1 -> {mode_id}"),
            expires_unix_secs: 1_900_000_000,
        };
        let mut st = self.state.lock().unwrap();
        st.pending = pending.clone();
        Ok(pending)
    }

    async fn confirm_display_change(&self, token: String) -> fdo::Result<()> {
        self.take_err("confirm_display_change")?;
        let mut st = self.state.lock().unwrap();
        if st.pending.token != token {
            return Err(fdo::Error::InvalidArgs(String::from("token invalido")));
        }
        st.pending = PendingDisplayChange::none();
        Ok(())
    }

    async fn revert_display_change(&self) -> fdo::Result<()> {
        self.take_err("revert_display_change")?;
        let mut st = self.state.lock().unwrap();
        st.pending = PendingDisplayChange::none();
        Ok(())
    }

    async fn set_icc_profile(
        &self,
        _output_name: String,
        _target: ColorProfileTarget,
        _icc_path: String,
    ) -> fdo::Result<()> {
        self.take_err("set_icc_profile")
    }

    async fn set_vibrance(&self, _output_name: String, value: i32) -> fdo::Result<()> {
        self.take_err("set_vibrance")?;
        let mut st = self.state.lock().unwrap();
        st.vibrance = value;
        Ok(())
    }

    async fn apply_color_calibration(
        &self,
        output_name: String,
        target: ColorProfileTarget,
        calibration: ColorCalibration,
    ) -> fdo::Result<String> {
        self.take_err("apply_color_calibration")?;
        if calibration.is_identity() {
            return Ok(String::new());
        }
        let suffix = match target {
            ColorProfileTarget::Sdr => "sdr",
            ColorProfileTarget::Hdr => "hdr",
        };
        Ok(format!(
            "/home/user/.local/share/nvpanel/icc/{output_name}_{suffix}.icc"
        ))
    }

    async fn reapply_saved_color(&self) -> fdo::Result<u32> {
        self.take_err("reapply_saved_color")?;
        Ok(1)
    }

    async fn set_color_output(
        &self,
        _output_name: String,
        _color_space: nvpanel_core::ColorSpaceKind,
        _color_range: nvpanel_core::ColorRangeKind,
    ) -> fdo::Result<()> {
        self.take_err("set_color_output")
    }

    async fn get_recent_logs(&self) -> fdo::Result<Vec<(u64, String, String)>> {
        self.take_err("get_recent_logs")?;
        Ok(vec![(
            1_700_000_000_000,
            String::from("NVKMS"),
            String::from("ok"),
        )])
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_ui_ipc_daemon_and_kde_roundtrip() {
    let sys_bus = PrivateDbusBus::start("ui-sys-rt");
    let sess_bus = PrivateDbusBus::start("ui-sess-rt");

    let daemon_state = Arc::new(Mutex::new(MockDaemonState::default()));
    let kde_state = Arc::new(Mutex::new(MockKdeState::default()));

    let _daemon_conn = zbus::connection::Builder::address(sys_bus.address())
        .name(DAEMON_BUS_NAME)
        .serve_at(
            DAEMON_OBJECT_PATH,
            MockDaemonService::new(Arc::clone(&daemon_state)),
        )
        .build()
        .await
        .expect("mock daemon deve iniciar");

    let _kde_conn = zbus::connection::Builder::address(sess_bus.address())
        .name(KDE_BUS_NAME)
        .serve_at(KDE_OBJECT_PATH, MockKdeService::new(Arc::clone(&kde_state)))
        .build()
        .await
        .expect("mock kde deve iniciar");

    let client = IpcClient::with_addresses(
        Some(sys_bus.address().to_owned()),
        Some(sess_bus.address().to_owned()),
    );

    // --- Daemon (todos os 15 metodos via IpcClient) ---
    let profile = GpuProfile {
        name: String::from("gaming"),
        power_limit_mw: 130_000,
        mem_offset_mhz: 200,
        ..GpuProfile::stock_default()
    };
    client
        .save_profile(profile.clone())
        .await
        .expect("save_profile");
    let loaded = client
        .fetch_profile(String::from("gaming"))
        .await
        .expect("fetch_profile");
    assert_eq!(loaded.name, "gaming");
    assert_eq!(loaded.power_limit_mw, 130_000);

    client
        .set_boot_profile(profile.clone())
        .await
        .expect("set_boot_profile");
    let boot = client
        .fetch_boot_profile()
        .await
        .expect("fetch_boot_profile");
    assert_eq!(boot.name, "gaming");

    client
        .apply_profile(profile.clone())
        .await
        .expect("apply_profile");
    client
        .apply_saved_profile(String::from("gaming"))
        .await
        .expect("apply_saved_profile");

    let lease = client
        .acquire_lease(String::from("gaming"), 4242)
        .await
        .expect("acquire_lease");
    assert_eq!(lease.lease_id, "lease-4242");
    assert_eq!(lease.profile_name, "gaming");

    let snap = client
        .fetch_daemon_snapshot()
        .await
        .expect("fetch_daemon_snapshot");
    assert_eq!(snap.telemetry.name, "Mock GTX 1060");
    assert_eq!(snap.diagnostics.vf_clock_divisor, 2);
    assert_eq!(snap.profiles, vec!["gaming"]);
    assert_eq!(snap.boot_profile.name, "gaming");
    assert_eq!(snap.leases.len(), 1);

    let telemetry = client
        .fetch_daemon_telemetry()
        .await
        .expect("fetch_daemon_telemetry");
    assert_eq!(telemetry.active_lease_count, 1);

    let vf = client.fetch_vf_curve().await.expect("fetch_vf_curve");
    assert_eq!(vf.len(), 1);
    assert_eq!(vf[0].offset_khz, 50_000);

    client
        .release_lease(lease.lease_id)
        .await
        .expect("release_lease");
    client.reset_to_stock().await.expect("reset_to_stock");
    client
        .delete_profile(String::from("gaming"))
        .await
        .expect("delete_profile");
    assert!(daemon_state.lock().unwrap().saved_profiles.is_empty());

    let daemon_logs = client.fetch_daemon_logs().await.expect("fetch_daemon_logs");
    assert_eq!(daemon_logs.len(), 1);
    assert_eq!(daemon_logs[0].1, "IPC");

    client
        .apply_vf_curve(BTreeMap::new())
        .await
        .expect("apply_vf_curve");

    // --- KDE (todos os metodos consumidos pela UI via IpcClient) ---
    let kde_snap = client
        .fetch_kde_snapshot()
        .await
        .expect("fetch_kde_snapshot");
    assert_eq!(kde_snap.diagnostics.nvkms_driver_version, "580.196.11");
    assert_eq!(kde_snap.outputs[0].name, "DP-1");
    assert!(!kde_snap.pending_change.active);

    let pending = client
        .apply_mode(String::from("DP-1"), String::from("2"))
        .await
        .expect("apply_mode");
    assert!(pending.active);
    assert_eq!(pending.token, "tok-e2e");

    let fetched_pending = client
        .fetch_pending_change()
        .await
        .expect("fetch_pending_change");
    assert_eq!(fetched_pending.token, "tok-e2e");

    client
        .confirm_display_change(pending.token)
        .await
        .expect("confirm_display_change");
    let _ = client
        .apply_mode(String::from("DP-1"), String::from("3"))
        .await
        .expect("apply_mode 2");
    client
        .revert_display_change()
        .await
        .expect("revert_display_change");

    client
        .add_custom_mode(CustomModeRequest {
            output_name: String::from("DP-1"),
            width: 1920,
            height: 1080,
            refresh_mhz: 144_000,
            timing: TimingStandard::Reduced,
        })
        .await
        .expect("add_custom_mode");
    client
        .remove_custom_mode(String::from("DP-1"), 0)
        .await
        .expect("remove_custom_mode");

    let vib = client
        .set_vibrance(String::from("DP-1"), 320)
        .await
        .expect("set_vibrance");
    assert_eq!(vib, 320);

    let icc_path = client
        .apply_color_calibration(
            String::from("DP-1"),
            ColorProfileTarget::Sdr,
            ColorCalibration {
                brightness_milli: 25,
                contrast_milli: 1050,
                gamma_r_milli: 1000,
                gamma_g_milli: 1000,
                gamma_b_milli: 1000,
            },
        )
        .await
        .expect("apply_color_calibration");
    assert!(icc_path.ends_with("DP-1_sdr.icc"));

    let reapplied = client
        .reapply_saved_color()
        .await
        .expect("reapply_saved_color");
    assert_eq!(reapplied, 1);

    client
        .set_color_output(
            String::from("DP-1"),
            nvpanel_core::ColorSpaceKind::Rgb,
            nvpanel_core::ColorRangeKind::Full,
        )
        .await
        .expect("set_color_output");

    let kde_logs = client.fetch_kde_logs().await.expect("fetch_kde_logs");
    assert_eq!(kde_logs.len(), 1);
    assert_eq!(kde_logs[0].1, "NVKMS");

    let daemon_calls = daemon_state.lock().unwrap().calls.clone();
    for expected in [
        "get_telemetry",
        "get_diagnostics",
        "get_vf_curve",
        "list_profiles",
        "get_profile",
        "get_boot_profile",
        "list_leases",
        "get_recent_logs",
        "apply_profile",
        "apply_vf_curve",
        "apply_saved_profile",
        "reset_to_stock",
        "save_profile",
        "delete_profile",
        "set_boot_profile",
        "acquire_lease",
        "release_lease",
    ] {
        assert!(
            daemon_calls.iter().any(|c| c == expected),
            "metodo daemon '{expected}' nao exercitado no roundtrip"
        );
    }

    let kde_calls = kde_state.lock().unwrap().calls.clone();
    for expected in [
        "list_outputs",
        "get_diagnostics",
        "get_pending_change",
        "add_custom_mode",
        "remove_custom_mode",
        "apply_mode",
        "confirm_display_change",
        "revert_display_change",
        "set_vibrance",
        "apply_color_calibration",
        "reapply_saved_color",
        "set_color_output",
        "get_recent_logs",
    ] {
        assert!(
            kde_calls.iter().any(|c| c == expected),
            "metodo kde '{expected}' nao exercitado no roundtrip"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_ui_ipc_cache_reuses_invalidates_on_transport_error_and_keeps_on_domain_error() {
    let sys_bus = PrivateDbusBus::start("ui-sys-cache");
    let sess_bus = PrivateDbusBus::start("ui-sess-cache");

    let daemon_state = Arc::new(Mutex::new(MockDaemonState::default()));
    let kde_state = Arc::new(Mutex::new(MockKdeState::default()));

    let daemon_conn = zbus::connection::Builder::address(sys_bus.address())
        .name(DAEMON_BUS_NAME)
        .serve_at(
            DAEMON_OBJECT_PATH,
            MockDaemonService::new(Arc::clone(&daemon_state)),
        )
        .build()
        .await
        .expect("daemon start");

    let kde_conn = zbus::connection::Builder::address(sess_bus.address())
        .name(KDE_BUS_NAME)
        .serve_at(KDE_OBJECT_PATH, MockKdeService::new(Arc::clone(&kde_state)))
        .build()
        .await
        .expect("kde start");

    let client = IpcClient::with_addresses(
        Some(sys_bus.address().to_owned()),
        Some(sess_bus.address().to_owned()),
    );

    assert!(!client.has_cached_system_connection());
    assert!(!client.has_cached_session_connection());

    // 1. Chamadas consecutivas reutilizam exatamente a mesma conexao (mesmo unique_name).
    let _ = client.fetch_daemon_telemetry().await.expect("call 1");
    let sys_name_1 = client
        .cached_system_unique_name()
        .expect("system unique_name deve existir");
    let _ = client.fetch_daemon_telemetry().await.expect("call 2");
    assert_eq!(
        client.cached_system_unique_name().as_deref(),
        Some(sys_name_1.as_str())
    );

    let _ = client.fetch_pending_change().await.expect("kde call 1");
    let sess_name_1 = client
        .cached_session_unique_name()
        .expect("session unique_name deve existir");
    let _ = client.fetch_pending_change().await.expect("kde call 2");
    assert_eq!(
        client.cached_session_unique_name().as_deref(),
        Some(sess_name_1.as_str())
    );

    // 2. Erro de dominio (Failed / AccessDenied) MANTEM a conexao cacheada.
    daemon_state.lock().unwrap().next_error =
        Some(fdo::Error::AccessDenied(String::from("polkit denied")));
    let err = client
        .reset_to_stock()
        .await
        .expect_err("AccessDenied deve retornar erro");
    assert!(err.contains("Autorizacao Polkit negada"));
    assert!(client.has_cached_system_connection());
    assert_eq!(
        client.cached_system_unique_name().as_deref(),
        Some(sys_name_1.as_str())
    );

    kde_state.lock().unwrap().next_error = Some(fdo::Error::Failed(String::from("kscreen busy")));
    let err = client
        .revert_display_change()
        .await
        .expect_err("Failed deve retornar erro");
    assert!(err.contains("kscreen busy"));
    assert!(client.has_cached_session_connection());
    assert_eq!(
        client.cached_session_unique_name().as_deref(),
        Some(sess_name_1.as_str())
    );

    // 3. Erro de transporte (ServiceUnknown / servico soltou nome) INVALIDA o cache.
    daemon_conn
        .release_name(DAEMON_BUS_NAME)
        .await
        .expect("release daemon name");
    let err = client
        .fetch_daemon_telemetry()
        .await
        .expect_err("servico ausente deve falhar");
    assert!(err.contains("systemctl status nvpanel-daemon.service"));
    assert!(!client.has_cached_system_connection());
    assert!(client.cached_system_unique_name().is_none());

    kde_conn
        .release_name(KDE_BUS_NAME)
        .await
        .expect("release kde name");
    let err = client
        .fetch_pending_change()
        .await
        .expect_err("kde ausente deve falhar");
    assert!(err.contains("systemctl --user status nvpanel-kde.service"));
    assert!(!client.has_cached_session_connection());
    assert!(client.cached_session_unique_name().is_none());

    // 4. Quando os servicos voltam ao ar, o cliente reconecta limpo com novo unique_name.
    daemon_conn
        .request_name(DAEMON_BUS_NAME)
        .await
        .expect("re-acquire daemon name");
    kde_conn
        .request_name(KDE_BUS_NAME)
        .await
        .expect("re-acquire kde name");

    let _ = client
        .fetch_daemon_telemetry()
        .await
        .expect("reconnect daemon");
    let _ = client.fetch_pending_change().await.expect("reconnect kde");
    assert!(client.has_cached_system_connection());
    assert!(client.has_cached_session_connection());
    let sys_name_2 = client.cached_system_unique_name().expect("sys name 2");
    let sess_name_2 = client.cached_session_unique_name().expect("sess name 2");
    assert_ne!(sys_name_1, sys_name_2);
    assert_ne!(sess_name_1, sess_name_2);
}

// --- Paridade estatica entre ipc.rs e dbus_service.rs do daemon/kde ---

#[derive(Debug, Clone, PartialEq, Eq)]
struct MethodSig {
    name: String,
    args: Vec<String>,
    ret: String,
}

fn normalize_type(raw: &str) -> String {
    let mut s: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if let Some(stripped) = s.strip_prefix('&') {
        s = stripped.to_owned();
    }
    if s == "str" {
        return String::from("String");
    }
    if let Some(inner) = s
        .strip_prefix("zbus::Result<")
        .or_else(|| s.strip_prefix("fdo::Result<"))
    {
        if let Some(ret) = inner.strip_suffix('>') {
            return normalize_type(ret);
        }
    }
    s
}

fn split_top_level_params(params: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut angle = 0usize;
    let mut paren = 0usize;
    for ch in params.chars() {
        match ch {
            '<' => angle += 1,
            '>' => angle = angle.saturating_sub(1),
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            ',' if angle == 0 && paren == 0 => {
                if !current.trim().is_empty() {
                    out.push(current.trim().to_owned());
                }
                current.clear();
                continue;
            }
            _ => {}
        }
        current.push(ch);
    }
    if !current.trim().is_empty() {
        out.push(current.trim().to_owned());
    }
    out
}

fn extract_block_methods(src: &str, marker: &str) -> Vec<MethodSig> {
    let start = src
        .find(marker)
        .unwrap_or_else(|| panic!("marcador '{marker}' nao encontrado"));
    let after = &src[start..];
    let brace_open = after
        .find('{')
        .unwrap_or_else(|| panic!("abertura '{{' nao encontrada apos '{marker}'"));
    let body_start = start + brace_open + 1;

    let mut depth = 1usize;
    let mut body_end = body_start;
    for (idx, ch) in src[body_start..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    body_end = body_start + idx;
                    break;
                }
            }
            _ => {}
        }
    }
    let body = &src[body_start..body_end];

    let mut methods = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = body[pos..].find("fn ") {
        let fn_pos = pos + rel;
        // Ignora comentarios de linha ou ocorrencias em strings simples.
        let line_start = body[..fn_pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
        if body[line_start..fn_pos].trim_start().starts_with("//") {
            pos = fn_pos + 3;
            continue;
        }
        let name_start = fn_pos + 3;
        let Some(open_paren_rel) = body[name_start..].find('(') else {
            break;
        };
        let name = body[name_start..name_start + open_paren_rel]
            .trim()
            .to_owned();

        let params_start = name_start + open_paren_rel + 1;
        let mut pdepth = 1usize;
        let mut params_end = params_start;
        for (idx, ch) in body[params_start..].char_indices() {
            match ch {
                '(' => pdepth += 1,
                ')' => {
                    pdepth -= 1;
                    if pdepth == 0 {
                        params_end = params_start + idx;
                        break;
                    }
                }
                _ => {}
            }
        }
        let raw_params = &body[params_start..params_end];

        let after_params = &body[params_end + 1..];
        let arrow = after_params
            .find("->")
            .unwrap_or_else(|| panic!("retorno '->' ausente para metodo '{name}'"));
        let ret_start = arrow + 2;
        let ret_end = after_params[ret_start..]
            .find([';', '{'])
            .unwrap_or_else(|| panic!("fim de assinatura ausente para metodo '{name}'"));
        let ret_raw = &after_params[ret_start..ret_start + ret_end];

        let mut args = Vec::new();
        for param in split_top_level_params(raw_params) {
            let trimmed = param.trim();
            if trimmed == "&self" || trimmed == "self" {
                continue;
            }
            // Ignora parametros injetados pelo zbus no servidor (`#[zbus(header)]`, `#[zbus(connection)]`, etc.).
            if trimmed.starts_with("#[zbus(") {
                continue;
            }
            if let Some((_, ty)) = trimmed.split_once(':') {
                args.push(normalize_type(ty));
            }
        }

        methods.push(MethodSig {
            name,
            args,
            ret: normalize_type(ret_raw),
        });

        pos = params_end + 1 + ret_start + ret_end + 1;
    }

    methods
}

#[test]
fn static_parity_ui_ipc_matches_daemon_and_kde_dbus_interfaces() {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .parent()
        .expect("workspace root");

    let ui_ipc = std::fs::read_to_string(workspace_root.join("crates/nvpanel-ui/src/ipc.rs"))
        .expect("leitura de nvpanel-ui/src/ipc.rs");
    let daemon_svc =
        std::fs::read_to_string(workspace_root.join("crates/nvpanel-daemon/src/dbus_service.rs"))
            .expect("leitura de nvpanel-daemon/src/dbus_service.rs");
    let kde_svc =
        std::fs::read_to_string(workspace_root.join("crates/nvpanel-kde/src/dbus_service.rs"))
            .expect("leitura de nvpanel-kde/src/dbus_service.rs");

    let ui_daemon = extract_block_methods(&ui_ipc, "trait Daemon");
    let real_daemon = extract_block_methods(
        &daemon_svc,
        "#[zbus::interface(name = \"org.nvpanel.Daemon\")]",
    );

    let ui_daemon_map: BTreeMap<_, _> =
        ui_daemon.into_iter().map(|m| (m.name.clone(), m)).collect();
    let real_daemon_map: BTreeMap<_, _> = real_daemon
        .into_iter()
        .map(|m| (m.name.clone(), m))
        .collect();
    assert_eq!(
        ui_daemon_map, real_daemon_map,
        "divergencia de contrato D-Bus entre nvpanel-ui/src/ipc.rs (trait Daemon) e nvpanel-daemon/src/dbus_service.rs"
    );
    assert_eq!(ui_daemon_map.len(), 17);

    let ui_kde = extract_block_methods(&ui_ipc, "trait Kde");
    let real_kde =
        extract_block_methods(&kde_svc, "#[zbus::interface(name = \"org.nvpanel.Kde\")]");

    let ui_kde_map: BTreeMap<_, _> = ui_kde.into_iter().map(|m| (m.name.clone(), m)).collect();
    let mut real_kde_map: BTreeMap<_, _> =
        real_kde.into_iter().map(|m| (m.name.clone(), m)).collect();

    // `set_icc_profile` existe em org.nvpanel.Kde (consumido por nvpanel-cli display set-icc),
    // mas a UI aplica/reseta ICC exclusivamente via `apply_color_calibration` (sem expor caminhos livres).
    assert!(
        real_kde_map.remove("set_icc_profile").is_some(),
        "org.nvpanel.Kde deve continuar expondo set_icc_profile"
    );
    assert!(
        !ui_kde_map.contains_key("set_icc_profile"),
        "se set_icc_profile foi adicionado a UI, atualize a assercao de paridade"
    );

    assert_eq!(
        ui_kde_map, real_kde_map,
        "divergencia de contrato D-Bus entre nvpanel-ui/src/ipc.rs (trait Kde) e nvpanel-kde/src/dbus_service.rs"
    );
    assert_eq!(ui_kde_map.len(), 13);
}
