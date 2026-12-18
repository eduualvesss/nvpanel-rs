//! Maquina de estado, mensagens, subscriptions sob demanda e layout principal do `nvpanel-ui`.

use crate::ipc::{self, DaemonSnapshot, KdeSnapshot};
use crate::theme;
use crate::views;
use iced::widget::{button, column, container, row, rule, scrollable, text, Space};
use iced::{Alignment, Element, Length, Subscription, Task, Theme};
use nvpanel_core::{
    ColorCalibration, ColorProfileTarget, CustomModeRequest, DisplayModeInfo, DisplayOutputInfo,
    GpuTelemetry, KdeDiagnostics, LeaseInfo, PendingDisplayChange, SystemDiagnostics,
    TimingStandard, VIBRANCE_MAX, VIBRANCE_MIN,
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

/// Parser decimal exato de taxa em Hz para mHz sem multiplicacao em ponto flutuante.
/// Aceita `.` ou `,` como separador decimal, arredonda na 4a casa decimal e rejeita
/// entradas vazias, negativas, multiplos separadores, caracteres nao numericos ou overflow.
pub fn parse_hz_to_mhz(input: &str) -> Result<u32, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(String::from("taxa de atualizacao nao pode ser vazia"));
    }

    let mut sep_index: Option<usize> = None;
    for (idx, byte) in trimmed.bytes().enumerate() {
        if byte == b'.' || byte == b',' {
            if sep_index.is_some() {
                return Err(format!(
                    "taxa de atualizacao com multiplos separadores decimais: '{trimmed}'"
                ));
            }
            sep_index = Some(idx);
        } else if !byte.is_ascii_digit() {
            return Err(format!("taxa de atualizacao invalida: '{trimmed}'"));
        }
    }

    let (int_str, frac_str) = match sep_index {
        Some(idx) => (&trimmed[..idx], &trimmed[idx + 1..]),
        None => (trimmed, ""),
    };

    if int_str.is_empty() || (sep_index.is_some() && frac_str.is_empty()) {
        return Err(format!("taxa de atualizacao malformada: '{trimmed}'"));
    }

    let int_part: u64 = int_str
        .parse()
        .map_err(|_| format!("taxa de atualizacao fora da faixa: '{trimmed}'"))?;

    let mut frac_mhz: u64 = 0;
    let frac_bytes = frac_str.as_bytes();
    for pos in 0..3 {
        let digit = frac_bytes
            .get(pos)
            .map(|b| u64::from(b - b'0'))
            .unwrap_or(0);
        frac_mhz = frac_mhz * 10 + digit;
    }

    let round_up = match frac_bytes.get(3) {
        Some(&b) if b >= b'5' => 1u64,
        _ => 0u64,
    };

    let total_mhz = int_part
        .checked_mul(1000)
        .and_then(|v| v.checked_add(frac_mhz))
        .and_then(|v| v.checked_add(round_up))
        .ok_or_else(|| format!("taxa de atualizacao fora da faixa: '{trimmed}'"))?;

    if total_mhz == 0 {
        return Err(format!(
            "taxa de atualizacao deve ser positiva: '{trimmed}'"
        ));
    }

    u32::try_from(total_mhz)
        .map_err(|_| format!("taxa de atualizacao fora da faixa: '{trimmed}'"))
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
        let brightness_milli = (f64::from(self.brightness) * 1000.0).round() as i32;
        let contrast_milli = (f64::from(self.contrast) * 1000.0).round().max(0.0) as u32;
        let (gamma_r_milli, gamma_g_milli, gamma_b_milli) = if self.unified_gamma {
            let g = (f64::from(self.gamma_all) * 1000.0).round().max(0.0) as u32;
            (g, g, g)
        } else {
            (
                (f64::from(self.gamma_r) * 1000.0).round().max(0.0) as u32,
                (f64::from(self.gamma_g) * 1000.0).round().max(0.0) as u32,
                (f64::from(self.gamma_b) * 1000.0).round().max(0.0) as u32,
            )
        };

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
    DaemonSnapshotLoaded(u64, Result<DaemonSnapshot, String>),
    TelemetryLoaded(u64, Result<GpuTelemetry, String>),
    KdeSnapshotLoaded(Result<KdeSnapshot, String>),
    PendingChangeSynced(Result<PendingDisplayChange, String>),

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
    CalibrationApplied(Result<String, String>),

    DismissFeedback,
}

