//! Tipos de navegacao, formularios, historico de telemetria, logs e helpers `parse_*`.

use nvpanel_core::{
    parse_decimal_to_milli, parse_hz_to_mhz, CustomModeRequest, GpuTelemetry, TimingStandard,
};
use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

pub const MAX_TELEMETRY_SAMPLES: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    SystemTelemetry,
    PerformanceTuning,
    VideoColor,
    ThreeDProfiles,
    DaemonIpc,
}

impl Category {
    pub const ALL: [Category; 5] = [
        Category::SystemTelemetry,
        Category::PerformanceTuning,
        Category::VideoColor,
        Category::ThreeDProfiles,
        Category::DaemonIpc,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Category::SystemTelemetry => "Sistema & Telemetria",
            Category::PerformanceTuning => "Desempenho & Tuning",
            Category::VideoColor => "Video & Cor",
            Category::ThreeDProfiles => "Configuracoes 3D & Perfis",
            Category::DaemonIpc => "Daemon & IPC",
        }
    }

    pub const fn screens(self) -> &'static [Screen] {
        match self {
            Category::SystemTelemetry => &[Screen::Overview, Screen::Realtime],
            Category::PerformanceTuning => {
                &[Screen::ClocksPower, Screen::VfCurve, Screen::FanControl]
            }
            Category::VideoColor => &[Screen::Resolution, Screen::DesktopColor],
            Category::ThreeDProfiles => &[Screen::Manage3d, Screen::AppProfiles],
            Category::DaemonIpc => &[Screen::DaemonLogs],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Screen {
    Overview,
    Realtime,
    ClocksPower,
    VfCurve,
    FanControl,
    Resolution,
    DesktopColor,
    Manage3d,
    AppProfiles,
    DaemonLogs,
}

impl Screen {
    pub const ALL: [Screen; 10] = [
        Screen::Overview,
        Screen::Realtime,
        Screen::ClocksPower,
        Screen::VfCurve,
        Screen::FanControl,
        Screen::Resolution,
        Screen::DesktopColor,
        Screen::Manage3d,
        Screen::AppProfiles,
        Screen::DaemonLogs,
    ];

    pub const fn category(self) -> Category {
        match self {
            Screen::Overview | Screen::Realtime => Category::SystemTelemetry,
            Screen::ClocksPower | Screen::VfCurve | Screen::FanControl => {
                Category::PerformanceTuning
            }
            Screen::Resolution | Screen::DesktopColor => Category::VideoColor,
            Screen::Manage3d | Screen::AppProfiles => Category::ThreeDProfiles,
            Screen::DaemonLogs => Category::DaemonIpc,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Screen::Overview => "Visao Geral do Sistema",
            Screen::Realtime => "Monitoramento em Tempo Real",
            Screen::ClocksPower => "Clocks & Limite de Energia",
            Screen::VfCurve => "Curva Tensao / Frequencia (V/F)",
            Screen::FanControl => "Controle de Ventoinhas",
            Screen::Resolution => "Mudar Resolucao",
            Screen::DesktopColor => "Ajustar Cor da Area de Trabalho",
            Screen::Manage3d => "Gerenciar Configuracoes 3D",
            Screen::AppProfiles => "Perfis por Aplicativo",
            Screen::DaemonLogs => "Servico nvpaneld & Logs",
        }
    }

    pub const fn subtitle(self) -> &'static str {
        match self {
            Screen::Overview => "Leitura consolidada da GPU, ambiente Linux/Wayland e processos do nvpanel-rs.",
            Screen::Realtime => "Amostragem continua de temperatura, clocks, consumo e VRAM via org.nvpanel.Daemon.",
            Screen::ClocksPower => "Ajuste offsets de core e memoria, limite de energia da VBIOS e persistencia no boot.",
            Screen::VfCurve => "Inspecao e ajuste por ponto da curva tensao/frequencia via NvAPI (normalizada GPCCLK).",
            Screen::FanControl => "Politica automatica da VBIOS, velocidade manual fixa ou curva personalizada com histerese.",
            Screen::Resolution => "Selecao de modo, criacao de resolucoes customizadas (CVT + EDID) e escala no Wayland.",
            Screen::DesktopColor => "Digital Vibrance nativo (NVKMS), calibracao ICC v2.4 (vcgt) e saida de cor.",
            Screen::Manage3d => "Mapeamento pragmatico de variaveis OpenGL/Vulkan/DXVK/VKD3D aplicadas pelo nvpanel-run.",
            Screen::AppProfiles => "Perfis por jogo ou aplicativo, overrides de cor/gamescope e gerenciamento de leases.",
            Screen::DaemonLogs => "Estado em tres camadas (daemon, zbus, agente KDE), diagnostico e console de logs.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceStatus {
    Connecting,
    Connected,
    Offline(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastLevel {
    Success,
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
pub struct ToastState {
    pub level: ToastLevel,
    pub message: String,
    pub remaining_ticks: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopMenuKind {
    File,
    View,
    Profiles,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PollingInterval {
    Ms500,
    #[default]
    Sec1,
    Sec2,
}

impl PollingInterval {
    pub const ALL: [PollingInterval; 3] = [
        PollingInterval::Ms500,
        PollingInterval::Sec1,
        PollingInterval::Sec2,
    ];

    pub const fn duration(self) -> Duration {
        match self {
            PollingInterval::Ms500 => Duration::from_millis(500),
            PollingInterval::Sec1 => Duration::from_secs(1),
            PollingInterval::Sec2 => Duration::from_secs(2),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            PollingInterval::Ms500 => "500 ms",
            PollingInterval::Sec1 => "1 s",
            PollingInterval::Sec2 => "2 s",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogFilter {
    #[default]
    All,
    Ipc,
    Nvml,
    Warn,
}

impl LogFilter {
    pub const ALL: [LogFilter; 4] = [
        LogFilter::All,
        LogFilter::Ipc,
        LogFilter::Nvml,
        LogFilter::Warn,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            LogFilter::All => "Todos",
            LogFilter::Ipc => "IPC",
            LogFilter::Nvml => "NVML",
            LogFilter::Warn => "Aviso",
        }
    }

    pub fn matches(self, record: &LogRecord) -> bool {
        match self {
            LogFilter::All => true,
            LogFilter::Ipc => record.category.eq_ignore_ascii_case("IPC"),
            LogFilter::Nvml => {
                record.category.eq_ignore_ascii_case("NVML")
                    || record.category.eq_ignore_ascii_case("NVKMS")
            }
            LogFilter::Warn => {
                let c = record.category.to_ascii_lowercase();
                c.contains("aviso") || c.contains("warn") || c.contains("erro")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThreeDScope {
    #[default]
    Global,
    Program,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorChannelSelection {
    #[default]
    All,
    Red,
    Green,
    Blue,
}

impl ColorChannelSelection {
    pub const ALL: [ColorChannelSelection; 4] = [
        ColorChannelSelection::All,
        ColorChannelSelection::Red,
        ColorChannelSelection::Green,
        ColorChannelSelection::Blue,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            ColorChannelSelection::All => "Todos (RGB)",
            ColorChannelSelection::Red => "Vermelho (R)",
            ColorChannelSelection::Green => "Verde (G)",
            ColorChannelSelection::Blue => "Azul (B)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimingChoice {
    #[default]
    Reduced,
    Full,
}

impl TimingChoice {
    pub const ALL: [TimingChoice; 2] = [TimingChoice::Reduced, TimingChoice::Full];

    pub const fn to_core(self) -> TimingStandard {
        match self {
            TimingChoice::Reduced => TimingStandard::Reduced,
            TimingChoice::Full => TimingStandard::Full,
        }
    }
}

impl fmt::Display for TimingChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TimingChoice::Reduced => f.write_str("CVT-RB (Reduzido)"),
            TimingChoice::Full => f.write_str("CVT Padrao (Full Blanking)"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CustomModeForm {
    pub expanded: bool,
    pub width: String,
    pub height: String,
    pub refresh_hz: String,
    pub timing: TimingChoice,
}

impl Default for CustomModeForm {
    fn default() -> Self {
        Self {
            expanded: false,
            width: String::from("1920"),
            height: String::from("1080"),
            refresh_hz: String::from("144"),
            timing: TimingChoice::Reduced,
        }
    }
}

impl CustomModeForm {
    pub fn build_request(&self, output_name: &str) -> Result<CustomModeRequest, String> {
        let width: u32 = self
            .width
            .trim()
            .parse()
            .map_err(|_| String::from("Largura invalida: informe um inteiro (ex.: 1920)."))?;
        let height: u32 = self
            .height
            .trim()
            .parse()
            .map_err(|_| String::from("Altura invalida: informe um inteiro (ex.: 1080)."))?;
        let refresh_mhz = parse_hz_to_mhz(&self.refresh_hz)?;
        let req = CustomModeRequest {
            output_name: output_name.to_owned(),
            width,
            height,
            refresh_mhz,
            timing: self.timing.to_core(),
        };
        req.validate().map_err(|err| err.to_string())?;
        Ok(req)
    }
}

pub fn parse_watts_to_mw(input: &str) -> Result<u32, String> {
    parse_decimal_to_milli(input, "Power Limit")
}

#[derive(Debug, Clone, Default)]
pub struct NewProfileModal {
    pub open: bool,
    pub name: String,
    pub executable: String,
    pub preset: String,
    pub vibrance_override: String,
    pub auto_switch: bool,
    pub gamescope_enabled: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TelemetrySample {
    pub temp_c: f32,
    pub core_clock_mhz: f32,
    pub power_watts: f32,
    pub vram_used_mb: f32,
}

#[derive(Debug, Clone, Default)]
pub struct TelemetryHistory {
    pub samples: VecDeque<TelemetrySample>,
}

impl TelemetryHistory {
    pub fn push(&mut self, t: &GpuTelemetry) {
        if self.samples.len() >= MAX_TELEMETRY_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(TelemetrySample {
            temp_c: t.temp_c as f32,
            core_clock_mhz: t.core_clock_mhz as f32,
            power_watts: f64::from(t.power_draw_mw) as f32 / 1000.0,
            vram_used_mb: t.vram_used_mb as f32,
        });
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    pub fn min_max<F: Fn(&TelemetrySample) -> f32>(&self, extract: F) -> Option<(f32, f32)> {
        let first = self.samples.front()?;
        let mut lo = extract(first);
        let mut hi = lo;
        for s in self.samples.iter().skip(1) {
            let v = extract(s);
            lo = lo.min(v);
            hi = hi.max(v);
        }
        Some((lo, hi))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRecord {
    pub ts_ms: u64,
    pub source: String,
    pub category: String,
    pub message: String,
}

pub fn format_vibrance_percent(value: i32) -> String {
    let clamped = value.clamp(-1024, 1023);
    let pct = if clamped >= 0 {
        f64::from(clamped) / 1023.0 * 100.0
    } else {
        f64::from(clamped) / 1024.0 * 100.0
    };
    format!("{pct:+.0}%")
}

pub fn remaining_rollback_secs(expires_unix_secs: u64, now_unix_secs: u64) -> u64 {
    expires_unix_secs.saturating_sub(now_unix_secs)
}

pub fn read_kernel_release() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_owned())
        .unwrap_or_else(|_| String::from("desconhecido"))
}

pub fn compare_mode_ids(a: &str, b: &str) -> std::cmp::Ordering {
    match (a.parse::<u32>(), b.parse::<u32>()) {
        (Ok(na), Ok(nb)) => na.cmp(&nb).then_with(|| a.cmp(b)),
        (Ok(_), Err(_)) => std::cmp::Ordering::Less,
        (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    }
}

pub fn sort_display_modes(
    modes: &[nvpanel_core::DisplayModeInfo],
) -> Vec<&nvpanel_core::DisplayModeInfo> {
    let mut ordered: Vec<&nvpanel_core::DisplayModeInfo> = modes.iter().collect();
    ordered.sort_by(|a, b| compare_mode_ids(&a.id, &b.id));
    ordered
}

pub fn format_timestamp_hms(ts_ms: u64) -> String {
    let total_secs = ts_ms / 1000;
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hours = (total_secs / 3600) % 24;
    format!("{hours:02}:{mins:02}:{secs:02}")
}
