//! Maquina de estados principal (`NvPanelApp`) da Fase B do `nvpanel-ui`.
//! Conecta `state`, `staged`, `shell`, `ipc` e as 10 telas em `views/`.

use crate::ipc;
use crate::shell;
use crate::staged::{compute_diff, AppSettingsSnapshot, ChangeDomain, TuningState};
use crate::state::{
    parse_watts_to_mw, read_output_edid_limits, Category, ColorChannelSelection, CustomModeForm,
    EdidLimitsUi, LogFilter, LogRecord, Message, NewProfileModal, PollingInterval, Screen,
    ServiceStatus, TelemetryHistory, ThreeDScope, ToastLevel, ToastState, TopMenuKind,
    THREE_D_OPTIONS,
};
use crate::theme;
use crate::views::daemon_logs::build_diagnostics_report;
use iced::{clipboard, time, window, Element, Subscription, Task, Theme};
use nvpanel_core::{
    validate_profile_name, validate_vibrance, ColorCalibration, ColorRangeKind, ColorSpaceKind,
    DisplayOutputInfo, FanMode, GpuProfile, GpuTelemetry, KdeDiagnostics, LeaseInfo,
    PendingDisplayChange, SystemDiagnostics, VfPoint, CORE_OFFSET_MAX_MHZ, CORE_OFFSET_MIN_MHZ,
    MEM_OFFSET_MAX_MHZ, MEM_OFFSET_MIN_MHZ,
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
    pub selected_color_channel: ColorChannelSelection,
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
            selected_color_channel: ColorChannelSelection::All,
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

    fn show_toast(&mut self, level: ToastLevel, message: impl Into<String>) {
        self.toast = Some(ToastState {
            level,
            message: message.into(),
            remaining_ticks: TOAST_AUTO_DISMISS_TICKS,
        });
    }

    fn sync_input_buffers_from_staged(&mut self) {
        self.core_offset_input = self.staged.tuning.core_offset_mhz.to_string();
        self.mem_offset_input = self.staged.tuning.mem_offset_mhz.to_string();
        self.power_limit_input = format!(
            "{:.1}",
            f64::from(self.staged.tuning.power_limit_mw) / 1000.0
        );
    }

    fn fetch_daemon_snapshot_task(&mut self) -> Task<Message> {
        let epoch = self.daemon_epoch;
        Task::perform(ipc::fetch_daemon_snapshot(), move |res| {
            Message::DaemonSnapshotLoaded(epoch, res.map(Box::new))
        })
    }

    fn fetch_kde_snapshot_task(&mut self) -> Task<Message> {
        let epoch = self.kde_epoch;
        Task::perform(ipc::fetch_kde_snapshot(), move |res| {
            Message::KdeSnapshotLoaded(epoch, res)
        })
    }

    fn fetch_vf_curve_task(&mut self) -> Task<Message> {
        if self.vf_curve_in_flight {
            return Task::none();
        }
        self.vf_curve_in_flight = true;
        let epoch = self.daemon_epoch;
        Task::perform(ipc::fetch_vf_curve(), move |res| {
            Message::VfCurveLoaded(epoch, res)
        })
    }

    fn fetch_logs_task(&mut self) -> Task<Message> {
        if self.logs_in_flight {
            return Task::none();
        }
        self.logs_in_flight = true;
        let epoch = self.daemon_epoch;
        Task::perform(fetch_combined_logs(), move |res| {
            Message::LogsLoaded(epoch, res)
        })
    }

    fn fetch_profile_detail_task(&mut self, name: String) -> Task<Message> {
        self.profile_detail_request_id = self.profile_detail_request_id.wrapping_add(1);
        let req_id = self.profile_detail_request_id;
        let epoch = self.daemon_epoch;
        Task::perform(ipc::fetch_profile(name), move |res| {
            Message::ProfileDetailLoaded(epoch, req_id, res.map(Box::new))
        })
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            // --- Navegacao & Chrome ---
            Message::SelectScreen(screen) => {
                self.open_menu = None;
                self.active_screen = screen;
                self.expanded_categories.insert(screen.category());
                match screen {
                    Screen::VfCurve if self.vf_curve.is_empty() => self.fetch_vf_curve_task(),
                    Screen::DaemonLogs => self.fetch_logs_task(),
                    _ => Task::none(),
                }
            }
            Message::ToggleCategory(cat) => {
                if !self.expanded_categories.remove(&cat) {
                    self.expanded_categories.insert(cat);
                }
                Task::none()
            }
            Message::ToggleTopMenu(kind) => {
                self.open_menu = if self.open_menu == Some(kind) {
                    None
                } else {
                    Some(kind)
                };
                Task::none()
            }
            Message::CloseOverlays => {
                self.open_menu = None;
                Task::none()
            }
            Message::QuickProfileSelected(name) => {
                self.open_menu = None;
                if name == "stock" {
                    let def_pw = self
                        .telemetry
                        .as_ref()
                        .map(|t| t.power_default_mw)
                        .unwrap_or(120_000);
                    self.staged.tuning = TuningState::from_profile(
                        &GpuProfile::stock_default(),
                        def_pw,
                        false,
                    );
                    self.sync_input_buffers_from_staged();
                    self.show_toast(
                        ToastLevel::Info,
                        "Preset 'stock' carregado em staging. Clique em Aplicar.",
                    );
                    Task::none()
                } else {
                    self.selected_profile_name = Some(name.clone());
                    self.fetch_profile_detail_task(name)
                }
            }
            Message::ToggleFullscreenPlaceholder => Task::none(),
            Message::QuitApp => window::get_latest().and_then(window::close),

            // --- Rodape persistente ---
            Message::DiscardStagedChanges => {
                self.staged = self.applied.clone();
                self.sync_input_buffers_from_staged();
                self.show_toast(ToastLevel::Info, "Alteracoes pendentes descartadas.");
                Task::none()
            }
            Message::RestoreDefaultsStaged => {
                let def_pw = self
                    .telemetry
                    .as_ref()
                    .map(|t| t.power_default_mw)
                    .unwrap_or(120_000);
                let mut defaults = AppSettingsSnapshot::stock_defaults(def_pw);
                defaults.display.selected_mode_id = self.applied.display.selected_mode_id.clone();
                defaults.color.target = self.staged.color.target;
                self.staged = defaults;
                self.sync_input_buffers_from_staged();
                self.show_toast(
                    ToastLevel::Warning,
                    "Padroes de fabrica preparados em staging. Clique em Aplicar.",
                );
                Task::none()
            }
            Message::ApplyStagedChanges => self.start_batch_apply(),
            Message::DismissToast => {
                self.toast = None;
                Task::none()
            }

            // --- Polling / Snapshots ---
            Message::Tick => {
                self.now_unix_secs = current_unix_secs();
                if let Some(ref mut toast) = self.toast {
                    if toast.remaining_ticks <= 1 {
                        self.toast = None;
                    } else {
                        toast.remaining_ticks -= 1;
                    }
                }

                let mut tasks = Vec::new();
                if self.should_poll_telemetry() && !self.telemetry_in_flight {
                    self.telemetry_in_flight = true;
                    let epoch = self.daemon_epoch;
                    tasks.push(Task::perform(ipc::fetch_daemon_telemetry(), move |res| {
                        Message::TelemetryLoaded(epoch, res)
                    }));
                }
                if self.pending_change.active
                    && !self.pending_sync_in_flight
                    && matches!(self.kde_status, ServiceStatus::Connected)
                {
                    self.pending_sync_in_flight = true;
                    let epoch = self.kde_epoch;
                    tasks.push(Task::perform(ipc::fetch_pending_change(), move |res| {
                        Message::PendingChangeLoaded(epoch, res)
                    }));
                }
                if self.active_screen == Screen::DaemonLogs && !self.logs_in_flight {
                    tasks.push(self.fetch_logs_task());
                }
                Task::batch(tasks)
            }
            Message::DaemonSnapshotLoaded(epoch, res) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                match res {
                    Ok(snap) => {
                        let was_dirty = !compute_diff(&self.applied, &self.staged).is_empty();
                        self.daemon_status = ServiceStatus::Connected;
                        self.history.push(&snap.telemetry);
                        self.saved_profiles = snap.profiles;
                        self.boot_profile = Some(snap.boot_profile.clone());
                        self.active_leases = snap.leases;
                        self.daemon_diagnostics = Some(snap.diagnostics);

                        let boot_name = (snap.boot_profile.name != "stock")
                            .then_some(snap.boot_profile.name.as_str());
                        let new_tuning = TuningState::from_telemetry(&snap.telemetry, boot_name);
                        self.applied.tuning = new_tuning.clone();
                        if !was_dirty {
                            self.staged.tuning = new_tuning;
                            self.sync_input_buffers_from_staged();
                        }
                        self.telemetry = Some(snap.telemetry);
                        Task::none()
                    }
                    Err(err) => {
                        self.daemon_status = ServiceStatus::Offline(err);
                        Task::none()
                    }
                }
            }
            Message::KdeSnapshotLoaded(epoch, res) => {
                if epoch != self.kde_epoch {
                    return Task::none();
                }
                match res {
                    Ok(snap) => {
                        let color_dirty = self.applied.color != self.staged.color;
                        let disp_dirty = self.applied.display != self.staged.display;
                        self.kde_status = ServiceStatus::Connected;
                        self.kde_diagnostics = Some(snap.diagnostics);
                        self.pending_change = snap.pending_change;
                        self.outputs = snap.outputs;

                        if self.selected_output.is_none()
                            || self
                                .selected_output
                                .as_deref()
                                .is_some_and(|n| !self.outputs.iter().any(|o| o.name == n))
                        {
                            self.selected_output = self
                                .outputs
                                .iter()
                                .find(|o| o.connected && o.enabled)
                                .or_else(|| self.outputs.first())
                                .map(|o| o.name.clone());
                        }
                        if let Some(ref out_name) = self.selected_output {
                            self.selected_edid_limits = read_output_edid_limits(out_name);
                            if let Some(out) = self.outputs.iter().find(|o| o.name == *out_name) {
                                self.applied.display.selected_mode_id = out.current_mode_id.clone();
                                self.applied.color.vibrance = out.vibrance;
                                if out.color_space != ColorSpaceKind::Unknown {
                                    self.applied.color.color_space = out.color_space;
                                }
                                if out.color_range != ColorRangeKind::Unknown {
                                    self.applied.color.color_range = out.color_range;
                                }
                                if !disp_dirty {
                                    self.staged.display = self.applied.display.clone();
                                }
                                if !color_dirty {
                                    self.staged.color.vibrance = self.applied.color.vibrance;
                                    self.staged.color.color_space = self.applied.color.color_space;
                                    self.staged.color.color_range = self.applied.color.color_range;
                                }
                            }
                        }
                        Task::none()
                    }
                    Err(err) => {
                        self.kde_status = ServiceStatus::Offline(err);
                        Task::none()
                    }
                }
            }
            Message::TelemetryLoaded(epoch, res) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.telemetry_in_flight = false;
                match res {
                    Ok(t) => {
                        self.history.push(&t);
                        self.telemetry = Some(t);
                        Task::none()
                    }
                    Err(err) => {
                        self.daemon_status = ServiceStatus::Offline(err);
                        Task::none()
                    }
                }
            }
            Message::VfCurveLoaded(epoch, res) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.vf_curve_in_flight = false;
                if let Ok(points) = res {
                    self.vf_curve = points;
                    if self.selected_vf_point_idx.is_none() && !self.vf_curve.is_empty() {
                        self.selected_vf_point_idx = Some(self.vf_curve.len() / 2);
                    }
                }
                Task::none()
            }
            Message::PendingChangeLoaded(epoch, res) => {
                if epoch != self.kde_epoch {
                    return Task::none();
                }
                self.pending_sync_in_flight = false;
                match res {
                    Ok(p) => self.pending_change = p,
                    Err(err) => self.kde_status = ServiceStatus::Offline(err),
                }
                Task::none()
            }
            Message::LogsLoaded(epoch, res) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.logs_in_flight = false;
                if let Ok(entries) = res {
                    self.logs = entries;
                }
                Task::none()
            }
            Message::ReconnectAll => {
                self.open_menu = None;
                self.daemon_epoch = self.daemon_epoch.wrapping_add(1);
                self.kde_epoch = self.kde_epoch.wrapping_add(1);
                self.daemon_status = ServiceStatus::Connecting;
                self.kde_status = ServiceStatus::Connecting;
                self.apply_in_flight = false;
                self.telemetry_in_flight = false;
                self.pending_sync_in_flight = false;
                self.vf_curve_in_flight = false;
                self.logs_in_flight = false;
                Task::batch([
                    self.fetch_daemon_snapshot_task(),
                    self.fetch_kde_snapshot_task(),
                    self.fetch_vf_curve_task(),
                    self.fetch_logs_task(),
                ])
            }
            Message::ReconnectDaemon => {
                self.daemon_epoch = self.daemon_epoch.wrapping_add(1);
                self.daemon_status = ServiceStatus::Connecting;
                self.apply_in_flight = false;
                self.telemetry_in_flight = false;
                self.vf_curve_in_flight = false;
                Task::batch([self.fetch_daemon_snapshot_task(), self.fetch_vf_curve_task()])
            }
            Message::ReconnectKde => {
                self.kde_epoch = self.kde_epoch.wrapping_add(1);
                self.kde_status = ServiceStatus::Connecting;
                self.pending_sync_in_flight = false;
                self.fetch_kde_snapshot_task()
            }
            Message::ToggleTelemetryPause => {
                self.telemetry_paused = !self.telemetry_paused;
                Task::none()
            }
            Message::ClearTelemetryHistory => {
                self.history.clear();
                Task::none()
            }
            Message::SelectPollingInterval(iv) => {
                self.polling_interval = iv;
                Task::none()
            }

            // --- Resultado do Apply em lote ---
            Message::BatchApplyFinished(epoch, res) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.apply_in_flight = false;
                match res {
                    Ok(applied_labels) => {
                        self.applied = self.staged.clone();
                        let summary = if applied_labels.is_empty() {
                            String::from("Alteracoes aplicadas via zbus.")
                        } else {
                            format!("Aplicado: {}", applied_labels.join(", "))
                        };
                        self.show_toast(ToastLevel::Success, summary);
                        Task::batch([
                            self.fetch_daemon_snapshot_task(),
                            self.fetch_kde_snapshot_task(),
                            self.fetch_logs_task(),
                        ])
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        self.fetch_logs_task()
                    }
                }
            }

            // --- Tela 3: Clocks & Limite de Energia ---
            Message::SelectQuickPreset(name) => self.update(Message::QuickProfileSelected(name)),
            Message::CoreOffsetChanged(v) => {
                let c = v.clamp(CORE_OFFSET_MIN_MHZ, CORE_OFFSET_MAX_MHZ);
                self.staged.tuning.core_offset_mhz = c;
                self.core_offset_input = c.to_string();
                Task::none()
            }
            Message::CoreOffsetInputChanged(s) => {
                self.core_offset_input = s.clone();
                if let Ok(v) = s.trim().parse::<i32>() {
                    self.staged.tuning.core_offset_mhz =
                        v.clamp(CORE_OFFSET_MIN_MHZ, CORE_OFFSET_MAX_MHZ);
                }
                Task::none()
            }
            Message::MemOffsetChanged(v) => {
                let c = v.clamp(MEM_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ);
                self.staged.tuning.mem_offset_mhz = c;
                self.mem_offset_input = c.to_string();
                Task::none()
            }
            Message::MemOffsetInputChanged(s) => {
                self.mem_offset_input = s.clone();
                if let Ok(v) = s.trim().parse::<i32>() {
                    self.staged.tuning.mem_offset_mhz =
                        v.clamp(MEM_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ);
                }
                Task::none()
            }
            Message::PowerLimitPercentChanged(pct) => {
                let def = self
                    .telemetry
                    .as_ref()
                    .map(|t| t.power_default_mw)
                    .unwrap_or(120_000);
                let mw = ((f64::from(def) * f64::from(pct) / 100.0).round() as u32)
                    .clamp(self.power_min_mw(), self.power_max_mw());
                self.staged.tuning.power_limit_mw = mw;
                self.power_limit_input = format!("{:.1}", f64::from(mw) / 1000.0);
                Task::none()
            }
            Message::PowerLimitWattsChanged(w) => {
                let mw = ((f64::from(w) * 1000.0).round() as u32)
                    .clamp(self.power_min_mw(), self.power_max_mw());
                self.staged.tuning.power_limit_mw = mw;
                self.power_limit_input = format!("{:.1}", f64::from(mw) / 1000.0);
                Task::none()
            }
            Message::PowerLimitInputChanged(s) => {
                self.power_limit_input = s.clone();
                if let Ok(mw) = parse_watts_to_mw(&s) {
                    self.staged.tuning.power_limit_mw =
                        mw.clamp(self.power_min_mw(), self.power_max_mw());
                }
                Task::none()
            }
            Message::TempLimitChanged(c) => {
                self.staged.tuning.temp_limit_c = c;
                Task::none()
            }
            Message::TogglePersistBoot(flag) => {
                self.staged.tuning.persist_boot = flag;
                Task::none()
            }

            // --- Tela 4: Curva V/F ---
            Message::VfPointSelected(idx) => {
                self.selected_vf_point_idx = Some(idx);
                Task::none()
            }
            Message::VfPointDragged(pt_idx, offset_khz) => {
                self.staged
                    .tuning
                    .vf_offsets_khz
                    .insert(pt_idx, offset_khz.clamp(-500_000, 300_000));
                Task::none()
            }
            Message::VfPointStepDelta(delta_mhz) => {
                if let Some(idx) = self.selected_vf_point_idx {
                    if let Some(p) = self.vf_curve.get(idx) {
                        let cur = self
                            .staged
                            .tuning
                            .vf_offsets_khz
                            .get(&p.index)
                            .copied()
                            .unwrap_or(p.offset_khz);
                        let next = (cur + delta_mhz * 1000).clamp(-500_000, 300_000);
                        self.staged.tuning.vf_offsets_khz.insert(p.index, next);
                    }
                }
                Task::none()
            }
            Message::VfShiftAll(delta_mhz) => {
                let d = delta_mhz * 1000;
                for p in &self.vf_curve {
                    let cur = self
                        .staged
                        .tuning
                        .vf_offsets_khz
                        .get(&p.index)
                        .copied()
                        .unwrap_or(p.offset_khz);
                    let next = (cur + d).clamp(-500_000, 300_000);
                    self.staged.tuning.vf_offsets_khz.insert(p.index, next);
                }
                Task::none()
            }
            Message::VfFlattenFrom900Mv => {
                if let Some(anchor) = self.vf_curve.iter().find(|p| p.voltage_uv >= 900_000) {
                    let cap_khz = crate::views::charts::effective_vf_khz(
                        anchor,
                        &self.staged.tuning.vf_offsets_khz,
                    );
                    for p in &self.vf_curve {
                        if p.voltage_uv >= 900_000 {
                            let delta = (i64::from(cap_khz) - i64::from(p.base_freq_khz))
                                .clamp(-500_000, 300_000) as i32;
                            self.staged.tuning.vf_offsets_khz.insert(p.index, delta);
                        }
                    }
                }
                Task::none()
            }
            Message::VfResetCurve => {
                self.staged.tuning.vf_offsets_khz.clear();
                Task::none()
            }

            // --- Tela 5: Ventoinhas ---
            Message::FanModeSelected(mode) => {
                self.staged.tuning.fan_mode = mode;
                Task::none()
            }
            Message::ManualFanSpeedChanged(pct) => {
                self.staged.tuning.manual_fan_speed = pct.min(100);
                if pct > 0 {
                    self.staged.tuning.zero_rpm = false;
                }
                Task::none()
            }
            Message::ToggleZeroRpm(flag) => {
                self.staged.tuning.zero_rpm = flag;
                if flag && self.staged.tuning.fan_mode == FanMode::Manual {
                    self.staged.tuning.manual_fan_speed = 0;
                }
                Task::none()
            }
            Message::FanCurveNodeDragged(idx, temp_c, speed_pct) => {
                if let Some(pt) = self.staged.tuning.fan_curve.points.get_mut(idx) {
                    pt.temp_c = temp_c;
                    pt.speed_percent = speed_pct.min(100);
                }
                Task::none()
            }
            Message::FanHysteresisChanged(h) => {
                self.staged.tuning.fan_curve.hysteresis_c = h.clamp(2, 8);
                Task::none()
            }
            Message::FanUpdateIntervalSelected(ms) => {
                self.staged.tuning.fan_update_interval_ms = ms;
                Task::none()
            }
            Message::FanCriticalTempChanged(c) => {
                self.staged.tuning.fan_curve.critical_temp_c = c.clamp(83, 95);
                Task::none()
            }

            // --- Tela 6: Resolucao ---
            Message::SelectOutput(name) => {
                self.selected_output = Some(name.clone());
                self.selected_edid_limits = read_output_edid_limits(&name);
                if let Some(out) = self.outputs.iter().find(|o| o.name == name) {
                    self.applied.display.selected_mode_id = out.current_mode_id.clone();
                    self.staged.display.selected_mode_id = out.current_mode_id.clone();
                    self.applied.color.vibrance = out.vibrance;
                    self.staged.color.vibrance = out.vibrance;
                }
                Task::none()
            }
            Message::SelectMode(id) => {
                self.staged.display.selected_mode_id = id;
                Task::none()
            }
            Message::SelectRefreshForCurrentRes(label) => {
                let target_hz = label
                    .trim_end_matches(" Hz")
                    .trim()
                    .parse::<f64>()
                    .unwrap_or(0.0);
                if let Some(out) = self.active_output() {
                    let cur_id = &self.staged.display.selected_mode_id;
                    if let Some(cur_mode) = out.modes.iter().find(|m| &m.id == cur_id) {
                        if let Some(found) = out.modes.iter().find(|m| {
                            m.width == cur_mode.width
                                && m.height == cur_mode.height
                                && ((f64::from(m.refresh_mhz) / 1000.0) - target_hz).abs() < 0.05
                        }) {
                            self.staged.display.selected_mode_id = found.id.clone();
                        }
                    }
                }
                Task::none()
            }
            Message::ToggleCustomModeForm => {
                self.custom_mode_form.expanded = !self.custom_mode_form.expanded;
                Task::none()
            }
            Message::CustomWidthChanged(v) => {
                self.custom_mode_form.width = v;
                Task::none()
            }
            Message::CustomHeightChanged(v) => {
                self.custom_mode_form.height = v;
                Task::none()
            }
            Message::CustomRefreshChanged(v) => {
                self.custom_mode_form.refresh_hz = v;
                Task::none()
            }
            Message::CustomTimingSelected(t) => {
                self.custom_mode_form.timing = t;
                Task::none()
            }
            Message::AddCustomMode => {
                let Some(out_name) = self.selected_output.clone() else {
                    return Task::none();
                };
                match self.custom_mode_form.build_request(&out_name) {
                    Ok(req) => {
                        self.busy_action = true;
                        Task::perform(ipc::add_custom_mode(req), Message::CustomModeAdded)
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::CustomModeAdded(res) => {
                self.busy_action = false;
                match res {
                    Ok(()) => {
                        self.show_toast(ToastLevel::Success, "Modo customizado adicionado no KWin.");
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::RemoveCustomMode(idx) => {
                let Some(out_name) = self.selected_output.clone() else {
                    return Task::none();
                };
                self.busy_action = true;
                Task::perform(
                    ipc::remove_custom_mode(out_name, idx),
                    Message::CustomModeRemoved,
                )
            }
            Message::CustomModeRemoved(res) => {
                self.busy_action = false;
                match res {
                    Ok(()) => {
                        self.show_toast(ToastLevel::Success, "Modo customizado removido.");
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::ConfirmDisplayChange => {
                let token = self.pending_change.token.clone();
                if token.is_empty() {
                    return Task::none();
                }
                self.busy_action = true;
                Task::perform(
                    ipc::confirm_display_change(token),
                    Message::DisplayChangeActionFinished,
                )
            }
            Message::RevertDisplayChange => {
                self.busy_action = true;
                Task::perform(
                    ipc::revert_display_change(),
                    Message::DisplayChangeActionFinished,
                )
            }
            Message::DisplayChangeActionFinished(res) => {
                self.busy_action = false;
                match res {
                    Ok(()) => {
                        self.pending_change = PendingDisplayChange::none();
                        self.show_toast(ToastLevel::Info, "Alteracao de display concluida.");
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::CopyGamescopeCommand(cmd) => clipboard::write(cmd)
                .map(|()| Message::ClipboardCopied(String::from("Comando Gamescope copiado."))),

            // --- Tela 7: Cor da Area de Trabalho ---
            Message::SelectColorTarget(target) => {
                self.staged.color.target = target;
                Task::none()
            }
            Message::SelectColorChannel(ch) => {
                self.selected_color_channel = ch;
                Task::none()
            }
            Message::VibranceChanged(v) => {
                self.staged.color.vibrance = v.clamp(-1024, 1023);
                Task::none()
            }
            Message::CalibrationGammaChanged(g) => {
                if g.is_finite() {
                    let milli = (g * 1000.0).round().clamp(500.0, 2500.0) as u32;
                    match self.selected_color_channel {
                        ColorChannelSelection::All => {
                            self.staged.color.calibration.gamma_r_milli = milli;
                            self.staged.color.calibration.gamma_g_milli = milli;
                            self.staged.color.calibration.gamma_b_milli = milli;
                        }
                        ColorChannelSelection::Red => {
                            self.staged.color.calibration.gamma_r_milli = milli;
                        }
                        ColorChannelSelection::Green => {
                            self.staged.color.calibration.gamma_g_milli = milli;
                        }
                        ColorChannelSelection::Blue => {
                            self.staged.color.calibration.gamma_b_milli = milli;
                        }
                    }
                }
                Task::none()
            }
            Message::CalibrationBrightnessChanged(b) => {
                if b.is_finite() {
                    self.staged.color.calibration.brightness_milli =
                        (b * 1000.0).round().clamp(-500.0, 500.0) as i32;
                }
                Task::none()
            }
            Message::CalibrationContrastChanged(c) => {
                if c.is_finite() {
                    self.staged.color.calibration.contrast_milli =
                        (c * 1000.0).round().clamp(500.0, 2000.0) as u32;
                }
                Task::none()
            }
            Message::ColorSpaceSelected(space) => {
                self.staged.color.color_space = space;
                Task::none()
            }
            Message::ColorRangeSelected(range) => {
                self.staged.color.color_range = range;
                Task::none()
            }
            Message::ReapplySavedColor => {
                Task::perform(ipc::reapply_saved_color(), Message::SavedColorReapplied)
            }
            Message::SavedColorReapplied(res) => {
                match res {
                    Ok(count) => self.show_toast(
                        ToastLevel::Success,
                        format!("Configuracoes de cor reaplicadas ({count} item(ns))."),
                    ),
                    Err(err) => self.show_toast(ToastLevel::Error, err),
                }
                self.fetch_kde_snapshot_task()
            }
            Message::ResetDesktopColorStaged => {
                self.staged.color.vibrance = 0;
                self.staged.color.calibration = ColorCalibration::identity();
                self.staged.color.color_space = ColorSpaceKind::Rgb;
                self.staged.color.color_range = ColorRangeKind::Full;
                Task::none()
            }

            // --- Tela 8: Configuracoes 3D ---
            Message::SelectThreeDScope(scope) => {
                self.three_d_scope = scope;
                Task::none()
            }
            Message::SelectThreeDProgram(prog) => {
                if prog != "(nenhum perfil salvo)" {
                    self.selected_three_d_program = Some(prog.clone());
                    return self.fetch_profile_detail_task(prog);
                }
                Task::none()
            }
            Message::SelectThreeDRow(key) => {
                self.selected_three_d_key = key;
                Task::none()
            }
            Message::SetThreeDOption(key, value) => {
                self.selected_three_d_key = key.clone();
                if value.is_empty() {
                    self.staged.three_d.env_3d.remove(&key);
                } else {
                    self.staged.three_d.env_3d.insert(key, value);
                }
                Task::none()
            }
            Message::SaveProgramThreeD => self.update(Message::ApplyStagedChanges),

            // --- Tela 9: Perfis por Aplicativo ---
            Message::SelectProfile(name) => {
                self.selected_profile_name = Some(name.clone());
                self.pending_delete_profile = None;
                self.fetch_profile_detail_task(name)
            }
            Message::ProfileDetailLoaded(epoch, req_id, res) => {
                if epoch != self.daemon_epoch || req_id != self.profile_detail_request_id {
                    return Task::none();
                }
                match res {
                    Ok(prof) => {
                        let p = *prof;
                        if p.gamescope.width > 0 {
                            self.inspector_gs_width = p.gamescope.width.to_string();
                        }
                        if p.gamescope.height > 0 {
                            self.inspector_gs_height = p.gamescope.height.to_string();
                        }
                        if p.gamescope.refresh_hz > 0 {
                            self.inspector_gs_hz = p.gamescope.refresh_hz.to_string();
                        }
                        if self.active_screen == Screen::ClocksPower
                            || self.active_screen == Screen::Overview
                            || self.active_screen == Screen::FanControl
                        {
                            let def_pw = self
                                .telemetry
                                .as_ref()
                                .map(|t| t.power_default_mw)
                                .unwrap_or(120_000);
                            let is_boot =
                                self.boot_profile.as_ref().is_some_and(|b| b.name == p.name);
                            self.staged.tuning = TuningState::from_profile(&p, def_pw, is_boot);
                            self.staged.three_d.env_3d = p.env_3d.clone();
                            self.sync_input_buffers_from_staged();
                        } else if self.active_screen == Screen::Manage3d
                            && self.three_d_scope == ThreeDScope::Program
                        {
                            self.applied.three_d.env_3d = p.env_3d.clone();
                            self.staged.three_d.env_3d = p.env_3d.clone();
                        }
                        self.selected_profile_detail = Some(p);
                        Task::none()
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::OpenNewProfileModal => {
                self.open_menu = None;
                self.new_profile_modal = NewProfileModal {
                    open: true,
                    preset: String::from("stock"),
                    ..NewProfileModal::default()
                };
                Task::none()
            }
            Message::CloseNewProfileModal => {
                self.new_profile_modal.open = false;
                Task::none()
            }
            Message::ModalProfileNameChanged(v) => {
                self.new_profile_modal.name = v;
                self.new_profile_modal.error = None;
                Task::none()
            }
            Message::ModalProfileExecChanged(v) => {
                self.new_profile_modal.executable = v;
                Task::none()
            }
            Message::ModalProfilePresetChanged(v) => {
                self.new_profile_modal.preset = v;
                Task::none()
            }
            Message::ModalProfileVibranceChanged(v) => {
                self.new_profile_modal.vibrance_override = v;
                Task::none()
            }
            Message::ModalProfileAutoSwitchToggled(v) => {
                self.new_profile_modal.auto_switch = v;
                Task::none()
            }
            Message::ModalProfileGamescopeToggled(v) => {
                self.new_profile_modal.gamescope_enabled = v;
                Task::none()
            }
            Message::ConfirmCreateProfile => {
                let name = self.new_profile_modal.name.trim().to_owned();
                if let Err(err) = validate_profile_name(&name) {
                    self.new_profile_modal.error = Some(err.to_string());
                    return Task::none();
                }
                let mut profile = match self.staged.tuning.build_profile(
                    &name,
                    self.daemon_diagnostics
                        .as_ref()
                        .is_some_and(|d| d.vf_write_validated),
                ) {
                    Ok(p) => p,
                    Err(err) => {
                        self.new_profile_modal.error = Some(err);
                        return Task::none();
                    }
                };
                profile.process_name = self.new_profile_modal.executable.trim().to_owned();
                profile.auto_switch = self.new_profile_modal.auto_switch;
                let vib_raw = self.new_profile_modal.vibrance_override.trim();
                if !vib_raw.is_empty() {
                    match vib_raw.parse::<i32>().ok().and_then(|v| {
                        validate_vibrance(v).ok().map(|()| v)
                    }) {
                        Some(v) => {
                            profile.has_vibrance_override = true;
                            profile.vibrance_override = v;
                        }
                        None => {
                            self.new_profile_modal.error = Some(String::from(
                                "Vibrance invalido: use um inteiro entre -1024 e 1023.",
                            ));
                            return Task::none();
                        }
                    }
                }
                if self.new_profile_modal.gamescope_enabled {
                    profile.gamescope = nvpanel_core::GamescopeConfig {
                        enabled: true,
                        width: 1280,
                        height: 1024,
                        output_width: 1920,
                        output_height: 1080,
                        refresh_hz: 180,
                        stretch: true,
                    };
                }
                self.new_profile_modal.open = false;
                self.selected_profile_name = Some(name.clone());
                let epoch = self.daemon_epoch;
                let msg_ok = format!("Perfil '{name}' criado.");
                Task::perform(ipc::save_profile(profile), move |res| {
                    Message::ProfileMutationFinished(epoch, msg_ok.clone(), res)
                })
            }
            Message::InspectorAutoSwitchToggled(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.auto_switch = v;
                }
                Task::none()
            }
            Message::InspectorExecChanged(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.process_name = v;
                }
                Task::none()
            }
            Message::InspectorPresetChanged(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    if v == "stock" {
                        p.core.offset_mhz = 0;
                        p.mem_offset_mhz = 0;
                    }
                }
                Task::none()
            }
            Message::InspectorFanModeChanged(mode) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.fan.mode = mode;
                }
                Task::none()
            }
            Message::InspectorHasVibranceToggled(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.has_vibrance_override = v;
                }
                Task::none()
            }
            Message::InspectorVibranceChanged(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.vibrance_override = v.clamp(-1024, 1023);
                }
                Task::none()
            }
            Message::InspectorGamescopeToggled(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.gamescope.enabled = v;
                    if v && p.gamescope.output_width == 0 {
                        p.gamescope.width = 1280;
                        p.gamescope.height = 1024;
                        p.gamescope.output_width = 1920;
                        p.gamescope.output_height = 1080;
                        p.gamescope.refresh_hz = 180;
                        p.gamescope.stretch = true;
                    }
                }
                Task::none()
            }
            Message::InspectorGamescopeWidthChanged(v) => {
                self.inspector_gs_width = v.clone();
                if let (Some(ref mut p), Ok(w)) = (&mut self.selected_profile_detail, v.parse()) {
                    p.gamescope.width = w;
                }
                Task::none()
            }
            Message::InspectorGamescopeHeightChanged(v) => {
                self.inspector_gs_height = v.clone();
                if let (Some(ref mut p), Ok(h)) = (&mut self.selected_profile_detail, v.parse()) {
                    p.gamescope.height = h;
                }
                Task::none()
            }
            Message::InspectorGamescopeHzChanged(v) => {
                self.inspector_gs_hz = v.clone();
                if let (Some(ref mut p), Ok(hz)) = (&mut self.selected_profile_detail, v.parse()) {
                    p.gamescope.refresh_hz = hz;
                }
                Task::none()
            }
            Message::InspectorGamescopeStretchToggled(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.gamescope.stretch = v;
                }
                Task::none()
            }
            Message::SaveSelectedProfileChanges => {
                let Some(prof) = self.selected_profile_detail.clone() else {
                    return Task::none();
                };
                let epoch = self.daemon_epoch;
                let msg = format!("Perfil '{}' salvo.", prof.name);
                Task::perform(ipc::save_profile(prof), move |res| {
                    Message::ProfileMutationFinished(epoch, msg.clone(), res)
                })
            }
            Message::ApplySelectedProfileNow => {
                let Some(prof) = self.selected_profile_detail.clone() else {
                    return Task::none();
                };
                let epoch = self.daemon_epoch;
                let msg = format!("Perfil '{}' aplicado.", prof.name);
                Task::perform(ipc::apply_saved_profile(prof.name), move |res| {
                    Message::ProfileMutationFinished(epoch, msg.clone(), res)
                })
            }
            Message::SetSelectedProfileAsBoot => {
                let Some(prof) = self.selected_profile_detail.clone() else {
                    return Task::none();
                };
                let epoch = self.daemon_epoch;
                let msg = format!("Perfil '{}' definido para o boot.", prof.name);
                Task::perform(ipc::set_boot_profile(prof), move |res| {
                    Message::ProfileMutationFinished(epoch, msg.clone(), res)
                })
            }
            Message::RequestDeleteProfile(name) => {
                self.pending_delete_profile = Some(name);
                Task::none()
            }
            Message::CancelDeleteProfile => {
                self.pending_delete_profile = None;
                Task::none()
            }
            Message::ConfirmDeleteProfile(name) => {
                self.pending_delete_profile = None;
                if self.selected_profile_name.as_deref() == Some(name.as_str()) {
                    self.selected_profile_name = None;
                    self.selected_profile_detail = None;
                }
                let epoch = self.daemon_epoch;
                let msg = format!("Perfil '{name}' removido.");
                Task::perform(ipc::delete_profile(name), move |res| {
                    Message::ProfileMutationFinished(epoch, msg.clone(), res)
                })
            }
            Message::ReleaseLease(id) => {
                let epoch = self.daemon_epoch;
                Task::perform(ipc::release_lease(id), move |res| {
                    Message::LeaseReleased(epoch, res)
                })
            }
            Message::CopyLaunchCommand(cmd) => clipboard::write(cmd)
                .map(|()| Message::ClipboardCopied(String::from("Comando Steam copiado."))),
            Message::ProfileMutationFinished(epoch, ok_msg, res) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                match res {
                    Ok(()) => self.show_toast(ToastLevel::Success, ok_msg),
                    Err(err) => self.show_toast(ToastLevel::Error, err),
                }
                self.fetch_daemon_snapshot_task()
            }
            Message::LeaseReleased(epoch, res) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                match res {
                    Ok(()) => self.show_toast(ToastLevel::Success, "Lease liberado."),
                    Err(err) => self.show_toast(ToastLevel::Error, err),
                }
                self.fetch_daemon_snapshot_task()
            }

            // --- Tela 10: Servico & Logs ---
            Message::SelectLogFilter(f) => {
                self.log_filter = f;
                Task::none()
            }
            Message::ClearLogs => {
                self.logs.clear();
                self.show_toast(ToastLevel::Info, "Visualizacao local de logs limpa.");
                Task::none()
            }
            Message::RefreshLogs => self.fetch_logs_task(),
            Message::ExportDiagnostics => {
                self.open_menu = None;
                let report = build_diagnostics_report(self);
                let ts = current_unix_secs();
                let path = std::env::temp_dir().join(format!("nvpanel-diagnostics-{ts}.txt"));
                match std::fs::write(&path, &report) {
                    Ok(()) => {
                        self.show_toast(
                            ToastLevel::Success,
                            format!("Diagnostico exportado em {}", path.display()),
                        );
                        Task::none()
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, format!("Falha ao exportar: {err}"));
                        Task::none()
                    }
                }
            }
            Message::CopyDiagnosticsReport => clipboard::write(build_diagnostics_report(self))
                .map(|()| Message::ClipboardCopied(String::from("Relatorio copiado."))),
            Message::CopyRecoveryGuide => {
                clipboard::write(nvpanel_core::bootloader_recovery_guide()).map(|()| {
                    Message::ClipboardCopied(String::from("Guia de recuperacao copiado."))
                })
            }
            Message::ClipboardCopied(msg) => {
                self.show_toast(ToastLevel::Success, msg);
                Task::none()
            }
            Message::NoOp => Task::none(),
        }
    }

    fn start_batch_apply(&mut self) -> Task<Message> {
        let diff = compute_diff(&self.applied, &self.staged);
        if diff.is_empty() || self.apply_in_flight {
            return Task::none();
        }

        let need_tuning = diff
            .iter()
            .any(|c| matches!(c.domain, ChangeDomain::Tuning | ChangeDomain::Fan));
        let need_vf = diff.iter().any(|c| c.domain == ChangeDomain::VfCurve);
        let need_display = diff.iter().any(|c| c.domain == ChangeDomain::Display);
        let need_vibrance = self.applied.color.vibrance != self.staged.color.vibrance;
        let need_cal = self.applied.color.calibration != self.staged.color.calibration;
        let need_color_out = diff.iter().any(|c| c.domain == ChangeDomain::ColorOutput);
        let need_three_d = diff.iter().any(|c| c.domain == ChangeDomain::ThreeD);

        let vf_validated = self
            .daemon_diagnostics
            .as_ref()
            .is_some_and(|d| d.vf_write_validated);

        let target_profile_name = if self.staged.tuning.profile_name.is_empty()
            || (self.staged.tuning.profile_name == "stock" && need_tuning)
        {
            String::from("custom")
        } else {
            self.staged.tuning.profile_name.clone()
        };

        let profile_opt = if need_tuning || self.applied.tuning.persist_boot != self.staged.tuning.persist_boot {
            match self.staged.tuning.build_profile(&target_profile_name, vf_validated) {
                Ok(p) => Some(p),
                Err(err) => {
                    self.show_toast(ToastLevel::Error, err);
                    return Task::none();
                }
            }
        } else {
            None
        };

        let persist_boot = self.staged.tuning.persist_boot;
        let persist_changed = self.applied.tuning.persist_boot != self.staged.tuning.persist_boot;
        let vf_offsets = self.staged.tuning.vf_offsets_khz.clone();
        let output_name = self.selected_output.clone().unwrap_or_default();
        let mode_id = self.staged.display.selected_mode_id.clone();
        let color = self.staged.color.clone();
        let three_d_target = if self.three_d_scope == ThreeDScope::Program {
            self.selected_three_d_program
                .clone()
                .and_then(|_| self.selected_profile_detail.clone())
                .map(|mut p| {
                    p.env_3d = self.staged.three_d.env_3d.clone();
                    p
                })
        } else {
            None
        };

        self.apply_in_flight = true;
        let epoch = self.daemon_epoch;
        Task::perform(
            async move {
                let mut done = Vec::new();
                if let Some(ref prof) = profile_opt {
                    if need_tuning {
                        ipc::apply_profile(prof.clone()).await?;
                        done.push(String::from("Tuning"));
                    }
                    if persist_changed {
                        let boot_prof = if persist_boot {
                            prof.clone()
                        } else {
                            GpuProfile::stock_default()
                        };
                        ipc::set_boot_profile(boot_prof).await?;
                        done.push(String::from("Boot"));
                    }
                }
                if need_vf && vf_validated {
                    ipc::apply_vf_curve(vf_offsets).await?;
                    done.push(String::from("Curva V/F"));
                }
                if need_display && !output_name.is_empty() && !mode_id.is_empty() {
                    let _ = ipc::apply_mode(output_name.clone(), mode_id).await?;
                    done.push(String::from("Modo de Video"));
                }
                if need_vibrance && !output_name.is_empty() {
                    let _ = ipc::set_vibrance(output_name.clone(), color.vibrance).await?;
                    done.push(String::from("Digital Vibrance"));
                }
                if need_cal && !output_name.is_empty() {
                    let _ = ipc::apply_color_calibration(
                        output_name.clone(),
                        color.target,
                        color.calibration,
                    )
                    .await?;
                    done.push(String::from("Calibracao ICC"));
                }
                if need_color_out && !output_name.is_empty() {
                    ipc::set_color_output(output_name, color.color_space, color.color_range)
                        .await?;
                    done.push(String::from("Saida de Cor"));
                }
                if need_three_d {
                    if let Some(prof) = three_d_target {
                        ipc::save_profile(prof).await?;
                        done.push(String::from("Configuracoes 3D"));
                    }
                }
                Ok(done)
            },
            move |res| Message::BatchApplyFinished(epoch, res),
        )
    }

    fn active_output(&self) -> Option<&DisplayOutputInfo> {
        self.selected_output
            .as_deref()
            .and_then(|n| self.outputs.iter().find(|o| o.name == n))
            .or_else(|| self.outputs.first())
    }

    fn power_min_mw(&self) -> u32 {
        self.telemetry
            .as_ref()
            .map(|t| t.power_min_mw)
            .filter(|&v| v > 0)
            .unwrap_or(60_000)
    }

    fn power_max_mw(&self) -> u32 {
        self.telemetry
            .as_ref()
            .map(|t| t.power_max_mw)
            .filter(|&v| v > 0)
            .unwrap_or(140_000)
    }
}

