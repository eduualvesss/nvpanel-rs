//! Maquina de estados principal (`NvPanelApp`) da Fase B do `nvpanel-ui`.
//! Conecta `state`, `staged`, `shell`, `ipc`, `widgets` e as 10 telas em `views/`.

mod apply;
mod sync;
mod update;
mod update_display;
mod update_profiles;

#[cfg(test)]
pub(crate) use apply::{
    boot_profile_persistence_actions, combine_log_results, merge_disk_profile_for_save,
    merge_three_d_only, validate_batch_apply_plan,
};
pub(crate) use update::{format_vf_voltage_mv, parse_vf_cap_uv};

use crate::shell;
use crate::staged::{AppSettingsSnapshot, ChangeDomain};
use crate::state::{
    Category, CustomModeForm, EdidLimitsUi, LogFilter, LogRecord, Message, NewProfileModal,
    PollingInterval, Screen, ServiceStatus, TelemetryHistory, ThreeDScope, ToastLevel, ToastState,
    TopMenuKind, THREE_D_OPTIONS,
};
use crate::theme;
use crate::widgets::ChartCaches;
use iced::{time, Element, Subscription, Task, Theme};
use nvpanel_core::{
    DisplayOutputInfo, DisplayScalingCapabilities, GpuProfile, GpuTelemetry, KdeDiagnostics,
    LeaseInfo, PendingDisplayChange, SystemDiagnostics, VfPoint,
};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

const TOAST_AUTO_DISMISS_TICKS: u8 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VfActiveCapSummary {
    pub anchor_index: u8,
    pub anchor_voltage_uv: u32,
    pub cap_freq_khz: u32,
    pub incorporated_global_offset_khz: i32,
    pub flattened_point_count: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingProfileApply {
    pub(crate) submitted_tuning: crate::staged::TuningState,
    pub(crate) inspector_rev: u64,
    pub(crate) vf_edit_revision: u64,
    pub(crate) applied_core_offset: i32,
}

pub struct NvPanelApp {
    // Navegacao e chrome
    pub active_screen: Screen,
    pub expanded_categories: BTreeSet<Category>,
    pub open_menu: Option<TopMenuKind>,
    pub new_profile_modal: NewProfileModal,
    pub toast: Option<ToastState>,

    // Estado de conexao e epochs
    pub daemon_status: ServiceStatus,
    pub kde_status: ServiceStatus,
    pub daemon_epoch: u64,
    pub kde_epoch: u64,

    // Dados reais vindos dos daemons
    pub telemetry: Option<GpuTelemetry>,
    pub daemon_diagnostics: Option<SystemDiagnostics>,
    pub kde_diagnostics: Option<KdeDiagnostics>,
    pub saved_profiles: Vec<String>,
    pub boot_profile: Option<GpuProfile>,
    pub active_leases: Vec<LeaseInfo>,
    pub vf_curve: Vec<VfPoint>,
    pub outputs: Vec<DisplayOutputInfo>,
    pub pending_change: PendingDisplayChange,
    pub history: TelemetryHistory,
    pub logs: Vec<LogRecord>,
    pub now_unix_secs: u64,

    // Modelo Applied vs Staged
    pub applied: AppSettingsSnapshot,
    pub staged: AppSettingsSnapshot,
    pub apply_in_flight: bool,
    pub failed_domains: BTreeSet<ChangeDomain>,
    pub last_apply_error: Option<String>,
    pub(crate) pending_apply_plan: Option<apply::BatchApplyPlan>,
    pub(crate) pending_apply_progress: Option<apply::SharedBatchApplyProgress>,
    pub(crate) pending_profile_persistence: Option<apply::BatchApplyPlan>,

    // Buffers de texto / selecoes locais
    pub core_offset_input: String,
    pub mem_offset_input: String,
    pub power_limit_input: String,
    pub temp_limit_input: String,
    pub selected_vf_point_idx: Option<usize>,
    pub vf_cap_mv_input: String,
    pub vf_cap_mhz_input: String,
    pub vf_cap_anchor_index: Option<u8>,
    pub vf_offsets_explicitly_cleared: bool,
    pub vf_curve_error: Option<String>,
    pub vf_active_cap: Option<VfActiveCapSummary>,
    pub selected_output: Option<String>,
    pub selected_edid_bytes: Option<Vec<u8>>,
    pub selected_edid_limits: Option<EdidLimitsUi>,
    pub scaling_capabilities: BTreeMap<String, DisplayScalingCapabilities>,
    pub custom_mode_form: CustomModeForm,
    pub selected_color_channel: crate::state::ColorChannelSelection,
    pub three_d_scope: ThreeDScope,
    pub selected_three_d_program: Option<String>,
    pub three_d_program_detail: Option<GpuProfile>,
    pub selected_three_d_key: String,
    pub selected_profile_name: Option<String>,
    pub selected_profile_detail: Option<GpuProfile>,
    pub selected_profile_baseline: Option<GpuProfile>,
    pub pending_delete_profile: Option<String>,
    pub inspector_gs_width: String,
    pub inspector_gs_height: String,
    pub inspector_gs_hz: String,
    pub log_filter: LogFilter,

    // Controle de concorrencia e polling
    pub telemetry_paused: bool,
    pub polling_interval: PollingInterval,
    pub telemetry_in_flight: bool,
    pub pending_sync_in_flight: bool,
    pub vf_curve_in_flight: bool,
    pub vf_curve_request_id: u64,
    pub logs_in_flight: bool,
    pub busy_action: bool,
    pub profile_detail_request_id: u64,
    pub quick_profile_request_id: u64,
    pub three_d_detail_request_id: u64,
    pub inspector_edit_revision: u64,
    pub vf_edit_revision: u64,
    pub clear_tuning_dirty_on_snapshot: bool,
    pub awaiting_post_apply_snapshot: bool,
    pub apply_generation: u64,
    pub vf_curve_generation: u64,
    pub forced_snapshot_generation: Option<u64>,
    pub forced_snapshot_vf_edit_revision: Option<u64>,
    pub(crate) pending_profile_apply: Option<PendingProfileApply>,

    // Cache de geometria dos widgets Canvas
    pub chart_caches: ChartCaches,
}

impl NvPanelApp {
    /// Retorna o passo efetivo de quantizacao V/F em kHz conforme a arquitetura/divisor
    /// reportado pelo daemon (`12_500 kHz` para Pascal 2x, `15_000 kHz` para Turing+ 1x).
    pub fn vf_clock_step_khz(&self) -> i32 {
        let divisor = self.daemon_diagnostics.as_ref().map(|d| d.vf_clock_divisor);
        nvpanel_core::infer_vf_clock_step_khz(&self.vf_curve, divisor)
    }

    pub fn new() -> (Self, Task<Message>) {
        let mut app = Self::new_headless();
        if let Some(screen) = std::env::var("NVPANEL_START_SCREEN")
            .ok()
            .as_deref()
            .and_then(parse_start_screen)
        {
            app.active_screen = screen;
            app.expanded_categories.insert(screen.category());
        }
        let tasks = Task::batch([
            app.fetch_daemon_snapshot_task(),
            app.fetch_kde_snapshot_task(),
            app.fetch_vf_curve_task(),
            app.fetch_logs_task(),
        ]);
        (app, tasks)
    }

    pub fn new_headless() -> Self {
        let expanded: BTreeSet<Category> = Category::ALL.into_iter().collect();
        let applied = AppSettingsSnapshot::stock_defaults(120_000);
        let staged = applied.clone();
        Self {
            active_screen: Screen::Overview,
            expanded_categories: expanded,
            open_menu: None,
            new_profile_modal: NewProfileModal {
                preset: String::from("stock"),
                ..NewProfileModal::default()
            },
            toast: None,
            daemon_status: ServiceStatus::Connecting,
            kde_status: ServiceStatus::Connecting,
            daemon_epoch: 1,
            kde_epoch: 1,
            telemetry: None,
            daemon_diagnostics: None,
            kde_diagnostics: None,
            saved_profiles: Vec::new(),
            boot_profile: None,
            active_leases: Vec::new(),
            vf_curve: Vec::new(),
            outputs: Vec::new(),
            pending_change: PendingDisplayChange::none(),
            history: TelemetryHistory::default(),
            logs: Vec::new(),
            now_unix_secs: current_unix_secs(),
            core_offset_input: String::from("0"),
            mem_offset_input: String::from("0"),
            power_limit_input: String::from("120.0"),
            temp_limit_input: String::from("83"),
            selected_vf_point_idx: None,
            vf_cap_mv_input: String::new(),
            vf_cap_mhz_input: String::new(),
            vf_cap_anchor_index: None,
            vf_offsets_explicitly_cleared: false,
            vf_curve_error: None,
            vf_active_cap: None,
            selected_output: None,
            selected_edid_bytes: None,
            selected_edid_limits: None,
            scaling_capabilities: BTreeMap::new(),
            custom_mode_form: CustomModeForm::default(),
            selected_color_channel: crate::state::ColorChannelSelection::All,
            three_d_scope: ThreeDScope::Global,
            selected_three_d_program: None,
            three_d_program_detail: None,
            selected_three_d_key: String::from(THREE_D_OPTIONS[0].key),
            selected_profile_name: None,
            selected_profile_detail: None,
            selected_profile_baseline: None,
            pending_delete_profile: None,
            inspector_gs_width: String::from("1280"),
            inspector_gs_height: String::from("1024"),
            inspector_gs_hz: String::from("180"),
            log_filter: LogFilter::All,
            telemetry_paused: false,
            polling_interval: PollingInterval::Sec1,
            telemetry_in_flight: false,
            pending_sync_in_flight: false,
            vf_curve_in_flight: false,
            vf_curve_request_id: 0,
            logs_in_flight: false,
            busy_action: false,
            profile_detail_request_id: 0,
            quick_profile_request_id: 0,
            three_d_detail_request_id: 0,
            inspector_edit_revision: 0,
            vf_edit_revision: 0,
            clear_tuning_dirty_on_snapshot: false,
            awaiting_post_apply_snapshot: false,
            apply_generation: 0,
            vf_curve_generation: 0,
            forced_snapshot_generation: None,
            forced_snapshot_vf_edit_revision: None,
            pending_profile_apply: None,
            applied,
            staged,
            apply_in_flight: false,
            failed_domains: BTreeSet::new(),
            last_apply_error: None,
            pending_apply_plan: None,
            pending_apply_progress: None,
            pending_profile_persistence: None,
            chart_caches: ChartCaches::default(),
        }
    }

    pub fn title(&self) -> String {
        String::from("nvpanel-rs")
    }

    pub fn theme(&self) -> Theme {
        theme::app_theme()
    }

    pub fn view(&self) -> Element<'_, Message> {
        shell::render_shell(self)
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let interval = if self.should_poll_telemetry() {
            self.polling_interval.duration()
        } else {
            std::time::Duration::from_secs(1)
        };
        time::every(interval).map(|_| Message::Tick)
    }

    pub fn should_poll_telemetry(&self) -> bool {
        !self.telemetry_paused
            && matches!(
                self.active_screen,
                Screen::Overview | Screen::Realtime | Screen::ClocksPower | Screen::FanControl
            )
            && matches!(self.daemon_status, ServiceStatus::Connected)
    }

    pub(crate) fn show_toast(&mut self, level: ToastLevel, message: impl Into<String>) {
        self.toast = Some(ToastState {
            level,
            message: message.into(),
            remaining_ticks: TOAST_AUTO_DISMISS_TICKS,
        });
    }

    pub(crate) fn sync_input_buffers_from_staged(&mut self) {
        self.core_offset_input = self.staged.tuning.core_offset_mhz.to_string();
        self.mem_offset_input = self.staged.tuning.mem_offset_mhz.to_string();
        self.power_limit_input = format!(
            "{:.1}",
            f64::from(self.staged.tuning.power_limit_mw) / 1000.0
        );
        self.temp_limit_input = self.staged.tuning.temp_limit_c.to_string();
    }

    pub(crate) fn active_output(&self) -> Option<&DisplayOutputInfo> {
        self.selected_output
            .as_deref()
            .and_then(|n| self.outputs.iter().find(|o| o.name == n))
            .or_else(|| self.outputs.first())
    }

    pub(crate) fn power_min_mw(&self) -> u32 {
        self.telemetry
            .as_ref()
            .map(|t| t.power_min_mw)
            .filter(|&v| v > 0)
            .unwrap_or(60_000)
    }

    pub(crate) fn power_max_mw(&self) -> u32 {
        self.telemetry
            .as_ref()
            .map(|t| t.power_max_mw)
            .filter(|&v| v > 0)
            .unwrap_or(140_000)
    }

    pub(crate) fn temp_limit_range_c(&self) -> Option<(u32, u32)> {
        let t = self.telemetry.as_ref()?;
        (t.temp_min_limit_c > 0 && t.temp_max_limit_c > t.temp_min_limit_c)
            .then_some((t.temp_min_limit_c, t.temp_max_limit_c))
    }
}

pub(crate) fn parse_start_screen(raw: &str) -> Option<Screen> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "overview" => Some(Screen::Overview),
        "realtime" => Some(Screen::Realtime),
        "clocks" | "clocks_power" => Some(Screen::ClocksPower),
        "vf" | "vf_curve" => Some(Screen::VfCurve),
        "fan" | "fan_control" => Some(Screen::FanControl),
        "resolution" => Some(Screen::Resolution),
        "color" | "desktop_color" => Some(Screen::DesktopColor),
        "3d" | "manage_3d" => Some(Screen::Manage3d),
        "profiles" | "app_profiles" => Some(Screen::AppProfiles),
        "logs" | "daemon_logs" => Some(Screen::DaemonLogs),
        _ => None,
    }
}

