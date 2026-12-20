//! Maquina de estado, mensagens, subscriptions sob demanda e layout principal do `nvpanel-ui`.

use crate::ipc::{self, DaemonSnapshot, KdeSnapshot};
use crate::theme::{self, BadgeTone};
use crate::views::performance::{PerformanceCoreChoice, PerformanceForm};
use crate::views;
use iced::clipboard;
use iced::widget::{button, column, container, row, rule, scrollable, text, Space};
use iced::{Alignment, Element, Length, Subscription, Task, Theme};
use nvpanel_core::{
    ColorCalibration, ColorProfileTarget, CustomModeRequest, DisplayModeInfo, DisplayOutputInfo,
    FanMode, GpuProfile, GpuTelemetry, KdeDiagnostics, LeaseInfo, PendingDisplayChange,
    SystemDiagnostics, TimingStandard, VfPoint, VIBRANCE_MAX, VIBRANCE_MIN,
};
use std::cmp::Ordering;
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tracing::debug;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    DisplayColor,
    Performance,
    ProfilesGames,
    Diagnostics,
}

impl Tab {
    pub const ALL: [Tab; 5] = [
        Tab::Overview,
        Tab::DisplayColor,
        Tab::Performance,
        Tab::ProfilesGames,
        Tab::Diagnostics,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Tab::Overview => "Visao Geral",
            Tab::DisplayColor => "Display e Cor",
            Tab::Performance => "Performance",
            Tab::ProfilesGames => "Perfis e Jogos",
            Tab::Diagnostics => "Diagnostico",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceStatus {
    Connecting,
    Connected,
    Offline(String),
}

impl ServiceStatus {
    pub fn short_label(&self) -> &'static str {
        match self {
            ServiceStatus::Connecting => "Conectando",
            ServiceStatus::Connected => "Conectado",
            ServiceStatus::Offline(_) => "Offline",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedbackLevel {
    Success,
    Error,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackBanner {
    pub level: FeedbackLevel,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingChoice {
    Reduced,
    Full,
}

impl TimingChoice {
    pub const ALL: [TimingChoice; 2] = [TimingChoice::Reduced, TimingChoice::Full];

    pub const fn into_core(self) -> TimingStandard {
        match self {
            TimingChoice::Reduced => TimingStandard::Reduced,
            TimingChoice::Full => TimingStandard::Full,
        }
    }
}

impl fmt::Display for TimingChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TimingChoice::Reduced => f.write_str("Reduced"),
            TimingChoice::Full => f.write_str("Full"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomModeForm {
    pub width: String,
    pub height: String,
    pub refresh_hz: String,
    pub timing: TimingChoice,
    pub remove_index: String,
}

impl Default for CustomModeForm {
    fn default() -> Self {
        Self {
            width: String::from("1920"),
            height: String::from("1080"),
            refresh_hz: String::from("120"),
            timing: TimingChoice::Reduced,
            remove_index: String::from("0"),
        }
    }
}

impl CustomModeForm {
    pub fn build_request(&self, output_name: &str) -> Result<CustomModeRequest, String> {
        let width: u32 = self
            .width
            .trim()
            .parse()
            .map_err(|_| format!("largura invalida: '{}'", self.width))?;
        let height: u32 = self
            .height
            .trim()
            .parse()
            .map_err(|_| format!("altura invalida: '{}'", self.height))?;
        let refresh_mhz = parse_hz_to_mhz(&self.refresh_hz)?;

        let req = CustomModeRequest {
            output_name: output_name.to_owned(),
            width,
            height,
            refresh_mhz,
            timing: self.timing.into_core(),
        };
        req.validate().map_err(|err| err.to_string())?;
        Ok(req)
    }

    pub fn parse_remove_index(&self) -> Result<u32, String> {
        self.remove_index
            .trim()
            .parse::<u32>()
            .map_err(|_| format!("indice de modo customizado invalido: '{}'", self.remove_index))
    }
}

/// Parser decimal exato de taxa em Hz para mHz (delegado a `nvpanel_core::parse_hz_to_mhz`).
pub fn parse_hz_to_mhz(input: &str) -> Result<u32, String> {
    nvpanel_core::parse_hz_to_mhz(input)
}

#[derive(Debug, Clone, PartialEq)]
pub struct CalibrationForm {
    pub target: ColorProfileTarget,
    pub brightness: f32,
    pub contrast: f32,
    pub unified_gamma: bool,
    pub gamma_all: f32,
    pub gamma_r: f32,
    pub gamma_g: f32,
    pub gamma_b: f32,
}

impl Default for CalibrationForm {
    fn default() -> Self {
        Self {
            target: ColorProfileTarget::Sdr,
            brightness: 0.0,
            contrast: 1.0,
            unified_gamma: true,
            gamma_all: 1.0,
            gamma_r: 1.0,
            gamma_g: 1.0,
            gamma_b: 1.0,
        }
    }
}

impl CalibrationForm {
    pub fn reset_identity(&mut self) {
        self.brightness = 0.0;
        self.contrast = 1.0;
        self.gamma_all = 1.0;
        self.gamma_r = 1.0;
        self.gamma_g = 1.0;
        self.gamma_b = 1.0;
    }

    pub fn to_color_calibration(&self) -> Result<ColorCalibration, String> {
        if !self.brightness.is_finite() || !self.contrast.is_finite() {
            return Err(String::from(
                "brilho e contraste devem ser numeros finitos.",
            ));
        }
        let (gamma_r_milli, gamma_g_milli, gamma_b_milli) = if self.unified_gamma {
            if !self.gamma_all.is_finite() {
                return Err(String::from("gama deve ser um numero finito."));
            }
            let g = (f64::from(self.gamma_all) * 1000.0).round().max(0.0) as u32;
            (g, g, g)
        } else {
            if !self.gamma_r.is_finite() || !self.gamma_g.is_finite() || !self.gamma_b.is_finite() {
                return Err(String::from("gama por canal deve ser um numero finito."));
            }
            (
                (f64::from(self.gamma_r) * 1000.0).round().max(0.0) as u32,
                (f64::from(self.gamma_g) * 1000.0).round().max(0.0) as u32,
                (f64::from(self.gamma_b) * 1000.0).round().max(0.0) as u32,
            )
        };
        let brightness_milli = (f64::from(self.brightness) * 1000.0).round() as i32;
        let contrast_milli = (f64::from(self.contrast) * 1000.0).round().max(0.0) as u32;

        let cal = ColorCalibration {
            brightness_milli,
            contrast_milli,
            gamma_r_milli,
            gamma_g_milli,
            gamma_b_milli,
        };
        cal.validate().map_err(|err| err.to_string())?;
        Ok(cal)
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    SelectTab(Tab),
    ReconnectAll,
    ReconnectDaemon,
    ReconnectKde,
    ToggleTelemetryPause,
    RefreshTelemetryNow,
    Tick,
    DaemonSnapshotLoaded(u64, Result<Box<DaemonSnapshot>, String>),
    TelemetryLoaded(u64, Result<GpuTelemetry, String>),
    KdeSnapshotLoaded(u64, Result<KdeSnapshot, String>),
    PendingChangeSynced(u64, Result<PendingDisplayChange, String>),

    // Display e Cor
    ReloadOutputs,
    SelectOutput(String),
    SelectMode(String),
    ApplySelectedMode,
    ModeApplied(Result<PendingDisplayChange, String>),
    ConfirmPendingChange,
    PendingChangeConfirmed(Result<(), String>),
    RevertPendingChange,
    PendingChangeReverted(Result<(), String>),

    // Modo customizado
    CustomWidthChanged(String),
    CustomHeightChanged(String),
    CustomRefreshChanged(String),
    CustomTimingSelected(TimingChoice),
    AddCustomMode,
    CustomModeAdded(Result<(), String>),
    RemoveCustomIndexChanged(String),
    RemoveCustomMode,
    CustomModeRemoved(Result<(), String>),

    // Digital Vibrance
    VibranceChanged(i32),
    ApplyVibrance,
    ResetVibrance,
    VibranceApplied(u64, Result<i32, String>),
    ReapplySavedColor,
    SavedColorReapplied(Result<u32, String>),

    // Calibracao ICC
    CalibrationTargetSelected(ColorProfileTarget),
    BrightnessChanged(f32),
    ContrastChanged(f32),
    UnifiedGammaToggled(bool),
    GammaAllChanged(f32),
    GammaRChanged(f32),
    GammaGChanged(f32),
    GammaBChanged(f32),
    ApplyCalibrationIcc,
    RestoreCalibrationSrgb,
    CalibrationApplied(ColorProfileTarget, bool, Result<String, String>),

    // Performance
    PerfPowerSliderChanged(f32),
    PerfPowerInputChanged(String),
    PerfCoreChoiceSelected(PerformanceCoreChoice),
    PerfCoreOffsetSliderChanged(i32),
    PerfCoreOffsetInputChanged(String),
    PerfMemOffsetSliderChanged(i32),
    PerfMemOffsetInputChanged(String),
    PerfFanModeSelected(FanMode),
    PerfManualFanChanged(u8),
    PerfHysteresisChanged(String),
    PerfCriticalTempChanged(String),
    PerfCurvePointTempChanged(usize, String),
    PerfCurvePointSpeedChanged(usize, String),
    PerfAddCurvePoint,
    PerfRemoveCurvePoint(usize),
    ApplyPerformanceProfile,
    PerformanceProfileApplied(u64, Result<(), String>),
    ResetGpuToStock,
    GpuResetToStock(u64, Result<(), String>),
    ReloadPerformanceFromTelemetry,
    RefreshVfCurve,
    VfCurveLoaded(u64, Result<Vec<VfPoint>, String>),

    // Perfis e Jogos
    RefreshDaemonSnapshot,
    SelectSavedProfile(String),
    ProfileDetailLoaded(u64, u64, String, Result<GpuProfile, String>),
    SaveProfileNameChanged(String),
    SaveCurrentProfile,
    ProfileSaved(u64, String, Result<(), String>),
    ApplySelectedSavedProfile,
    SavedProfileApplied(u64, String, Result<(), String>),
    LoadSelectedProfileIntoPerformance,
    SetSelectedAsBootProfile,
    BootProfileUpdated(u64, GpuProfile, Result<(), String>),
    RequestDeleteProfile(String),
    ConfirmDeleteProfile,
    CancelDeleteProfile,
    ProfileDeleted(u64, String, Result<(), String>),
    ReleaseActiveLease(String),
    LeaseReleased(u64, String, Result<(), String>),
    CopySteamCommand,

    // Diagnostico e recuperacao
    CopyDiagnosticsReport,
    CopyRecoveryGuide,

    DismissFeedback,
}

pub struct NvPanelApp {
    pub active_tab: Tab,
    pub daemon_status: ServiceStatus,
    pub kde_status: ServiceStatus,
    pub telemetry: Option<GpuTelemetry>,
    pub daemon_diagnostics: Option<SystemDiagnostics>,
    pub saved_profiles: Vec<String>,
    pub boot_profile: Option<GpuProfile>,
    pub active_leases: Vec<LeaseInfo>,
    pub telemetry_paused: bool,
    pub telemetry_in_flight: bool,
    pub daemon_epoch: u64,
    pub vf_curve: Vec<VfPoint>,
    pub vf_curve_in_flight: bool,
    pub vf_curve_error: Option<String>,
    pub performance_form: PerformanceForm,
    pub performance_initialized: bool,
    pub performance_dirty: bool,
    pub daemon_mutation_in_flight: bool,
    pub selected_profile: Option<String>,
    pub selected_profile_detail: Option<GpuProfile>,
    pub profile_detail_in_flight: bool,
    pub profile_detail_request_id: u64,
    pub save_profile_name: String,
    pub delete_confirm_profile: Option<String>,

    pub kde_diagnostics: Option<KdeDiagnostics>,
    pub kde_epoch: u64,
    pub outputs: Vec<DisplayOutputInfo>,
    pub selected_output: Option<String>,
    pub selected_mode_id: Option<String>,
    pub pending_change: PendingDisplayChange,
    pub pending_sync_in_flight: bool,
    pub now_unix_secs: u64,
    pub vibrance_slider: i32,
    pub vibrance_revision: u64,
    pub vibrance_dirty: bool,
    pub custom_mode_form: CustomModeForm,
    pub calibration_form: CalibrationForm,

    pub feedback: Option<FeedbackBanner>,
    pub busy_action: bool,
}

impl Default for NvPanelApp {
    fn default() -> Self {
        Self::new_headless()
    }
}

impl NvPanelApp {
    /// Estado inicial puro sem disparar chamadas D-Bus (usado por `new()` e testes headless).
    pub fn new_headless() -> Self {
        Self {
            active_tab: Tab::Overview,
            daemon_status: ServiceStatus::Connecting,
            kde_status: ServiceStatus::Connecting,
            telemetry: None,
            daemon_diagnostics: None,
            saved_profiles: Vec::new(),
            boot_profile: None,
            active_leases: Vec::new(),
            telemetry_paused: false,
            telemetry_in_flight: false,
            daemon_epoch: 0,
            vf_curve: Vec::new(),
            vf_curve_in_flight: false,
            vf_curve_error: None,
            performance_form: PerformanceForm::default(),
            performance_initialized: false,
            performance_dirty: false,
            daemon_mutation_in_flight: false,
            selected_profile: None,
            selected_profile_detail: None,
            profile_detail_in_flight: false,
            profile_detail_request_id: 0,
            save_profile_name: String::new(),
            delete_confirm_profile: None,
            kde_diagnostics: None,
            kde_epoch: 0,
            outputs: Vec::new(),
            selected_output: None,
            selected_mode_id: None,
            pending_change: PendingDisplayChange::none(),
            pending_sync_in_flight: false,
            now_unix_secs: current_unix_secs(),
            vibrance_slider: 0,
            vibrance_revision: 0,
            vibrance_dirty: false,
            custom_mode_form: CustomModeForm::default(),
            calibration_form: CalibrationForm::default(),
            feedback: None,
            busy_action: false,
        }
    }

    pub fn new() -> (Self, Task<Message>) {
        let state = Self::new_headless();
        let daemon_epoch = state.daemon_epoch;
        let kde_epoch = state.kde_epoch;
        let startup = Task::batch([
            Task::perform(ipc::fetch_daemon_snapshot(), move |res| {
                Message::DaemonSnapshotLoaded(daemon_epoch, res.map(Box::new))
            }),
            Task::perform(ipc::fetch_kde_snapshot(), move |res| {
                Message::KdeSnapshotLoaded(kde_epoch, res)
            }),
        ]);
        (state, startup)
    }

    pub fn title(&self) -> String {
        format!("nvpanel-rs - {}", self.active_tab.label())
    }

    pub fn theme(&self) -> Theme {
        theme::app_theme()
    }

    pub fn should_poll_telemetry(&self) -> bool {
        matches!(self.active_tab, Tab::Overview | Tab::Performance)
            && matches!(self.daemon_status, ServiceStatus::Connected)
            && !self.telemetry_paused
            && !self.telemetry_in_flight
    }

    pub fn selected_output_info(&self) -> Option<&DisplayOutputInfo> {
        let name = self.selected_output.as_deref()?;
        self.outputs.iter().find(|o| o.name == name)
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let needs_telemetry_tick = matches!(self.active_tab, Tab::Overview | Tab::Performance)
            && matches!(self.daemon_status, ServiceStatus::Connected)
            && !self.telemetry_paused;

        if needs_telemetry_tick || self.pending_change.active {
            iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick)
        } else {
            Subscription::none()
        }
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SelectTab(tab) => {
                self.active_tab = tab;
                match tab {
                    Tab::Performance | Tab::Diagnostics => {
                        if matches!(self.daemon_status, ServiceStatus::Connected)
                            && self.vf_curve.is_empty()
                            && !self.vf_curve_in_flight
                            && self.vf_curve_error.is_none()
                        {
                            self.vf_curve_in_flight = true;
                            let epoch = self.daemon_epoch;
                            return Task::perform(ipc::fetch_vf_curve(), move |res| {
                                Message::VfCurveLoaded(epoch, res)
                            });
                        }
                    }
                    Tab::ProfilesGames => {
                        if matches!(self.daemon_status, ServiceStatus::Connected)
                            && !self.profile_detail_in_flight
                        {
                            if let Some(name) = self.selected_profile.clone() {
                                let has_detail = self
                                    .selected_profile_detail
                                    .as_ref()
                                    .is_some_and(|p| p.name == name);
                                if !has_detail {
                                    self.profile_detail_request_id =
                                        self.profile_detail_request_id.wrapping_add(1);
                                    let req_id = self.profile_detail_request_id;
                                    self.profile_detail_in_flight = true;
                                    let epoch = self.daemon_epoch;
                                    let req_name = name.clone();
                                    return Task::perform(ipc::fetch_profile(req_name), move |res| {
                                        Message::ProfileDetailLoaded(epoch, req_id, name.clone(), res)
                                    });
                                }
                            }
                        }
                    }
                    Tab::Overview | Tab::DisplayColor => {}
                }
                Task::none()
            }
            Message::ReconnectAll => {
                self.daemon_epoch = self.daemon_epoch.wrapping_add(1);
                self.kde_epoch = self.kde_epoch.wrapping_add(1);
                let daemon_epoch = self.daemon_epoch;
                let kde_epoch = self.kde_epoch;
                self.daemon_status = ServiceStatus::Connecting;
                self.kde_status = ServiceStatus::Connecting;
                self.reset_daemon_in_flight();
                self.pending_sync_in_flight = false;
                self.vibrance_dirty = false;
                Task::batch([
                    Task::perform(ipc::fetch_daemon_snapshot(), move |res| {
                        Message::DaemonSnapshotLoaded(daemon_epoch, res.map(Box::new))
                    }),
                    Task::perform(ipc::fetch_kde_snapshot(), move |res| {
                        Message::KdeSnapshotLoaded(kde_epoch, res)
                    }),
                ])
            }
            Message::ReconnectDaemon => {
                self.daemon_epoch = self.daemon_epoch.wrapping_add(1);
                let epoch = self.daemon_epoch;
                self.daemon_status = ServiceStatus::Connecting;
                self.reset_daemon_in_flight();
                Task::perform(ipc::fetch_daemon_snapshot(), move |res| {
                    Message::DaemonSnapshotLoaded(epoch, res.map(Box::new))
                })
            }
            Message::ReconnectKde | Message::ReloadOutputs => {
                self.kde_epoch = self.kde_epoch.wrapping_add(1);
                let kde_epoch = self.kde_epoch;
                self.kde_status = ServiceStatus::Connecting;
                self.pending_sync_in_flight = false;
                self.vibrance_dirty = false;
                Task::perform(ipc::fetch_kde_snapshot(), move |res| {
                    Message::KdeSnapshotLoaded(kde_epoch, res)
                })
            }
            Message::ToggleTelemetryPause => {
                self.telemetry_paused = !self.telemetry_paused;
                Task::none()
            }
            Message::RefreshTelemetryNow => {
                if matches!(self.daemon_status, ServiceStatus::Connected) && !self.telemetry_in_flight
                {
                    self.telemetry_in_flight = true;
                    let epoch = self.daemon_epoch;
                    Task::perform(ipc::fetch_daemon_telemetry(), move |res| {
                        Message::TelemetryLoaded(epoch, res)
                    })
                } else {
                    Task::none()
                }
            }
            Message::Tick => {
                self.now_unix_secs = current_unix_secs();
                let mut tasks = Vec::new();

                if self.should_poll_telemetry() {
                    self.telemetry_in_flight = true;
                    let epoch = self.daemon_epoch;
                    tasks.push(Task::perform(ipc::fetch_daemon_telemetry(), move |res| {
                        Message::TelemetryLoaded(epoch, res)
                    }));
                }

                if self.pending_change.active
                    && !self.pending_sync_in_flight
                    && matches!(self.kde_status, ServiceStatus::Connected)
                    && remaining_rollback_secs(
                        self.pending_change.expires_unix_secs,
                        self.now_unix_secs,
                    ) == 0
                {
                    self.pending_sync_in_flight = true;
                    let kde_epoch = self.kde_epoch;
                    tasks.push(Task::perform(ipc::fetch_pending_change(), move |res| {
                        Message::PendingChangeSynced(kde_epoch, res)
                    }));
                }

                Task::batch(tasks)
            }
            Message::DaemonSnapshotLoaded(epoch, result) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.telemetry_in_flight = false;
                match result {
                    Ok(snapshot) => {
                        self.daemon_status = ServiceStatus::Connected;
                        if !self.performance_initialized && !self.performance_dirty {
                            self.performance_form =
                                PerformanceForm::from_telemetry(&snapshot.telemetry);
                            self.performance_initialized = true;
                        }
                        self.telemetry = Some(snapshot.telemetry);
                        self.daemon_diagnostics = Some(snapshot.diagnostics);
                        self.saved_profiles = snapshot.profiles;
                        self.boot_profile = Some(snapshot.boot_profile);
                        self.active_leases = snapshot.leases;
                        self.sync_selected_profile();

                        let mut follow_up = Vec::new();
                        if matches!(self.active_tab, Tab::Performance | Tab::Diagnostics)
                            && self.vf_curve.is_empty()
                            && !self.vf_curve_in_flight
                            && self.vf_curve_error.is_none()
                        {
                            self.vf_curve_in_flight = true;
                            follow_up.push(Task::perform(ipc::fetch_vf_curve(), move |res| {
                                Message::VfCurveLoaded(epoch, res)
                            }));
                        }
                        if self.active_tab == Tab::ProfilesGames && !self.profile_detail_in_flight {
                            if let Some(name) = self.selected_profile.clone() {
                                let has_detail = self
                                    .selected_profile_detail
                                    .as_ref()
                                    .is_some_and(|p| p.name == name);
                                if !has_detail {
                                    self.profile_detail_request_id =
                                        self.profile_detail_request_id.wrapping_add(1);
                                    let req_id = self.profile_detail_request_id;
                                    self.profile_detail_in_flight = true;
                                    let req_name = name.clone();
                                    follow_up.push(Task::perform(
                                        ipc::fetch_profile(req_name),
                                        move |res| {
                                            Message::ProfileDetailLoaded(
                                                epoch,
                                                req_id,
                                                name.clone(),
                                                res,
                                            )
                                        },
                                    ));
                                }
                            }
                        }
                        return Task::batch(follow_up);
                    }
                    Err(err) => {
                        debug!("nvpanel-daemon indisponivel: {err}");
                        self.daemon_status = ServiceStatus::Offline(err);
                    }
                }
                Task::none()
            }
            Message::TelemetryLoaded(epoch, result) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.telemetry_in_flight = false;
                match result {
                    Ok(telemetry) => {
                        self.daemon_status = ServiceStatus::Connected;
                        self.telemetry = Some(telemetry);
                    }
                    Err(err) => {
                        debug!("falha no polling de telemetria: {err}");
                        self.daemon_status = ServiceStatus::Offline(err);
                    }
                }
                Task::none()
            }
            Message::KdeSnapshotLoaded(epoch, result) => {
                if epoch != self.kde_epoch {
                    return Task::none();
                }
                match result {
                    Ok(snapshot) => {
                        self.kde_status = ServiceStatus::Connected;
                        self.kde_diagnostics = Some(snapshot.diagnostics);
                        self.outputs = snapshot.outputs;
                        self.pending_change = snapshot.pending_change;
                        self.pending_sync_in_flight = false;
                        self.now_unix_secs = current_unix_secs();
                        self.sync_selected_output();
                    }
                    Err(err) => {
                        debug!("nvpanel-kde indisponivel: {err}");
                        self.kde_status = ServiceStatus::Offline(err);
                        self.pending_sync_in_flight = false;
                    }
                }
                Task::none()
            }
            Message::PendingChangeSynced(epoch, result) => {
                if epoch != self.kde_epoch {
                    return Task::none();
                }
                self.pending_sync_in_flight = false;
                match result {
                    Ok(pending) => {
                        let was_active = self.pending_change.active;
                        self.pending_change = pending;
                        self.now_unix_secs = current_unix_secs();
                        if was_active && !self.pending_change.active {
                            self.set_feedback(
                                FeedbackLevel::Info,
                                "Tempo de confirmacao expirado; configuracao revertida pelo agente KDE.",
                            );
                            let kde_epoch = self.kde_epoch;
                            return Task::perform(ipc::fetch_kde_snapshot(), move |res| {
                                Message::KdeSnapshotLoaded(kde_epoch, res)
                            });
                        }
                    }
                    Err(err) => {
                        debug!("falha ao sincronizar pendencia no nvpanel-kde: {err}");
                        self.pending_change = PendingDisplayChange::none();
                        self.kde_status = ServiceStatus::Offline(err.clone());
                        self.set_feedback(FeedbackLevel::Error, err);
                    }
                }
                Task::none()
            }
            Message::SelectOutput(name) => {
                self.selected_output = Some(name);
                self.vibrance_dirty = false;
                self.sync_output_controls(true);
                Task::none()
            }
            Message::SelectMode(mode_id) => {
                self.selected_mode_id = Some(mode_id);
                Task::none()
            }
            Message::ApplySelectedMode => {
                if self.busy_action {
                    return Task::none();
                }
                let Some(output_name) = self.selected_output.clone() else {
                    self.set_feedback(FeedbackLevel::Error, "Nenhuma saida de video selecionada.");
                    return Task::none();
                };
                let Some(mode_id) = self.selected_mode_id.clone() else {
                    self.set_feedback(FeedbackLevel::Error, "Nenhum modo selecionado.");
                    return Task::none();
                };

                self.busy_action = true;
                Task::perform(ipc::apply_mode(output_name, mode_id), Message::ModeApplied)
            }
            Message::ModeApplied(result) => {
                self.busy_action = false;
                match result {
                    Ok(pending) => {
                        let summary = pending.summary.clone();
                        self.pending_change = pending;
                        self.now_unix_secs = current_unix_secs();
                        self.set_feedback(
                            FeedbackLevel::Info,
                            format!(
                                "Modo aplicado ({summary}). Confirme em ate 15s ou sera revertido."
                            ),
                        );
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::ConfirmPendingChange => {
                if !self.pending_change.active || self.busy_action {
                    return Task::none();
                }
                self.busy_action = true;
                let token = self.pending_change.token.clone();
                Task::perform(
                    ipc::confirm_display_change(token),
                    Message::PendingChangeConfirmed,
                )
            }
            Message::PendingChangeConfirmed(result) => {
                self.busy_action = false;
                match result {
                    Ok(()) => {
                        self.pending_change = PendingDisplayChange::none();
                        self.set_feedback(
                            FeedbackLevel::Success,
                            "Alteracao de display confirmada.",
                        );
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::RevertPendingChange => {
                if !self.pending_change.active || self.busy_action {
                    return Task::none();
                }
                self.busy_action = true;
                Task::perform(ipc::revert_display_change(), Message::PendingChangeReverted)
            }
            Message::PendingChangeReverted(result) => {
                self.busy_action = false;
                match result {
                    Ok(()) => {
                        self.pending_change = PendingDisplayChange::none();
                        self.set_feedback(
                            FeedbackLevel::Info,
                            "Alteracao de display revertida para o modo anterior.",
                        );
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::CustomWidthChanged(val) => {
                self.custom_mode_form.width = val;
                Task::none()
            }
            Message::CustomHeightChanged(val) => {
                self.custom_mode_form.height = val;
                Task::none()
            }
            Message::CustomRefreshChanged(val) => {
                self.custom_mode_form.refresh_hz = val;
                Task::none()
            }
            Message::CustomTimingSelected(choice) => {
                self.custom_mode_form.timing = choice;
                Task::none()
            }
            Message::AddCustomMode => {
                if self.busy_action {
                    return Task::none();
                }
                let Some(output_name) = self.selected_output.clone() else {
                    self.set_feedback(FeedbackLevel::Error, "Nenhuma saida selecionada.");
                    return Task::none();
                };
                match self.custom_mode_form.build_request(&output_name) {
                    Ok(req) => {
                        self.busy_action = true;
                        Task::perform(ipc::add_custom_mode(req), Message::CustomModeAdded)
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::CustomModeAdded(result) => {
                self.busy_action = false;
                match result {
                    Ok(()) => {
                        self.set_feedback(
                            FeedbackLevel::Success,
                            "Modo customizado adicionado via KScreen.",
                        );
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::RemoveCustomIndexChanged(val) => {
                self.custom_mode_form.remove_index = val;
                Task::none()
            }
            Message::RemoveCustomMode => {
                if self.busy_action {
                    return Task::none();
                }
                let Some(output_name) = self.selected_output.clone() else {
                    self.set_feedback(FeedbackLevel::Error, "Nenhuma saida selecionada.");
                    return Task::none();
                };
                match self.custom_mode_form.parse_remove_index() {
                    Ok(index) => {
                        self.busy_action = true;
                        Task::perform(
                            ipc::remove_custom_mode(output_name, index),
                            Message::CustomModeRemoved,
                        )
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::CustomModeRemoved(result) => {
                self.busy_action = false;
                match result {
                    Ok(()) => {
                        self.set_feedback(
                            FeedbackLevel::Success,
                            "Modo customizado removido com sucesso.",
                        );
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::VibranceChanged(val) => {
                self.vibrance_slider = val.clamp(VIBRANCE_MIN, VIBRANCE_MAX);
                self.vibrance_revision = self.vibrance_revision.wrapping_add(1);
                self.vibrance_dirty = true;
                Task::none()
            }
            Message::ApplyVibrance => {
                if self.busy_action {
                    return Task::none();
                }
                let Some(output_name) = self.selected_output.clone() else {
                    self.set_feedback(FeedbackLevel::Error, "Nenhuma saida selecionada.");
                    return Task::none();
                };
                self.busy_action = true;
                let rev = self.vibrance_revision;
                Task::perform(
                    ipc::set_vibrance(output_name, self.vibrance_slider),
                    move |res| Message::VibranceApplied(rev, res),
                )
            }
            Message::ResetVibrance => {
                if self.busy_action {
                    return Task::none();
                }
                let Some(output_name) = self.selected_output.clone() else {
                    self.set_feedback(FeedbackLevel::Error, "Nenhuma saida selecionada.");
                    return Task::none();
                };
                // Nao altera `vibrance_slider` antes da confirmacao do agente KDE para
                // preservar o valor anterior em caso de erro de IPC.
                let rev = self.vibrance_revision;
                self.busy_action = true;
                Task::perform(ipc::set_vibrance(output_name, 0), move |res| {
                    Message::VibranceApplied(rev, res)
                })
            }
            Message::VibranceApplied(rev, result) => {
                self.busy_action = false;
                match result {
                    Ok(val) => {
                        if rev == self.vibrance_revision {
                            self.vibrance_slider = val;
                            self.vibrance_dirty = false;
                        }
                        self.set_feedback(
                            FeedbackLevel::Success,
                            format!(
                                "Digital Vibrance ajustado para {val} ({}).",
                                format_vibrance_percent(val)
                            ),
                        );
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::ReapplySavedColor => {
                if self.busy_action {
                    return Task::none();
                }
                self.busy_action = true;
                Task::perform(ipc::reapply_saved_color(), Message::SavedColorReapplied)
            }
            Message::SavedColorReapplied(result) => {
                self.busy_action = false;
                match result {
                    Ok(count) => {
                        self.set_feedback(
                            FeedbackLevel::Success,
                            format!("Cor salva reaplicada em {count} saida(s) conectada(s)."),
                        );
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::CalibrationTargetSelected(target) => {
                self.calibration_form.target = target;
                Task::none()
            }
            Message::BrightnessChanged(v) => {
                self.calibration_form.brightness = v;
                Task::none()
            }
            Message::ContrastChanged(v) => {
                self.calibration_form.contrast = v;
                Task::none()
            }
            Message::UnifiedGammaToggled(unified) => {
                self.calibration_form.unified_gamma = unified;
                if unified {
                    self.calibration_form.gamma_all = self.calibration_form.gamma_r;
                } else {
                    let g = self.calibration_form.gamma_all;
                    self.calibration_form.gamma_r = g;
                    self.calibration_form.gamma_g = g;
                    self.calibration_form.gamma_b = g;
                }
                Task::none()
            }
            Message::GammaAllChanged(v) => {
                self.calibration_form.gamma_all = v;
                Task::none()
            }
            Message::GammaRChanged(v) => {
                self.calibration_form.gamma_r = v;
                Task::none()
            }
            Message::GammaGChanged(v) => {
                self.calibration_form.gamma_g = v;
                Task::none()
            }
            Message::GammaBChanged(v) => {
                self.calibration_form.gamma_b = v;
                Task::none()
            }
            Message::ApplyCalibrationIcc => {
                if self.busy_action {
                    return Task::none();
                }
                let Some(output_name) = self.selected_output.clone() else {
                    self.set_feedback(FeedbackLevel::Error, "Nenhuma saida selecionada.");
                    return Task::none();
                };
                match self.calibration_form.to_color_calibration() {
                    Ok(cal) => {
                        self.busy_action = true;
                        let target = self.calibration_form.target;
                        Task::perform(
                            ipc::apply_color_calibration(output_name, target, cal),
                            move |res| Message::CalibrationApplied(target, false, res),
                        )
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::RestoreCalibrationSrgb => {
                if self.busy_action {
                    return Task::none();
                }
                let Some(output_name) = self.selected_output.clone() else {
                    self.set_feedback(FeedbackLevel::Error, "Nenhuma saida selecionada.");
                    return Task::none();
                };
                // Nao reseta o formulario local antes da confirmacao D-Bus para preservar
                // os ajustes do usuario caso ocorra erro de IPC.
                let target = self.calibration_form.target;
                self.busy_action = true;
                Task::perform(
                    ipc::apply_color_calibration(
                        output_name,
                        target,
                        ColorCalibration::identity(),
                    ),
                    move |res| Message::CalibrationApplied(target, true, res),
                )
            }
            Message::CalibrationApplied(target, was_reset, result) => {
                self.busy_action = false;
                match result {
                    Ok(path) if was_reset || path.is_empty() => {
                        if was_reset {
                            self.calibration_form.reset_identity();
                        }
                        let msg = match target {
                            ColorProfileTarget::Sdr => "Perfil de cor SDR restaurado para sRGB.",
                            ColorProfileTarget::Hdr => "Perfil de cor HDR restaurado para EDID.",
                        };
                        self.set_feedback(FeedbackLevel::Success, msg);
                        self.fetch_kde_snapshot_task()
                    }
                    Ok(path) => {
                        self.set_feedback(
                            FeedbackLevel::Success,
                            format!("Calibracao ICC aplicada: {path}"),
                        );
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::PerfPowerSliderChanged(watts) => {
                self.performance_form.set_power_watts(watts);
                self.performance_dirty = true;
                Task::none()
            }
            Message::PerfPowerInputChanged(raw) => {
                self.performance_form.set_power_input(raw);
                self.performance_dirty = true;
                Task::none()
            }
            Message::PerfCoreChoiceSelected(choice) => {
                self.performance_form.core_choice = choice;
                self.performance_dirty = true;
                Task::none()
            }
            Message::PerfCoreOffsetSliderChanged(mhz) => {
                self.performance_form.set_core_offset(mhz);
                self.performance_dirty = true;
                Task::none()
            }
            Message::PerfCoreOffsetInputChanged(raw) => {
                self.performance_form.set_core_offset_input(raw);
                self.performance_dirty = true;
                Task::none()
            }
            Message::PerfMemOffsetSliderChanged(mhz) => {
                self.performance_form.set_mem_offset(mhz);
                self.performance_dirty = true;
                Task::none()
            }
            Message::PerfMemOffsetInputChanged(raw) => {
                self.performance_form.set_mem_offset_input(raw);
                self.performance_dirty = true;
                Task::none()
            }
            Message::PerfFanModeSelected(mode) => {
                self.performance_form.fan_mode = mode;
                self.performance_dirty = true;
                Task::none()
            }
            Message::PerfManualFanChanged(speed) => {
                self.performance_form.manual_fan_speed = speed.min(100);
                self.performance_dirty = true;
                Task::none()
            }
            Message::PerfHysteresisChanged(raw) => {
                self.performance_form.hysteresis_input = raw;
                self.performance_dirty = true;
                Task::none()
            }
            Message::PerfCriticalTempChanged(raw) => {
                self.performance_form.critical_temp_input = raw;
                self.performance_dirty = true;
                Task::none()
            }
            Message::PerfCurvePointTempChanged(idx, raw) => {
                if let Some(point) = self.performance_form.fan_curve_points.get_mut(idx) {
                    point.temp_input = raw;
                    self.performance_dirty = true;
                }
                Task::none()
            }
            Message::PerfCurvePointSpeedChanged(idx, raw) => {
                if let Some(point) = self.performance_form.fan_curve_points.get_mut(idx) {
                    point.speed_input = raw;
                    self.performance_dirty = true;
                }
                Task::none()
            }
            Message::PerfAddCurvePoint => {
                match self.performance_form.add_curve_point() {
                    Ok(()) => self.performance_dirty = true,
                    Err(err) => self.set_feedback(FeedbackLevel::Error, err),
                }
                Task::none()
            }
            Message::PerfRemoveCurvePoint(idx) => {
                match self.performance_form.remove_curve_point(idx) {
                    Ok(()) => self.performance_dirty = true,
                    Err(err) => self.set_feedback(FeedbackLevel::Error, err),
                }
                Task::none()
            }
            Message::ApplyPerformanceProfile => {
                if self.daemon_mutation_in_flight {
                    return Task::none();
                }
                let target_name = if self.performance_form.source_profile_name.trim().is_empty() {
                    "custom"
                } else {
                    self.performance_form.source_profile_name.trim()
                };
                match self
                    .performance_form
                    .build_profile(target_name, self.vbios_power_bounds())
                {
                    Ok(profile) => {
                        self.daemon_mutation_in_flight = true;
                        let epoch = self.daemon_epoch;
                        Task::perform(ipc::apply_profile(profile), move |res| {
                            Message::PerformanceProfileApplied(epoch, res)
                        })
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::PerformanceProfileApplied(epoch, result) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.daemon_mutation_in_flight = false;
                match result {
                    Ok(()) => {
                        self.performance_dirty = false;
                        self.set_feedback(
                            FeedbackLevel::Success,
                            "Ajustes de Performance aplicados no daemon GPU.",
                        );
                        self.fetch_daemon_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::ResetGpuToStock => {
                if self.daemon_mutation_in_flight {
                    return Task::none();
                }
                self.daemon_mutation_in_flight = true;
                let epoch = self.daemon_epoch;
                Task::perform(ipc::reset_to_stock(), move |res| {
                    Message::GpuResetToStock(epoch, res)
                })
            }
            Message::GpuResetToStock(epoch, result) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.daemon_mutation_in_flight = false;
                match result {
                    Ok(()) => {
                        self.performance_dirty = false;
                        self.performance_initialized = false;
                        self.set_feedback(
                            FeedbackLevel::Success,
                            "GPU restaurada para configuracao stock.",
                        );
                        self.fetch_daemon_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::ReloadPerformanceFromTelemetry => {
                if let Some(t) = &self.telemetry {
                    self.performance_form = PerformanceForm::from_telemetry(t);
                    self.performance_initialized = true;
                    self.performance_dirty = false;
                    self.set_feedback(
                        FeedbackLevel::Info,
                        "Formulario de Performance recarregado a partir da telemetria atual.",
                    );
                } else {
                    self.performance_dirty = false;
                    self.performance_initialized = false;
                    return self.fetch_daemon_snapshot_task();
                }
                Task::none()
            }
            Message::RefreshVfCurve => {
                if !matches!(self.daemon_status, ServiceStatus::Connected)
                    || self.vf_curve_in_flight
                {
                    return Task::none();
                }
                self.vf_curve_in_flight = true;
                self.vf_curve_error = None;
                let epoch = self.daemon_epoch;
                Task::perform(ipc::fetch_vf_curve(), move |res| {
                    Message::VfCurveLoaded(epoch, res)
                })
            }
            Message::VfCurveLoaded(epoch, result) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.vf_curve_in_flight = false;
                match result {
                    Ok(points) => {
                        self.vf_curve = points;
                        self.vf_curve_error = None;
                    }
                    Err(err) => {
                        self.vf_curve_error = Some(err);
                    }
                }
                Task::none()
            }
            Message::RefreshDaemonSnapshot => {
                if matches!(self.daemon_status, ServiceStatus::Connected) {
                    self.fetch_daemon_snapshot_task()
                } else {
                    self.daemon_epoch = self.daemon_epoch.wrapping_add(1);
                    let epoch = self.daemon_epoch;
                    self.daemon_status = ServiceStatus::Connecting;
                    self.reset_daemon_in_flight();
                    Task::perform(ipc::fetch_daemon_snapshot(), move |res| {
                        Message::DaemonSnapshotLoaded(epoch, res.map(Box::new))
                    })
                }
            }
            Message::SelectSavedProfile(name) => {
                self.selected_profile = Some(name.clone());
                self.delete_confirm_profile = None;
                if self
                    .selected_profile_detail
                    .as_ref()
                    .is_some_and(|p| p.name == name)
                {
                    self.profile_detail_in_flight = false;
                    return Task::none();
                }
                if !matches!(self.daemon_status, ServiceStatus::Connected) {
                    return Task::none();
                }
                self.profile_detail_request_id = self.profile_detail_request_id.wrapping_add(1);
                let req_id = self.profile_detail_request_id;
                self.profile_detail_in_flight = true;
                let epoch = self.daemon_epoch;
                let req_name = name.clone();
                Task::perform(ipc::fetch_profile(req_name), move |res| {
                    Message::ProfileDetailLoaded(epoch, req_id, name.clone(), res)
                })
            }
            Message::ProfileDetailLoaded(epoch, req_id, name, result) => {
                if epoch != self.daemon_epoch || req_id != self.profile_detail_request_id {
                    return Task::none();
                }
                self.profile_detail_in_flight = false;
                match result {
                    Ok(profile) => {
                        if self.selected_profile.as_deref() == Some(name.as_str()) {
                            self.selected_profile_detail = Some(profile);
                        }
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                    }
                }
                Task::none()
            }
            Message::SaveProfileNameChanged(name) => {
                self.save_profile_name = name;
                Task::none()
            }
            Message::SaveCurrentProfile => {
                if self.daemon_mutation_in_flight {
                    return Task::none();
                }
                let name = self.save_profile_name.trim().to_owned();
                match self
                    .performance_form
                    .build_profile(&name, self.vbios_power_bounds())
                {
                    Ok(profile) => {
                        self.daemon_mutation_in_flight = true;
                        let epoch = self.daemon_epoch;
                        Task::perform(ipc::save_profile(profile), move |res| {
                            Message::ProfileSaved(epoch, name.clone(), res)
                        })
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::ProfileSaved(epoch, name, result) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.daemon_mutation_in_flight = false;
                match result {
                    Ok(()) => {
                        self.save_profile_name.clear();
                        self.selected_profile = Some(name.clone());
                        self.selected_profile_detail = None;
                        self.set_feedback(
                            FeedbackLevel::Success,
                            format!("Perfil '{name}' salvo em /etc/nvpanel/profiles/."),
                        );
                        self.fetch_daemon_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::ApplySelectedSavedProfile => {
                if self.daemon_mutation_in_flight {
                    return Task::none();
                }
                let Some(name) = self.selected_profile.clone() else {
                    self.set_feedback(FeedbackLevel::Error, "Nenhum perfil selecionado.");
                    return Task::none();
                };
                self.daemon_mutation_in_flight = true;
                let epoch = self.daemon_epoch;
                let req_name = name.clone();
                Task::perform(ipc::apply_saved_profile(req_name), move |res| {
                    Message::SavedProfileApplied(epoch, name.clone(), res)
                })
            }
            Message::SavedProfileApplied(epoch, name, result) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.daemon_mutation_in_flight = false;
                match result {
                    Ok(()) => {
                        if !self.performance_dirty {
                            if let Some(detail) = self
                                .selected_profile_detail
                                .as_ref()
                                .filter(|p| p.name == name)
                            {
                                let default_mw = self
                                    .telemetry
                                    .as_ref()
                                    .map(|t| t.power_default_mw)
                                    .unwrap_or(120_000);
                                self.performance_form =
                                    PerformanceForm::from_profile(detail, default_mw);
                                self.performance_initialized = true;
                            }
                        }
                        self.set_feedback(
                            FeedbackLevel::Success,
                            format!("Perfil salvo '{name}' aplicado na GPU."),
                        );
                        self.fetch_daemon_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::LoadSelectedProfileIntoPerformance => {
                let Some(detail) = self.selected_profile_detail.clone() else {
                    self.set_feedback(
                        FeedbackLevel::Error,
                        "Aguarde o carregamento dos detalhes do perfil selecionado.",
                    );
                    return Task::none();
                };
                let default_mw = self
                    .telemetry
                    .as_ref()
                    .map(|t| t.power_default_mw)
                    .unwrap_or(120_000);
                self.performance_form = PerformanceForm::from_profile(&detail, default_mw);
                self.performance_initialized = true;
                self.performance_dirty = true;
                self.active_tab = Tab::Performance;
                self.set_feedback(
                    FeedbackLevel::Info,
                    format!(
                        "Perfil '{}' carregado na aba Performance para edicao.",
                        detail.name
                    ),
                );
                Task::none()
            }
            Message::SetSelectedAsBootProfile => {
                if self.daemon_mutation_in_flight {
                    return Task::none();
                }
                let Some(detail) = self.selected_profile_detail.clone() else {
                    self.set_feedback(
                        FeedbackLevel::Error,
                        "Carregue os detalhes do perfil antes de defini-lo como boot.",
                    );
                    return Task::none();
                };
                self.daemon_mutation_in_flight = true;
                let epoch = self.daemon_epoch;
                let sent_profile = detail.clone();
                Task::perform(ipc::set_boot_profile(detail), move |res| {
                    Message::BootProfileUpdated(epoch, sent_profile.clone(), res)
                })
            }
            Message::BootProfileUpdated(epoch, profile, result) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.daemon_mutation_in_flight = false;
                match result {
                    Ok(()) => {
                        let name = profile.name.clone();
                        self.boot_profile = Some(profile);
                        self.set_feedback(
                            FeedbackLevel::Success,
                            format!("Perfil '{name}' definido como perfil de boot (/etc/nvpanel/boot.toml)."),
                        );
                        Task::none()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::RequestDeleteProfile(name) => {
                self.delete_confirm_profile = Some(name);
                Task::none()
            }
            Message::CancelDeleteProfile => {
                self.delete_confirm_profile = None;
                Task::none()
            }
            Message::ConfirmDeleteProfile => {
                if self.daemon_mutation_in_flight {
                    return Task::none();
                }
                let Some(name) = self.delete_confirm_profile.take() else {
                    return Task::none();
                };
                self.daemon_mutation_in_flight = true;
                let epoch = self.daemon_epoch;
                let req_name = name.clone();
                Task::perform(ipc::delete_profile(req_name), move |res| {
                    Message::ProfileDeleted(epoch, name.clone(), res)
                })
            }
            Message::ProfileDeleted(epoch, name, result) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.daemon_mutation_in_flight = false;
                match result {
                    Ok(()) => {
                        if self.selected_profile.as_deref() == Some(name.as_str()) {
                            self.selected_profile = None;
                            self.selected_profile_detail = None;
                        }
                        self.set_feedback(
                            FeedbackLevel::Success,
                            format!("Perfil '{name}' excluido com sucesso."),
                        );
                        self.fetch_daemon_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::ReleaseActiveLease(lease_id) => {
                if self.daemon_mutation_in_flight {
                    return Task::none();
                }
                self.daemon_mutation_in_flight = true;
                let epoch = self.daemon_epoch;
                let req_id = lease_id.clone();
                Task::perform(ipc::release_lease(req_id), move |res| {
                    Message::LeaseReleased(epoch, lease_id.clone(), res)
                })
            }
            Message::LeaseReleased(epoch, lease_id, result) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                self.daemon_mutation_in_flight = false;
                match result {
                    Ok(()) => {
                        self.set_feedback(
                            FeedbackLevel::Success,
                            format!("Lease '{lease_id}' liberado com sucesso."),
                        );
                        self.fetch_daemon_snapshot_task()
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::CopySteamCommand => {
                let cmd = views::profiles::nvpanel_run_steam_command(self.selected_profile.as_deref());
                self.set_feedback(
                    FeedbackLevel::Success,
                    format!("Comando Steam copiado: {cmd}"),
                );
                clipboard::write(cmd)
            }
            Message::CopyDiagnosticsReport => {
                let report = views::diagnostics::build_diagnostics_report(self);
                self.set_feedback(
                    FeedbackLevel::Success,
                    "Relatorio de diagnostico copiado para a area de transferencia.",
                );
                clipboard::write(report)
            }
            Message::CopyRecoveryGuide => {
                let guide = nvpanel_core::bootloader_recovery_guide();
                self.set_feedback(
                    FeedbackLevel::Success,
                    "Guia de recuperacao de bootloader copiado para a area de transferencia.",
                );
                clipboard::write(guide)
            }
            Message::DismissFeedback => {
                self.feedback = None;
                Task::none()
            }
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let sidebar = self.view_sidebar();

        let mut header = row![
            text(self.active_tab.label())
                .size(theme::TEXT_PAGE)
                .color(theme::TEXT_PRIMARY),
            Space::with_width(Length::Fill),
        ]
        .align_y(Alignment::Center);

        if self.daemon_mutation_in_flight {
            header = header.push(views::status_badge(
                "Aguardando Polkit...",
                BadgeTone::Warning,
            ));
        } else if self.busy_action {
            header = header.push(views::status_badge("Em andamento", BadgeTone::Warning));
        }

        let mut content_col = column![header, rule::Rule::horizontal(1).style(theme::rule_style)]
            .spacing(theme::SPACE_MD)
            .width(Length::Fill);

        if let Some(banner) = &self.feedback {
            let (banner_style, badge_tone, prefix): (
                fn(&Theme) -> iced::widget::container::Style,
                BadgeTone,
                &str,
            ) = match banner.level {
                FeedbackLevel::Success => (theme::success_banner_style, BadgeTone::Success, "OK"),
                FeedbackLevel::Error => (theme::error_banner_style, BadgeTone::Danger, "ERRO"),
                FeedbackLevel::Info => (theme::info_banner_style, BadgeTone::Neutral, "INFO"),
            };
            let banner_box = container(
                row![
                    views::status_badge(prefix, badge_tone),
                    text(&banner.text)
                        .size(theme::TEXT_SM)
                        .color(theme::TEXT_PRIMARY)
                        .width(Length::Fill),
                    button(text("Fechar").size(theme::TEXT_XS))
                        .style(theme::secondary_button_style)
                        .padding([theme::SPACE_XS, theme::SPACE_MD])
                        .on_press(Message::DismissFeedback),
                ]
                .align_y(Alignment::Center)
                .spacing(theme::SPACE_MD)
                .width(Length::Fill),
            )
            .padding([theme::SPACE_SM, theme::SPACE_MD])
            .width(Length::Fill)
            .style(banner_style);

            content_col = content_col.push(banner_box);
        }

        let body: Element<'_, Message> = match self.active_tab {
            Tab::Overview => views::overview::view(self),
            Tab::DisplayColor => views::display::view(self),
            Tab::Performance => views::performance::view(self),
            Tab::ProfilesGames => views::profiles::view(self),
            Tab::Diagnostics => views::diagnostics::view(self),
        };

        content_col = content_col.push(
            scrollable(body)
                .height(Length::Fill)
                .width(Length::Fill)
                .style(theme::scrollable_style),
        );

        let main_area = container(content_col)
            .padding(theme::SPACE_XL)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::main_canvas_style);

        row![sidebar, main_area]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_sidebar(&self) -> Element<'_, Message> {
        let mut nav_list = column![
            text("nvpanel-rs")
                .size(theme::TEXT_TITLE)
                .color(theme::TEXT_PRIMARY),
            text("Wayland / Plasma 6")
                .size(theme::TEXT_XS)
                .color(theme::TEXT_SECONDARY),
            rule::Rule::horizontal(1).style(theme::rule_style),
        ]
        .spacing(theme::SPACE_SM)
        .width(Length::Fill);

        for tab in Tab::ALL {
            let active = self.active_tab == tab;
            let btn = button(text(tab.label()).size(theme::TEXT_MD))
                .width(Length::Fill)
                .padding([10.0, theme::SPACE_MD])
                .style(theme::nav_button_style(active))
                .on_press(Message::SelectTab(tab));
            nav_list = nav_list.push(btn);
        }

        let footer = column![
            rule::Rule::horizontal(1).style(theme::rule_style),
            row![
                text("Daemon GPU")
                    .size(theme::TEXT_XS)
                    .color(theme::TEXT_SECONDARY),
                Space::with_width(Length::Fill),
                views::status_badge(
                    self.daemon_status.short_label(),
                    status_tone(&self.daemon_status),
                ),
            ]
            .align_y(Alignment::Center),
            row![
                text("Agente KDE")
                    .size(theme::TEXT_XS)
                    .color(theme::TEXT_SECONDARY),
                Space::with_width(Length::Fill),
                views::status_badge(
                    self.kde_status.short_label(),
                    status_tone(&self.kde_status),
                ),
            ]
            .align_y(Alignment::Center),
            button(text("Reconectar").size(theme::TEXT_SM))
                .width(Length::Fill)
                .padding([theme::SPACE_SM, 10.0])
                .style(theme::secondary_button_style)
                .on_press(Message::ReconnectAll),
        ]
        .spacing(theme::SPACE_SM)
        .width(Length::Fill);

        container(
            column![nav_list, Space::with_height(Length::Fill), footer]
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fixed(224.0))
        .height(Length::Fill)
        .padding(theme::SPACE_MD + 2.0)
        .style(theme::sidebar_style)
        .into()
    }

    fn reset_daemon_in_flight(&mut self) {
        self.telemetry_in_flight = false;
        self.vf_curve_in_flight = false;
        self.daemon_mutation_in_flight = false;
        self.profile_detail_in_flight = false;
        self.profile_detail_request_id = self.profile_detail_request_id.wrapping_add(1);
    }

    fn vbios_power_bounds(&self) -> Option<(u32, u32, u32)> {
        let t = self.telemetry.as_ref()?;
        if t.power_min_mw > 0 && t.power_max_mw > t.power_min_mw {
            Some((t.power_min_mw, t.power_default_mw, t.power_max_mw))
        } else {
            None
        }
    }

    fn sync_selected_profile(&mut self) {
        let keep = self
            .selected_profile
            .as_deref()
            .is_some_and(|name| self.saved_profiles.iter().any(|p| p == name));
        if !keep {
            self.selected_profile = self.saved_profiles.first().cloned();
            self.selected_profile_detail = None;
            self.delete_confirm_profile = None;
        }
    }

    fn fetch_daemon_snapshot_task(&self) -> Task<Message> {
        let daemon_epoch = self.daemon_epoch;
        Task::perform(ipc::fetch_daemon_snapshot(), move |res| {
            Message::DaemonSnapshotLoaded(daemon_epoch, res.map(Box::new))
        })
    }

    fn fetch_kde_snapshot_task(&self) -> Task<Message> {
        let kde_epoch = self.kde_epoch;
        Task::perform(ipc::fetch_kde_snapshot(), move |res| {
            Message::KdeSnapshotLoaded(kde_epoch, res)
        })
    }

    fn set_feedback(&mut self, level: FeedbackLevel, text: impl Into<String>) {
        self.feedback = Some(FeedbackBanner {
            level,
            text: text.into(),
        });
    }

    fn sync_selected_output(&mut self) {
        let prev_selected = self.selected_output.clone();
        let keep_current = self
            .selected_output
            .as_deref()
            .is_some_and(|name| self.outputs.iter().any(|o| o.name == name));

        if !keep_current {
            self.selected_output = self
                .outputs
                .iter()
                .find(|o| o.connected)
                .or_else(|| self.outputs.first())
                .map(|o| o.name.clone());
        }

        let output_changed = prev_selected != self.selected_output;
        if output_changed {
            self.vibrance_dirty = false;
        }
        self.sync_output_controls(output_changed);
    }

    fn sync_output_controls(&mut self, force_vibrance_sync: bool) {
        let Some(output) = self.selected_output_info().cloned() else {
            self.selected_mode_id = None;
            self.vibrance_slider = 0;
            self.vibrance_dirty = false;
            return;
        };

        let mode_still_valid = self
            .selected_mode_id
            .as_deref()
            .is_some_and(|id| output.modes.iter().any(|m| m.id == id));

        if !mode_still_valid {
            self.selected_mode_id = if !output.current_mode_id.is_empty() {
                Some(output.current_mode_id.clone())
            } else {
                sort_display_modes(&output.modes)
                    .first()
                    .map(|m| m.id.clone())
            };
        }

        if force_vibrance_sync || !self.vibrance_dirty {
            self.vibrance_slider = output.vibrance.clamp(VIBRANCE_MIN, VIBRANCE_MAX);
            self.vibrance_dirty = false;
        }
    }
}

fn status_tone(status: &ServiceStatus) -> BadgeTone {
    match status {
        ServiceStatus::Connected => BadgeTone::Success,
        ServiceStatus::Connecting => BadgeTone::Warning,
        ServiceStatus::Offline(_) => BadgeTone::Danger,
    }
}

pub fn compare_mode_ids(a: &str, b: &str) -> Ordering {
    match (a.parse::<u32>(), b.parse::<u32>()) {
        (Ok(na), Ok(nb)) => na.cmp(&nb).then_with(|| a.cmp(b)),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    }
}

pub fn sort_display_modes(modes: &[DisplayModeInfo]) -> Vec<&DisplayModeInfo> {
    let mut ordered: Vec<&DisplayModeInfo> = modes.iter().collect();
    ordered.sort_by(|a, b| compare_mode_ids(&a.id, &b.id));
    ordered
}

/// Formata o valor bruto de Digital Vibrance (`-1024..=1023`) em percentual legivel:
/// `-1024` = `0%`, `0` = `100%`, `1023` = `200%`.
pub fn format_vibrance_percent(value: i32) -> String {
    let clamped = value.clamp(VIBRANCE_MIN, VIBRANCE_MAX);
    let pct = if clamped <= 0 {
        ((f64::from(clamped) + 1024.0) / 1024.0 * 100.0).round() as i32
    } else {
        (100.0 + f64::from(clamped) / 1023.0 * 100.0).round() as i32
    };
    format!("{pct}%")
}

pub fn remaining_rollback_secs(expires_unix_secs: u64, now_unix_secs: u64) -> u64 {
    expires_unix_secs.saturating_sub(now_unix_secs)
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

    fn sample_output(name: &str, connected: bool, vibrance: i32) -> DisplayOutputInfo {
        DisplayOutputInfo {
            id: 1,
            name: name.to_owned(),
            enabled: connected,
            connected,
            current_mode_id: String::from("2"),
            scale_percent: 100,
            hdr_enabled: false,
            sdr_icc_path: String::new(),
            hdr_icc_path: String::new(),
            vibrance,
            modes: vec![
                DisplayModeInfo {
                    id: String::from("10"),
                    width: 1280,
                    height: 720,
                    refresh_mhz: 60_000,
                    is_current: false,
                    is_preferred: false,
                    is_custom: false,
                },
                DisplayModeInfo {
                    id: String::from("2"),
                    width: 1920,
                    height: 1080,
                    refresh_mhz: 180_000,
                    is_current: true,
                    is_preferred: true,
                    is_custom: false,
                },
                DisplayModeInfo {
                    id: String::from("1"),
                    width: 1920,
                    height: 1080,
                    refresh_mhz: 60_000,
                    is_current: false,
                    is_preferred: false,
                    is_custom: false,
                },
            ],
        }
    }

    #[test]
    fn sort_display_modes_orders_numerically_with_lexicographical_fallback() {
        let make = |id: &str| DisplayModeInfo {
            id: id.to_owned(),
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
            is_current: false,
            is_preferred: false,
            is_custom: false,
        };
        let modes = vec![
            make("10"),
            make("custom-b"),
            make("2"),
            make("1"),
            make("20"),
            make("custom-a"),
            make("9"),
        ];
        let ids: Vec<&str> = sort_display_modes(&modes)
            .into_iter()
            .map(|m| m.id.as_str())
            .collect();
        assert_eq!(ids, vec!["1", "2", "9", "10", "20", "custom-a", "custom-b"]);
    }

    #[test]
    fn custom_mode_form_converts_hz_to_mhz_and_validates() {
        let form = CustomModeForm {
            width: String::from("2560"),
            height: String::from("1440"),
            refresh_hz: String::from("143.998"),
            timing: TimingChoice::Full,
            remove_index: String::from("0"),
        };
        let req = form.build_request("DP-1").unwrap();
        assert_eq!(req.output_name, "DP-1");
        assert_eq!(req.width, 2560);
        assert_eq!(req.height, 1440);
        assert_eq!(req.refresh_mhz, 143_998);
        assert_eq!(req.timing, TimingStandard::Full);

        let bad_width = CustomModeForm {
            width: String::from("100"),
            ..form.clone()
        };
        assert!(bad_width.build_request("DP-1").is_err());

        let bad_refresh = CustomModeForm {
            refresh_hz: String::from("abc"),
            ..form
        };
        assert!(bad_refresh.build_request("DP-1").is_err());
    }

    #[test]
    fn calibration_form_converts_unified_per_channel_and_identity() {
        let mut form = CalibrationForm::default();
        assert_eq!(
            form.to_color_calibration().unwrap(),
            ColorCalibration::identity()
        );

        form.brightness = 0.05;
        form.contrast = 1.15;
        form.unified_gamma = true;
        form.gamma_all = 1.25;
        assert_eq!(
            form.to_color_calibration().unwrap(),
            ColorCalibration {
                brightness_milli: 50,
                contrast_milli: 1150,
                gamma_r_milli: 1250,
                gamma_g_milli: 1250,
                gamma_b_milli: 1250,
            }
        );

        form.unified_gamma = false;
        form.gamma_r = 1.3;
        form.gamma_g = 1.0;
        form.gamma_b = 0.9;
        assert_eq!(
            form.to_color_calibration().unwrap(),
            ColorCalibration {
                brightness_milli: 50,
                contrast_milli: 1150,
                gamma_r_milli: 1300,
                gamma_g_milli: 1000,
                gamma_b_milli: 900,
            }
        );

        form.reset_identity();
        assert_eq!(
            form.to_color_calibration().unwrap(),
            ColorCalibration::identity()
        );
    }

    #[test]
    fn format_vibrance_percent_matches_expected_endpoints() {
        assert_eq!(format_vibrance_percent(-1024), "0%");
        assert_eq!(format_vibrance_percent(0), "100%");
        assert_eq!(format_vibrance_percent(1023), "200%");
        assert_eq!(format_vibrance_percent(-512), "50%");
        assert_eq!(format_vibrance_percent(512), "150%");
    }

    #[test]
    fn update_supports_independent_service_degradation_pending_rollback_and_inflight_guard() {
        let mut app = NvPanelApp::new_headless();

        // Daemon offline + KDE online: degradacao independente
        let _ = app.update(Message::DaemonSnapshotLoaded(
            0,
            Err(String::from("daemon offline")),
        ));
        let _ = app.update(Message::KdeSnapshotLoaded(
            0,
            Ok(KdeSnapshot {
                diagnostics: KdeDiagnostics {
                    kscreen_available: true,
                    nvkms_available: true,
                    nvkms_abi_status: String::from("ok"),
                    nvkms_driver_version: String::from("580.196.11"),
                    session_type: String::from("wayland"),
                },
                outputs: vec![
                    sample_output("HDMI-A-1", false, 0),
                    sample_output("DP-1", true, 256),
                ],
                pending_change: PendingDisplayChange::none(),
            }),
        ));

        assert!(matches!(app.daemon_status, ServiceStatus::Offline(_)));
        assert_eq!(app.kde_status, ServiceStatus::Connected);
        // Seleciona automaticamente a primeira saida conectada (DP-1) e sincroniza vibrance
        assert_eq!(app.selected_output.as_deref(), Some("DP-1"));
        assert_eq!(app.vibrance_slider, 256);
        assert!(!app.should_poll_telemetry());

        // Atualizacao de PendingDisplayChange arma banner de rollback
        let pending = PendingDisplayChange {
            active: true,
            token: String::from("tok-1"),
            output_name: String::from("DP-1"),
            summary: String::from("saida DP-1: modo 2 -> 1"),
            expires_unix_secs: app.now_unix_secs + 15,
        };
        let _ = app.update(Message::ModeApplied(Ok(pending.clone())));
        assert!(app.pending_change.active);
        assert_eq!(app.pending_change.token, "tok-1");
        assert!(remaining_rollback_secs(app.pending_change.expires_unix_secs, app.now_unix_secs) > 0);

        // Confirmacao limpa pendencia
        let _ = app.update(Message::PendingChangeConfirmed(Ok(())));
        assert!(!app.pending_change.active);

        // Quando daemon conecta na aba Overview, Tick dispara telemetria e bloqueia duplicidade em voo
        let _ = app.update(Message::DaemonSnapshotLoaded(
            0,
            Ok(Box::new(DaemonSnapshot {
                telemetry: GpuTelemetry {
                    name: String::from("NVIDIA GeForce GTX 1060 6GB"),
                    ..GpuTelemetry::default()
                },
                diagnostics: SystemDiagnostics::default(),
                profiles: vec![String::from("stock")],
                boot_profile: GpuProfile::stock_default(),
                leases: Vec::new(),
            })),
        ));
        assert_eq!(app.daemon_status, ServiceStatus::Connected);
        assert!(app.should_poll_telemetry());

        let _ = app.update(Message::Tick);
        assert!(app.telemetry_in_flight);
        assert!(
            !app.should_poll_telemetry(),
            "nao pode disparar segunda telemetria enquanto ha uma requisicao em voo"
        );

        let _ = app.update(Message::TelemetryLoaded(
            0,
            Ok(GpuTelemetry {
                temp_c: 44,
                ..GpuTelemetry::default()
            }),
        ));
        assert!(!app.telemetry_in_flight);
        assert_eq!(app.telemetry.as_ref().unwrap().temp_c, 44);
        assert!(app.should_poll_telemetry());

        // Pausar telemetria ou sair da aba Overview desabilita polling
        let _ = app.update(Message::ToggleTelemetryPause);
        assert!(!app.should_poll_telemetry());
        let _ = app.update(Message::ToggleTelemetryPause);
        assert!(app.should_poll_telemetry());

        let _ = app.update(Message::SelectTab(Tab::DisplayColor));
        assert!(!app.should_poll_telemetry());
    }

    #[test]
    fn headless_view_renders_all_tabs_and_rollback_timer_clamps_at_zero() {
        assert_eq!(remaining_rollback_secs(1_000, 990), 10);
        assert_eq!(remaining_rollback_secs(1_000, 1_000), 0);
        assert_eq!(remaining_rollback_secs(1_000, 1_020), 0);

        let mut app = NvPanelApp::new_headless();
        for tab in Tab::ALL {
            app.active_tab = tab;
            let _tree = app.view();
        }

        // Renderiza com ambos servicos conectados, banner de rollback ativo e gama por canal
        let _ = app.update(Message::DaemonSnapshotLoaded(
            0,
            Ok(Box::new(DaemonSnapshot {
            telemetry: GpuTelemetry {
                name: String::from("NVIDIA GeForce GTX 1060 6GB"),
                temp_c: 45,
                power_draw_mw: 35_000,
                power_limit_mw: 120_000,
                power_min_mw: 60_000,
                power_max_mw: 140_000,
                power_default_mw: 120_000,
                core_clock_mhz: 1500,
                mem_clock_mhz: 4006,
                fan_speeds_percent: vec![40],
                active_profile: String::from("stock"),
                ..GpuTelemetry::default()
            },
            diagnostics: SystemDiagnostics {
                nvml_available: true,
                nvapi_available: true,
                vf_write_validated: false,
                locked_clocks_supported: false,
                vf_clock_divisor: 2,
                nvkms_device_accessible: true,
                drm_modeset: true,
                drm_fbdev: true,
                safe_mode_active: true,
                safe_mode_reason: String::from("applying.lock present"),
                daemon_version: String::from("0.1.0"),
            },
            profiles: vec![String::from("stock"), String::from("jogo_fps")],
            boot_profile: GpuProfile::stock_default(),
            leases: vec![LeaseInfo {
                lease_id: String::from("lease-1-4242"),
                owner_bus_name: String::from(":1.88"),
                profile_name: String::from("jogo_fps"),
                pid: 4242,
                acquired_unix_secs: app.now_unix_secs,
            }],
        }))));
        let _ = app.update(Message::VfCurveLoaded(
            app.daemon_epoch,
            Ok(vec![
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
                    base_freq_khz: 1_750_000,
                    effective_freq_khz: 1_825_000,
                    offset_khz: 75_000,
                },
            ]),
        ));
        let _ = app.update(Message::PerfFanModeSelected(FanMode::Curve));
        let _ = app.update(Message::PerfCoreChoiceSelected(
            PerformanceCoreChoice::NvmlOffset,
        ));
        let _ = app.update(Message::SelectSavedProfile(String::from("jogo_fps")));
        let _ = app.update(Message::ProfileDetailLoaded(
            app.daemon_epoch,
            app.profile_detail_request_id,
            String::from("jogo_fps"),
            Ok(GpuProfile {
                name: String::from("jogo_fps"),
                power_limit_mw: 130_000,
                mem_offset_mhz: 200,
                ..GpuProfile::stock_default()
            }),
        ));
        let _ = app.update(Message::RequestDeleteProfile(String::from("jogo_fps")));
        let _ = app.update(Message::KdeSnapshotLoaded(
            0,
            Ok(KdeSnapshot {
                diagnostics: KdeDiagnostics {
                    kscreen_available: true,
                    nvkms_available: false,
                    nvkms_abi_status: String::from(
                        "abi_mismatch: expected 580.196.11, found 590.0.0",
                    ),
                    nvkms_driver_version: String::from("590.0.0"),
                    session_type: String::from("wayland"),
                },
                outputs: vec![sample_output("DP-1", true, 0)],
                pending_change: PendingDisplayChange {
                    active: true,
                    token: String::from("tok-2"),
                    output_name: String::from("DP-1"),
                    summary: String::from("DP-1: 2 -> 1"),
                    expires_unix_secs: app.now_unix_secs + 12,
                },
            }),
        ));
        let _ = app.update(Message::UnifiedGammaToggled(false));

        for tab in Tab::ALL {
            app.active_tab = tab;
            let _tree = app.view();
        }
    }

    #[test]
    fn parse_hz_to_mhz_handles_exact_decimals_pt_br_rounding_and_invalid_inputs() {
        assert_eq!(parse_hz_to_mhz("59.94").unwrap(), 59_940);
        assert_eq!(parse_hz_to_mhz("59,94").unwrap(), 59_940);
        assert_eq!(parse_hz_to_mhz("143.856").unwrap(), 143_856);
        assert_eq!(parse_hz_to_mhz("179.999").unwrap(), 179_999);
        assert_eq!(parse_hz_to_mhz("180").unwrap(), 180_000);
        assert_eq!(parse_hz_to_mhz("59.9404").unwrap(), 59_940);
        assert_eq!(parse_hz_to_mhz("59.9406").unwrap(), 59_941);
        assert_eq!(parse_hz_to_mhz("59.9995").unwrap(), 60_000);
        assert_eq!(parse_hz_to_mhz("  120,5 ").unwrap(), 120_500);

        for invalid in [
            "",
            "   ",
            "-60",
            "+60",
            "0",
            "0.000",
            "59.94.1",
            "59,94.1",
            "59.",
            ".94",
            "NaN",
            "inf",
            "120hz",
            "999999999999",
        ] {
            assert!(
                parse_hz_to_mhz(invalid).is_err(),
                "esperava erro para entrada '{invalid}'"
            );
        }
    }

    #[test]
    fn vibrance_percent_is_monotonic_across_full_range_and_slider_drag_is_local_only() {
        assert_eq!(format_vibrance_percent(VIBRANCE_MIN), "0%");
        assert_eq!(format_vibrance_percent(0), "100%");
        assert_eq!(format_vibrance_percent(VIBRANCE_MAX), "200%");

        let mut prev_pct = 0u32;
        for value in VIBRANCE_MIN..=VIBRANCE_MAX {
            let formatted = format_vibrance_percent(value);
            let numeric = formatted
                .strip_suffix('%')
                .expect("percentual deve terminar com '%'")
                .parse::<u32>()
                .expect("percentual deve ser inteiro positivo");
            assert!(numeric <= 200, "valor {value} gerou percentual > 200: {numeric}");
            assert!(
                numeric >= prev_pct,
                "percentual decresceu em {value}: {numeric} < {prev_pct}"
            );
            prev_pct = numeric;
        }

        // Arrastar o slider atualiza apenas o estado local sem acionar mutacao D-Bus.
        let mut app = NvPanelApp::new_headless();
        let _ = app.update(Message::VibranceChanged(350));
        assert_eq!(app.vibrance_slider, 350);
        assert!(!app.busy_action);
        let _ = app.update(Message::VibranceChanged(9999));
        assert_eq!(app.vibrance_slider, VIBRANCE_MAX);
        assert!(!app.busy_action);
    }

    #[test]
    fn telemetry_timeout_resets_inflight_flag_degrades_daemon_and_recovers_after_reconnect() {
        let mut app = NvPanelApp::new_headless();
        let _ = app.update(Message::DaemonSnapshotLoaded(
            0,
            Ok(Box::new(DaemonSnapshot {
                telemetry: GpuTelemetry::default(),
                diagnostics: SystemDiagnostics::default(),
                profiles: Vec::new(),
                boot_profile: GpuProfile::stock_default(),
                leases: Vec::new(),
            })),
        ));
        assert_eq!(app.daemon_status, ServiceStatus::Connected);

        // Dispara requisicao de telemetria
        let _ = app.update(Message::Tick);
        assert!(app.telemetry_in_flight);
        assert!(!app.should_poll_telemetry());

        // Simula timeout na chamada D-Bus
        let _ = app.update(Message::TelemetryLoaded(
            0,
            Err(String::from(
                "Tempo limite excedido ao comunicar com org.nvpanel.Daemon (5s).",
            )),
        ));
        assert!(!app.telemetry_in_flight);
        assert!(matches!(
            app.daemon_status,
            ServiceStatus::Offline(ref msg) if msg.contains("Tempo limite excedido")
        ));

        // Apos reconexao bem-sucedida, novo polling volta a ser disparado normalmente
        let _ = app.update(Message::DaemonSnapshotLoaded(
            0,
            Ok(Box::new(DaemonSnapshot {
                telemetry: GpuTelemetry::default(),
                diagnostics: SystemDiagnostics::default(),
                profiles: Vec::new(),
                boot_profile: GpuProfile::stock_default(),
                leases: Vec::new(),
            })),
        ));
        assert!(app.should_poll_telemetry());
        let _ = app.update(Message::Tick);
        assert!(app.telemetry_in_flight);
    }

    #[test]
    fn daemon_epoch_discards_stale_responses_after_reconnect() {
        let mut app = NvPanelApp::new_headless();
        let initial_epoch = app.daemon_epoch;
        let _ = app.update(Message::DaemonSnapshotLoaded(
            initial_epoch,
            Ok(Box::new(DaemonSnapshot {
                telemetry: GpuTelemetry::default(),
                diagnostics: SystemDiagnostics::default(),
                profiles: Vec::new(),
                boot_profile: GpuProfile::stock_default(),
                leases: Vec::new(),
            })),
        ));
        let _ = app.update(Message::Tick);
        assert!(app.telemetry_in_flight);

        // Usuario dispara ReconnectDaemon (incrementa daemon_epoch) e novo snapshot conecta
        let _ = app.update(Message::ReconnectDaemon);
        let new_epoch = app.daemon_epoch;
        assert_ne!(new_epoch, initial_epoch);
        let _ = app.update(Message::DaemonSnapshotLoaded(
            new_epoch,
            Ok(Box::new(DaemonSnapshot {
                telemetry: GpuTelemetry {
                    temp_c: 55,
                    ..GpuTelemetry::default()
                },
                diagnostics: SystemDiagnostics::default(),
                profiles: Vec::new(),
                boot_profile: GpuProfile::stock_default(),
                leases: Vec::new(),
            })),
        ));
        assert_eq!(app.daemon_status, ServiceStatus::Connected);

        // Erro atrasado da epoch antiga DEVE ser ignorado sem derrubar o status atual
        let _ = app.update(Message::TelemetryLoaded(
            initial_epoch,
            Err(String::from("timeout antigo")),
        ));
        let _ = app.update(Message::DaemonSnapshotLoaded(
            initial_epoch,
            Err(String::from("snapshot antigo")),
        ));
        assert_eq!(app.daemon_status, ServiceStatus::Connected);
        assert_eq!(app.telemetry.as_ref().unwrap().temp_c, 55);
    }

    #[test]
    fn pending_sync_inflight_guard_and_offline_transition_on_error() {
        let mut app = NvPanelApp::new_headless();
        let _ = app.update(Message::KdeSnapshotLoaded(
            0,
            Ok(KdeSnapshot {
                diagnostics: KdeDiagnostics {
                    kscreen_available: true,
                    nvkms_available: true,
                    nvkms_abi_status: String::from("ok"),
                    nvkms_driver_version: String::from("580.196.11"),
                    session_type: String::from("wayland"),
                },
                outputs: vec![sample_output("DP-1", true, 0)],
                pending_change: PendingDisplayChange {
                    active: true,
                    token: String::from("tok-expired"),
                    output_name: String::from("DP-1"),
                    summary: String::from("DP-1: 2 -> 1"),
                    expires_unix_secs: 1, // ja expirado
                },
            }),
        ));
        assert_eq!(app.kde_status, ServiceStatus::Connected);
        assert!(!app.pending_sync_in_flight);

        // Primeiro Tick dispara sincronizacao e marca in_flight
        let _ = app.update(Message::Tick);
        assert!(app.pending_sync_in_flight);

        // Segundo Tick enquanto in_flight mantem a guarda ativa
        let _ = app.update(Message::Tick);
        assert!(app.pending_sync_in_flight);

        // Falha na consulta transiciona agente KDE para Offline e limpa pendencia
        let _ = app.update(Message::PendingChangeSynced(
            0,
            Err(String::from("ServiceUnknown: org.nvpanel.Kde")),
        ));
        assert!(!app.pending_sync_in_flight);
        assert!(!app.pending_change.active);
        assert!(matches!(
            app.kde_status,
            ServiceStatus::Offline(ref msg) if msg.contains("ServiceUnknown")
        ));
    }

    #[test]
    fn vibrance_revision_prevents_stale_apply_from_overwriting_newer_slider_drag() {
        let mut app = NvPanelApp::new_headless();
        let _ = app.update(Message::KdeSnapshotLoaded(
            0,
            Ok(KdeSnapshot {
                diagnostics: KdeDiagnostics {
                    kscreen_available: true,
                    nvkms_available: true,
                    nvkms_abi_status: String::from("ok"),
                    nvkms_driver_version: String::from("580.196.11"),
                    session_type: String::from("wayland"),
                },
                outputs: vec![sample_output("DP-1", true, 0)],
                pending_change: PendingDisplayChange::none(),
            }),
        ));

        let _ = app.update(Message::VibranceChanged(200));
        let apply_rev = app.vibrance_revision;
        let _ = app.update(Message::ApplyVibrance);
        assert!(app.busy_action);

        // Enquanto ApplyVibrance(200) esta em voo, usuario arrasta slider para 500
        let _ = app.update(Message::VibranceChanged(500));
        assert_ne!(app.vibrance_revision, apply_rev);
        assert_eq!(app.vibrance_slider, 500);

        // Resposta da chamada antiga nao deve sobrescrever o slider de 500 para 200
        let _ = app.update(Message::VibranceApplied(apply_rev, Ok(200)));
        assert!(!app.busy_action);
        assert_eq!(app.vibrance_slider, 500);

        // Ja uma resposta na revisao atual sincroniza normalmente
        let latest_rev = app.vibrance_revision;
        let _ = app.update(Message::VibranceApplied(latest_rev, Ok(500)));
        assert_eq!(app.vibrance_slider, 500);
        assert!(!app.vibrance_dirty);
    }

    #[test]
    fn kde_epoch_discards_stale_kde_snapshot_and_pending_sync_after_reconnect() {
        let mut app = NvPanelApp::new_headless();
        let initial_epoch = app.kde_epoch;
        let _ = app.update(Message::KdeSnapshotLoaded(
            initial_epoch,
            Ok(KdeSnapshot {
                diagnostics: KdeDiagnostics {
                    kscreen_available: true,
                    nvkms_available: true,
                    nvkms_abi_status: String::from("ok"),
                    nvkms_driver_version: String::from("580.196.11"),
                    session_type: String::from("wayland"),
                },
                outputs: vec![sample_output("DP-1", true, 128)],
                pending_change: PendingDisplayChange::none(),
            }),
        ));
        assert_eq!(app.kde_status, ServiceStatus::Connected);

        let _ = app.update(Message::ReconnectKde);
        let new_epoch = app.kde_epoch;
        assert_ne!(new_epoch, initial_epoch);

        let _ = app.update(Message::KdeSnapshotLoaded(
            new_epoch,
            Ok(KdeSnapshot {
                diagnostics: KdeDiagnostics {
                    kscreen_available: true,
                    nvkms_available: true,
                    nvkms_abi_status: String::from("ok"),
                    nvkms_driver_version: String::from("580.196.11"),
                    session_type: String::from("wayland"),
                },
                outputs: vec![sample_output("DP-1", true, 300)],
                pending_change: PendingDisplayChange::none(),
            }),
        ));
        assert_eq!(app.kde_status, ServiceStatus::Connected);
        assert_eq!(app.vibrance_slider, 300);

        // Respostas atrasadas da epoch antiga devem ser ignoradas
        let _ = app.update(Message::KdeSnapshotLoaded(
            initial_epoch,
            Err(String::from("snapshot antigo")),
        ));
        let _ = app.update(Message::PendingChangeSynced(
            initial_epoch,
            Err(String::from("sync antigo")),
        ));
        assert_eq!(app.kde_status, ServiceStatus::Connected);
        assert_eq!(app.vibrance_slider, 300);
    }

    #[test]
    fn kde_snapshot_after_vibrance_apply_does_not_clobber_newer_slider_drag() {
        let mut app = NvPanelApp::new_headless();
        let epoch = app.kde_epoch;
        let _ = app.update(Message::KdeSnapshotLoaded(
            epoch,
            Ok(KdeSnapshot {
                diagnostics: KdeDiagnostics {
                    kscreen_available: true,
                    nvkms_available: true,
                    nvkms_abi_status: String::from("ok"),
                    nvkms_driver_version: String::from("580.196.11"),
                    session_type: String::from("wayland"),
                },
                outputs: vec![sample_output("DP-1", true, 100)],
                pending_change: PendingDisplayChange::none(),
            }),
        ));

        let _ = app.update(Message::VibranceChanged(200));
        let apply_rev = app.vibrance_revision;
        assert!(app.vibrance_dirty);
        let _ = app.update(Message::ApplyVibrance);

        // Usuario continua arrastando para 600 antes do snapshot chegar
        let _ = app.update(Message::VibranceChanged(600));
        let _ = app.update(Message::VibranceApplied(apply_rev, Ok(200)));
        assert_eq!(app.vibrance_slider, 600);
        assert!(app.vibrance_dirty);

        // Snapshot pos-aplicacao traz valor antigo (200) e NAO deve sobrescrever 600
        let _ = app.update(Message::KdeSnapshotLoaded(
            epoch,
            Ok(KdeSnapshot {
                diagnostics: KdeDiagnostics {
                    kscreen_available: true,
                    nvkms_available: true,
                    nvkms_abi_status: String::from("ok"),
                    nvkms_driver_version: String::from("580.196.11"),
                    session_type: String::from("wayland"),
                },
                outputs: vec![sample_output("DP-1", true, 200)],
                pending_change: PendingDisplayChange::none(),
            }),
        ));
        assert_eq!(app.vibrance_slider, 600);
        assert!(app.vibrance_dirty);

        // ResetVibrance nao zera o slider localmente em caso de erro de IPC
        let reset_rev = app.vibrance_revision;
        let _ = app.update(Message::ResetVibrance);
        assert_eq!(app.vibrance_slider, 600);
        let _ = app.update(Message::VibranceApplied(
            reset_rev,
            Err(String::from("falha nvkms")),
        ));
        assert_eq!(app.vibrance_slider, 600);
        assert!(app.vibrance_dirty);
    }

    #[test]
    fn calibration_reset_preserves_form_on_error_and_reports_exact_target_on_success() {
        let mut app = NvPanelApp::new_headless();
        let epoch = app.kde_epoch;
        let _ = app.update(Message::KdeSnapshotLoaded(
            epoch,
            Ok(KdeSnapshot {
                diagnostics: KdeDiagnostics {
                    kscreen_available: true,
                    nvkms_available: true,
                    nvkms_abi_status: String::from("ok"),
                    nvkms_driver_version: String::from("580.196.11"),
                    session_type: String::from("wayland"),
                },
                outputs: vec![sample_output("DP-1", true, 0)],
                pending_change: PendingDisplayChange::none(),
            }),
        ));

        let _ = app.update(Message::CalibrationTargetSelected(ColorProfileTarget::Hdr));
        let _ = app.update(Message::BrightnessChanged(0.15));
        let _ = app.update(Message::ContrastChanged(1.2));
        let _ = app.update(Message::RestoreCalibrationSrgb);
        // Formulario preservado enquanto chamada esta em voo
        assert!((app.calibration_form.brightness - 0.15).abs() < f32::EPSILON);

        // Erro de IPC preserva valores do usuario
        let _ = app.update(Message::CalibrationApplied(
            ColorProfileTarget::Hdr,
            true,
            Err(String::from("kscreen timeout")),
        ));
        assert!((app.calibration_form.brightness - 0.15).abs() < f32::EPSILON);
        assert!((app.calibration_form.contrast - 1.2).abs() < f32::EPSILON);

        // Sucesso em HDR reseta o formulario e informa exatamente EDID
        let _ = app.update(Message::RestoreCalibrationSrgb);
        let _ = app.update(Message::CalibrationApplied(
            ColorProfileTarget::Hdr,
            true,
            Ok(String::new()),
        ));
        assert!((app.calibration_form.brightness - 0.0).abs() < f32::EPSILON);
        assert!((app.calibration_form.contrast - 1.0).abs() < f32::EPSILON);
        assert_eq!(
            app.feedback.as_ref().unwrap().text,
            "Perfil de cor HDR restaurado para EDID."
        );

        // Sucesso em SDR informa exatamente sRGB
        let _ = app.update(Message::CalibrationTargetSelected(ColorProfileTarget::Sdr));
        let _ = app.update(Message::CalibrationApplied(
            ColorProfileTarget::Sdr,
            true,
            Ok(String::new()),
        ));
        assert_eq!(
            app.feedback.as_ref().unwrap().text,
            "Perfil de cor SDR restaurado para sRGB."
        );
    }

    #[test]
    fn performance_dirty_preserves_local_edits_across_telemetry_and_snapshot_updates() {
        let mut app = NvPanelApp::new_headless();
        let epoch = app.daemon_epoch;
        let _ = app.update(Message::DaemonSnapshotLoaded(
            epoch,
            Ok(Box::new(DaemonSnapshot {
                telemetry: GpuTelemetry {
                    power_limit_mw: 120_000,
                    power_min_mw: 60_000,
                    power_max_mw: 140_000,
                    power_default_mw: 120_000,
                    ..GpuTelemetry::default()
                },
                diagnostics: SystemDiagnostics::default(),
                profiles: vec![String::from("stock")],
                boot_profile: GpuProfile::stock_default(),
                leases: Vec::new(),
            })),
        ));
        assert!(app.performance_initialized);
        assert!(!app.performance_dirty);

        let _ = app.update(Message::PerfPowerSliderChanged(135.0));
        let _ = app.update(Message::PerfCoreChoiceSelected(
            PerformanceCoreChoice::NvmlOffset,
        ));
        let _ = app.update(Message::PerfCoreOffsetSliderChanged(80));
        assert!(app.performance_dirty);

        // Polling e novo snapshot NAO devem sobrescrever edicoes locais
        let _ = app.update(Message::TelemetryLoaded(
            epoch,
            Ok(GpuTelemetry {
                power_limit_mw: 100_000,
                core_offset_mhz: 0,
                ..GpuTelemetry::default()
            }),
        ));
        let _ = app.update(Message::DaemonSnapshotLoaded(
            epoch,
            Ok(Box::new(DaemonSnapshot {
                telemetry: GpuTelemetry {
                    power_limit_mw: 100_000,
                    core_offset_mhz: 0,
                    ..GpuTelemetry::default()
                },
                diagnostics: SystemDiagnostics::default(),
                profiles: vec![String::from("stock")],
                boot_profile: GpuProfile::stock_default(),
                leases: Vec::new(),
            })),
        ));
        assert!((app.performance_form.power_limit_watts - 135.0).abs() < 0.01);
        assert_eq!(app.performance_form.core_offset_mhz, 80);
        assert!(app.performance_dirty);

        // Recarregar da telemetria limpa dirty e sincroniza
        let _ = app.update(Message::ReloadPerformanceFromTelemetry);
        assert!(!app.performance_dirty);
        assert!((app.performance_form.power_limit_watts - 100.0).abs() < 0.01);
    }

    #[test]
    fn daemon_epoch_and_mutation_inflight_reset_on_error_and_reconnect() {
        let mut app = NvPanelApp::new_headless();
        let initial_epoch = app.daemon_epoch;
        let _ = app.update(Message::DaemonSnapshotLoaded(
            initial_epoch,
            Ok(Box::new(DaemonSnapshot {
                telemetry: GpuTelemetry {
                    power_limit_mw: 120_000,
                    power_min_mw: 60_000,
                    power_max_mw: 140_000,
                    power_default_mw: 120_000,
                    ..GpuTelemetry::default()
                },
                diagnostics: SystemDiagnostics::default(),
                profiles: vec![String::from("stock")],
                boot_profile: GpuProfile::stock_default(),
                leases: Vec::new(),
            })),
        ));

        let _ = app.update(Message::ApplyPerformanceProfile);
        assert!(app.daemon_mutation_in_flight);

        // Erro reseta daemon_mutation_in_flight imediatamente
        let _ = app.update(Message::PerformanceProfileApplied(
            initial_epoch,
            Err(String::from("Autorizacao Polkit negada")),
        ));
        assert!(!app.daemon_mutation_in_flight);

        // Nova mutacao seguida de ReconnectDaemon invalida resposta atrasada e reseta flags
        let _ = app.update(Message::ResetGpuToStock);
        assert!(app.daemon_mutation_in_flight);
        let _ = app.update(Message::ReconnectDaemon);
        assert!(!app.daemon_mutation_in_flight);
        assert_ne!(app.daemon_epoch, initial_epoch);

        let _ = app.update(Message::GpuResetToStock(
            initial_epoch,
            Err(String::from("erro antigo")),
        ));
        assert_ne!(
            app.feedback.as_ref().map(|b| b.text.as_str()),
            Some("erro antigo")
        );
    }

    #[test]
    fn profiles_tab_delete_two_step_load_into_performance_and_lease_release_flow() {
        let mut app = NvPanelApp::new_headless();
        let epoch = app.daemon_epoch;
        let game_profile = GpuProfile {
            name: String::from("jogo_fps"),
            power_limit_mw: 132_000,
            mem_offset_mhz: 250,
            ..GpuProfile::stock_default()
        };
        let _ = app.update(Message::DaemonSnapshotLoaded(
            epoch,
            Ok(Box::new(DaemonSnapshot {
                telemetry: GpuTelemetry {
                    power_default_mw: 120_000,
                    power_min_mw: 60_000,
                    power_max_mw: 140_000,
                    power_limit_mw: 120_000,
                    ..GpuTelemetry::default()
                },
                diagnostics: SystemDiagnostics::default(),
                profiles: vec![String::from("jogo_fps")],
                boot_profile: GpuProfile::stock_default(),
                leases: vec![LeaseInfo {
                    lease_id: String::from("lease-1-999"),
                    owner_bus_name: String::from(":1.50"),
                    profile_name: String::from("jogo_fps"),
                    pid: 999,
                    acquired_unix_secs: 100,
                }],
            })),
        ));
        let _ = app.update(Message::ProfileDetailLoaded(
            epoch,
            app.profile_detail_request_id,
            String::from("jogo_fps"),
            Ok(game_profile),
        ));

        // Confirmacao em 2 passos para exclusao
        let _ = app.update(Message::RequestDeleteProfile(String::from("jogo_fps")));
        assert_eq!(app.delete_confirm_profile.as_deref(), Some("jogo_fps"));
        let _ = app.update(Message::CancelDeleteProfile);
        assert!(app.delete_confirm_profile.is_none());

        // Carregar perfil para aba Performance sem mutar hardware
        let _ = app.update(Message::LoadSelectedProfileIntoPerformance);
        assert_eq!(app.active_tab, Tab::Performance);
        assert_eq!(app.performance_form.source_profile_name, "jogo_fps");
        assert!(app.performance_dirty);
        assert!(!app.daemon_mutation_in_flight);

        // Liberar lease controla in_flight e limpa ao retornar
        let _ = app.update(Message::ReleaseActiveLease(String::from("lease-1-999")));
        assert!(app.daemon_mutation_in_flight);
        let _ = app.update(Message::LeaseReleased(
            epoch,
            String::from("lease-1-999"),
            Ok(()),
        ));
        assert!(!app.daemon_mutation_in_flight);

        // Renderiza tambem com ambos servicos Offline
        let _ = app.update(Message::DaemonSnapshotLoaded(
            epoch,
            Err(String::from("daemon offline")),
        ));
        let _ = app.update(Message::KdeSnapshotLoaded(
            app.kde_epoch,
            Err(String::from("kde offline")),
        ));
        for tab in Tab::ALL {
            app.active_tab = tab;
            let _tree = app.view();
        }
    }

    #[test]
    fn profile_detail_request_id_discards_stale_profile_selection_responses() {
        let mut app = NvPanelApp::new_headless();
        let epoch = app.daemon_epoch;
        let _ = app.update(Message::DaemonSnapshotLoaded(
            epoch,
            Ok(Box::new(DaemonSnapshot {
                telemetry: GpuTelemetry::default(),
                diagnostics: SystemDiagnostics::default(),
                profiles: vec![String::from("perfil_a"), String::from("perfil_b")],
                boot_profile: GpuProfile::stock_default(),
                leases: Vec::new(),
            })),
        ));

        let _ = app.update(Message::SelectSavedProfile(String::from("perfil_a")));
        let req_a = app.profile_detail_request_id;
        assert!(app.profile_detail_in_flight);

        let _ = app.update(Message::SelectSavedProfile(String::from("perfil_b")));
        let req_b = app.profile_detail_request_id;
        assert_ne!(req_a, req_b);

        // Resposta atrasada do perfil_a nao deve encerrar in_flight nem popular detalhe de perfil_b
        let _ = app.update(Message::ProfileDetailLoaded(
            epoch,
            req_a,
            String::from("perfil_a"),
            Err(String::from("erro antigo")),
        ));
        assert!(app.profile_detail_in_flight);
        assert!(app.selected_profile_detail.is_none());

        // Resposta atual do perfil_b conclui normalmente
        let _ = app.update(Message::ProfileDetailLoaded(
            epoch,
            req_b,
            String::from("perfil_b"),
            Ok(GpuProfile {
                name: String::from("perfil_b"),
                ..GpuProfile::stock_default()
            }),
        ));
        assert!(!app.profile_detail_in_flight);
        assert_eq!(
            app.selected_profile_detail.as_ref().map(|p| p.name.as_str()),
            Some("perfil_b")
        );
    }

    #[test]
    fn refresh_daemon_snapshot_preserves_connected_status_and_mutation_guard() {
        let mut app = NvPanelApp::new_headless();
        let epoch = app.daemon_epoch;
        let _ = app.update(Message::DaemonSnapshotLoaded(
            epoch,
            Ok(Box::new(DaemonSnapshot {
                telemetry: GpuTelemetry {
                    power_limit_mw: 120_000,
                    power_min_mw: 60_000,
                    power_max_mw: 140_000,
                    power_default_mw: 120_000,
                    ..GpuTelemetry::default()
                },
                diagnostics: SystemDiagnostics::default(),
                profiles: vec![String::from("stock")],
                boot_profile: GpuProfile::stock_default(),
                leases: Vec::new(),
            })),
        ));

        let _ = app.update(Message::ApplyPerformanceProfile);
        assert!(app.daemon_mutation_in_flight);
        assert_eq!(app.daemon_status, ServiceStatus::Connected);

        let _ = app.update(Message::RefreshDaemonSnapshot);
        assert_eq!(app.daemon_status, ServiceStatus::Connected);
        assert!(app.daemon_mutation_in_flight);
        assert_eq!(app.daemon_epoch, epoch);
    }

    #[test]
    fn copy_recovery_guide_and_phase4_tabs_render_headless() {
        let mut app = NvPanelApp::new_headless();
        app.daemon_status = ServiceStatus::Connected;
        app.kde_status = ServiceStatus::Connected;
        app.outputs = vec![DisplayOutputInfo {
            id: 1,
            name: String::from("DP-1"),
            connected: true,
            enabled: true,
            current_mode_id: String::from("1"),
            scale_percent: 100,
            modes: vec![DisplayModeInfo {
                id: String::from("1"),
                width: 1920,
                height: 1080,
                refresh_mhz: 180_000,
                is_current: true,
                is_preferred: true,
                is_custom: false,
            }],
            ..DisplayOutputInfo::default()
        }];
        app.selected_output = Some(String::from("DP-1"));
        app.selected_mode_id = Some(String::from("1"));

        let _ = app.update(Message::SelectTab(Tab::DisplayColor));
        let _ = app.view();

        app.custom_mode_form.refresh_hz = String::from("invalido");
        let _ = app.view();

        let _ = app.update(Message::SelectTab(Tab::Diagnostics));
        let _ = app.view();

        let _ = app.update(Message::CopyRecoveryGuide);
        let fb = app.feedback.as_ref().expect("feedback deve existir");
        assert_eq!(fb.level, FeedbackLevel::Success);
        assert!(fb.text.contains("Guia de recuperacao"));
    }

    #[test]
    fn all_message_variants_transition_state_deterministically() {
        let mut app = NvPanelApp::new_headless();
        let out_dp1 = sample_output("DP-1", true, 120);
        let out_hdmi = sample_output("HDMI-A-1", true, -50);
        let stock = GpuProfile::stock_default();
        let custom_prof = GpuProfile {
            name: String::from("perf_test"),
            power_limit_mw: 132_000,
            mem_offset_mhz: 200,
            ..stock.clone()
        };

        // Navegacao e reconexao
        for tab in Tab::ALL {
            let _ = app.update(Message::SelectTab(tab));
            assert_eq!(app.active_tab, tab);
        }
        let _ = app.update(Message::ReconnectAll);
        assert_eq!(app.daemon_status, ServiceStatus::Connecting);
        assert_eq!(app.kde_status, ServiceStatus::Connecting);
        let _ = app.update(Message::ReconnectDaemon);
        let _ = app.update(Message::ReconnectKde);
        let _ = app.update(Message::ReloadOutputs);

        let d_epoch = app.daemon_epoch;
        let k_epoch = app.kde_epoch;
        let _ = app.update(Message::DaemonSnapshotLoaded(
            d_epoch,
            Ok(Box::new(DaemonSnapshot {
                telemetry: GpuTelemetry {
                    name: String::from("GTX 1060"),
                    power_limit_mw: 120_000,
                    power_min_mw: 60_000,
                    power_max_mw: 140_000,
                    power_default_mw: 120_000,
                    ..GpuTelemetry::default()
                },
                diagnostics: SystemDiagnostics::default(),
                profiles: vec![String::from("perf_test")],
                boot_profile: stock.clone(),
                leases: vec![LeaseInfo {
                    lease_id: String::from("l-1"),
                    owner_bus_name: String::from(":1.1"),
                    profile_name: String::from("perf_test"),
                    pid: 100,
                    acquired_unix_secs: 1,
                }],
            })),
        ));
        let _ = app.update(Message::KdeSnapshotLoaded(
            k_epoch,
            Ok(KdeSnapshot {
                diagnostics: KdeDiagnostics {
                    kscreen_available: true,
                    nvkms_available: true,
                    nvkms_abi_status: String::from("ok"),
                    nvkms_driver_version: String::from("580.196.11"),
                    session_type: String::from("wayland"),
                },
                outputs: vec![out_dp1, out_hdmi],
                pending_change: PendingDisplayChange::none(),
            }),
        ));

        // Telemetria / Tick
        let _ = app.update(Message::ToggleTelemetryPause);
        assert!(app.telemetry_paused);
        let _ = app.update(Message::ToggleTelemetryPause);
        assert!(!app.telemetry_paused);
        let _ = app.update(Message::RefreshTelemetryNow);
        assert!(app.telemetry_in_flight);
        let _ = app.update(Message::TelemetryLoaded(
            d_epoch,
            Ok(GpuTelemetry {
                temp_c: 50,
                power_limit_mw: 120_000,
                power_min_mw: 60_000,
                power_max_mw: 140_000,
                power_default_mw: 120_000,
                ..GpuTelemetry::default()
            }),
        ));
        assert!(!app.telemetry_in_flight);
        let _ = app.update(Message::Tick);

        // Display e rollback
        let _ = app.update(Message::SelectOutput(String::from("HDMI-A-1")));
        assert_eq!(app.selected_output.as_deref(), Some("HDMI-A-1"));
        let _ = app.update(Message::SelectMode(String::from("1")));
        assert_eq!(app.selected_mode_id.as_deref(), Some("1"));
        let _ = app.update(Message::ApplySelectedMode);
        assert!(app.busy_action);
        let _ = app.update(Message::ModeApplied(Ok(PendingDisplayChange {
            active: true,
            token: String::from("tok-x"),
            output_name: String::from("HDMI-A-1"),
            summary: String::from("HDMI-A-1: 2 -> 1"),
            expires_unix_secs: 1,
        })));
        assert!(app.pending_change.active);
        let _ = app.update(Message::PendingChangeSynced(
            k_epoch,
            Ok(PendingDisplayChange {
                active: true,
                token: String::from("tok-x"),
                output_name: String::from("HDMI-A-1"),
                summary: String::from("HDMI-A-1: 2 -> 1"),
                expires_unix_secs: app.now_unix_secs + 10,
            }),
        ));
        let _ = app.update(Message::ConfirmPendingChange);
        let _ = app.update(Message::PendingChangeConfirmed(Ok(())));
        assert!(!app.pending_change.active);
        app.pending_change = PendingDisplayChange {
            active: true,
            token: String::from("tok-y"),
            output_name: String::from("HDMI-A-1"),
            summary: String::from("revert"),
            expires_unix_secs: app.now_unix_secs + 10,
        };
        let _ = app.update(Message::RevertPendingChange);
        let _ = app.update(Message::PendingChangeReverted(Ok(())));
        assert!(!app.pending_change.active);

        // Modo customizado
        let _ = app.update(Message::CustomWidthChanged(String::from("2560")));
        let _ = app.update(Message::CustomHeightChanged(String::from("1440")));
        let _ = app.update(Message::CustomRefreshChanged(String::from("144")));
        let _ = app.update(Message::CustomTimingSelected(TimingChoice::Full));
        let _ = app.update(Message::AddCustomMode);
        assert!(app.busy_action);
        let _ = app.update(Message::CustomModeAdded(Ok(())));
        assert!(!app.busy_action);
        let _ = app.update(Message::RemoveCustomIndexChanged(String::from("0")));
        let _ = app.update(Message::RemoveCustomMode);
        assert!(app.busy_action);
        let _ = app.update(Message::CustomModeRemoved(Ok(())));
        assert!(!app.busy_action);

        // Vibrance e cor salva
        let _ = app.update(Message::VibranceChanged(250));
        let v_rev = app.vibrance_revision;
        let _ = app.update(Message::ApplyVibrance);
        let _ = app.update(Message::VibranceApplied(v_rev, Ok(250)));
        let _ = app.update(Message::ResetVibrance);
        let _ = app.update(Message::VibranceApplied(v_rev, Ok(0)));
        let _ = app.update(Message::ReapplySavedColor);
        let _ = app.update(Message::SavedColorReapplied(Ok(2)));
        assert!(app.feedback.as_ref().unwrap().text.contains("2 saida(s)"));

        // Calibracao ICC
        let _ = app.update(Message::CalibrationTargetSelected(ColorProfileTarget::Sdr));
        let _ = app.update(Message::BrightnessChanged(0.05));
        let _ = app.update(Message::ContrastChanged(1.1));
        let _ = app.update(Message::UnifiedGammaToggled(false));
        let _ = app.update(Message::GammaRChanged(1.1));
        let _ = app.update(Message::GammaGChanged(1.0));
        let _ = app.update(Message::GammaBChanged(0.95));
        let _ = app.update(Message::UnifiedGammaToggled(true));
        let _ = app.update(Message::GammaAllChanged(1.05));
        let _ = app.update(Message::ApplyCalibrationIcc);
        let _ = app.update(Message::CalibrationApplied(
            ColorProfileTarget::Sdr,
            false,
            Ok(String::from("/home/u/.local/share/nvpanel/icc/HDMI-A-1_sdr.icc")),
        ));
        let _ = app.update(Message::RestoreCalibrationSrgb);
        let _ = app.update(Message::CalibrationApplied(
            ColorProfileTarget::Sdr,
            true,
            Ok(String::new()),
        ));

        // Performance
        let _ = app.update(Message::PerfPowerSliderChanged(130.0));
        let _ = app.update(Message::PerfPowerInputChanged(String::from("132")));
        let _ = app.update(Message::PerfCoreChoiceSelected(
            PerformanceCoreChoice::NvmlOffset,
        ));
        let _ = app.update(Message::PerfCoreOffsetSliderChanged(60));
        let _ = app.update(Message::PerfCoreOffsetInputChanged(String::from("75")));
        let _ = app.update(Message::PerfMemOffsetSliderChanged(150));
        let _ = app.update(Message::PerfMemOffsetInputChanged(String::from("200")));
        let _ = app.update(Message::PerfFanModeSelected(FanMode::Manual));
        let _ = app.update(Message::PerfManualFanChanged(70));
        let _ = app.update(Message::PerfFanModeSelected(FanMode::Curve));
        let _ = app.update(Message::PerfHysteresisChanged(String::from("4")));
        let _ = app.update(Message::PerfCriticalTempChanged(String::from("88")));
        let _ = app.update(Message::PerfAddCurvePoint);
        let added_idx = app.performance_form.fan_curve_points.len() - 1;
        let _ = app.update(Message::PerfCurvePointTempChanged(added_idx, String::from("70")));
        let _ = app.update(Message::PerfCurvePointSpeedChanged(added_idx, String::from("80")));
        let _ = app.update(Message::PerfRemoveCurvePoint(added_idx));
        let _ = app.update(Message::ApplyPerformanceProfile);
        let _ = app.update(Message::PerformanceProfileApplied(d_epoch, Ok(())));
        assert!(!app.performance_dirty);
        let _ = app.update(Message::ResetGpuToStock);
        let _ = app.update(Message::GpuResetToStock(d_epoch, Ok(())));
        let _ = app.update(Message::ReloadPerformanceFromTelemetry);
        let _ = app.update(Message::RefreshVfCurve);
        assert!(app.vf_curve_in_flight);
        let _ = app.update(Message::VfCurveLoaded(d_epoch, Ok(Vec::new())));
        assert!(!app.vf_curve_in_flight);

        // Perfis e Jogos
        let _ = app.update(Message::RefreshDaemonSnapshot);
        let _ = app.update(Message::SelectSavedProfile(String::from("perf_test")));
        let req_id = app.profile_detail_request_id;
        let _ = app.update(Message::ProfileDetailLoaded(
            d_epoch,
            req_id,
            String::from("perf_test"),
            Ok(custom_prof.clone()),
        ));
        let _ = app.update(Message::SaveProfileNameChanged(String::from("novo_perfil")));
        let _ = app.update(Message::SaveCurrentProfile);
        let _ = app.update(Message::ProfileSaved(
            d_epoch,
            String::from("novo_perfil"),
            Ok(()),
        ));
        assert!(app.save_profile_name.is_empty());
        let _ = app.update(Message::SelectSavedProfile(String::from("perf_test")));
        let _ = app.update(Message::ApplySelectedSavedProfile);
        let _ = app.update(Message::SavedProfileApplied(
            d_epoch,
            String::from("perf_test"),
            Ok(()),
        ));
        app.selected_profile_detail = Some(custom_prof.clone());
        let _ = app.update(Message::LoadSelectedProfileIntoPerformance);
        assert_eq!(app.active_tab, Tab::Performance);
        let _ = app.update(Message::SetSelectedAsBootProfile);
        let _ = app.update(Message::BootProfileUpdated(
            d_epoch,
            custom_prof,
            Ok(()),
        ));
        let _ = app.update(Message::RequestDeleteProfile(String::from("perf_test")));
        let _ = app.update(Message::CancelDeleteProfile);
        assert!(app.delete_confirm_profile.is_none());
        let _ = app.update(Message::RequestDeleteProfile(String::from("perf_test")));
        let _ = app.update(Message::ConfirmDeleteProfile);
        let _ = app.update(Message::ProfileDeleted(
            d_epoch,
            String::from("perf_test"),
            Ok(()),
        ));
        let _ = app.update(Message::ReleaseActiveLease(String::from("l-1")));
        let _ = app.update(Message::LeaseReleased(d_epoch, String::from("l-1"), Ok(())));

        // Clipboard e feedback
        let _ = app.update(Message::CopySteamCommand);
        let _ = app.update(Message::CopyDiagnosticsReport);
        let _ = app.update(Message::CopyRecoveryGuide);
        assert!(app.feedback.is_some());
        let _ = app.update(Message::DismissFeedback);
        assert!(app.feedback.is_none());
    }

    #[test]
    fn headless_view_renders_all_tabs_in_extreme_states() {
        let mut app = NvPanelApp::new_headless();
        let d_epoch = app.daemon_epoch;
        let k_epoch = app.kde_epoch;

        // 1. Curva fan 32 pontos, V/F 80 pontos, multiplas saidas, safe mode, leases empilhados, rollback e erro longo
        let vf_80: Vec<VfPoint> = (0..80u32)
            .map(|i| VfPoint {
                index: i as u8,
                voltage_uv: 450_000 + i * 10_000,
                base_freq_khz: 139_000 + i * 22_000,
                effective_freq_khz: 169_000 + i * 22_000,
                offset_khz: 30_000,
            })
            .collect();
        let leases_stacked: Vec<LeaseInfo> = (0..6u32)
            .map(|i| LeaseInfo {
                lease_id: format!("lease-{i}-{}", 1000 + i),
                owner_bus_name: format!(":1.{}", 40 + i),
                profile_name: format!("jogo_{i}"),
                pid: 1000 + i,
                acquired_unix_secs: app.now_unix_secs.saturating_sub(u64::from(i) * 15),
            })
            .collect();
        let mut out_hdr = sample_output("DP-1", true, 512);
        out_hdr.hdr_enabled = true;
        out_hdr.sdr_icc_path = String::from("/home/u/.local/share/nvpanel/icc/DP-1_sdr.icc");
        out_hdr.hdr_icc_path = String::from("/home/u/.local/share/nvpanel/icc/DP-1_hdr.icc");
        let out_2 = sample_output("HDMI-A-1", true, -512);
        let out_off = sample_output("DP-2", false, 0);

        let _ = app.update(Message::DaemonSnapshotLoaded(
            d_epoch,
            Ok(Box::new(DaemonSnapshot {
                telemetry: GpuTelemetry {
                    name: String::from("NVIDIA GeForce GTX 1060 6GB"),
                    temp_c: 84,
                    power_draw_mw: 138_000,
                    power_limit_mw: 140_000,
                    power_min_mw: 60_000,
                    power_max_mw: 140_000,
                    power_default_mw: 120_000,
                    core_clock_mhz: 1911,
                    mem_clock_mhz: 4100,
                    fan_speeds_percent: vec![88, 86],
                    active_profile: String::from("jogo_5"),
                    active_lease_count: leases_stacked.len() as u32,
                    ..GpuTelemetry::default()
                },
                diagnostics: SystemDiagnostics {
                    nvml_available: true,
                    nvapi_available: true,
                    vf_write_validated: false,
                    locked_clocks_supported: false,
                    vf_clock_divisor: 2,
                    nvkms_device_accessible: true,
                    drm_modeset: true,
                    drm_fbdev: true,
                    safe_mode_active: true,
                    safe_mode_reason: "applying.lock persistido apos crash anterior: ".repeat(6),
                    daemon_version: String::from("0.1.0"),
                },
                profiles: (0..6).map(|i| format!("jogo_{i}")).collect(),
                boot_profile: GpuProfile::stock_default(),
                leases: leases_stacked,
            })),
        ));
        let _ = app.update(Message::VfCurveLoaded(d_epoch, Ok(vf_80)));
        let _ = app.update(Message::PerfFanModeSelected(FanMode::Curve));
        app.performance_form.fan_curve_points = (0..32u8)
            .map(|i| crate::views::performance::FanCurvePointDraft {
                temp_input: (30 + i * 2).to_string(),
                speed_input: (20 + i * 2).min(100).to_string(),
            })
            .collect();
        let _ = app.update(Message::KdeSnapshotLoaded(
            k_epoch,
            Ok(KdeSnapshot {
                diagnostics: KdeDiagnostics {
                    kscreen_available: true,
                    nvkms_available: true,
                    nvkms_abi_status: String::from("matched_580xx"),
                    nvkms_driver_version: String::from("580.196.11"),
                    session_type: String::from("wayland"),
                },
                outputs: vec![out_hdr, out_2, out_off],
                pending_change: PendingDisplayChange {
                    active: true,
                    token: String::from("tok-extreme"),
                    output_name: String::from("DP-1"),
                    summary: String::from("DP-1: 2 -> 1"),
                    expires_unix_secs: app.now_unix_secs + 15,
                },
            }),
        ));
        app.feedback = Some(FeedbackBanner {
            level: FeedbackLevel::Error,
            text: "Erro D-Bus extremamente longo para validar quebra visual e ausencia de panico: "
                .repeat(8),
        });
        for tab in Tab::ALL {
            app.active_tab = tab;
            let _tree = app.view();
        }

        // 2. Curvas com 0 pontos e 1 ponto
        app.performance_form.fan_curve_points.clear();
        app.vf_curve.clear();
        for tab in [Tab::Performance, Tab::Diagnostics] {
            app.active_tab = tab;
            let _tree = app.view();
        }

        app.performance_form.fan_curve_points = vec![crate::views::performance::FanCurvePointDraft {
            temp_input: String::from("55"),
            speed_input: String::from("50"),
        }];
        app.vf_curve = vec![VfPoint {
            index: 0,
            voltage_uv: 800_000,
            base_freq_khz: 1_500_000,
            effective_freq_khz: 1_500_000,
            offset_khz: 0,
        }];
        for tab in [Tab::Performance, Tab::Diagnostics] {
            app.active_tab = tab;
            let _tree = app.view();
        }

        // 3. Servicos Offline com mensagens longas e nenhuma saida
        app.outputs.clear();
        app.selected_output = None;
        app.daemon_status = ServiceStatus::Offline("org.nvpanel.Daemon indisponivel ".repeat(10));
        app.kde_status = ServiceStatus::Offline("org.nvpanel.Kde indisponivel ".repeat(10));
        for tab in Tab::ALL {
            app.active_tab = tab;
            let _tree = app.view();
        }
    }

    #[test]
    fn calibration_form_rejects_nan_and_infinite_values() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let form = CalibrationForm {
                brightness: bad,
                ..Default::default()
            };
            assert!(form.to_color_calibration().is_err());

            let form = CalibrationForm {
                contrast: bad,
                ..Default::default()
            };
            assert!(form.to_color_calibration().is_err());

            let form = CalibrationForm {
                unified_gamma: true,
                gamma_all: bad,
                ..Default::default()
            };
            assert!(form.to_color_calibration().is_err());

            let form = CalibrationForm {
                unified_gamma: false,
                gamma_r: bad,
                ..Default::default()
            };
            assert!(form.to_color_calibration().is_err());

            let form = CalibrationForm {
                unified_gamma: false,
                gamma_g: bad,
                ..Default::default()
            };
            assert!(form.to_color_calibration().is_err());

            let form = CalibrationForm {
                unified_gamma: false,
                gamma_b: bad,
                ..Default::default()
            };
            assert!(form.to_color_calibration().is_err());
        }
    }
}
