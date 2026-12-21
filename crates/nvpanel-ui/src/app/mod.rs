//! Maquina de estados principal (`NvPanelApp`) da Fase B do `nvpanel-ui`.
//! Conecta `state`, `staged`, `shell`, `ipc`, `widgets` e as 10 telas em `views/`.

mod apply;
mod sync;
mod update;
mod update_display;
mod update_profiles;

#[cfg(test)]
pub(crate) use apply::{combine_log_results, validate_batch_apply_plan};

use crate::shell;
use crate::staged::AppSettingsSnapshot;
use crate::state::{
    Category, CustomModeForm, EdidLimitsUi, LogFilter, LogRecord, Message, NewProfileModal,
    PollingInterval, Screen, ServiceStatus, TelemetryHistory, ThreeDScope, ToastLevel, ToastState,
    TopMenuKind, THREE_D_OPTIONS,
};
use crate::theme;
use crate::widgets::ChartCaches;
use iced::{time, Element, Subscription, Task, Theme};
use nvpanel_core::{
    DisplayOutputInfo, GpuProfile, GpuTelemetry, KdeDiagnostics, LeaseInfo, PendingDisplayChange,
    SystemDiagnostics, VfPoint,
};
use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

const TOAST_AUTO_DISMISS_TICKS: u8 = 5;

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

    // Buffers de texto / selecoes locais
    pub core_offset_input: String,
    pub mem_offset_input: String,
    pub power_limit_input: String,
    pub selected_vf_point_idx: Option<usize>,
    pub selected_output: Option<String>,
    pub selected_edid_limits: Option<EdidLimitsUi>,
    pub custom_mode_form: CustomModeForm,
    pub selected_color_channel: crate::state::ColorChannelSelection,
    pub three_d_scope: ThreeDScope,
    pub selected_three_d_program: Option<String>,
    pub selected_three_d_key: String,
    pub selected_profile_name: Option<String>,
    pub selected_profile_detail: Option<GpuProfile>,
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
    pub logs_in_flight: bool,
    pub busy_action: bool,
    pub profile_detail_request_id: u64,

    // Cache de geometria dos widgets Canvas
    pub chart_caches: ChartCaches,
}

impl NvPanelApp {
    pub fn new() -> (Self, Task<Message>) {
        let mut app = Self::new_headless();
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
            selected_vf_point_idx: None,
            selected_output: None,
            selected_edid_limits: None,
            custom_mode_form: CustomModeForm::default(),
            selected_color_channel: crate::state::ColorChannelSelection::All,
            three_d_scope: ThreeDScope::Global,
            selected_three_d_program: None,
            selected_three_d_key: String::from(THREE_D_OPTIONS[0].key),
            selected_profile_name: None,
            selected_profile_detail: None,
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
            logs_in_flight: false,
            busy_action: false,
            profile_detail_request_id: 0,
            applied,
            staged,
            apply_in_flight: false,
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
            vram_used_mb: 640,
            vram_total_mb: 6144,
            active_profile: String::from("stock"),
            active_lease_count: 0,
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
        assert_eq!(TimingChoice::Reduced.to_string(), "CVT-RB (Reduzido)");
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
            Err(String::from("Polkit negado")),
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
}