pub(crate) fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::staged::{compute_diff, ChangeDomain};
    use crate::state::{BatchApplyOutcome, TimingChoice};
    use crate::views::daemon_logs::build_diagnostics_report;
    use nvpanel_core::{ColorRangeKind, ColorSpaceKind, CoreMode, DisplayModeInfo, FanMode};

    fn sample_telemetry() -> GpuTelemetry {
        GpuTelemetry {
            gpu_index: 0,
            name: String::from("NVIDIA GeForce GTX 1060 6GB"),
            pci_bus_id: String::from("0000:03:00.0"),
            driver_version: String::from("580.196.11"),
            pstate: 0,
            temp_c: 54,
            power_draw_mw: 48_000,
            power_limit_mw: 120_000,
            power_min_mw: 60_000,
            power_max_mw: 140_000,
            power_default_mw: 120_000,
            core_clock_mhz: 1708,
            mem_clock_mhz: 4006,
            core_offset_mhz: 0,
            mem_offset_mhz: 0,
            fan_speeds_percent: vec![42],
            fan_control_policy: FanMode::Auto,
            fan_rpm: vec![],
            temp_limit_c: 83,
            default_temp_limit_c: 83,
            temp_min_limit_c: 60,
            temp_max_limit_c: 92,
            vram_used_mb: 640,
            vram_total_mb: 6144,
            active_profile: String::from("stock"),
            active_lease_count: 0,
            ..Default::default()
        }
    }

    fn sample_app_with_data() -> NvPanelApp {
        let mut app = NvPanelApp::new_headless();
        let telem = sample_telemetry();
        app.daemon_status = ServiceStatus::Connected;
        app.kde_status = ServiceStatus::Connected;
        app.history.push(&telem);
        app.history.push(&telem);
        app.telemetry = Some(telem);
        app.daemon_diagnostics = Some(SystemDiagnostics {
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
        });
        app.kde_diagnostics = Some(KdeDiagnostics {
            kscreen_available: true,
            nvkms_available: true,
            nvkms_abi_status: String::from("matched_580xx"),
            nvkms_driver_version: String::from("580.196.11"),
            session_type: String::from("wayland"),
        });
        app.outputs = vec![DisplayOutputInfo {
            id: 1,
            name: String::from("DP-1"),
            enabled: true,
            connected: true,
            current_mode_id: String::from("2"),
            scale_percent: 100,
            hdr_enabled: false,
            sdr_icc_path: String::new(),
            hdr_icc_path: String::new(),
            color_profile_source: String::from("sRGB"),
            hdr_color_profile_source: String::from("EDID"),
            color_space: ColorSpaceKind::Rgb,
            color_range: ColorRangeKind::Full,
            vibrance: 0,
            modes: vec![DisplayModeInfo {
                id: String::from("2"),
                width: 1920,
                height: 1080,
                refresh_mhz: 180_000,
                is_current: true,
                is_preferred: true,
                is_custom: false,
            }],
        }];
        app.selected_output = Some(String::from("DP-1"));
        app.vf_curve = vec![
            VfPoint {
                index: 0,
                voltage_uv: 650_000,
                base_freq_khz: 1_200_000,
                effective_freq_khz: 1_200_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 1,
                voltage_uv: 950_000,
                base_freq_khz: 1_850_000,
                effective_freq_khz: 1_850_000,
                offset_khz: 0,
            },
        ];
        app.logs = vec![LogRecord {
            ts_ms: 1_700_000_000_000,
            source: String::from("daemon"),
            category: String::from("IPC"),
            message: String::from("nvpanel-daemon pronto"),
        }];
        app
    }

    #[test]
    fn all_10_screens_and_overlays_render_headless() {
        let mut app = sample_app_with_data();
        for screen in Screen::ALL {
            let _ = app.update(Message::SelectScreen(screen));
            let _ = app.view();
        }
        let _ = app.update(Message::ToggleTopMenu(TopMenuKind::Profiles));
        let _ = app.view();
        let _ = app.update(Message::OpenNewProfileModal);
        let _ = app.view();
        let _ = app.update(Message::CloseNewProfileModal);
        app.show_toast(ToastLevel::Success, "OK");
        let _ = app.view();
    }

    #[test]
    fn staged_edits_compute_diff_discard_and_restore_without_dbus() {
        let mut app = sample_app_with_data();
        assert!(compute_diff(&app.applied, &app.staged).is_empty());

        let _ = app.update(Message::CoreOffsetChanged(120));
        let _ = app.update(Message::MemOffsetChanged(300));
        let _ = app.update(Message::PowerLimitWattsChanged(135.0));
        let _ = app.update(Message::VibranceChanged(250));
        let _ = app.update(Message::FanModeSelected(FanMode::Curve));
        assert_eq!(compute_diff(&app.applied, &app.staged).len(), 5);

        let _ = app.update(Message::DiscardStagedChanges);
        assert!(compute_diff(&app.applied, &app.staged).is_empty());

        let _ = app.update(Message::CoreOffsetChanged(90));
        let _ = app.update(Message::RestoreDefaultsStaged);
        assert_eq!(app.staged.tuning.core_offset_mhz, 0);
        assert_eq!(app.staged.color.vibrance, 0);
    }

    #[test]
    fn diagnostics_report_contains_no_forbidden_chars_and_key_fields() {
        let app = sample_app_with_data();
        let report = build_diagnostics_report(&app);
        assert!(report.contains("org.nvpanel.Daemon: Conectado"));
        assert!(report.contains("org.nvpanel.Kde: Conectado"));
        assert!(report.contains("NVIDIA GeForce GTX 1060 6GB"));
        assert!(report.contains("nvpanel-daemon pronto"));
        assert!(!report.contains('\u{2013}'));
        assert!(!report.contains('\u{2014}'));
    }

    #[test]
    fn timing_choice_labels_are_honest() {
        assert_eq!(
            TimingChoice::NativeMatched.to_string(),
            "Native-Matched (EDID)"
        );
        assert_eq!(TimingChoice::ReducedV2.to_string(), "CVT-RB v2 (DisplayID)");
        assert_eq!(TimingChoice::Reduced.to_string(), "CVT-RB v1 (Reduzido)");
        assert_eq!(TimingChoice::Full.to_string(), "CVT Padrao (Full Blanking)");
    }

    #[test]
    fn batch_apply_finished_preserves_pending_display_change_and_handles_failure_honestly() {
        let mut app = sample_app_with_data();
        app.applied.display.selected_mode_id = String::from("1");
        app.staged.display.selected_mode_id = String::from("2");
        app.apply_in_flight = true;

        let epoch = app.daemon_epoch;
        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Err((String::from("Polkit negado"), false)),
        ));
        assert!(!app.apply_in_flight);
        assert_eq!(app.applied.display.selected_mode_id, "1");
        assert!(app
            .toast
            .as_ref()
            .is_some_and(|t| t.level == ToastLevel::Error && t.message.contains("Polkit negado")));

        app.apply_in_flight = true;
        let pending = PendingDisplayChange {
            active: true,
            token: String::from("tok-123"),
            output_name: String::from("DP-1"),
            expires_unix_secs: app.now_unix_secs + 15,
            summary: String::from("1920x1080@180Hz"),
        };
        let outcome = BatchApplyOutcome {
            done: vec![String::from("Modo de Video")],
            pending_display_change: Some(pending.clone()),
        };
        let _ = app.update(Message::BatchApplyFinished(epoch, Ok(outcome)));
        assert!(!app.apply_in_flight);
        assert_eq!(app.applied.display.selected_mode_id, "2");
        assert!(app.pending_change.active);
        assert_eq!(app.pending_change.token, "tok-123");
    }

    #[test]
    fn three_d_global_apply_refuses_silent_sync_without_target_profile() {
        let mut app = sample_app_with_data();
        app.three_d_scope = ThreeDScope::Global;
        let _ = app.update(Message::SetThreeDOption(
            String::from("__GL_THREADED_OPTIMIZATIONS"),
            String::from("1"),
        ));
        let err = validate_batch_apply_plan(&app);
        assert!(err.is_err());

        let _ = app.update(Message::ApplyStagedChanges);
        assert!(!app.apply_in_flight);
        assert!(app.applied.three_d.env_3d.is_empty());
        assert!(app
            .toast
            .as_ref()
            .is_some_and(|t| t.level == ToastLevel::Error));
    }

    #[test]
    fn display_or_color_apply_refuses_missing_selected_output() {
        let mut app = sample_app_with_data();
        app.selected_output = None;
        let _ = app.update(Message::VibranceChanged(200));

        let err = validate_batch_apply_plan(&app);
        assert!(err.is_err());
        let _ = app.update(Message::ApplyStagedChanges);
        assert!(!app.apply_in_flight);
        assert_eq!(app.applied.color.vibrance, 0);
        assert!(app
            .toast
            .as_ref()
            .is_some_and(|t| t.level == ToastLevel::Error));
    }

    #[test]
    fn combine_log_results_reports_partial_and_total_failures_honestly() {
        let both_err = combine_log_results(
            Err(String::from("daemon offline")),
            Err(String::from("kde offline")),
        );
        assert!(both_err.is_err());
        if let Err(msg) = both_err {
            assert!(msg.contains("daemon offline"));
            assert!(msg.contains("kde offline"));
        }

        let partial = combine_log_results(
            Ok(vec![(100, String::from("IPC"), String::from("ok"))]),
            Err(String::from("kde timeout")),
        );
        assert!(partial.is_ok());
        if let Ok(records) = partial {
            assert_eq!(records.len(), 2);
            assert!(records.iter().any(|r| r.source == "kde"
                && r.category == "Aviso"
                && r.message.contains("kde timeout")));
        }
    }

    #[test]
    fn chart_caches_invalidate_on_state_mutations() {
        let mut app = sample_app_with_data();
        let before_color = app.chart_caches.color_gen;
        let before_fan = app.chart_caches.fan_gen;
        let before_vf = app.chart_caches.vf_gen;
        let before_monitor = app.chart_caches.monitor_gen;
        let before_rt = app.chart_caches.realtime_gen;

        let _ = app.update(Message::VibranceChanged(100));
        assert_eq!(app.chart_caches.color_gen, before_color + 1);

        let _ = app.update(Message::FanCurveNodeDragged(0, 40, 35));
        assert_eq!(app.chart_caches.fan_gen, before_fan + 1);

        let _ = app.update(Message::VfPointSelected(0));
        assert_eq!(app.chart_caches.vf_gen, before_vf + 1);

        let _ = app.update(Message::SelectOutput(String::from("DP-1")));
        assert_eq!(app.chart_caches.monitor_gen, before_monitor + 1);

        let _ = app.update(Message::ClearTelemetryHistory);
        assert_eq!(app.chart_caches.realtime_gen, before_rt + 1);
    }

    #[test]
    fn realtime_headless_flow_survives_clear_zero_one_and_multiple_samples() {
        let mut app = sample_app_with_data();
        for (temp, core, power, vram) in [(58, 1750, 62_000, 900), (63, 1810, 88_000, 1400)] {
            let mut t = sample_telemetry();
            t.temp_c = temp;
            t.core_clock_mhz = core;
            t.power_draw_mw = power;
            t.vram_used_mb = vram;
            app.history.push(&t);
        }

        let _ = app.update(Message::SelectScreen(Screen::Realtime));
        assert!(app.history.samples.len() >= 4);
        let _ = app.view();

        let _ = app.update(Message::ClearTelemetryHistory);
        assert!(app.history.samples.is_empty());
        let _ = app.view();

        let mut single = sample_telemetry();
        single.temp_c = 50;
        app.history.push(&single);
        assert_eq!(app.history.samples.len(), 1);
        let _ = app.view();

        let mut second = sample_telemetry();
        second.temp_c = 55;
        second.core_clock_mhz = 1780;
        app.history.push(&second);
        let mut third = sample_telemetry();
        third.temp_c = 61;
        third.core_clock_mhz = 1860;
        app.history.push(&third);
        assert_eq!(app.history.samples.len(), 3);
        let _ = app.view();
    }

    #[test]
    fn select_polling_interval_invalidates_realtime_chart_cache() {
        let mut app = sample_app_with_data();
        let before_rt = app.chart_caches.realtime_gen;

        let _ = app.update(Message::SelectPollingInterval(PollingInterval::Ms500));
        assert_eq!(app.polling_interval, PollingInterval::Ms500);
        assert_eq!(app.chart_caches.realtime_gen, before_rt + 1);
    }

    #[test]
    fn diagnostics_report_includes_bootloader_recovery_guide_once() {
        let app = sample_app_with_data();
        let report = build_diagnostics_report(&app);
        assert_eq!(
            report
                .matches("=== Guia de Recuperacao de Bootloader (nvpanel-rs) ===")
                .count(),
            1
        );
    }

    #[test]
    fn vf_curve_switches_readonly_and_editable_modes_dynamically() {
        let mut app = sample_app_with_data();
        let _ = app.update(Message::SelectScreen(Screen::VfCurve));

        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = false;
        }
        let _ = app.view();
        app.staged.tuning.vf_offsets_khz.insert(1, 26_000);
        let readonly_profile = app.staged.tuning.build_profile("custom", false);
        assert!(readonly_profile.is_ok());
        if let Ok(prof) = readonly_profile {
            assert_eq!(prof.core.mode, CoreMode::NvmlOffset);
            assert!(prof.core.point_offsets_khz.is_empty());
        }

        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        let _ = app.view();
        let editable_profile = app.staged.tuning.build_profile("custom", true);
        assert!(editable_profile.is_ok());
        if let Ok(prof) = editable_profile {
            assert_eq!(prof.core.mode, CoreMode::NvApiVfCurve);
            assert_eq!(prof.core.point_offsets_khz.get(&1), Some(&26_000));
        }
    }

    #[test]
    fn vf_reset_curve_stages_zero_offsets_for_non_zero_hardware_points() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        if let Some(pt) = app.vf_curve.get_mut(1) {
            pt.offset_khz = 26_000;
            pt.effective_freq_khz = pt.base_freq_khz + 26_000;
        }
        assert!(app.applied.tuning.vf_offsets_khz.is_empty());
        assert!(app.staged.tuning.vf_offsets_khz.is_empty());

        let _ = app.update(Message::VfResetCurve);

        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&1), Some(&0));
        assert!(!app.staged.tuning.vf_offsets_khz.contains_key(&0));
        let diff = compute_diff(&app.applied, &app.staged);
        assert!(diff.iter().any(|c| c.domain == ChangeDomain::VfCurve));
    }

    #[test]
    fn failed_vf_error_does_not_cascade_into_fan_control_and_recovers_cleanly() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        // Usuario edita VfCurve com valor invalido (nao monotonico) e tenta aplicar
        let _ = app.update(Message::SelectScreen(Screen::VfCurve));
        let _ = app.update(Message::VfPointDragged(1, -900_000));
        let epoch = app.daemon_epoch;
        let _ = app.update(Message::ApplyStagedChanges);
        assert!(app.apply_in_flight);

        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Err((String::from("curva V/F nao monotonica"), false)),
        ));
        assert!(!app.apply_in_flight);
        assert!(app.last_apply_error.is_some());

        // Agora usuario muda para FanControl sem reiniciar o app, ajusta ventoinha e clica Aplicar.
        // O erro anterior de VfCurve NAO pode vazar no plano nem no GpuProfile enviado ao daemon.
        let _ = app.update(Message::SelectScreen(Screen::FanControl));
        let _ = app.update(Message::FanModeSelected(FanMode::Manual));
        let _ = app.update(Message::ManualFanSpeedChanged(65));

        let plan = validate_batch_apply_plan(&app)
            .expect("plano de FanControl nao pode falhar por erro residual de VfCurve")
            .expect("plano de FanControl deve existir");
        assert!(
            !plan.need_vf,
            "erro anterior de VfCurve nao pode disparar ApplyVfCurve a partir de FanControl"
        );
        let prof = plan
            .profile_opt
            .expect("profile_opt deve ser gerado para FanControl");
        assert_eq!(prof.core.mode, CoreMode::NvmlOffset);
        assert!(prof.core.point_offsets_khz.is_empty());
        assert_eq!(prof.fan.mode, FanMode::Manual);
        assert_eq!(prof.fan.speed_percent, 65);
    }

    #[test]
    fn quick_profile_with_env_3d_does_not_poison_global_three_d_applies() {
        let mut app = sample_app_with_data();
        app.three_d_scope = ThreeDScope::Global;
        let _ = app.update(Message::SelectScreen(Screen::FanControl));

        let mut prof = GpuProfile::stock_default();
        prof.name = String::from("jogo_dxvk");
        prof.fan.mode = FanMode::Manual;
        prof.fan.speed_percent = 70;
        prof.env_3d
            .insert(String::from("DXVK_FRAME_RATE"), String::from("144"));

        let epoch = app.daemon_epoch;
        let _ = app.update(Message::QuickProfileSelected(prof.name.clone()));
        let _ = app.update(Message::QuickProfileLoaded(
            epoch,
            app.quick_profile_request_id,
            Ok(Box::new(prof)),
        ));

        assert!(
            app.staged.three_d.env_3d.is_empty(),
            "QuickProfileLoaded nao pode sujar staged.three_d"
        );
        let plan = validate_batch_apply_plan(&app)
            .expect("THREE_D_GLOBAL_ERROR nao pode bloquear aplicacao de perfil/fan");
        assert!(plan.is_some());
    }

    #[test]
    fn concurrent_edit_during_apply_in_flight_is_not_clobbered_as_applied() {
        let mut app = sample_app_with_data();
        let _ = app.update(Message::SelectScreen(Screen::ClocksPower));
        let _ = app.update(Message::CoreOffsetChanged(100));
        let epoch = app.daemon_epoch;
        let _ = app.update(Message::ApplyStagedChanges);
        assert!(app.apply_in_flight);

        // Enquanto o Polkit esta aberto, usuario move slider para +180 MHz
        let _ = app.update(Message::CoreOffsetChanged(180));
        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Ok(BatchApplyOutcome {
                done: vec![String::from("Tuning")],
                pending_display_change: None,
            }),
        ));

        assert_eq!(app.applied.tuning.core_offset_mhz, 100);
        assert_eq!(app.staged.tuning.core_offset_mhz, 180);
        assert!(!compute_diff(&app.applied, &app.staged).is_empty());
    }

    #[test]
    fn daemon_snapshot_after_fan_apply_preserves_custom_fan_curve_and_active_vf() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        let _ = app.update(Message::SelectScreen(Screen::FanControl));
        let _ = app.update(Message::FanModeSelected(FanMode::Curve));
        let _ = app.update(Message::FanCurveNodeDragged(0, 40, 45));
        app.applied.tuning.vf_offsets_khz.insert(1, -25_000);
        app.staged.tuning.vf_offsets_khz.insert(1, -25_000);

        let epoch = app.daemon_epoch;
        let _ = app.update(Message::ApplyStagedChanges);
        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Ok(BatchApplyOutcome {
                done: vec![String::from("Tuning")],
                pending_display_change: None,
            }),
        ));

        let mut tel = sample_telemetry();
        tel.fan_control_policy = FanMode::Curve;
        tel.active_fan_curve = app.applied.tuning.fan_curve.clone();
        let snap = crate::ipc::DaemonSnapshot {
            telemetry: tel,
            diagnostics: app.daemon_diagnostics.clone().unwrap(),
            profiles: Vec::new(),
            boot_profile: GpuProfile::stock_default(),
            leases: Vec::new(),
        };
        let _ = app.update(Message::DaemonSnapshotLoaded(
            epoch,
            app.apply_generation,
            Ok(Box::new(snap)),
        ));

        assert_eq!(app.applied.tuning.fan_curve.points[0].speed_percent, 45);
        assert_eq!(app.staged.tuning.fan_curve.points[0].speed_percent, 45);
        assert_eq!(app.applied.tuning.vf_offsets_khz.get(&1), Some(&-25_000));
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&1), Some(&-25_000));
    }

    #[test]
    fn batch_apply_does_not_schedule_duplicate_vf_write_when_profile_already_includes_vf() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }

        let _ = app.update(Message::SelectScreen(Screen::VfCurve));
        let _ = app.update(Message::CoreOffsetChanged(0));
        let _ = app.update(Message::FanModeSelected(FanMode::Manual));
        let _ = app.update(Message::ManualFanSpeedChanged(60));
        let _ = app.update(Message::VfPointDragged(1, 25_000));

        let plan = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert!(plan.profile_opt.is_some());
        assert!(
            !plan.has_separate_vf_apply(),
            "quando ApplyProfile ja envia NvApiVfCurve, nao deve chamar ApplyVfCurve duplicado em seguida"
        );
    }

    #[test]
    fn nvml_profile_with_empty_vf_map_does_not_schedule_a_second_reset() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        app.applied.tuning.core_offset_mhz = 100;
        app.applied.tuning.vf_offsets_khz.insert(30, -25_000);
        app.staged.tuning.core_offset_mhz = 50;
        app.staged.tuning.vf_offsets_khz.clear();

        let plan = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert!(plan.need_tuning);
        assert!(plan.need_vf);
        assert_eq!(
            plan.profile_opt.as_ref().unwrap().core.mode,
            CoreMode::NvmlOffset
        );
        assert!(plan.vf_offsets.is_empty());
        assert!(!plan.has_separate_vf_apply());
    }

    #[test]
    fn vf_curve_loaded_syncs_hardware_offsets_and_flatten_900mv_enforces_monotonicity() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        let curve = vec![
            VfPoint {
                index: 44,
                voltage_uv: 893_750,
                base_freq_khz: 1_670_500,
                effective_freq_khz: 1_720_500,
                offset_khz: 50_000,
            },
            VfPoint {
                index: 45,
                voltage_uv: 900_000,
                base_freq_khz: 1_683_000,
                effective_freq_khz: 1_683_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 46,
                voltage_uv: 912_500,
                base_freq_khz: 1_708_500,
                effective_freq_khz: 1_708_500,
                offset_khz: 0,
            },
        ];
        let epoch = app.daemon_epoch;
        let _ = app.update(Message::VfCurveLoaded(epoch, Ok(curve)));

        assert_eq!(app.applied.tuning.vf_offsets_khz.get(&44), Some(&50_000));
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&44), Some(&50_000));

        // Simula CoreOffset ativo + Achatar a partir de 900 mV
        let _ = app.update(Message::CoreOffsetChanged(210));
        let _ = app.update(Message::VfFlattenFrom900Mv);
        assert_eq!(app.staged.tuning.core_offset_mhz, 0);

        let eff_44 =
            crate::widgets::effective_vf_khz(&app.vf_curve[0], &app.staged.tuning.vf_offsets_khz);
        let eff_45 =
            crate::widgets::effective_vf_khz(&app.vf_curve[1], &app.staged.tuning.vf_offsets_khz);
        let eff_46 =
            crate::widgets::effective_vf_khz(&app.vf_curve[2], &app.staged.tuning.vf_offsets_khz);
        assert!(eff_45 >= eff_44, "idx 45 ({eff_45}) < idx 44 ({eff_44})");
        assert!(eff_46 >= eff_45, "idx 46 ({eff_46}) < idx 45 ({eff_45})");

        // Passo exato Pascal 12.5 MHz (12_500 kHz)
        let _ = app.update(Message::VfPointSelected(1));
        let before_45 =
            crate::widgets::effective_vf_khz(&app.vf_curve[1], &app.staged.tuning.vf_offsets_khz);
        let _ = app.update(Message::VfPointStepDeltaKhz(12_500));
        let after_45 =
            crate::widgets::effective_vf_khz(&app.vf_curve[1], &app.staged.tuning.vf_offsets_khz);
        assert_eq!(after_45 - before_45, 12_500);

        let _ = app.update(Message::VfShiftAllKhz(-12_500));
        let shifted_45 =
            crate::widgets::effective_vf_khz(&app.vf_curve[1], &app.staged.tuning.vf_offsets_khz);
        assert_eq!(shifted_45, before_45);
    }

    #[test]
    fn consecutive_fan_applies_and_critical_temp_bounds_never_panic_or_violate_validate() {
        let mut app = sample_app_with_data();
        let _ = app.update(Message::SelectScreen(Screen::FanControl));

        // 1. Ponto ultimo em 90C + FanCriticalTempChanged(83) nao pode entrar em panico nem violar validate
        app.staged.tuning.fan_mode = FanMode::Curve;
        app.staged
            .tuning
            .fan_curve
            .points
            .last_mut()
            .unwrap()
            .temp_c = 90;
        let _ = app.update(Message::FanCriticalTempChanged(83));
        assert!(app.staged.tuning.fan_curve.critical_temp_c > 90);
        assert!(app.staged.tuning.fan_curve.validate().is_ok());

        // 2. Ponto ultimo em 96C (>95C) + FanCriticalTempChanged(83) nao pode entrar em panico no clamp
        app.staged
            .tuning
            .fan_curve
            .points
            .last_mut()
            .unwrap()
            .temp_c = 96;
        let _ = app.update(Message::FanCriticalTempChanged(83));
        assert!(app.staged.tuning.fan_curve.critical_temp_c > 96);

        // 3. Troca Manual(ZeroRpm=true) -> Curve limpa zero_rpm
        let _ = app.update(Message::FanModeSelected(FanMode::Manual));
        let _ = app.update(Message::ToggleZeroRpm(true));
        assert!(app.staged.tuning.zero_rpm);
        let _ = app.update(Message::FanModeSelected(FanMode::Curve));
        assert!(!app.staged.tuning.zero_rpm);

        // 4. Tres aplicacoes consecutivas com DaemonSnapshotLoaded intermediario
        app.staged.tuning.fan_curve = nvpanel_core::FanCurveConfig::default();
        for (idx, speed) in [(0usize, 44u8), (0usize, 52u8), (1usize, 66u8)] {
            let _ = app.update(Message::FanCurveNodeDragged(
                idx,
                40 + (idx as u8) * 15,
                speed,
            ));
            let plan = validate_batch_apply_plan(&app).unwrap().unwrap();
            let sent_curve = plan.profile_opt.as_ref().unwrap().fan_curve.clone();
            let epoch = app.daemon_epoch;
            let _ = app.update(Message::ApplyStagedChanges);
            let _ = app.update(Message::BatchApplyFinished(
                epoch,
                Ok(BatchApplyOutcome {
                    done: vec![String::from("Tuning")],
                    pending_display_change: None,
                }),
            ));
            let mut tel = sample_telemetry();
            tel.fan_control_policy = FanMode::Curve;
            tel.active_fan_curve = sent_curve.clone();
            let snap = crate::ipc::DaemonSnapshot {
                telemetry: tel,
                diagnostics: app.daemon_diagnostics.clone().unwrap(),
                profiles: Vec::new(),
                boot_profile: GpuProfile::stock_default(),
                leases: Vec::new(),
            };
            let _ = app.update(Message::DaemonSnapshotLoaded(
                epoch,
                app.apply_generation,
                Ok(Box::new(snap)),
            ));
            assert_eq!(app.applied.tuning.fan_curve, sent_curve);
            assert_eq!(app.staged.tuning.fan_curve, sent_curve);
        }
    }

    #[test]
    fn temp_limit_and_saved_profile_boot_persistence_sync_correctly() {
        // 1. Race de inicializacao: VfCurveLoaded com +210MHz chega ANTES de DaemonSnapshotLoaded(core_offset=+210)
        let mut boot_app = NvPanelApp::new_headless();
        boot_app.daemon_status = ServiceStatus::Connected;
        let epoch = boot_app.daemon_epoch;
        let curve = vec![VfPoint {
            index: 45,
            voltage_uv: 900_000,
            base_freq_khz: 1_683_000,
            effective_freq_khz: 1_893_000,
            offset_khz: 210_000,
        }];
        let _ = boot_app.update(Message::VfCurveLoaded(epoch, Ok(curve)));
        let mut tel_oc = sample_telemetry();
        tel_oc.core_offset_mhz = 210;
        let snap_oc = crate::ipc::DaemonSnapshot {
            telemetry: tel_oc,
            diagnostics: SystemDiagnostics {
                nvml_available: true,
                nvapi_available: true,
                vf_write_validated: true,
                locked_clocks_supported: false,
                vf_clock_divisor: 2,
                nvkms_device_accessible: true,
                drm_modeset: true,
                drm_fbdev: true,
                safe_mode_active: false,
                safe_mode_reason: String::new(),
                daemon_version: String::from("0.1.0"),
            },
            profiles: vec![String::from("overclock")],
            boot_profile: GpuProfile::stock_default(),
            leases: Vec::new(),
        };
        let _ = boot_app.update(Message::DaemonSnapshotLoaded(
            epoch,
            boot_app.apply_generation,
            Ok(Box::new(snap_oc)),
        ));
        assert!(
            boot_app.applied.tuning.vf_offsets_khz.is_empty(),
            "core_offset_mhz != 0 no daemon deve manter vf_offsets_khz vazio mesmo se VfCurveLoaded chegou antes"
        );
        assert!(boot_app.staged.tuning.vf_offsets_khz.is_empty());

        // 2. TempLimitChanged aparece no diff e gera profile_opt com temp_limit_c=85
        let mut app = sample_app_with_data();
        app.saved_profiles = vec![String::from("overclock")];
        app.applied.tuning.profile_name = String::from("overclock");
        app.applied.tuning.persist_boot = true;
        app.staged.tuning.profile_name = String::from("overclock");
        app.staged.tuning.persist_boot = true;

        let _ = app.update(Message::SelectScreen(Screen::ClocksPower));
        let _ = app.update(Message::TempLimitChanged(85));
        let diff = compute_diff(&app.applied, &app.staged);
        assert!(
            diff.iter()
                .any(|c| c.label == "Temp Limit" && c.to == "85 C"),
            "TempLimitChanged deve gerar StagedChange visivel: {diff:?}"
        );
        let plan = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert_eq!(plan.profile_opt.as_ref().unwrap().temp_limit_c, 85);
        assert!(plan.save_profile_to_disk);
        assert!(plan.update_boot_profile);

        // 3. Apenas Curva V/F modificada em perfil salvo com persist_boot=true deve manter
        // separate_vf_apply + atualizar TOML do perfil e boot.toml.
        let mut vf_app = sample_app_with_data();
        if let Some(diag) = vf_app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        vf_app.saved_profiles = vec![String::from("overclock")];
        vf_app.applied.tuning.profile_name = String::from("overclock");
        vf_app.applied.tuning.persist_boot = true;
        vf_app.staged.tuning.profile_name = String::from("overclock");
        vf_app.staged.tuning.persist_boot = true;
        let _ = vf_app.update(Message::SelectScreen(Screen::VfCurve));
        let _ = vf_app.update(Message::VfPointDragged(0, -50_000));
        let vf_plan = validate_batch_apply_plan(&vf_app).unwrap().unwrap();
        assert!(vf_plan.has_separate_vf_apply());
        assert!(vf_plan.profile_opt.is_some());
        assert!(vf_plan.save_profile_to_disk);
        assert!(vf_plan.update_boot_profile);
    }

    #[test]
    fn quick_profile_switching_syncs_all_screens_isolates_inspector_and_switches_stock() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        app.saved_profiles = vec![String::from("perfil_a"), String::from("perfil_b")];

        // Abre inspetor em AppProfiles para 'perfil_a' com gamescope custom
        let _ = app.update(Message::SelectScreen(Screen::AppProfiles));
        let mut prof_a = GpuProfile::stock_default();
        prof_a.name = String::from("perfil_a");
        prof_a.gamescope.width = 1600;
        prof_a.gamescope.height = 900;
        prof_a.gamescope.refresh_hz = 144;
        let _ = app.update(Message::SelectProfile(String::from("perfil_a")));
        let _ = app.update(Message::ProfileDetailLoaded(
            app.daemon_epoch,
            app.profile_detail_request_id,
            None,
            Ok(Box::new(prof_a)),
        ));
        assert_eq!(app.inspector_gs_width, "1600");

        // Inspecionar 'perfil_b' (gamescope.width=0) deve limpar inspector_gs_* para defaults
        let mut prof_b = GpuProfile::stock_default();
        prof_b.name = String::from("perfil_b");
        prof_b.core.mode = CoreMode::NvApiVfCurve;
        prof_b.core.point_offsets_khz.insert(45, -50_000);
        prof_b.power_limit_mw = 132_000;
        prof_b.temp_limit_c = 84;
        prof_b.fan.mode = FanMode::Curve;
        prof_b.fan_curve.points[0].speed_percent = 38;
        prof_b.fan_update_interval_ms = 500;
        let _ = app.update(Message::SelectProfile(String::from("perfil_b")));
        let _ = app.update(Message::ProfileDetailLoaded(
            app.daemon_epoch,
            app.profile_detail_request_id,
            None,
            Ok(Box::new(prof_b.clone())),
        ));
        assert_eq!(app.inspector_gs_width, "1280");
        assert_eq!(app.inspector_gs_height, "1024");
        assert_eq!(app.inspector_gs_hz, "180");

        // Trocar QuickProfile enquanto estiver na tela VfCurve deve carregar todos os
        // parametros de 'perfil_b' no staged.tuning sem depender de ClocksPower estar ativa,
        // e sem sobrescrever selected_profile_name para o inspetor de AppProfiles.
        let _ = app.update(Message::SelectProfile(String::from("perfil_a")));
        let _ = app.update(Message::SelectScreen(Screen::VfCurve));
        let _ = app.update(Message::QuickProfileSelected(String::from("perfil_b")));
        let _ = app.update(Message::QuickProfileLoaded(
            app.daemon_epoch,
            app.quick_profile_request_id,
            Ok(Box::new(prof_b.clone())),
        ));
        assert_eq!(app.staged.tuning.profile_name, "perfil_b");
        assert_eq!(app.staged.tuning.power_limit_mw, 132_000);
        assert_eq!(app.staged.tuning.temp_limit_c, 84);
        assert_eq!(app.staged.tuning.fan_curve.points[0].speed_percent, 38);
        assert_eq!(app.staged.tuning.fan_update_interval_ms, 500);
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&45), Some(&-50_000));
        assert_eq!(app.selected_profile_name.as_deref(), Some("perfil_a"));

        // Aplicar e alternar explicitamente 'perfil_b' -> 'stock' deve gerar plano com 'stock'
        app.applied = app.staged.clone();
        let _ = app.update(Message::QuickProfileSelected(String::from("stock")));
        assert_eq!(app.staged.tuning.profile_name, "stock");
        let plan_stock = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert_eq!(plan_stock.profile_opt.as_ref().unwrap().name, "stock");
        assert!(!plan_stock.save_profile_to_disk);
    }

    #[test]
    fn selecting_stock_invalidates_pending_quick_profile_load() {
        let mut app = sample_app_with_data();
        let epoch = app.daemon_epoch;
        let mut named = GpuProfile::stock_default();
        named.name = String::from("gaming");
        named.core.offset_mhz = 125;

        let _ = app.update(Message::QuickProfileSelected(String::from("gaming")));
        let stale_request_id = app.quick_profile_request_id;
        let _ = app.update(Message::QuickProfileSelected(String::from("stock")));
        assert_ne!(app.quick_profile_request_id, stale_request_id);

        let _ = app.update(Message::QuickProfileLoaded(
            epoch,
            stale_request_id,
            Ok(Box::new(named)),
        ));
        assert_eq!(app.staged.tuning.profile_name, "stock");
        assert_eq!(app.staged.tuning.core_offset_mhz, 0);
    }

    #[test]
    fn profile_applied_finished_three_d_isolation_and_delete_cleanup() {
        let mut app = sample_app_with_data();
        app.saved_profiles = vec![String::from("jogo_a"), String::from("jogo_b")];

        // 1. Manage3d(Program) carrega env_3d sem poluir inspetor de AppProfiles nem staged.tuning
        let _ = app.update(Message::SelectScreen(Screen::Manage3d));
        let _ = app.update(Message::SelectThreeDScope(ThreeDScope::Program));
        let _ = app.update(Message::SelectThreeDProgram(String::from("jogo_a")));
        let mut p_3d = GpuProfile::stock_default();
        p_3d.name = String::from("jogo_a");
        p_3d.core.offset_mhz = 150;
        p_3d.env_3d
            .insert(String::from("DXVK_FRAME_RATE"), String::from("120"));
        let _ = app.update(Message::ThreeDProgramLoaded(
            app.daemon_epoch,
            app.three_d_detail_request_id,
            Ok(Box::new(p_3d.clone())),
        ));
        assert_eq!(
            app.staged.three_d.env_3d.get("DXVK_FRAME_RATE"),
            Some(&String::from("120"))
        );
        assert!(app.selected_profile_detail.is_none());
        assert_eq!(app.staged.tuning.core_offset_mhz, 0);

        // 2. ProfileAppliedFinished limpa failed_domains e forca sincronizacao no proximo snapshot
        app.failed_domains.insert(ChangeDomain::Tuning);
        app.staged.tuning.core_offset_mhz = 99;
        app.staged.tuning.vf_offsets_khz.insert(45, -25_000);
        let _ = app.update(Message::ProfileAppliedFinished(
            app.daemon_epoch,
            String::from("Perfil 'jogo_b' aplicado."),
            Ok(()),
        ));
        assert!(app.failed_domains.is_empty());
        assert!(!app.clear_tuning_dirty_on_snapshot);
        assert!(app.staged.tuning.vf_offsets_khz.is_empty());
        let force_capture = app.staged.tuning.clone();
        app.staged.tuning.core_offset_mhz = 77;

        let mut tel_b = sample_telemetry();
        tel_b.active_profile = String::from("jogo_b");
        tel_b.core_offset_mhz = 120;
        tel_b.temp_limit_c = 84;
        let snap_b = crate::ipc::DaemonSnapshot {
            telemetry: tel_b,
            diagnostics: app.daemon_diagnostics.clone().unwrap(),
            profiles: app.saved_profiles.clone(),
            boot_profile: GpuProfile::stock_default(),
            leases: Vec::new(),
        };
        let force_profile_name = force_capture.profile_name.clone();
        let force_temp_limit = force_capture.temp_limit_c;
        let _ = app.update(Message::ForcedDaemonSnapshotLoaded(
            app.daemon_epoch,
            force_capture,
            Ok(Box::new(snap_b)),
        ));
        assert_eq!(app.applied.tuning.profile_name, "jogo_b");
        assert_eq!(app.staged.tuning.profile_name, force_profile_name);
        assert_eq!(app.applied.tuning.core_offset_mhz, 120);
        assert_eq!(app.staged.tuning.core_offset_mhz, 77);
        assert_eq!(app.staged.tuning.temp_limit_c, force_temp_limit);

        // 3. Excluir 'jogo_a' limpa selecao de ThreeD e staged.tuning se coincidirem
        app.staged.tuning.profile_name = String::from("jogo_a");
        app.selected_profile_name = Some(String::from("jogo_a"));
        app.selected_profile_detail = Some(p_3d.clone());
        app.selected_profile_baseline = Some(p_3d.clone());
        app.selected_three_d_program = Some(String::from("jogo_a"));
        app.three_d_program_detail = Some(p_3d);
        let _ = app.update(Message::ConfirmDeleteProfile(String::from("jogo_a")));
        assert_eq!(app.selected_three_d_program.as_deref(), Some("jogo_a"));
        assert_eq!(app.staged.tuning.profile_name, "jogo_a");
        let _ = app.update(Message::ProfileMutationFinished {
            epoch: app.daemon_epoch,
            ok_msg: String::from("Perfil 'jogo_a' removido."),
            refresh_selected: false,
            expected_inspector_rev: None,
            deleted_profile: Some(String::from("jogo_a")),
            res: Err(String::from("falha de persistencia")),
        });
        assert_eq!(app.selected_three_d_program.as_deref(), Some("jogo_a"));
        assert_eq!(app.staged.tuning.profile_name, "jogo_a");

        let _ = app.update(Message::ConfirmDeleteProfile(String::from("jogo_a")));
        let _ = app.update(Message::ProfileMutationFinished {
            epoch: app.daemon_epoch,
            ok_msg: String::from("Perfil 'jogo_a' removido."),
            refresh_selected: false,
            expected_inspector_rev: None,
            deleted_profile: Some(String::from("jogo_a")),
            res: Ok(()),
        });
        assert!(app.selected_three_d_program.is_none());
        assert!(app.selected_profile_name.is_none());
        assert!(app.selected_profile_detail.is_none());
        assert!(app.three_d_program_detail.is_none());
        assert_eq!(app.staged.tuning.profile_name, "custom");
    }

    #[test]
    fn vf_flatten_after_active_nvml_offset_preserves_zeroed_chart_even_after_failed_apply_and_resets_on_discard(
    ) {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        if let Some(tel) = app.telemetry.as_mut() {
            tel.core_offset_mhz = 50;
        }
        app.applied.tuning.core_offset_mhz = 50;
        app.staged.tuning.core_offset_mhz = 50;
        app.core_offset_input = String::from("50");

        let hw_curve_50mhz = vec![
            VfPoint {
                index: 44,
                voltage_uv: 893_750,
                base_freq_khz: 1_658_500,
                effective_freq_khz: 1_708_500,
                offset_khz: 50_000,
            },
            VfPoint {
                index: 45,
                voltage_uv: 900_000,
                base_freq_khz: 1_683_500,
                effective_freq_khz: 1_733_500,
                offset_khz: 50_000,
            },
            VfPoint {
                index: 46,
                voltage_uv: 912_500,
                base_freq_khz: 1_708_500,
                effective_freq_khz: 1_758_500,
                offset_khz: 50_000,
            },
        ];
        let epoch = app.daemon_epoch;
        let _ = app.update(Message::VfCurveLoaded(epoch, Ok(hw_curve_50mhz.clone())));
        assert_eq!(app.vf_curve[0].offset_khz, 50_000);

        // Usuario clica "Achatar a partir de 900 mV" com +50 MHz NVML ativo:
        // o +50 MHz global e incorporado nos pontos da curva e o offset NVML e zerado.
        let _ = app.update(Message::VfFlattenFrom900Mv);
        assert_eq!(app.staged.tuning.core_offset_mhz, 0);
        assert_eq!(app.vf_curve[0].offset_khz, 0);
        assert_eq!(app.vf_curve[0].effective_freq_khz, 1_658_500);
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&44), Some(&50_000));
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&45), Some(&50_000));
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&46), Some(&25_000));
        assert_eq!(
            crate::widgets::effective_vf_khz(&app.vf_curve[0], &app.staged.tuning.vf_offsets_khz),
            1_708_500
        );

        // Aplicar falha e dispara recarga da curva real do hardware (+50 MHz ainda ativo no daemon)
        let _ = app.update(Message::ApplyStagedChanges);
        assert!(app.apply_in_flight);
        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Err((String::from("erro simulado"), false)),
        ));
        assert!(!app.apply_in_flight);
        assert!(app.vf_curve_in_flight);

        let _ = app.update(Message::VfCurveLoaded(epoch, Ok(hw_curve_50mhz.clone())));
        assert!(!app.vf_curve_in_flight);
        assert_eq!(app.staged.tuning.core_offset_mhz, 0);
        assert_eq!(
            app.vf_curve[0].offset_khz, 0,
            "grafico V/F nao pode exibir +50 MHz residual enquanto staged.core_offset_mhz == 0"
        );
        assert_eq!(app.vf_curve[0].effective_freq_khz, 1_658_500);
        assert_eq!(
            crate::widgets::effective_vf_khz(&app.vf_curve[0], &app.staged.tuning.vf_offsets_khz),
            1_708_500
        );
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&44), Some(&50_000));
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&45), Some(&50_000));
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&46), Some(&25_000));

        // DiscardFailedDomains reverte para +50 MHz e solicita recarga da curva V/F real
        let _ = app.update(Message::DiscardFailedDomains);
        assert_eq!(app.staged.tuning.core_offset_mhz, 50);
        assert!(app.staged.tuning.vf_offsets_khz.is_empty());
        assert!(app.vf_active_cap.is_none());
        assert!(
            app.vf_curve_in_flight,
            "DiscardFailedDomains deve solicitar recarga da curva V/F quando applied.core_offset_mhz != 0"
        );
        let _ = app.update(Message::VfCurveLoaded(epoch, Ok(hw_curve_50mhz.clone())));
        assert_eq!(app.vf_curve[0].offset_khz, 50_000);
        assert_eq!(app.vf_curve[0].effective_freq_khz, 1_708_500);

        // Novo achatamento seguido de DiscardStagedChanges tambem deve restaurar +50 MHz reais
        let _ = app.update(Message::VfFlattenFrom900Mv);
        assert_eq!(app.staged.tuning.core_offset_mhz, 0);
        assert_eq!(app.vf_curve[0].offset_khz, 0);

        let _ = app.update(Message::DiscardStagedChanges);
        assert_eq!(app.staged.tuning.core_offset_mhz, 50);
        assert!(app.staged.tuning.vf_offsets_khz.is_empty());
        assert!(app.vf_active_cap.is_none());
        assert!(
            app.vf_curve_in_flight,
            "DiscardStagedChanges deve solicitar recarga da curva V/F quando applied.core_offset_mhz != 0"
        );
        let _ = app.update(Message::VfCurveLoaded(epoch, Ok(hw_curve_50mhz)));
        assert_eq!(app.vf_curve[0].offset_khz, 50_000);
        assert_eq!(app.vf_curve[0].effective_freq_khz, 1_708_500);
    }

    #[test]
    fn u1_batch_apply_failure_on_vf_curve_records_all_attempted_domains_and_discards_cleanly() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        if let Some(tel) = app.telemetry.as_mut() {
            tel.core_offset_mhz = 50;
        }
        app.applied.tuning.core_offset_mhz = 50;
        app.staged.tuning.core_offset_mhz = 50;
        app.core_offset_input = String::from("50");

        let _ = app.update(Message::SelectScreen(Screen::VfCurve));
        let _ = app.update(Message::VfPointDragged(1, -25_000));
        assert_eq!(app.staged.tuning.core_offset_mhz, 0);
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&1), Some(&-25_000));

        let epoch = app.daemon_epoch;
        let _ = app.update(Message::ApplyStagedChanges);
        assert!(app.apply_in_flight);

        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Err((String::from("falha simulada na curva V/F"), false)),
        ));
        assert!(!app.apply_in_flight);
        assert!(app.failed_domains.contains(&ChangeDomain::Tuning));
        assert!(app.failed_domains.contains(&ChangeDomain::VfCurve));

        let _ = app.update(Message::DiscardFailedDomains);
        assert_eq!(app.staged.tuning.core_offset_mhz, 50);
        assert!(app.staged.tuning.vf_offsets_khz.is_empty());
        assert!(app.failed_domains.is_empty());
    }

    #[test]
    fn u2_boot_persistence_actions_and_three_d_disk_merge_rules() {
        // (a) save_profile_to_disk=true + update_boot_profile=true + persist_boot=false
        // deve salvar o perfil E resetar boot profile para stock.
        let reset_actions = boot_profile_persistence_actions(true, true, false);
        assert!(reset_actions.need_disk_profile());
        assert!(reset_actions.save_profile);
        assert!(!reset_actions.set_boot_to_profile);
        assert!(reset_actions.reset_boot_to_stock);

        let persist_actions = boot_profile_persistence_actions(true, true, true);
        assert!(persist_actions.need_disk_profile());
        assert!(persist_actions.save_profile);
        assert!(persist_actions.set_boot_to_profile);
        assert!(!persist_actions.reset_boot_to_stock);

        // (b) Tuning + env_3d para o mesmo perfil X mescla em um unico disk_prof e pula segundo save.
        let mut prof_x = GpuProfile::stock_default();
        prof_x.name = String::from("jogo_x");
        prof_x.core.offset_mhz = 120;

        let mut existing_x = GpuProfile::stock_default();
        existing_x.name = String::from("jogo_x");
        existing_x.process_name = String::from("game_x.exe");
        existing_x.auto_switch = true;
        existing_x
            .env_3d
            .insert(String::from("OLD_VAR"), String::from("1"));

        let mut three_d_x = GpuProfile::stock_default();
        three_d_x.name = String::from("jogo_x");
        three_d_x
            .env_3d
            .insert(String::from("DXVK_FRAME_RATE"), String::from("144"));

        let (merged_x, skip_second_save) =
            merge_disk_profile_for_save(&prof_x, Some(&existing_x), Some(&three_d_x), true);
        assert!(skip_second_save);
        assert_eq!(merged_x.core.offset_mhz, 120);
        assert_eq!(merged_x.process_name, "game_x.exe");
        assert!(merged_x.auto_switch);
        assert_eq!(merged_x.env_3d, three_d_x.env_3d);

        // (c) 3D para perfil Y diferente de X mantem ambos separados e recarga 3D preserva tuning de Y.
        let mut three_d_y = GpuProfile::stock_default();
        three_d_y.name = String::from("jogo_y");
        three_d_y
            .env_3d
            .insert(String::from("__GL_SYNC_TO_VBLANK"), String::from("0"));

        let (unmerged_x, skip_y) =
            merge_disk_profile_for_save(&prof_x, Some(&existing_x), Some(&three_d_y), true);
        assert!(!skip_y);
        assert_eq!(unmerged_x.env_3d, existing_x.env_3d);

        let mut existing_y = GpuProfile::stock_default();
        existing_y.name = String::from("jogo_y");
        existing_y.core.offset_mhz = 165;
        existing_y.mem_offset_mhz = 400;
        let merged_y = merge_three_d_only(&three_d_y, Some(existing_y));
        assert_eq!(merged_y.core.offset_mhz, 165);
        assert_eq!(merged_y.mem_offset_mhz, 400);
        assert_eq!(merged_y.env_3d, three_d_y.env_3d);

        let fallback_y = merge_three_d_only(&three_d_y, None);
        assert_eq!(fallback_y.env_3d, three_d_y.env_3d);
    }

    #[test]
    fn failed_profile_persistence_remains_applyable_after_hardware_snapshot_sync() {
        let mut app = sample_app_with_data();
        app.active_screen = Screen::ClocksPower;
        app.saved_profiles = vec![String::from("gaming")];
        app.applied.tuning.profile_name = String::from("gaming");
        app.staged.tuning.profile_name = String::from("gaming");
        app.staged.tuning.persist_boot = true;
        app.staged.tuning.core_offset_mhz = 100;

        let planned = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert!(planned.save_profile_to_disk);
        assert!(planned.update_boot_profile);

        let epoch = app.daemon_epoch;
        let _ = app.update(Message::ApplyStagedChanges);
        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Err((String::from("boot-profile save failed"), true)),
        ));

        let retry = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert!(!retry.need_tuning);
        assert!(retry.save_profile_to_disk);
        assert!(retry.update_boot_profile);
        assert!(retry.attempted_domains.is_empty());
        assert_eq!(retry.profile_opt.as_ref().unwrap().name, "gaming");
    }

    #[test]
    fn vf_curve_refresh_started_before_apply_is_ignored_in_favor_of_fresh_read() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        let epoch = app.daemon_epoch;
        app.active_screen = Screen::FanControl;
        let _ = app.fetch_vf_curve_task();
        let stale_request_id = app.vf_curve_request_id;
        let prior_curve = app.vf_curve.clone();
        assert!(app.vf_curve_in_flight);

        let _ = app.update(Message::FanModeSelected(FanMode::Manual));
        let _ = app.update(Message::ManualFanSpeedChanged(60));
        let _ = app.update(Message::ApplyStagedChanges);
        assert!(!app.vf_curve_in_flight);
        assert_ne!(app.vf_curve_request_id, stale_request_id);

        let stale_curve = vec![VfPoint {
            index: 1,
            voltage_uv: 950_000,
            base_freq_khz: 1_850_000,
            effective_freq_khz: 1_800_000,
            offset_khz: -50_000,
        }];
        let _ = app.update(Message::VfCurveLoadedRequest(
            epoch,
            stale_request_id,
            Ok(stale_curve),
        ));
        assert_eq!(app.vf_curve, prior_curve);

        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Ok(BatchApplyOutcome::default()),
        ));
        let fresh_request_id = app.vf_curve_request_id;
        assert!(app.vf_curve_in_flight);
        let fresh_curve = vec![VfPoint {
            index: 1,
            voltage_uv: 950_000,
            base_freq_khz: 1_850_000,
            effective_freq_khz: 1_825_000,
            offset_khz: -25_000,
        }];
        let _ = app.update(Message::VfCurveLoadedRequest(
            epoch,
            fresh_request_id,
            Ok(fresh_curve),
        ));
        assert_eq!(app.vf_curve[0].offset_khz, -25_000);
    }

    #[test]
    fn u3_vf_curve_loaded_before_post_apply_daemon_snapshot_preserves_vf_offsets_and_curve() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        if let Some(tel) = app.telemetry.as_mut() {
            tel.core_offset_mhz = 50;
        }
        app.applied.tuning.core_offset_mhz = 50;
        app.staged.tuning.core_offset_mhz = 50;
        app.core_offset_input = String::from("50");

        let _ = app.update(Message::SelectScreen(Screen::VfCurve));
        let _ = app.update(Message::VfPointDragged(1, -25_000));
        assert_eq!(app.staged.tuning.core_offset_mhz, 0);

        let epoch = app.daemon_epoch;
        let _ = app.update(Message::ApplyStagedChanges);
        assert!(app.apply_in_flight);

        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Ok(BatchApplyOutcome {
                done: vec![String::from("Tuning"), String::from("Curva V/F")],
                pending_display_change: None,
            }),
        ));
        assert!(!app.apply_in_flight);
        assert!(app.awaiting_post_apply_snapshot);
        assert_eq!(app.applied.tuning.core_offset_mhz, 0);

        // VfCurveLoaded chega ANTES de DaemonSnapshotLoaded
        let new_hw_curve = vec![
            VfPoint {
                index: 0,
                voltage_uv: 650_000,
                base_freq_khz: 1_200_000,
                effective_freq_khz: 1_200_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 1,
                voltage_uv: 950_000,
                base_freq_khz: 1_850_000,
                effective_freq_khz: 1_825_000,
                offset_khz: -25_000,
            },
        ];
        let _ = app.update(Message::VfCurveLoaded(epoch, Ok(new_hw_curve)));
        assert_eq!(app.vf_curve[1].offset_khz, -25_000);
        assert_eq!(app.vf_curve[1].effective_freq_khz, 1_825_000);
        assert_eq!(app.applied.tuning.vf_offsets_khz.get(&1), Some(&-25_000));
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&1), Some(&-25_000));

        // DaemonSnapshotLoaded chega depois com core_offset_mhz = 0
        let mut tel = sample_telemetry();
        tel.core_offset_mhz = 0;
        let snap = crate::ipc::DaemonSnapshot {
            telemetry: tel,
            diagnostics: app.daemon_diagnostics.clone().unwrap(),
            profiles: Vec::new(),
            boot_profile: GpuProfile::stock_default(),
            leases: Vec::new(),
        };
        let _ = app.update(Message::DaemonSnapshotLoaded(
            epoch,
            app.apply_generation,
            Ok(Box::new(snap)),
        ));
        assert!(!app.awaiting_post_apply_snapshot);
        assert_eq!(app.vf_curve[1].offset_khz, -25_000);
        assert_eq!(app.applied.tuning.vf_offsets_khz.get(&1), Some(&-25_000));
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&1), Some(&-25_000));
    }

    #[test]
    fn u4_stale_three_d_program_loaded_after_switching_to_global_is_ignored() {
        let mut app = sample_app_with_data();
        let epoch = app.daemon_epoch;

        let _ = app.update(Message::SelectThreeDScope(ThreeDScope::Program));
        let _ = app.update(Message::SelectThreeDProgram(String::from("A")));
        let stale_req_id = app.three_d_detail_request_id;

        let _ = app.update(Message::SelectThreeDScope(ThreeDScope::Global));
        let _ = app.update(Message::SetThreeDOption(
            String::from("DXVK_FRAME_RATE"),
            String::from("144"),
        ));

        let mut prof_a = GpuProfile::stock_default();
        prof_a.name = String::from("A");
        prof_a
            .env_3d
            .insert(String::from("DXVK_FRAME_RATE"), String::from("60"));

        let _ = app.update(Message::ThreeDProgramLoaded(
            epoch,
            stale_req_id,
            Ok(Box::new(prof_a)),
        ));

        assert!(app.applied.three_d.env_3d.is_empty());
        assert_eq!(
            app.staged.three_d.env_3d.get("DXVK_FRAME_RATE"),
            Some(&String::from("144"))
        );
        assert!(app.three_d_program_detail.is_none());
    }

    #[test]
    fn u4_apply_selected_profile_now_preserves_concurrent_vf_staging_edits() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        let mut prof = GpuProfile::stock_default();
        prof.name = String::from("jogo_a");
        prof.core.offset_mhz = 100;
        app.selected_profile_name = Some(String::from("jogo_a"));
        app.selected_profile_baseline = Some(prof.clone());
        app.selected_profile_detail = Some(prof);

        let epoch = app.daemon_epoch;
        let _ = app.update(Message::ApplySelectedProfileNow);
        let _ = app.update(Message::VfPointDragged(1, -25_000));
        let _ = app.update(Message::ApplySelectedProfileNow);
        assert_eq!(
            app.pending_profile_apply
                .as_ref()
                .unwrap()
                .submitted_tuning
                .vf_offsets_khz
                .get(&1),
            None
        );

        let _ = app.update(Message::ProfileAppliedFinished(
            epoch,
            String::from("Perfil 'jogo_a' aplicado."),
            Ok(()),
        ));

        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&1), Some(&-25_000));
        assert!(!app.clear_tuning_dirty_on_snapshot);
    }

    #[test]
    fn u4_profile_detail_refresh_after_save_preserves_newer_inspector_edits() {
        let mut app = sample_app_with_data();
        let epoch = app.daemon_epoch;

        let mut prof = GpuProfile::stock_default();
        prof.name = String::from("jogo_a");
        prof.mem_offset_mhz = 0;

        let _ = app.update(Message::SelectProfile(String::from("jogo_a")));
        let _ = app.update(Message::ProfileDetailLoaded(
            epoch,
            app.profile_detail_request_id,
            None,
            Ok(Box::new(prof.clone())),
        ));

        let submitted_rev = app.inspector_edit_revision;
        let _ = app.update(Message::SaveSelectedProfileChanges);
        let _ = app.update(Message::InspectorMemOffsetChanged(200));
        assert_ne!(app.inspector_edit_revision, submitted_rev);

        let _ = app.update(Message::ProfileMutationFinished {
            epoch,
            ok_msg: String::from("Perfil 'jogo_a' salvo."),
            refresh_selected: true,
            expected_inspector_rev: Some(submitted_rev),
            deleted_profile: None,
            res: Ok(()),
        });
        let _ = app.update(Message::ProfileDetailLoaded(
            epoch,
            app.profile_detail_request_id,
            Some(submitted_rev),
            Ok(Box::new(prof)),
        ));

        assert_eq!(
            app.selected_profile_baseline
                .as_ref()
                .map(|p| p.mem_offset_mhz),
            Some(0)
        );
        assert_eq!(
            app.selected_profile_detail
                .as_ref()
                .map(|p| p.mem_offset_mhz),
            Some(200)
        );
    }

    #[test]
    fn u4_profile_mutation_finished_uses_explicit_refresh_selected_flag() {
        let mut app = sample_app_with_data();
        let epoch = app.daemon_epoch;
        app.selected_profile_name = Some(String::from("removido"));

        let req_before = app.profile_detail_request_id;
        let _ = app.update(Message::ProfileMutationFinished {
            epoch,
            ok_msg: String::from("Perfil 'removido' salvo."),
            refresh_selected: true,
            expected_inspector_rev: Some(app.inspector_edit_revision),
            deleted_profile: None,
            res: Ok(()),
        });
        assert_eq!(app.profile_detail_request_id, req_before + 1);

        let req_after_save = app.profile_detail_request_id;
        let _ = app.update(Message::ProfileMutationFinished {
            epoch,
            ok_msg: String::from("Perfil 'removido' removido."),
            refresh_selected: false,
            expected_inspector_rev: None,
            deleted_profile: Some(String::from("removido")),
            res: Ok(()),
        });
        assert_eq!(app.profile_detail_request_id, req_after_save);
    }

    #[test]
    fn u5_vf_reset_curve_clears_global_core_offset_and_plans_zero_offset_profile() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        if let Some(tel) = app.telemetry.as_mut() {
            tel.core_offset_mhz = 50;
        }
        app.applied.tuning.core_offset_mhz = 50;
        app.staged.tuning.core_offset_mhz = 50;
        app.core_offset_input = String::from("50");
        for pt in &mut app.vf_curve {
            pt.offset_khz = 50_000;
            pt.effective_freq_khz = pt.base_freq_khz + 50_000;
        }

        let _ = app.update(Message::SelectScreen(Screen::VfCurve));
        let _ = app.update(Message::VfResetCurve);

        assert_eq!(app.staged.tuning.core_offset_mhz, 0);
        let plan = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert!(plan.need_tuning);
        let prof = plan.profile_opt.unwrap();
        assert_eq!(prof.core.offset_mhz, 0);
    }

    #[test]
    fn u5_failed_tuning_domain_does_not_restore_global_offset_when_applying_vf_curve() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        if let Some(tel) = app.telemetry.as_mut() {
            tel.core_offset_mhz = 50;
        }
        app.applied.tuning.core_offset_mhz = 50;
        app.staged.tuning.core_offset_mhz = 50;
        app.staged.tuning.mem_offset_mhz = 200;
        app.failed_domains.insert(ChangeDomain::Tuning);

        let _ = app.update(Message::SelectScreen(Screen::VfCurve));
        let _ = app.update(Message::VfPointDragged(1, -25_000));

        let plan = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert!(plan.need_tuning);
        assert!(plan.need_vf);
        assert_eq!(plan.snapshot_for_apply.tuning.core_offset_mhz, 0);
        assert_eq!(plan.snapshot_for_apply.tuning.mem_offset_mhz, 0);
        let prof = plan.profile_opt.unwrap();
        assert_eq!(prof.core.offset_mhz, 0);
        assert_eq!(prof.mem_offset_mhz, 0);
    }

    #[test]
    fn u5_restore_defaults_staged_respects_default_temp_limit_and_global_three_d() {
        let mut app = sample_app_with_data();
        if let Some(tel) = app.telemetry.as_mut() {
            tel.temp_min_limit_c = 65;
            tel.temp_max_limit_c = 92;
            tel.default_temp_limit_c = 79;
        }
        app.three_d_scope = ThreeDScope::Global;
        app.applied
            .three_d
            .env_3d
            .insert(String::from("DXVK_FRAME_RATE"), String::from("144"));
        app.staged.three_d.env_3d = app.applied.three_d.env_3d.clone();

        let _ = app.update(Message::RestoreDefaultsStaged);

        assert_eq!(app.staged.tuning.temp_limit_c, 79);
        assert_eq!(app.staged.three_d.env_3d, app.applied.three_d.env_3d);
    }

    #[test]
    fn r3_1_partial_batch_progress_promotes_only_completed_and_keeps_unfinished_in_retry() {
        let mut app = sample_app_with_data();
        app.saved_profiles = vec![String::from("gaming")];
        app.applied.tuning.profile_name = String::from("gaming");
        app.staged.tuning.profile_name = String::from("gaming");
        app.staged.tuning.persist_boot = true;
        app.staged.tuning.core_offset_mhz = 100;
        app.staged.color.vibrance = 250;
        app.applied.display.selected_mode_id = String::from("1");
        app.staged.display.selected_mode_id = String::from("3");

        let epoch = app.daemon_epoch;
        let _ = app.update(Message::ApplyStagedChanges);
        assert!(app.apply_in_flight);

        // Simula tuning + display concluidos, erro de persistencia antes de vibrance
        let pending_chg = PendingDisplayChange {
            active: true,
            token: String::from("tok-r3"),
            output_name: String::from("DP-1"),
            expires_unix_secs: app.now_unix_secs + 15,
            summary: String::from("1920x1080@144Hz"),
        };
        if let Some(ref progress) = app.pending_apply_progress {
            let mut guard = progress.lock().unwrap();
            guard.recorded = true;
            guard.tuning_done = true;
            guard.display_done = true;
            guard.pending_display_change = Some(pending_chg.clone());
        }

        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Err((String::from("save_profile falhou"), true)),
        ));

        assert_eq!(app.applied.tuning.core_offset_mhz, 100);
        assert_eq!(app.applied.display.selected_mode_id, "3");
        assert_eq!(app.applied.color.vibrance, 0);
        assert!(app.pending_change.active);
        assert_eq!(app.pending_change.token, "tok-r3");
        assert!(app.awaiting_post_apply_snapshot);
        assert_eq!(app.telemetry.as_ref().unwrap().core_offset_mhz, 100);

        let stored_retry = app.pending_profile_persistence.as_ref().unwrap();
        assert!(!stored_retry.need_tuning);
        assert!(!stored_retry.need_display);
        assert!(stored_retry.need_vibrance);
        assert!(stored_retry.save_profile_to_disk);
        assert!(stored_retry.update_boot_profile);

        let replanned = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert!(!replanned.need_tuning);
        assert!(!replanned.need_display);
        assert!(replanned.need_vibrance);
        assert!(replanned.save_profile_to_disk);
        assert!(replanned.update_boot_profile);
        assert_eq!(replanned.color.vibrance, 250);
    }

    #[test]
    fn r3_2_classify_fetch_profile_result_only_treats_confirmed_not_found_as_none() {
        let prof = GpuProfile::stock_default();
        assert!(apply::classify_fetch_profile_result(Ok(prof))
            .unwrap()
            .is_some());
        assert!(apply::classify_fetch_profile_result(Err(String::from(
            "falha ao carregar perfil 'x': org.freedesktop.DBus.Error.Failed: perfil 'x' nao encontrado"
        )))
        .unwrap()
        .is_none());
        assert!(apply::classify_fetch_profile_result(Err(String::from(
            "No such file or directory (os error 2)"
        )))
        .unwrap()
        .is_none());
        assert!(
            apply::classify_fetch_profile_result(Err(String::from("profile NotFound")))
                .unwrap()
                .is_none()
        );

        for err in [
            "Invalid argument (os error 22)",
            "Tempo limite excedido ao comunicar com org.nvpanel.Daemon (5s).",
            "servico org.nvpanel.Daemon indisponivel: ServiceUnknown",
            "Autorizacao Polkit negada ou cancelada pelo usuario (AccessDenied)",
            "permission denied",
            "falha ao parsear toml do perfil",
            "deserialization error: missing field",
            "erro desconhecido do daemon",
        ] {
            let res = apply::classify_fetch_profile_result(Err(String::from(err)));
            assert!(res.is_err(), "erro deveria abortar save: {err}");
        }
    }

    #[test]
    fn r3_3_persistence_failure_marks_awaiting_snapshot_and_updates_telemetry_offset() {
        let mut app = sample_app_with_data();
        app.saved_profiles = vec![String::from("gaming")];
        app.applied.tuning.profile_name = String::from("gaming");
        app.staged.tuning.profile_name = String::from("gaming");
        app.staged.tuning.persist_boot = true;
        app.staged.tuning.core_offset_mhz = 115;

        let epoch = app.daemon_epoch;
        let _ = app.update(Message::ApplyStagedChanges);
        if let Some(ref progress) = app.pending_apply_progress {
            let mut guard = progress.lock().unwrap();
            guard.recorded = true;
            guard.tuning_done = true;
        }
        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Err((String::from("erro ao salvar boot.toml"), true)),
        ));
        assert!(app.awaiting_post_apply_snapshot);
        assert_eq!(app.telemetry.as_ref().unwrap().core_offset_mhz, 115);

        // Falha de hardware nao deve marcar awaiting_post_apply_snapshot nem alterar core_offset
        let mut hw_fail_app = sample_app_with_data();
        hw_fail_app.staged.tuning.core_offset_mhz = 130;
        let hw_epoch = hw_fail_app.daemon_epoch;
        let _ = hw_fail_app.update(Message::ApplyStagedChanges);
        let _ = hw_fail_app.update(Message::BatchApplyFinished(
            hw_epoch,
            Err((String::from("nvml erro de hardware"), false)),
        ));
        assert!(!hw_fail_app.awaiting_post_apply_snapshot);
        assert_eq!(hw_fail_app.telemetry.as_ref().unwrap().core_offset_mhz, 0);
        assert!(hw_fail_app.failed_domains.contains(&ChangeDomain::Tuning));
    }

    #[test]
    fn r3_4_pending_profile_persistence_reused_when_matching_and_invalidated_on_changes() {
        let mut app = sample_app_with_data();
        app.saved_profiles = vec![String::from("gaming")];
        app.applied.tuning.profile_name = String::from("gaming");
        app.staged.tuning.profile_name = String::from("gaming");
        app.staged.tuning.persist_boot = true;
        app.staged.tuning.core_offset_mhz = 100;

        let epoch = app.daemon_epoch;
        let _ = app.update(Message::ApplyStagedChanges);
        if let Some(ref progress) = app.pending_apply_progress {
            let mut guard = progress.lock().unwrap();
            guard.recorded = true;
            guard.tuning_done = true;
        }
        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Err((String::from("boot save failed"), true)),
        ));
        assert!(app.pending_profile_persistence.is_some());

        // Compativel sem novas mudancas -> reutiliza pendencia
        let retry = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert!(!retry.need_tuning);
        assert!(retry.save_profile_to_disk);
        assert!(retry.update_boot_profile);

        // Nova mudanca staged nao-tuning incorpora mudanca e preserva persistencia
        let _ = app.update(Message::VibranceChanged(180));
        let merged = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert!(merged.need_vibrance);
        assert_eq!(merged.color.vibrance, 180);
        assert!(merged.save_profile_to_disk);
        assert!(merged.update_boot_profile);

        // Alterar tuning invalida uso da pendencia antiga (replaneja com novo offset)
        let _ = app.update(Message::CoreOffsetChanged(150));
        let fresh = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert!(fresh.need_tuning);
        assert_eq!(fresh.profile_opt.as_ref().unwrap().core.offset_mhz, 150);

        // Discard limpa pendencia
        let _ = app.update(Message::DiscardStagedChanges);
        assert!(app.pending_profile_persistence.is_none());

        // RestoreDefaults limpa pendencia
        app.pending_profile_persistence = Some(retry.clone());
        let _ = app.update(Message::RestoreDefaultsStaged);
        assert!(app.pending_profile_persistence.is_none());

        // Troca de perfil para stock limpa pendencia
        app.pending_profile_persistence = Some(retry.clone());
        let _ = app.update(Message::QuickProfileSelected(String::from("stock")));
        assert!(app.pending_profile_persistence.is_none());

        // Troca de perfil via QuickProfileLoaded limpa pendencia
        app.pending_profile_persistence = Some(retry);
        let _ = app.update(Message::QuickProfileSelected(String::from("gaming")));
        let mut gp = GpuProfile::stock_default();
        gp.name = String::from("gaming");
        let _ = app.update(Message::QuickProfileLoaded(
            app.daemon_epoch,
            app.quick_profile_request_id,
            Ok(Box::new(gp)),
        ));
        assert!(app.pending_profile_persistence.is_none());
    }

    #[test]
    fn r3_5_and_6_apply_generation_rejects_stale_snapshots_and_stale_vf_curve_copy() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        // Curva da geracao 0 tem offset antigo +75 MHz
        app.vf_curve[1].offset_khz = 75_000;
        app.vf_curve[1].effective_freq_khz = app.vf_curve[1].base_freq_khz + 75_000;
        app.vf_curve_generation = 0;

        let old_gen = app.apply_generation;
        let epoch = app.daemon_epoch;
        let _ = app.update(Message::SelectScreen(Screen::VfCurve));
        let _ = app.update(Message::VfPointDragged(1, -25_000));
        let _ = app.update(Message::ApplyStagedChanges);
        assert!(app.apply_generation > old_gen);

        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Ok(BatchApplyOutcome {
                done: vec![String::from("Tuning"), String::from("Curva V/F")],
                pending_display_change: None,
            }),
        ));
        assert!(app.awaiting_post_apply_snapshot);

        // Snapshot antigo (geracao 0) deve ser rejeitado e nao limpar awaiting_post_apply_snapshot
        let mut stale_tel = sample_telemetry();
        stale_tel.core_offset_mhz = 99;
        let stale_snap = crate::ipc::DaemonSnapshot {
            telemetry: stale_tel,
            diagnostics: app.daemon_diagnostics.clone().unwrap(),
            profiles: Vec::new(),
            boot_profile: GpuProfile::stock_default(),
            leases: Vec::new(),
        };
        let _ = app.update(Message::DaemonSnapshotLoaded(
            epoch,
            old_gen,
            Ok(Box::new(stale_snap)),
        ));
        assert!(app.awaiting_post_apply_snapshot);
        assert_eq!(app.applied.tuning.core_offset_mhz, 0);

        // ForcedDaemonSnapshotLoaded da geracao atual com self.vf_curve ainda de geracao antiga
        // nao deve copiar +75 MHz antigo para new_tuning/applied/staged.
        app.forced_snapshot_generation = Some(app.apply_generation);
        let capture = app.staged.tuning.clone();
        let mut fresh_tel = sample_telemetry();
        fresh_tel.core_offset_mhz = 0;
        let fresh_snap = crate::ipc::DaemonSnapshot {
            telemetry: fresh_tel,
            diagnostics: app.daemon_diagnostics.clone().unwrap(),
            profiles: Vec::new(),
            boot_profile: GpuProfile::stock_default(),
            leases: Vec::new(),
        };
        let _ = app.update(Message::ForcedDaemonSnapshotLoaded(
            epoch,
            capture,
            Ok(Box::new(fresh_snap)),
        ));
        assert!(!app.awaiting_post_apply_snapshot);
        assert_eq!(app.applied.tuning.vf_offsets_khz.get(&1), Some(&-25_000));
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&1), Some(&-25_000));
    }

    #[test]
    fn snapshot_sync_clears_vf_cap_only_when_staged_vf_state_changes() {
        let cap = VfActiveCapSummary {
            anchor_index: 4,
            anchor_voltage_uv: 900_000,
            cap_freq_khz: 1_600_000,
            incorporated_global_offset_khz: 0,
            flattened_point_count: 3,
        };
        let mut changed = sample_app_with_data();
        changed.vf_active_cap = Some(cap);
        let mut telemetry = sample_telemetry();
        telemetry.core_offset_mhz = 50;
        let snapshot = crate::ipc::DaemonSnapshot {
            telemetry,
            diagnostics: changed.daemon_diagnostics.clone().unwrap(),
            profiles: Vec::new(),
            boot_profile: GpuProfile::stock_default(),
            leases: Vec::new(),
        };
        let _ = changed.handle_daemon_snapshot_loaded(
            changed.daemon_epoch,
            changed.apply_generation,
            Ok(Box::new(snapshot)),
        );
        assert_eq!(changed.staged.tuning.core_offset_mhz, 50);
        assert!(changed.vf_active_cap.is_none());

        let mut unchanged = sample_app_with_data();
        unchanged.vf_active_cap = Some(cap);
        let current_curve = unchanged.vf_curve.clone();
        let _ = unchanged.handle_vf_curve_loaded_request(
            unchanged.daemon_epoch,
            unchanged.vf_curve_request_id,
            Ok(current_curve),
        );
        assert_eq!(unchanged.vf_active_cap, Some(cap));

        let point = VfPoint {
            index: 4,
            voltage_uv: 900_000,
            base_freq_khz: 1_600_000,
            effective_freq_khz: 1_625_000,
            offset_khz: 25_000,
        };
        let mut curve_read = sample_app_with_data();
        curve_read.vf_active_cap = Some(cap);
        let _ = curve_read.handle_vf_curve_loaded_request(
            curve_read.daemon_epoch,
            curve_read.vf_curve_request_id,
            Ok(vec![point]),
        );
        assert_eq!(
            curve_read.staged.tuning.vf_offsets_khz.get(&4),
            Some(&25_000)
        );
        assert!(curve_read.vf_active_cap.is_none());

        let mut forced_sync = sample_app_with_data();
        forced_sync.vf_active_cap = Some(cap);
        forced_sync.vf_curve = vec![point];
        forced_sync.vf_curve_generation = forced_sync.apply_generation;
        let capture = forced_sync.staged.tuning.clone();
        let mut telemetry = sample_telemetry();
        telemetry.core_offset_mhz = 0;
        let snapshot = crate::ipc::DaemonSnapshot {
            telemetry,
            diagnostics: forced_sync.daemon_diagnostics.clone().unwrap(),
            profiles: Vec::new(),
            boot_profile: GpuProfile::stock_default(),
            leases: Vec::new(),
        };
        let _ = forced_sync.handle_forced_daemon_snapshot_loaded(
            forced_sync.daemon_epoch,
            capture,
            Ok(Box::new(snapshot)),
        );
        assert_eq!(
            forced_sync.staged.tuning.vf_offsets_khz.get(&4),
            Some(&25_000)
        );
        assert!(forced_sync.vf_active_cap.is_none());
    }

    #[test]
    fn r3_7_three_d_program_switch_clears_detail_and_blocks_mismatched_edit_or_save() {
        let mut app = sample_app_with_data();
        app.saved_profiles = vec![String::from("jogo_a"), String::from("jogo_b")];
        let epoch = app.daemon_epoch;

        let _ = app.update(Message::SelectThreeDScope(ThreeDScope::Program));
        let _ = app.update(Message::SelectThreeDProgram(String::from("jogo_a")));
        let mut prof_a = GpuProfile::stock_default();
        prof_a.name = String::from("jogo_a");
        prof_a
            .env_3d
            .insert(String::from("DXVK_FRAME_RATE"), String::from("60"));
        let _ = app.update(Message::ThreeDProgramLoaded(
            epoch,
            app.three_d_detail_request_id,
            Ok(Box::new(prof_a)),
        ));
        assert!(app.three_d_program_detail.is_some());

        // Seleciona jogo_b: limpa detalhe e env_3d ate carregar jogo_b
        let _ = app.update(Message::SelectThreeDProgram(String::from("jogo_b")));
        assert!(app.three_d_program_detail.is_none());
        assert!(app.staged.three_d.env_3d.is_empty());

        // Enquanto carrega jogo_b, editar ou salvar nao deve agir
        let _ = app.update(Message::SetThreeDOption(
            String::from("DXVK_FRAME_RATE"),
            String::from("144"),
        ));
        assert!(app.staged.three_d.env_3d.is_empty());
        let _ = app.update(Message::SaveProgramThreeD);
        assert!(!app.apply_in_flight);
        assert!(app
            .toast
            .as_ref()
            .is_some_and(|t| t.level == ToastLevel::Error));

        // Mesmo se detalhe divergente existir manualmente, planejamento rejeita
        let mut wrong_detail = GpuProfile::stock_default();
        wrong_detail.name = String::from("jogo_a");
        app.three_d_program_detail = Some(wrong_detail);
        app.staged
            .three_d
            .env_3d
            .insert(String::from("DXVK_FRAME_RATE"), String::from("120"));
        assert!(validate_batch_apply_plan(&app).is_err());
    }

    #[test]
    fn r3_8_saved_vf_profile_inspector_edit_to_plus_100_switches_to_nvml_and_zero_preserves_vf() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        let epoch = app.daemon_epoch;
        let mut vf_prof = GpuProfile::stock_default();
        vf_prof.name = String::from("uv_curve");
        vf_prof.core.mode = CoreMode::NvApiVfCurve;
        vf_prof.core.offset_mhz = 0;
        vf_prof.core.point_offsets_khz.insert(45, -25_000);

        // Load
        let _ = app.update(Message::SelectProfile(String::from("uv_curve")));
        let _ = app.update(Message::ProfileDetailLoaded(
            epoch,
            app.profile_detail_request_id,
            None,
            Ok(Box::new(vf_prof.clone())),
        ));

        // Editar para 0 preserva curva V/F
        let _ = app.update(Message::InspectorCoreOffsetChanged(0));
        let detail_zero = app.selected_profile_detail.as_ref().unwrap();
        assert_eq!(detail_zero.core.mode, CoreMode::NvApiVfCurve);
        assert_eq!(detail_zero.core.point_offsets_khz.get(&45), Some(&-25_000));

        // Editar para +100 MHz troca CoreMode para NvmlOffset e limpa pontos V/F
        let _ = app.update(Message::InspectorCoreOffsetChanged(100));
        let detail_oc = app.selected_profile_detail.as_ref().unwrap();
        assert_eq!(detail_oc.core.mode, CoreMode::NvmlOffset);
        assert_eq!(detail_oc.core.offset_mhz, 100);
        assert!(detail_oc.core.point_offsets_khz.is_empty());

        // Save -> Apply
        let saved_rev = app.inspector_edit_revision;
        let _ = app.update(Message::SaveSelectedProfileChanges);
        let saved_prof = app.selected_profile_detail.clone().unwrap();
        let _ = app.update(Message::ProfileMutationFinished {
            epoch,
            ok_msg: String::from("Perfil 'uv_curve' salvo."),
            refresh_selected: true,
            expected_inspector_rev: Some(saved_rev),
            deleted_profile: None,
            res: Ok(()),
        });
        let _ = app.update(Message::ProfileDetailLoaded(
            epoch,
            app.profile_detail_request_id,
            Some(saved_rev),
            Ok(Box::new(saved_prof)),
        ));
        let gen_before_apply = app.apply_generation;
        let _ = app.update(Message::ApplySelectedProfileNow);
        assert!(app.apply_generation > gen_before_apply);
        assert_eq!(
            app.pending_profile_apply
                .as_ref()
                .map(|p| p.applied_core_offset),
            Some(100)
        );
        let _ = app.update(Message::ProfileAppliedFinished(
            epoch,
            String::from("Perfil 'uv_curve' aplicado."),
            Ok(()),
        ));
        assert_eq!(app.applied.tuning.core_offset_mhz, 100);
        assert_eq!(app.telemetry.as_ref().unwrap().core_offset_mhz, 100);
    }

    fn sample_pascal_vf_curve() -> Vec<VfPoint> {
        let rows = [
            (0u8, 800_000u32, 1_550_000u32),
            (1, 825_000, 1_600_000),
            (2, 850_000, 1_650_000),
            (3, 875_000, 1_700_000),
            (4, 900_000, 1_750_000),
            (5, 925_000, 1_800_000),
            (6, 950_000, 1_850_000),
            (7, 975_000, 1_900_000),
            (8, 1_000_000, 1_950_000),
            (9, 1_025_000, 2_000_000),
            (10, 1_050_000, 2_050_000),
        ];
        rows.into_iter()
            .map(|(index, voltage_uv, base_freq_khz)| VfPoint {
                index,
                voltage_uv,
                base_freq_khz,
                effective_freq_khz: base_freq_khz,
                offset_khz: 0,
            })
            .collect()
    }

    #[test]
    fn vf_generic_flatten_supports_arbitrary_pairs_text_inputs_and_fill_from_selected() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        app.vf_curve = sample_pascal_vf_curve();
        let _ = app.update(Message::SelectScreen(Screen::VfCurve));

        // 1. Preenchimento a partir do ponto selecionado (#4 = 900 mV, 1750.0 MHz)
        let _ = app.update(Message::VfPointSelected(4));
        let _ = app.update(Message::VfFillCapFromSelected);
        assert_eq!(app.vf_cap_mv_input, "900");
        assert_eq!(app.vf_cap_mhz_input, "1750.0");

        // 2. Par arbitrario (875 mV, 1850 MHz) via inputs de texto + VfFlattenConfigured
        let _ = app.update(Message::VfCapMvInputChanged(String::from("875")));
        let _ = app.update(Message::VfCapMhzInputChanged(String::from("1850")));
        let _ = app.update(Message::VfFlattenConfigured);
        assert!(app.vf_curve_error.is_none());
        assert_eq!(app.current_staged_core_mode(), CoreMode::NvApiVfCurve);
        let cap_a = app.vf_active_cap.expect("teto ativo deve estar preenchido");
        assert_eq!(cap_a.anchor_index, 3);
        assert_eq!(cap_a.anchor_voltage_uv, 875_000);
        assert_eq!(cap_a.cap_freq_khz, 1_850_000);
        assert_eq!(cap_a.flattened_point_count, 8);
        for p in &app.vf_curve[..3] {
            assert_eq!(
                crate::widgets::effective_vf_khz(p, &app.staged.tuning.vf_offsets_khz),
                p.base_freq_khz
            );
        }
        for p in &app.vf_curve[3..] {
            assert_eq!(
                crate::widgets::effective_vf_khz(p, &app.staged.tuning.vf_offsets_khz),
                1_850_000
            );
        }
        let _ = app.view();

        // 3. Par arbitrario (950 mV, 1987.5 MHz com virgula decimal) com OC global +100 MHz
        let mut app_b = sample_app_with_data();
        if let Some(diag) = app_b.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        app_b.vf_curve = sample_pascal_vf_curve();
        let _ = app_b.update(Message::SelectScreen(Screen::VfCurve));
        let _ = app_b.update(Message::CoreOffsetChanged(100));
        let _ = app_b.update(Message::VfCapMvInputChanged(String::from("950")));
        let _ = app_b.update(Message::VfCapMhzInputChanged(String::from("1987,5")));
        let _ = app_b.update(Message::VfFlattenConfigured);

        assert!(app_b.vf_curve_error.is_none());
        assert_eq!(app_b.staged.tuning.core_offset_mhz, 0);
        let cap_b = app_b
            .vf_active_cap
            .expect("teto ativo deve estar preenchido");
        assert_eq!(cap_b.anchor_index, 6);
        assert_eq!(cap_b.cap_freq_khz, 1_987_500);
        assert_eq!(cap_b.incorporated_global_offset_khz, 100_000);
        assert_eq!(cap_b.flattened_point_count, 5);
        for p in &app_b.vf_curve[..6] {
            assert_eq!(
                app_b.staged.tuning.vf_offsets_khz.get(&p.index),
                Some(&100_000)
            );
        }
        assert_eq!(app_b.staged.tuning.vf_offsets_khz.get(&6), Some(&137_500));
        assert_eq!(app_b.staged.tuning.vf_offsets_khz.get(&10), Some(&-62_500));
        for p in &app_b.vf_curve[6..] {
            assert_eq!(
                crate::widgets::effective_vf_khz(p, &app_b.staged.tuning.vf_offsets_khz),
                1_987_500
            );
        }
        let _ = app_b.view();
    }

    #[test]
    fn vf_global_offset_positive_and_negative_incorporated_without_falling_back_to_stock() {
        // 1. Offset global positivo (+150 MHz) incorporado em flatten (875 mV, 1850 MHz)
        let mut app_pos = sample_app_with_data();
        if let Some(diag) = app_pos.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        app_pos.vf_curve = sample_pascal_vf_curve();
        let _ = app_pos.update(Message::CoreOffsetChanged(150));
        assert_eq!(app_pos.current_staged_core_mode(), CoreMode::NvmlOffset);

        let _ = app_pos.update(Message::VfFlattenFrom {
            v_cap_mv: 875,
            f_cap_khz: Some(1_850_000),
        });
        assert!(app_pos.vf_curve_error.is_none());
        assert_eq!(app_pos.staged.tuning.core_offset_mhz, 0);
        assert_eq!(app_pos.core_offset_input, "0");
        assert_eq!(
            app_pos
                .vf_active_cap
                .map(|c| c.incorporated_global_offset_khz),
            Some(150_000)
        );
        for p in &app_pos.vf_curve[..3] {
            assert_eq!(
                app_pos.staged.tuning.vf_offsets_khz.get(&p.index),
                Some(&150_000)
            );
            assert_eq!(
                crate::widgets::effective_vf_khz(p, &app_pos.staged.tuning.vf_offsets_khz),
                p.base_freq_khz + 150_000
            );
        }
        for p in &app_pos.vf_curve[3..] {
            assert_eq!(
                crate::widgets::effective_vf_khz(p, &app_pos.staged.tuning.vf_offsets_khz),
                1_850_000
            );
        }

        // 2. Offset global negativo (-100 MHz) incorporado em flatten (900 mV, None)
        let mut app_neg = sample_app_with_data();
        if let Some(diag) = app_neg.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        app_neg.vf_curve = sample_pascal_vf_curve();
        let _ = app_neg.update(Message::CoreOffsetChanged(-100));

        let _ = app_neg.update(Message::VfFlattenFrom {
            v_cap_mv: 900,
            f_cap_khz: None,
        });
        assert!(app_neg.vf_curve_error.is_none());
        assert_eq!(app_neg.staged.tuning.core_offset_mhz, 0);
        assert_eq!(
            app_neg
                .vf_active_cap
                .map(|c| (c.cap_freq_khz, c.incorporated_global_offset_khz)),
            Some((1_650_000, -100_000))
        );
        for p in &app_neg.vf_curve[..4] {
            assert_eq!(
                app_neg.staged.tuning.vf_offsets_khz.get(&p.index),
                Some(&-100_000)
            );
        }
        assert_eq!(
            app_neg.staged.tuning.vf_offsets_khz.get(&4),
            Some(&-100_000)
        );
        assert_eq!(
            app_neg.staged.tuning.vf_offsets_khz.get(&10),
            Some(&-400_000)
        );
        for p in &app_neg.vf_curve[4..] {
            assert_eq!(
                crate::widgets::effective_vf_khz(p, &app_neg.staged.tuning.vf_offsets_khz),
                1_650_000
            );
        }

        // 3. Step e Shift a partir de +150 MHz global incorporam +150 MHz em vez de cair para stock
        let mut app_edit = sample_app_with_data();
        if let Some(diag) = app_edit.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        app_edit.vf_curve = sample_pascal_vf_curve();
        let _ = app_edit.update(Message::CoreOffsetChanged(150));
        let _ = app_edit.update(Message::VfPointSelected(3));
        let _ = app_edit.update(Message::VfPointStepDeltaKhz(12_500));
        assert_eq!(app_edit.staged.tuning.core_offset_mhz, 0);
        assert_eq!(
            app_edit.staged.tuning.vf_offsets_khz.get(&0),
            Some(&150_000)
        );
        assert_eq!(
            app_edit.staged.tuning.vf_offsets_khz.get(&3),
            Some(&162_500)
        );
    }

    #[test]
    fn vf_reflatten_in_vf_curve_mode_never_double_counts_offset() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        app.vf_curve = sample_pascal_vf_curve();
        let _ = app.update(Message::CoreOffsetChanged(150));

        // Primeiro flatten incorpora +150 MHz e nivela em 900 mV (1900 MHz)
        let _ = app.update(Message::VfFlattenFrom {
            v_cap_mv: 900,
            f_cap_khz: None,
        });
        assert_eq!(app.staged.tuning.core_offset_mhz, 0);
        assert_eq!(app.current_staged_core_mode(), CoreMode::NvApiVfCurve);
        assert_eq!(
            app.vf_active_cap
                .map(|c| (c.cap_freq_khz, c.incorporated_global_offset_khz)),
            Some((1_900_000, 150_000))
        );

        // Re-flatten em 950 mV nao pode somar +150 MHz novamente
        let _ = app.update(Message::VfFlattenFrom {
            v_cap_mv: 950,
            f_cap_khz: None,
        });
        assert_eq!(
            app.vf_active_cap
                .map(|c| (c.cap_freq_khz, c.incorporated_global_offset_khz)),
            Some((1_900_000, 0))
        );
        for p in &app.vf_curve[..4] {
            assert_eq!(
                app.staged.tuning.vf_offsets_khz.get(&p.index),
                Some(&150_000)
            );
        }

        // Re-flatten em (875 mV, 1850 MHz) preserva prefixo em +150 MHz sem dupla contagem
        let _ = app.update(Message::VfFlattenFrom {
            v_cap_mv: 875,
            f_cap_khz: Some(1_850_000),
        });
        assert_eq!(
            app.vf_active_cap
                .map(|c| (c.cap_freq_khz, c.incorporated_global_offset_khz)),
            Some((1_850_000, 0))
        );
        for p in &app.vf_curve[..3] {
            assert_eq!(
                app.staged.tuning.vf_offsets_khz.get(&p.index),
                Some(&150_000)
            );
        }
        for p in &app.vf_curve[3..] {
            assert_eq!(
                crate::widgets::effective_vf_khz(p, &app.staged.tuning.vf_offsets_khz),
                1_850_000
            );
        }
    }

    #[test]
    fn vf_invalid_cap_sets_visible_error_without_corrupting_staged_and_clears_on_recovery() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        app.vf_curve = sample_pascal_vf_curve();
        let _ = app.update(Message::SelectScreen(Screen::VfCurve));
        let _ = app.update(Message::CoreOffsetChanged(150));
        let _ = app.update(Message::VfFlattenFrom {
            v_cap_mv: 875,
            f_cap_khz: Some(1_850_000),
        });
        let staged_before = app.staged.clone();

        // 1. F_cap estoura limite de offset (+800 MHz no ponto #3)
        let _ = app.update(Message::VfCapMvInputChanged(String::from("875")));
        let _ = app.update(Message::VfCapMhzInputChanged(String::from("2500")));
        let _ = app.update(Message::VfFlattenConfigured);
        assert!(app.vf_curve_error.is_some());
        assert_eq!(app.staged, staged_before);
        assert!(app
            .toast
            .as_ref()
            .is_some_and(|t| t.level == ToastLevel::Error));
        let _ = app.view();

        // 2. V_cap fora da faixa da curva (600 mV < 800 mV)
        let _ = app.update(Message::VfCapMvInputChanged(String::from("600")));
        let _ = app.update(Message::VfCapMhzInputChanged(String::new()));
        let _ = app.update(Message::VfFlattenConfigured);
        assert!(app.vf_curve_error.is_some());
        assert_eq!(app.staged, staged_before);

        // 3. F_cap viola monotonicidade (1600 MHz em 900 mV abaixo de 1850 MHz em 875 mV)
        let _ = app.update(Message::VfFlattenFrom {
            v_cap_mv: 900,
            f_cap_khz: Some(1_600_000),
        });
        assert!(app.vf_curve_error.is_some());
        assert_eq!(app.staged, staged_before);

        // 4. Editar input limpa erro; reset e discard tambem limpam erro
        let _ = app.update(Message::VfCapMvInputChanged(String::from("875")));
        assert!(app.vf_curve_error.is_none());

        let _ = app.update(Message::VfFlattenFrom {
            v_cap_mv: 600,
            f_cap_khz: None,
        });
        assert!(app.vf_curve_error.is_some());
        let _ = app.update(Message::VfResetCurve);
        assert!(app.vf_curve_error.is_none());
        assert!(app.vf_active_cap.is_none());

        let _ = app.update(Message::VfFlattenFrom {
            v_cap_mv: 600,
            f_cap_khz: None,
        });
        assert!(app.vf_curve_error.is_some());
        let _ = app.update(Message::DiscardStagedChanges);
        assert!(app.vf_curve_error.is_none());
    }

    #[test]
    fn vf_oc_uv_flatten_apply_failure_and_persistence_failure_preserve_generations_and_rollback() {
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        if let Some(tel) = app.telemetry.as_mut() {
            tel.core_offset_mhz = 150;
            tel.active_profile = String::from("overclock");
        }
        app.saved_profiles = vec![String::from("overclock")];
        app.applied.tuning.profile_name = String::from("overclock");
        app.applied.tuning.core_offset_mhz = 150;
        app.applied.tuning.persist_boot = true;
        app.staged = app.applied.clone();
        app.core_offset_input = String::from("150");

        let hw_curve_150: Vec<VfPoint> = sample_pascal_vf_curve()
            .into_iter()
            .map(|mut p| {
                p.offset_khz = 150_000;
                p.effective_freq_khz = p.base_freq_khz + 150_000;
                p
            })
            .collect();
        let epoch = app.daemon_epoch;
        let _ = app.update(Message::VfCurveLoaded(epoch, Ok(hw_curve_150.clone())));
        let _ = app.update(Message::SelectScreen(Screen::VfCurve));

        // Flatten OC + UV: (875 mV, 1850 MHz) incorporando +150 MHz
        let _ = app.update(Message::VfFlattenFrom {
            v_cap_mv: 875,
            f_cap_khz: Some(1_850_000),
        });
        let plan = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert!(plan.need_tuning);
        assert!(plan.need_vf);
        assert!(!plan.has_separate_vf_apply());
        assert!(plan.attempted_domains.contains(&ChangeDomain::Tuning));
        assert!(plan.attempted_domains.contains(&ChangeDomain::VfCurve));
        let prof = plan.profile_opt.as_ref().unwrap();
        assert_eq!(prof.core.mode, CoreMode::NvApiVfCurve);
        assert_eq!(prof.core.offset_mhz, 0);

        // 1. Falha de hardware no apply registra Tuning + VfCurve e reverte no discard
        let gen_before = app.apply_generation;
        let _ = app.update(Message::ApplyStagedChanges);
        assert!(app.apply_generation > gen_before);
        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Err((String::from("falha simulada no ApplyProfile V/F"), false)),
        ));
        assert!(!app.awaiting_post_apply_snapshot);
        assert!(app.failed_domains.contains(&ChangeDomain::Tuning));
        assert!(app.failed_domains.contains(&ChangeDomain::VfCurve));

        let _ = app.update(Message::DiscardFailedDomains);
        assert_eq!(app.staged.tuning.core_offset_mhz, 150);
        assert!(app.staged.tuning.vf_offsets_khz.is_empty());
        assert!(app.failed_domains.is_empty());
        assert!(app.vf_active_cap.is_none());
        assert!(app.vf_curve_in_flight);
        let _ = app.update(Message::VfCurveLoaded(epoch, Ok(hw_curve_150)));
        assert_eq!(app.vf_curve_generation, app.apply_generation);

        // 2. Falha apenas de persistencia apos hardware concluir mantem awaiting_post_apply_snapshot
        //    e agenda retry somente de persistencia em pending_profile_persistence.
        let _ = app.update(Message::VfFlattenFrom {
            v_cap_mv: 875,
            f_cap_khz: Some(1_850_000),
        });
        let gen_persist = app.apply_generation;
        let _ = app.update(Message::ApplyStagedChanges);
        assert!(app.apply_generation > gen_persist);
        if let Some(ref progress) = app.pending_apply_progress {
            let mut guard = progress.lock().unwrap();
            guard.recorded = true;
            guard.tuning_done = true;
            guard.vf_done = true;
        }
        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Err((String::from("erro ao salvar boot.toml"), true)),
        ));
        assert!(app.awaiting_post_apply_snapshot);
        assert_eq!(app.applied.tuning.core_offset_mhz, 0);
        assert_eq!(app.telemetry.as_ref().unwrap().core_offset_mhz, 0);
        assert!(app.pending_profile_persistence.is_some());

        let retry_plan = validate_batch_apply_plan(&app).unwrap().unwrap();
        assert!(!retry_plan.need_tuning);
        assert!(!retry_plan.need_vf);
        assert!(retry_plan.save_profile_to_disk);
        assert!(retry_plan.update_boot_profile);
    }

    #[test]
    fn vf_normal_reflatten_preserves_hw_offsets_but_explicit_zero_reset_never_restores_them() {
        // 1. Curva V/F ainda nao hidratada no staging (applied/staged vazios, hardware com +100 MHz):
        //    re-achatamento normal deve selecionar NvApiVfCurve e preservar +100 MHz do hardware.
        let mut uninit_app = sample_app_with_data();
        if let Some(diag) = uninit_app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        let hw_curve_100: Vec<VfPoint> = sample_pascal_vf_curve()
            .into_iter()
            .map(|mut p| {
                p.offset_khz = 100_000;
                p.effective_freq_khz = p.base_freq_khz + 100_000;
                p
            })
            .collect();
        uninit_app.vf_curve = hw_curve_100.clone();
        assert!(uninit_app.applied.tuning.vf_offsets_khz.is_empty());
        assert!(uninit_app.staged.tuning.vf_offsets_khz.is_empty());
        assert_eq!(
            uninit_app.current_staged_core_mode(),
            CoreMode::NvApiVfCurve
        );

        let _ = uninit_app.update(Message::VfFlattenFrom {
            v_cap_mv: 900,
            f_cap_khz: None,
        });
        assert!(uninit_app.vf_curve_error.is_none());
        assert_eq!(
            uninit_app.staged.tuning.vf_offsets_khz.get(&0),
            Some(&100_000)
        );
        assert_eq!(
            uninit_app.staged.tuning.vf_offsets_khz.get(&4),
            Some(&100_000)
        );
        assert_eq!(
            uninit_app.vf_active_cap.map(|c| c.cap_freq_khz),
            Some(1_850_000)
        );

        // 2. VfResetCurve (reset explicito para zero-offset) seguido de VfFlattenFrom:
        //    NAO pode ressuscitar +100 MHz do hardware nem duplicar offset global.
        let mut reset_app = sample_app_with_data();
        if let Some(diag) = reset_app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        let epoch = reset_app.daemon_epoch;
        let _ = reset_app.update(Message::VfCurveLoaded(epoch, Ok(hw_curve_100.clone())));
        assert_eq!(
            reset_app.staged.tuning.vf_offsets_khz.get(&0),
            Some(&100_000)
        );
        assert_eq!(reset_app.current_staged_core_mode(), CoreMode::NvApiVfCurve);

        let _ = reset_app.update(Message::VfResetCurve);
        assert!(reset_app.vf_offsets_explicitly_cleared);
        assert_eq!(reset_app.current_staged_core_mode(), CoreMode::NvmlOffset);
        assert_eq!(reset_app.staged.tuning.vf_offsets_khz.get(&0), Some(&0));

        // Mesmo se chegar ponto extra com offset de hardware nao listado no mapa de reset,
        // flatten_from nao ressuscita offsets antigos do hardware.
        let _ = reset_app.update(Message::VfFlattenFrom {
            v_cap_mv: 900,
            f_cap_khz: None,
        });
        assert!(reset_app.vf_curve_error.is_none());
        assert_eq!(reset_app.staged.tuning.core_offset_mhz, 0);
        assert_eq!(
            reset_app
                .vf_active_cap
                .map(|c| (c.cap_freq_khz, c.incorporated_global_offset_khz)),
            Some((1_750_000, 0)),
            "apos VfResetCurve o plato deve ficar no stock (1750 MHz), sem ressuscitar +100 MHz"
        );
        for idx in 0..=4u8 {
            assert_eq!(reset_app.staged.tuning.vf_offsets_khz.get(&idx), Some(&0));
        }
        assert_eq!(
            reset_app.staged.tuning.vf_offsets_khz.get(&10),
            Some(&-300_000)
        );

        // 3. Limpeza explicita via RestoreDefaultsStaged e via CoreOffsetChanged(+50 -> 0):
        //    nao pode ressuscitar +100 MHz do hardware ao achatar ou editar ponto.
        let _ = reset_app.update(Message::DiscardStagedChanges);
        assert!(!reset_app.vf_offsets_explicitly_cleared);
        assert_eq!(
            reset_app.staged.tuning.vf_offsets_khz.get(&0),
            Some(&100_000)
        );

        let _ = reset_app.update(Message::RestoreDefaultsStaged);
        assert!(reset_app.vf_offsets_explicitly_cleared);
        assert!(reset_app.staged.tuning.vf_offsets_khz.is_empty());
        assert_eq!(reset_app.current_staged_core_mode(), CoreMode::NvmlOffset);

        let _ = reset_app.update(Message::VfPointSelected(2));
        let _ = reset_app.update(Message::VfPointStepDeltaKhz(12_500));
        assert_eq!(
            reset_app.staged.tuning.vf_offsets_khz.get(&2),
            Some(&12_500)
        );
        assert_eq!(
            reset_app.staged.tuning.vf_offsets_khz.get(&0),
            Some(&0),
            "editar ponto apos RestoreDefaultsStaged nao pode ressuscitar +100 MHz em outros pontos"
        );

        // CoreOffsetChanged(+50) seguido de CoreOffsetChanged(0) + Flatten -> stock, nao +100 MHz
        let _ = reset_app.update(Message::DiscardStagedChanges);
        let _ = reset_app.update(Message::CoreOffsetChanged(50));
        let _ = reset_app.update(Message::CoreOffsetChanged(0));
        assert!(reset_app.vf_offsets_explicitly_cleared);
        assert_eq!(reset_app.current_staged_core_mode(), CoreMode::NvmlOffset);
        let _ = reset_app.update(Message::VfFlattenFrom {
            v_cap_mv: 900,
            f_cap_khz: None,
        });
        assert_eq!(
            reset_app.vf_active_cap.map(|c| c.cap_freq_khz),
            Some(1_750_000)
        );
        assert_eq!(reset_app.staged.tuning.vf_offsets_khz.get(&0), Some(&0));

        // VfResetCurve seguido de CoreOffsetChanged(+150) + Flatten -> incorpora +150 MHz sem duplicar +100 MHz
        let _ = reset_app.update(Message::DiscardStagedChanges);
        let _ = reset_app.update(Message::VfResetCurve);
        let _ = reset_app.update(Message::CoreOffsetChanged(150));
        let _ = reset_app.update(Message::VfFlattenFrom {
            v_cap_mv: 900,
            f_cap_khz: None,
        });
        assert_eq!(
            reset_app.staged.tuning.vf_offsets_khz.get(&0),
            Some(&150_000)
        );
        assert_eq!(
            reset_app
                .vf_active_cap
                .map(|c| (c.cap_freq_khz, c.incorporated_global_offset_khz)),
            Some((1_900_000, 150_000))
        );
    }

    #[test]
    fn vf_fractional_mv_and_same_integer_mv_anchor_identity_preserved_until_manual_edit() {
        // 1. Ponto fracionario Pascal 893_750 uV (entre 887_500 uV e 900_000 uV):
        //    preenchimento automatico e VfFillCapFromSelected resolvem de volta para #44 (893.75 mV).
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        let fractional_curve = vec![
            VfPoint {
                index: 43,
                voltage_uv: 887_500,
                base_freq_khz: 1_645_500,
                effective_freq_khz: 1_645_500,
                offset_khz: 0,
            },
            VfPoint {
                index: 44,
                voltage_uv: 893_750,
                base_freq_khz: 1_658_500,
                effective_freq_khz: 1_658_500,
                offset_khz: 0,
            },
            VfPoint {
                index: 45,
                voltage_uv: 900_000,
                base_freq_khz: 1_683_500,
                effective_freq_khz: 1_683_500,
                offset_khz: 0,
            },
            VfPoint {
                index: 46,
                voltage_uv: 950_000,
                base_freq_khz: 1_783_500,
                effective_freq_khz: 1_783_500,
                offset_khz: 0,
            },
        ];
        let epoch = app.daemon_epoch;
        let _ = app.update(Message::VfCurveLoaded(epoch, Ok(fractional_curve)));
        let _ = app.update(Message::SelectScreen(Screen::VfCurve));

        // Preenchimento automatico ao clicar em #44 (893_750 uV) com vf_cap_mv_input vazio
        let _ = app.update(Message::VfPointSelected(1));
        assert_eq!(app.vf_cap_mv_input, "893.75");
        assert_eq!(app.vf_cap_anchor_index, Some(44));
        let hint = crate::views::vf_curve::build_reachable_range_hint(&app);
        assert!(
            hint.contains("Ancora #44 (893.75 mV)"),
            "preview deve apontar para #44 (893.75 mV), obtido: {hint}"
        );

        let _ = app.update(Message::VfFlattenConfigured);
        assert!(app.vf_curve_error.is_none());
        let cap_auto = app.vf_active_cap.expect("teto ativo em 893.75 mV");
        assert_eq!(cap_auto.anchor_index, 44);
        assert_eq!(cap_auto.anchor_voltage_uv, 893_750);
        assert_eq!(cap_auto.cap_freq_khz, 1_658_500);
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&44), Some(&0));
        assert_eq!(app.staged.tuning.vf_offsets_khz.get(&45), Some(&-25_000));

        // VfFillCapFromSelected tambem resolve de volta para #44 (893_750 uV)
        let _ = app.update(Message::DiscardStagedChanges);
        let _ = app.update(Message::VfPointSelected(1));
        let _ = app.update(Message::VfFillCapFromSelected);
        assert_eq!(app.vf_cap_mv_input, "893.75");
        assert_eq!(app.vf_cap_anchor_index, Some(44));
        let _ = app.update(Message::VfCapMhzInputChanged(String::new()));
        let _ = app.update(Message::VfFlattenConfigured);
        assert_eq!(
            app.vf_active_cap
                .map(|c| (c.anchor_index, c.anchor_voltage_uv)),
            Some((44, 893_750))
        );

        // 2. Pontos com mV inteiro (875, 900, 950 mV) permanecem inalterados ("875", "900", "950")
        let mut int_app = sample_app_with_data();
        if let Some(diag) = int_app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        let int_epoch = int_app.daemon_epoch;
        let _ = int_app.update(Message::VfCurveLoaded(
            int_epoch,
            Ok(sample_pascal_vf_curve()),
        ));
        for (idx, expected_str, expected_uv) in [
            (3usize, "875", 875_000u32),
            (4usize, "900", 900_000u32),
            (6usize, "950", 950_000u32),
        ] {
            let _ = int_app.update(Message::VfPointSelected(idx));
            let _ = int_app.update(Message::VfFillCapFromSelected);
            assert_eq!(int_app.vf_cap_mv_input, expected_str);
            let _ = int_app.update(Message::VfCapMhzInputChanged(String::new()));
            let _ = int_app.update(Message::VfFlattenConfigured);
            assert_eq!(
                int_app.vf_active_cap.map(|c| c.anchor_voltage_uv),
                Some(expected_uv)
            );
            let _ = int_app.update(Message::DiscardStagedChanges);
        }

        // 3. Dois pontos no mesmo milivolt inteiro (ambiguidade onde u32 mV ou ate mesma tensao nao basta):
        //    identidade da ancora #21 e retida ate edicao manual de VfCapMvInputChanged ou nova selecao.
        let mut ambig_app = sample_app_with_data();
        if let Some(diag) = ambig_app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        let ambig_curve = vec![
            VfPoint {
                index: 20,
                voltage_uv: 893_500,
                base_freq_khz: 1_650_000,
                effective_freq_khz: 1_650_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 21,
                voltage_uv: 893_500,
                base_freq_khz: 1_662_500,
                effective_freq_khz: 1_662_500,
                offset_khz: 0,
            },
            VfPoint {
                index: 22,
                voltage_uv: 900_000,
                base_freq_khz: 1_687_500,
                effective_freq_khz: 1_687_500,
                offset_khz: 0,
            },
        ];
        let ambig_epoch = ambig_app.daemon_epoch;
        let _ = ambig_app.update(Message::VfCurveLoaded(ambig_epoch, Ok(ambig_curve)));
        let _ = ambig_app.update(Message::VfPointSelected(1)); // #21
        let _ = ambig_app.update(Message::VfFillCapFromSelected);
        assert_eq!(ambig_app.vf_cap_mv_input, "893.5");
        assert_eq!(ambig_app.vf_cap_anchor_index, Some(21));

        let ambig_hint = crate::views::vf_curve::build_reachable_range_hint(&ambig_app);
        assert!(
            ambig_hint.contains("Ancora #21 (893.5 mV)"),
            "preview deve reter ancora #21, obtido: {ambig_hint}"
        );

        let _ = ambig_app.update(Message::VfCapMhzInputChanged(String::new()));
        let _ = ambig_app.update(Message::VfFlattenConfigured);
        assert_eq!(
            ambig_app
                .vf_active_cap
                .map(|c| (c.anchor_index, c.cap_freq_khz)),
            Some((21, 1_662_500))
        );
        assert!(!ambig_app.staged.tuning.vf_offsets_khz.contains_key(&20));
        assert_eq!(ambig_app.staged.tuning.vf_offsets_khz.get(&21), Some(&0));
        assert_eq!(
            ambig_app.staged.tuning.vf_offsets_khz.get(&22),
            Some(&-25_000)
        );

        // Edicao manual de VfCapMvInputChanged invalida a ancora retida (#21 -> None) e resolve por tensao (#20)
        let _ = ambig_app.update(Message::DiscardStagedChanges);
        let _ = ambig_app.update(Message::VfPointSelected(1));
        let _ = ambig_app.update(Message::VfFillCapFromSelected);
        assert_eq!(ambig_app.vf_cap_anchor_index, Some(21));
        let _ = ambig_app.update(Message::VfCapMvInputChanged(String::from("893.5")));
        assert!(ambig_app.vf_cap_anchor_index.is_none());
        let _ = ambig_app.update(Message::VfCapMhzInputChanged(String::new()));
        let _ = ambig_app.update(Message::VfFlattenConfigured);
        assert_eq!(
            ambig_app.vf_active_cap.map(|c| c.anchor_index),
            Some(20),
            "apos edicao manual, snap por tensao deve escolher o primeiro ponto >= 893_500 uV (#20)"
        );

        // Selecionar outro ponto tambem invalida a ancora retida
        let _ = ambig_app.update(Message::VfPointSelected(1));
        let _ = ambig_app.update(Message::VfFillCapFromSelected);
        assert_eq!(ambig_app.vf_cap_anchor_index, Some(21));
        let _ = ambig_app.update(Message::VfPointSelected(2));
        assert!(ambig_app.vf_cap_anchor_index.is_none());
    }

    #[test]
    fn vf_edit_revision_guards_all_batch_apply_completion_paths() {
        let setup_app = || {
            let mut app = sample_app_with_data();
            if let Some(diag) = app.daemon_diagnostics.as_mut() {
                diag.vf_write_validated = true;
            }
            let epoch = app.daemon_epoch;
            let _ = app.update(Message::VfCurveLoaded(epoch, Ok(sample_pascal_vf_curve())));
            let _ = app.update(Message::SelectScreen(Screen::VfCurve));
            app
        };

        // 1. Caminho Ok(outcome): reset V/F in-flight preserva vf_offsets_explicitly_cleared;
        //    sem edicao concorrente, limpa normalmente.
        let mut app_ok = setup_app();
        let epoch = app_ok.daemon_epoch;
        let _ = app_ok.update(Message::VfFlattenFrom {
            v_cap_mv: 900,
            f_cap_khz: None,
        });
        let _ = app_ok.update(Message::ApplyStagedChanges);
        let _ = app_ok.update(Message::VfResetCurve);
        assert!(app_ok.vf_offsets_explicitly_cleared);
        let _ = app_ok.update(Message::BatchApplyFinished(
            epoch,
            Ok(BatchApplyOutcome {
                done: vec![String::from("Curva V/F")],
                pending_display_change: None,
            }),
        ));
        assert!(
            app_ok.vf_offsets_explicitly_cleared,
            "nova intencao V/F in-flight deve impedir BatchApplyFinished(Ok) de limpar a flag"
        );

        let mut app_ok_clean = setup_app();
        app_ok_clean.vf_offsets_explicitly_cleared = true;
        let _ = app_ok_clean.update(Message::VfPointDragged(4, -25_000));
        app_ok_clean.vf_offsets_explicitly_cleared = true;
        let _ = app_ok_clean.update(Message::ApplyStagedChanges);
        let _ = app_ok_clean.update(Message::BatchApplyFinished(
            app_ok_clean.daemon_epoch,
            Ok(BatchApplyOutcome {
                done: vec![String::from("Curva V/F")],
                pending_display_change: None,
            }),
        ));
        assert!(
            !app_ok_clean.vf_offsets_explicitly_cleared,
            "sem edicao concorrente, BatchApplyFinished(Ok) deve limpar a flag"
        );

        // 2. Caminho Err((_, true)) sem progress.recorded (falha de persistencia)
        let mut app_persist = setup_app();
        let p_epoch = app_persist.daemon_epoch;
        let _ = app_persist.update(Message::VfFlattenFrom {
            v_cap_mv: 900,
            f_cap_khz: None,
        });
        let _ = app_persist.update(Message::ApplyStagedChanges);
        let _ = app_persist.update(Message::RestoreDefaultsStaged);
        assert!(app_persist.vf_offsets_explicitly_cleared);
        let _ = app_persist.update(Message::BatchApplyFinished(
            p_epoch,
            Err((String::from("falha ao salvar perfil"), true)),
        ));
        assert!(
            app_persist.vf_offsets_explicitly_cleared,
            "reset in-flight deve permanecer protegido em persistence_pending sem progress.recorded"
        );

        let mut app_persist_clean = setup_app();
        let pc_epoch = app_persist_clean.daemon_epoch;
        let _ = app_persist_clean.update(Message::VfFlattenFrom {
            v_cap_mv: 900,
            f_cap_khz: None,
        });
        app_persist_clean.vf_offsets_explicitly_cleared = true;
        let _ = app_persist_clean.update(Message::ApplyStagedChanges);
        let _ = app_persist_clean.update(Message::BatchApplyFinished(
            pc_epoch,
            Err((String::from("falha ao salvar perfil"), true)),
        ));
        assert!(!app_persist_clean.vf_offsets_explicitly_cleared);

        // 3. Caminho apply_completed_progress (progress.recorded = true, progress.vf_done = true)
        let mut app_prog = setup_app();
        let pr_epoch = app_prog.daemon_epoch;
        let _ = app_prog.update(Message::VfFlattenFrom {
            v_cap_mv: 900,
            f_cap_khz: None,
        });
        let _ = app_prog.update(Message::ApplyStagedChanges);
        if let Some(ref progress) = app_prog.pending_apply_progress {
            let mut guard = progress.lock().unwrap();
            guard.recorded = true;
            guard.vf_done = true;
        }
        let _ = app_prog.update(Message::VfResetCurve);
        assert!(app_prog.vf_offsets_explicitly_cleared);
        let _ = app_prog.update(Message::BatchApplyFinished(
            pr_epoch,
            Err((String::from("falha ao salvar boot.toml"), true)),
        ));
        assert!(
            app_prog.vf_offsets_explicitly_cleared,
            "reset in-flight deve permanecer protegido em apply_completed_progress"
        );

        let mut app_prog_clean = setup_app();
        let prc_epoch = app_prog_clean.daemon_epoch;
        let _ = app_prog_clean.update(Message::VfFlattenFrom {
            v_cap_mv: 900,
            f_cap_khz: None,
        });
        app_prog_clean.vf_offsets_explicitly_cleared = true;
        let _ = app_prog_clean.update(Message::ApplyStagedChanges);
        if let Some(ref progress) = app_prog_clean.pending_apply_progress {
            let mut guard = progress.lock().unwrap();
            guard.recorded = true;
            guard.vf_done = true;
        }
        let _ = app_prog_clean.update(Message::BatchApplyFinished(
            prc_epoch,
            Err((String::from("falha ao salvar boot.toml"), true)),
        ));
        assert!(!app_prog_clean.vf_offsets_explicitly_cleared);
    }

    #[test]
    fn vf_edit_revision_guards_forced_snapshot_sync_in_flight() {
        let hw_curve_100: Vec<VfPoint> = sample_pascal_vf_curve()
            .into_iter()
            .map(|mut p| {
                p.offset_khz = 100_000;
                p.effective_freq_khz = p.base_freq_khz + 100_000;
                p
            })
            .collect();

        // 1. Com RestoreDefaultsStaged in-flight (vf_offsets_khz continua vazio == capture,
        //    mas vf_edit_revision avancou), forced-sync NAO sobrescreve staging nem limpa a flag.
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        app.vf_curve = hw_curve_100.clone();
        app.vf_curve_generation = app.apply_generation;
        app.clear_tuning_dirty_on_snapshot = true;
        let capture = app.staged.tuning.clone();
        let _ = app.fetch_daemon_snapshot_task();
        assert!(app.forced_snapshot_vf_edit_revision.is_some());

        let _ = app.update(Message::RestoreDefaultsStaged);
        assert!(app.vf_offsets_explicitly_cleared);
        assert!(app.staged.tuning.vf_offsets_khz.is_empty());

        let mut tel = sample_telemetry();
        tel.core_offset_mhz = 0;
        let snap = crate::ipc::DaemonSnapshot {
            telemetry: tel,
            diagnostics: app.daemon_diagnostics.clone().unwrap(),
            profiles: Vec::new(),
            boot_profile: GpuProfile::stock_default(),
            leases: Vec::new(),
        };
        let _ = app.update(Message::ForcedDaemonSnapshotLoaded(
            app.daemon_epoch,
            capture,
            Ok(Box::new(snap.clone())),
        ));
        assert!(
            app.vf_offsets_explicitly_cleared,
            "forced-sync nao pode limpar vf_offsets_explicitly_cleared apos edicao in-flight"
        );
        assert!(
            app.staged.tuning.vf_offsets_khz.is_empty(),
            "forced-sync nao pode sobrescrever staging com offsets do hardware apos edicao in-flight"
        );

        // 2. Com revisao inalterada, forced-sync sincroniza normalmente e limpa a flag.
        let mut clean_app = sample_app_with_data();
        if let Some(diag) = clean_app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        clean_app.vf_curve = hw_curve_100;
        clean_app.vf_curve_generation = clean_app.apply_generation;
        clean_app.clear_tuning_dirty_on_snapshot = true;
        let clean_capture = clean_app.staged.tuning.clone();
        let _ = clean_app.fetch_daemon_snapshot_task();

        let _ = clean_app.update(Message::ForcedDaemonSnapshotLoaded(
            clean_app.daemon_epoch,
            clean_capture,
            Ok(Box::new(snap)),
        ));
        assert!(!clean_app.vf_offsets_explicitly_cleared);
        assert_eq!(
            clean_app.applied.tuning.vf_offsets_khz.get(&0),
            Some(&100_000)
        );
        assert_eq!(
            clean_app.staged.tuning.vf_offsets_khz.get(&0),
            Some(&100_000)
        );
    }

    #[test]
    fn vf_edit_revision_guards_profile_apply_completion_against_inflight_reset() {
        let mut prof = GpuProfile::stock_default();
        prof.name = String::from("uv_perfil");
        prof.core.mode = CoreMode::NvApiVfCurve;
        prof.core.point_offsets_khz.insert(4, 100_000);

        // 1. ApplySelectedProfileNow seguido de RestoreDefaultsStaged (mesmo com TuningState igual):
        //    ProfileAppliedFinished NAO pode limpar vf_offsets_explicitly_cleared nem forcar sync.
        let mut app = sample_app_with_data();
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        app.selected_profile_name = Some(prof.name.clone());
        app.selected_profile_detail = Some(prof.clone());
        app.selected_profile_baseline = Some(prof.clone());

        let _ = app.update(Message::ApplySelectedProfileNow);
        assert!(app.pending_profile_apply.is_some());
        let submitted_tuning = app
            .pending_profile_apply
            .as_ref()
            .unwrap()
            .submitted_tuning
            .clone();

        let _ = app.update(Message::RestoreDefaultsStaged);
        assert_eq!(
            app.staged.tuning, submitted_tuning,
            "TuningState coincide com submitted_tuning, exercitando o bug de depender so de staging_unchanged"
        );
        assert!(app.vf_offsets_explicitly_cleared);

        let _ = app.update(Message::ProfileAppliedFinished(
            app.daemon_epoch,
            String::from("Perfil aplicado."),
            Ok(()),
        ));
        assert!(
            app.vf_offsets_explicitly_cleared,
            "ProfileAppliedFinished nao pode limpar vf_offsets_explicitly_cleared apos RestoreDefaultsStaged in-flight"
        );
        assert!(
            app.forced_snapshot_generation.is_none(),
            "ProfileAppliedFinished nao pode agendar forced-sync quando vf_edit_revision mudou"
        );

        // 2. Sem edicao concorrente: limpa vf_offsets_explicitly_cleared e agenda forced-sync normalmente.
        let mut clean_app = sample_app_with_data();
        if let Some(diag) = clean_app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        clean_app.selected_profile_name = Some(prof.name.clone());
        clean_app.selected_profile_detail = Some(prof.clone());
        clean_app.selected_profile_baseline = Some(prof);
        clean_app.vf_offsets_explicitly_cleared = true;

        let _ = clean_app.update(Message::ApplySelectedProfileNow);
        let _ = clean_app.update(Message::ProfileAppliedFinished(
            clean_app.daemon_epoch,
            String::from("Perfil aplicado."),
            Ok(()),
        ));
        assert!(!clean_app.vf_offsets_explicitly_cleared);
        assert_eq!(
            clean_app.forced_snapshot_generation,
            Some(clean_app.apply_generation)
        );
    }

    #[test]
    fn m1a_display_apply_failure_reverts_staged_mode_and_keeps_error_visible() {
        let mut app = sample_app_with_data();
        app.active_screen = Screen::Resolution;
        app.applied.display.selected_mode_id = String::from("2");
        app.staged.display.selected_mode_id = String::from("30");

        let epoch = app.daemon_epoch;
        let _ = app.update(Message::ApplyStagedChanges);
        assert!(app.apply_in_flight);

        if let Some(ref progress) = app.pending_apply_progress {
            let mut guard = progress.lock().unwrap();
            guard.recorded = true;
            guard.display_failed = true;
        }

        let err_msg = String::from("KWin rejeitou modo '30' (1280x1080@179.801 Hz, custom)");
        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Err((err_msg.clone(), false)),
        ));

        assert!(!app.apply_in_flight);
        assert_eq!(app.applied.display.selected_mode_id, "2");
        assert_eq!(
            app.staged.display.selected_mode_id, "2",
            "staged.display deve voltar para o modo aplicado quando ApplyMode falhar"
        );
        assert!(
            compute_diff(&app.applied, &app.staged).is_empty(),
            "nao pode restar pendencia travada apos rejeicao de ApplyMode"
        );
        assert!(!app.failed_domains.contains(&ChangeDomain::Display));
        assert_eq!(app.last_apply_error.as_deref(), Some(err_msg.as_str()));
        assert!(app
            .toast
            .as_ref()
            .is_some_and(|t| t.level == ToastLevel::Error && t.message.contains("30")));

        // Se o usuario selecionou outro modo enquanto o ApplyMode anterior estava em voo,
        // a selecao mais recente deve ser preservada.
        app.staged.display.selected_mode_id = String::from("30");
        let _ = app.update(Message::ApplyStagedChanges);
        let _ = app.update(Message::SelectMode(String::from("3")));
        if let Some(ref progress) = app.pending_apply_progress {
            let mut guard = progress.lock().unwrap();
            guard.recorded = true;
            guard.display_failed = true;
        }
        let _ = app.update(Message::BatchApplyFinished(epoch, Err((err_msg, false))));
        assert_eq!(app.staged.display.selected_mode_id, "3");
    }

    #[test]
    fn m1a_tuning_failure_before_apply_mode_preserves_staged_display_mode() {
        let mut app = sample_app_with_data();
        app.applied.display.selected_mode_id = String::from("2");
        app.staged.display.selected_mode_id = String::from("3");
        app.staged.tuning.core_offset_mhz = 100;

        let epoch = app.daemon_epoch;
        let _ = app.update(Message::ApplyStagedChanges);
        assert!(app.apply_in_flight);

        if let Some(ref progress) = app.pending_apply_progress {
            let mut guard = progress.lock().unwrap();
            guard.recorded = true;
            // ApplyProfile falhou antes de ApplyMode rodar -> display_failed permanece false.
        }

        let _ = app.update(Message::BatchApplyFinished(
            epoch,
            Err((String::from("Polkit negado"), false)),
        ));
        assert_eq!(
            app.staged.display.selected_mode_id, "3",
            "falha anterior em Tuning nao deve descartar selecao de modo de video"
        );
    }

    #[test]
    fn m1a_kde_snapshot_clears_staged_mode_when_removed_custom_mode_disappears() {
        let mut app = sample_app_with_data();
        app.applied.display.selected_mode_id = String::from("1");
        app.staged.display.selected_mode_id = String::from("30");
        app.failed_domains.insert(ChangeDomain::Display);

        let snap = crate::ipc::KdeSnapshot {
            diagnostics: app.kde_diagnostics.clone().unwrap(),
            outputs: app.outputs.clone(),
            pending_change: PendingDisplayChange::none(),
            scaling_capabilities: BTreeMap::new(),
        };
        let _ = app.update(Message::KdeSnapshotLoaded(app.kde_epoch, Ok(snap)));

        let expected_mode = app.outputs[0].current_mode_id.clone();
        assert_eq!(
            app.staged.display.selected_mode_id, expected_mode,
            "modo customizado removido nao pode permanecer preso em staged.display"
        );
        assert!(!app.failed_domains.contains(&ChangeDomain::Display));
    }

    #[test]
    fn m1a_add_custom_mode_blocks_out_of_edid_range_before_ipc() {
        let mut app = sample_app_with_data();
        app.selected_edid_limits = Some(EdidLimitsUi {
            min_v_hz: 48,
            max_v_hz: 180,
            min_h_khz: 200,
            max_h_khz: 200,
            max_pclk_mhz: 600,
        });
        app.custom_mode_form.width = String::from("1280");
        app.custom_mode_form.height = String::from("1080");
        app.custom_mode_form.refresh_hz = String::from("179");
        app.custom_mode_form.timing = TimingChoice::Reduced;

        let _ = app.update(Message::AddCustomMode);
        assert!(
            !app.busy_action,
            "AddCustomMode fora do limite EDID deve bloquear antes de disparar IPC"
        );
        assert!(app
            .toast
            .as_ref()
            .is_some_and(|t| t.level == ToastLevel::Error && t.message.contains("AVISO EDID")));
    }

    #[test]
    fn m1a_custom_mode_removed_resets_staged_when_pointing_to_custom_mode() {
        let mut app = sample_app_with_data();
        app.outputs[0].modes.push(DisplayModeInfo {
            id: String::from("30"),
            width: 1280,
            height: 1080,
            refresh_mhz: 179_801,
            is_current: false,
            is_preferred: false,
            is_custom: true,
        });
        app.applied.display.selected_mode_id = String::from("1");
        app.staged.display.selected_mode_id = String::from("30");
        app.busy_action = true;

        let _ = app.update(Message::CustomModeRemoved(Ok(())));
        assert!(!app.busy_action);
        assert_eq!(
            app.staged.display.selected_mode_id, "1",
            "remover modo customizado deve limpar selecao staged de modo custom para evitar ID deslocado"
        );
    }

    #[test]
    fn parse_start_screen_supports_known_aliases_and_ignores_unknown() {
        assert_eq!(parse_start_screen("realtime"), Some(Screen::Realtime));
        assert_eq!(parse_start_screen(" VF "), Some(Screen::VfCurve));
        assert_eq!(parse_start_screen("vf_curve"), Some(Screen::VfCurve));
        assert_eq!(parse_start_screen("fan"), Some(Screen::FanControl));
        assert_eq!(parse_start_screen("fan_control"), Some(Screen::FanControl));
        assert_eq!(parse_start_screen("resolution"), Some(Screen::Resolution));
        assert_eq!(parse_start_screen("color"), Some(Screen::DesktopColor));
        assert_eq!(
            parse_start_screen("desktop_color"),
            Some(Screen::DesktopColor)
        );
        assert_eq!(parse_start_screen("overview"), Some(Screen::Overview));
        assert_eq!(parse_start_screen("clocks"), Some(Screen::ClocksPower));
        assert_eq!(parse_start_screen("3d"), Some(Screen::Manage3d));
        assert_eq!(parse_start_screen("profiles"), Some(Screen::AppProfiles));
        assert_eq!(parse_start_screen("logs"), Some(Screen::DaemonLogs));
        assert_eq!(parse_start_screen(""), None);
        assert_eq!(parse_start_screen("invalida"), None);
    }

    #[test]
    fn switching_three_d_scope_isolates_env_3d_and_auto_selects_first_profile() {
        let mut app = sample_app_with_data();
        app.saved_profiles = vec![String::from("cs2"), String::from("cyberpunk")];
        let epoch = app.daemon_epoch;

        // Switching from Global -> Program auto-selects the first saved profile.
        let _ = app.update(Message::SelectThreeDScope(ThreeDScope::Program));
        assert_eq!(app.selected_three_d_program.as_deref(), Some("cs2"));

        let mut prof = GpuProfile::stock_default();
        prof.name = String::from("cs2");
        prof.env_3d
            .insert(String::from("DXVK_FRAME_RATE"), String::from("177"));
        let _ = app.update(Message::ThreeDProgramLoaded(
            epoch,
            app.three_d_detail_request_id,
            Ok(Box::new(prof)),
        ));
        assert!(app.selected_three_d_program_ready());
        assert_eq!(
            app.staged.three_d.env_3d.get("DXVK_FRAME_RATE"),
            Some(&String::from("177"))
        );

        // Stage a program edit, then switch back to Global: env_3d must be cleared in both
        // applied and staged so program values never leak into Global or block tuning applies.
        let _ = app.update(Message::SetThreeDOption(
            String::from("DXVK_ASYNC"),
            String::from("1"),
        ));
        let _ = app.update(Message::SelectThreeDScope(ThreeDScope::Global));
        assert!(app.applied.three_d.env_3d.is_empty());
        assert!(app.staged.three_d.env_3d.is_empty());
        assert!(app.three_d_program_detail.is_none());

        // An unrelated tuning change in Global scope must still plan cleanly.
        let _ = app.update(Message::CoreOffsetChanged(50));
        assert!(validate_batch_apply_plan(&app).is_ok());
    }
}