async fn fetch_combined_logs() -> Result<Vec<LogRecord>, String> {
    let mut out = Vec::new();
    if let Ok(d_logs) = ipc::fetch_daemon_logs().await {
        for (ts_ms, category, message) in d_logs {
            out.push(LogRecord {
                ts_ms,
                source: String::from("daemon"),
                category,
                message,
            });
        }
    }
    if let Ok(k_logs) = ipc::fetch_kde_logs().await {
        for (ts_ms, category, message) in k_logs {
            out.push(LogRecord {
                ts_ms,
                source: String::from("kde"),
                category,
                message,
            });
        }
    }
    out.sort_by_key(|r| r.ts_ms);
    Ok(out)
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvpanel_core::DisplayModeInfo;

    fn sample_app_with_data() -> NvPanelApp {
        let mut app = NvPanelApp::new_headless();
        app.daemon_status = ServiceStatus::Connected;
        app.kde_status = ServiceStatus::Connected;
        app.telemetry = Some(GpuTelemetry {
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
        });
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
        app.history.push(app.telemetry.as_ref().unwrap());
        app.history.push(app.telemetry.as_ref().unwrap());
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
        use crate::state::TimingChoice;
        assert_eq!(TimingChoice::Reduced.to_string(), "CVT-RB (Reduzido)");
        assert_eq!(TimingChoice::Full.to_string(), "CVT Padrao (Full Blanking)");
    }
}