pub struct NvPanelApp {
    pub active_tab: Tab,
    pub daemon_status: ServiceStatus,
    pub kde_status: ServiceStatus,
    pub telemetry: Option<GpuTelemetry>,
    pub daemon_diagnostics: Option<SystemDiagnostics>,
    pub saved_profiles: Vec<String>,
    pub active_leases: Vec<LeaseInfo>,
    pub telemetry_paused: bool,
    pub telemetry_in_flight: bool,
    pub daemon_epoch: u64,

    pub kde_diagnostics: Option<KdeDiagnostics>,
    pub outputs: Vec<DisplayOutputInfo>,
    pub selected_output: Option<String>,
    pub selected_mode_id: Option<String>,
    pub pending_change: PendingDisplayChange,
    pub pending_sync_in_flight: bool,
    pub now_unix_secs: u64,
    pub vibrance_slider: i32,
    pub vibrance_revision: u64,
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
            active_leases: Vec::new(),
            telemetry_paused: false,
            telemetry_in_flight: false,
            daemon_epoch: 0,
            kde_diagnostics: None,
            outputs: Vec::new(),
            selected_output: None,
            selected_mode_id: None,
            pending_change: PendingDisplayChange::none(),
            pending_sync_in_flight: false,
            now_unix_secs: current_unix_secs(),
            vibrance_slider: 0,
            vibrance_revision: 0,
            custom_mode_form: CustomModeForm::default(),
            calibration_form: CalibrationForm::default(),
            feedback: None,
            busy_action: false,
        }
    }

    pub fn new() -> (Self, Task<Message>) {
        let state = Self::new_headless();
        let epoch = state.daemon_epoch;
        let startup = Task::batch([
            Task::perform(ipc::fetch_daemon_snapshot(), move |res| {
                Message::DaemonSnapshotLoaded(epoch, res)
            }),
            Task::perform(ipc::fetch_kde_snapshot(), Message::KdeSnapshotLoaded),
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
        self.active_tab == Tab::Overview
            && matches!(self.daemon_status, ServiceStatus::Connected)
            && !self.telemetry_paused
            && !self.telemetry_in_flight
    }

    pub fn selected_output_info(&self) -> Option<&DisplayOutputInfo> {
        let name = self.selected_output.as_deref()?;
        self.outputs.iter().find(|o| o.name == name)
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let needs_telemetry_tick = self.active_tab == Tab::Overview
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
                Task::none()
            }
            Message::ReconnectAll => {
                self.daemon_epoch = self.daemon_epoch.wrapping_add(1);
                let epoch = self.daemon_epoch;
                self.daemon_status = ServiceStatus::Connecting;
                self.kde_status = ServiceStatus::Connecting;
                self.telemetry_in_flight = false;
                self.pending_sync_in_flight = false;
                Task::batch([
                    Task::perform(ipc::fetch_daemon_snapshot(), move |res| {
                        Message::DaemonSnapshotLoaded(epoch, res)
                    }),
                    Task::perform(ipc::fetch_kde_snapshot(), Message::KdeSnapshotLoaded),
                ])
            }
            Message::ReconnectDaemon => {
                self.daemon_epoch = self.daemon_epoch.wrapping_add(1);
                let epoch = self.daemon_epoch;
                self.daemon_status = ServiceStatus::Connecting;
                self.telemetry_in_flight = false;
                Task::perform(ipc::fetch_daemon_snapshot(), move |res| {
                    Message::DaemonSnapshotLoaded(epoch, res)
                })
            }
            Message::ReconnectKde | Message::ReloadOutputs => {
                self.kde_status = ServiceStatus::Connecting;
                self.pending_sync_in_flight = false;
                Task::perform(ipc::fetch_kde_snapshot(), Message::KdeSnapshotLoaded)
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
                    tasks.push(Task::perform(
                        ipc::fetch_pending_change(),
                        Message::PendingChangeSynced,
                    ));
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
                        self.telemetry = Some(snapshot.telemetry);
                        self.daemon_diagnostics = Some(snapshot.diagnostics);
                        self.saved_profiles = snapshot.profiles;
                        self.active_leases = snapshot.leases;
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
            Message::KdeSnapshotLoaded(result) => {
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
            Message::PendingChangeSynced(result) => {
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
                            return Task::perform(
                                ipc::fetch_kde_snapshot(),
                                Message::KdeSnapshotLoaded,
                            );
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
                self.sync_output_controls();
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
                        Task::perform(ipc::fetch_kde_snapshot(), Message::KdeSnapshotLoaded)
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
                        Task::perform(ipc::fetch_kde_snapshot(), Message::KdeSnapshotLoaded)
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
                        Task::perform(ipc::fetch_kde_snapshot(), Message::KdeSnapshotLoaded)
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
                        Task::perform(ipc::fetch_kde_snapshot(), Message::KdeSnapshotLoaded)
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
                        Task::perform(ipc::fetch_kde_snapshot(), Message::KdeSnapshotLoaded)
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
                self.vibrance_slider = 0;
                self.vibrance_revision = self.vibrance_revision.wrapping_add(1);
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
                        }
                        self.set_feedback(
                            FeedbackLevel::Success,
                            format!(
                                "Digital Vibrance ajustado para {val} ({}).",
                                format_vibrance_percent(val)
                            ),
                        );
                        Task::perform(ipc::fetch_kde_snapshot(), Message::KdeSnapshotLoaded)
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
                        Task::perform(ipc::fetch_kde_snapshot(), Message::KdeSnapshotLoaded)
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
                        Task::perform(
                            ipc::apply_color_calibration(
                                output_name,
                                self.calibration_form.target,
                                cal,
                            ),
                            Message::CalibrationApplied,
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
                self.calibration_form.reset_identity();
                self.busy_action = true;
                Task::perform(
                    ipc::apply_color_calibration(
                        output_name,
                        self.calibration_form.target,
                        ColorCalibration::identity(),
                    ),
                    Message::CalibrationApplied,
                )
            }
            Message::CalibrationApplied(result) => {
                self.busy_action = false;
                match result {
                    Ok(path) if path.is_empty() => {
                        self.set_feedback(
                            FeedbackLevel::Success,
                            "Perfil de cor restaurado para padrao (sRGB/EDID).",
                        );
                        Task::perform(ipc::fetch_kde_snapshot(), Message::KdeSnapshotLoaded)
                    }
                    Ok(path) => {
                        self.set_feedback(
                            FeedbackLevel::Success,
                            format!("Calibracao ICC aplicada: {path}"),
                        );
                        Task::perform(ipc::fetch_kde_snapshot(), Message::KdeSnapshotLoaded)
                    }
                    Err(err) => {
                        self.set_feedback(FeedbackLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::DismissFeedback => {
                self.feedback = None;
                Task::none()
            }
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let sidebar = self.view_sidebar();

        let header = row![
            text(self.active_tab.label())
                .size(22)
                .color(theme::TEXT_PRIMARY),
            Space::with_width(Length::Fill),
            text(if self.busy_action {
                "Executando..."
            } else {
                ""
            })
            .size(13)
            .color(theme::TEXT_SECONDARY),
        ]
        .align_y(Alignment::Center);

        let mut content_col = column![header, rule::Rule::horizontal(1).style(theme::rule_style)]
            .spacing(12)
            .width(Length::Fill);

        if let Some(banner) = &self.feedback {
            let banner_style = match banner.level {
                FeedbackLevel::Success => theme::success_banner_style,
                FeedbackLevel::Error => theme::error_banner_style,
                FeedbackLevel::Info => theme::info_banner_style,
            };
            let prefix = match banner.level {
                FeedbackLevel::Success => "OK",
                FeedbackLevel::Error => "ERRO",
                FeedbackLevel::Info => "INFO",
            };
            let banner_box = container(
                row![
                    text(format!("[{prefix}] {}", banner.text))
                        .size(13)
                        .color(theme::TEXT_PRIMARY),
                    Space::with_width(Length::Fill),
                    button(text("Fechar").size(12))
                        .style(theme::secondary_button_style)
                        .padding([4, 10])
                        .on_press(Message::DismissFeedback),
                ]
                .align_y(Alignment::Center)
                .spacing(12),
            )
            .padding([8, 12])
            .width(Length::Fill)
            .style(banner_style);

            content_col = content_col.push(banner_box);
        }

        let body: Element<'_, Message> = match self.active_tab {
            Tab::Overview => views::overview::view(self),
            Tab::DisplayColor => views::display::view(self),
            Tab::Performance => views::placeholders::view(
                "Performance e Curvas V/F",
                "Controles de Power Limit, offsets de nucleo/VRAM, curva de ventoinhas e visualizacao interativa da curva V/F serao entregues na Fase 3B.",
            ),
            Tab::ProfilesGames => views::placeholders::view(
                "Perfis e Jogos",
                "Gerenciamento de perfis persistidos, perfil de boot e monitoramento de leases temporarios do nvpanel-run serao entregues na Fase 3B.",
            ),
            Tab::Diagnostics => views::placeholders::view(
                "Diagnostico do Sistema",
                "Painel completo de diagnostico NVML/NvAPI/NVKMS, parametros nvidia_drm e watchdog anti-bootloop sera entregue na Fase 3B.",
            ),
        };

        content_col = content_col.push(
            scrollable(body)
                .height(Length::Fill)
                .width(Length::Fill)
                .style(theme::scrollable_style),
        );

        let main_area = container(content_col)
            .padding(20)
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
            text("nvpanel-rs").size(20).color(theme::TEXT_PRIMARY),
            text("Wayland / Plasma 6")
                .size(12)
                .color(theme::TEXT_SECONDARY),
            rule::Rule::horizontal(1).style(theme::rule_style),
        ]
        .spacing(8)
        .width(Length::Fill);

        for tab in Tab::ALL {
            let active = self.active_tab == tab;
            let btn = button(text(tab.label()).size(14))
                .width(Length::Fill)
                .padding([10, 12])
                .style(theme::nav_button_style(active))
                .on_press(Message::SelectTab(tab));
            nav_list = nav_list.push(btn);
        }

        let daemon_color = status_color(&self.daemon_status);
        let kde_color = status_color(&self.kde_status);

        let footer = column![
            rule::Rule::horizontal(1).style(theme::rule_style),
            row![
                text("Daemon GPU").size(12).color(theme::TEXT_SECONDARY),
                Space::with_width(Length::Fill),
                text(self.daemon_status.short_label())
                    .size(12)
                    .color(daemon_color),
            ]
            .align_y(Alignment::Center),
            row![
                text("Agente KDE").size(12).color(theme::TEXT_SECONDARY),
                Space::with_width(Length::Fill),
                text(self.kde_status.short_label())
                    .size(12)
                    .color(kde_color),
            ]
            .align_y(Alignment::Center),
            button(text("Reconectar").size(13))
                .width(Length::Fill)
                .padding([8, 10])
                .style(theme::secondary_button_style)
                .on_press(Message::ReconnectAll),
        ]
        .spacing(8)
        .width(Length::Fill);

        container(
            column![nav_list, Space::with_height(Length::Fill), footer]
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fixed(220.0))
        .height(Length::Fill)
        .padding(14)
        .style(theme::sidebar_style)
        .into()
    }

    fn set_feedback(&mut self, level: FeedbackLevel, text: impl Into<String>) {
        self.feedback = Some(FeedbackBanner {
            level,
            text: text.into(),
        });
    }

    fn sync_selected_output(&mut self) {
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

        self.sync_output_controls();
    }

    fn sync_output_controls(&mut self) {
        let Some(output) = self.selected_output_info().cloned() else {
            self.selected_mode_id = None;
            self.vibrance_slider = 0;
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

        self.vibrance_slider = output.vibrance.clamp(VIBRANCE_MIN, VIBRANCE_MAX);
    }
}

fn status_color(status: &ServiceStatus) -> iced::Color {
    match status {
        ServiceStatus::Connected => theme::ACCENT_PRIMARY,
        ServiceStatus::Connecting => theme::ACCENT_WARNING,
        ServiceStatus::Offline(_) => theme::ACCENT_DANGER,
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
        let _ = app.update(Message::KdeSnapshotLoaded(Ok(KdeSnapshot {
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
        })));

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
            Ok(DaemonSnapshot {
                telemetry: GpuTelemetry {
                    name: String::from("NVIDIA GeForce GTX 1060 6GB"),
                    ..GpuTelemetry::default()
                },
                diagnostics: SystemDiagnostics::default(),
                profiles: vec![String::from("stock")],
                leases: Vec::new(),
            }),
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
            Ok(DaemonSnapshot {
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
            diagnostics: SystemDiagnostics::default(),
            profiles: vec![String::from("stock")],
            leases: Vec::new(),
        })));
        let _ = app.update(Message::KdeSnapshotLoaded(Ok(KdeSnapshot {
            diagnostics: KdeDiagnostics {
                kscreen_available: true,
                nvkms_available: false,
                nvkms_abi_status: String::from("abi_mismatch: expected 580.196.11, found 590.0.0"),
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
        })));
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
            Ok(DaemonSnapshot {
                telemetry: GpuTelemetry::default(),
                diagnostics: SystemDiagnostics::default(),
                profiles: Vec::new(),
                leases: Vec::new(),
            }),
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
            Ok(DaemonSnapshot {
                telemetry: GpuTelemetry::default(),
                diagnostics: SystemDiagnostics::default(),
                profiles: Vec::new(),
                leases: Vec::new(),
            }),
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
            Ok(DaemonSnapshot {
                telemetry: GpuTelemetry::default(),
                diagnostics: SystemDiagnostics::default(),
                profiles: Vec::new(),
                leases: Vec::new(),
            }),
        ));
        let _ = app.update(Message::Tick);
        assert!(app.telemetry_in_flight);

        // Usuario dispara ReconnectDaemon (incrementa daemon_epoch) e novo snapshot conecta
        let _ = app.update(Message::ReconnectDaemon);
        let new_epoch = app.daemon_epoch;
        assert_ne!(new_epoch, initial_epoch);
        let _ = app.update(Message::DaemonSnapshotLoaded(
            new_epoch,
            Ok(DaemonSnapshot {
                telemetry: GpuTelemetry {
                    temp_c: 55,
                    ..GpuTelemetry::default()
                },
                diagnostics: SystemDiagnostics::default(),
                profiles: Vec::new(),
                leases: Vec::new(),
            }),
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
        let _ = app.update(Message::KdeSnapshotLoaded(Ok(KdeSnapshot {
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
        })));
        assert_eq!(app.kde_status, ServiceStatus::Connected);
        assert!(!app.pending_sync_in_flight);

        // Primeiro Tick dispara sincronizacao e marca in_flight
        let _ = app.update(Message::Tick);
        assert!(app.pending_sync_in_flight);

        // Segundo Tick enquanto in_flight mantem a guarda ativa
        let _ = app.update(Message::Tick);
        assert!(app.pending_sync_in_flight);

        // Falha na consulta transiciona agente KDE para Offline e limpa pendencia
        let _ = app.update(Message::PendingChangeSynced(Err(String::from(
            "ServiceUnknown: org.nvpanel.Kde",
        ))));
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
        let _ = app.update(Message::KdeSnapshotLoaded(Ok(KdeSnapshot {
            diagnostics: KdeDiagnostics {
                kscreen_available: true,
                nvkms_available: true,
                nvkms_abi_status: String::from("ok"),
                nvkms_driver_version: String::from("580.196.11"),
                session_type: String::from("wayland"),
            },
            outputs: vec![sample_output("DP-1", true, 0)],
            pending_change: PendingDisplayChange::none(),
        })));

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
    }
}
