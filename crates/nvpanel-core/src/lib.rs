use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;
use zbus::zvariant::Type;

pub mod cvt;
pub mod dbus_contract;
pub mod edid_builder;
pub mod logs;
pub mod recovery;
pub mod vf;

pub use cvt::{
    compute_cvt_timing, max_cvt_refresh_mhz_for_limits, parse_decimal_to_milli, parse_hz_to_mhz,
    CvtTimingPreview,
};
pub use edid_builder::{
    analyze_edid_capabilities, build_edid_with_custom_modes, compute_displayid_timing_params,
    compute_displayid_timing_params_for_edid, compute_edid_aware_timing_preview,
    displayid_aspect_ratio_bits, parse_base_edid_range_limits, parse_edid_detailed_timings,
    BaseEdidRangeLimits, DisplayIdTimingParams, EdidCapabilities, EdidDetailedTiming,
    MAX_EDID_CUSTOM_MODES_PER_OUTPUT,
};
pub use logs::{LogRingBuffer, DEFAULT_LOG_CAPACITY};
pub use recovery::{
    bootloader_recovery_guide, bootloader_recovery_sections, bootloader_recovery_summary,
    RecoveryGuideSection,
};
pub use vf::{
    effective_vf_freq_khz, find_vf_anchor_point, find_vf_anchor_point_uv, flatten_from,
    flatten_from_anchor, flatten_from_anchor_with_step, flatten_from_uv, flatten_from_uv_with_step,
    flatten_from_with_step, format_vf_clock_step_mhz, format_vf_voltage_mv,
    incorporate_global_core_offset, incorporate_global_core_offset_with_step,
    infer_vf_clock_step_khz, mhz_to_pascal_khz, mhz_to_vf_khz, normalize_and_stabilize_vf_offsets,
    normalize_and_stabilize_vf_offsets_with_step, normalize_vf_rounding_jitter,
    quantize_pascal_khz, quantize_vf_khz, reachable_vf_cap_range_for_anchor_khz,
    reachable_vf_cap_range_khz, stabilize_vf_flatline_for_temp_drift,
    stabilize_vf_flatline_for_temp_drift_with_step, validate_vf_point_offsets,
    vf_clock_step_for_divisor, VfCurveError, VfFlatlineStabilization, VfFlattenResult,
    VF_PASCAL_CLOCK_STEP_KHZ, VF_POINT_OFFSET_MAX_KHZ, VF_POINT_OFFSET_MIN_KHZ,
    VF_ROUNDING_SNAP_MAX_KHZ, VF_THERMAL_FLATLINE_DRIFT_MAX_KHZ,
    VF_THERMAL_FLATLINE_MIN_OFFSET_DROP_KHZ, VF_THERMAL_FLATLINE_MIN_POINTS,
    VF_TURING_PLUS_CLOCK_STEP_KHZ,
};

pub mod dbus {
    pub const DAEMON_BUS_NAME: &str = "org.nvpanel.Daemon";
    pub const DAEMON_OBJECT_PATH: &str = "/org/nvpanel/Daemon";
    pub const DAEMON_INTERFACE: &str = "org.nvpanel.Daemon";

    pub const KDE_BUS_NAME: &str = "org.nvpanel.Kde";
    pub const KDE_OBJECT_PATH: &str = "/org/nvpanel/Kde";
    pub const KDE_INTERFACE: &str = "org.nvpanel.Kde";
}

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("curva de ventoinha vazia")]
    EmptyFanCurve,
    #[error("curva de ventoinha excede o limite de pontos ({count} > {max})")]
    TooManyFanCurvePoints { count: usize, max: usize },
    #[error("curva de ventoinha fora de ordem crescente de temperatura")]
    NonMonotonicFanCurve,
    #[error("velocidade de ventoinha fora da faixa 0..=100: {0}")]
    InvalidFanSpeed(u8),
    #[error(
        "temperatura critica ({critical} C) menor ou igual ao maior ponto da curva ({max_point} C)"
    )]
    InvalidCriticalTemp { critical: u8, max_point: u8 },
    #[error("nome de perfil invalido '{0}': permitido apenas [a-zA-Z0-9_-] com 1..=64 caracteres")]
    InvalidProfileName(String),
    #[error(
        "limite de temperatura invalido ({value} C): esperado 0 (padrao VBIOS) ou {min}..={max} C"
    )]
    InvalidTempLimitC { value: u32, min: u32, max: u32 },
    #[error("mapa de offsets V/F excede o limite de pontos ({count} > {max})")]
    TooManyVfPointOffsets { count: usize, max: usize },
    #[error("offset de nucleo fora da faixa conservadora {min}..={max} MHz: {value} MHz")]
    InvalidCoreOffsetMhz { value: i32, min: i32, max: i32 },
    #[error("offset de VRAM fora da faixa conservadora {min}..={max} MHz: {value} MHz")]
    InvalidMemOffsetMhz { value: i32, min: i32, max: i32 },
    #[error("falha ao serializar perfil TOML: {0}")]
    TomlSerialize(String),
    #[error("falha ao desserializar perfil TOML: {0}")]
    TomlDeserialize(String),
    #[error(
        "unsupported profile schema_version {found}: this version of nvpanel-rs supports schema versions 1..={max_supported}"
    )]
    UnsupportedProfileSchemaVersion { found: u32, max_supported: u32 },
    #[error("nome de saida de video invalido: {0}")]
    InvalidOutputName(String),
    #[error(
        "resolucao customizada invalida ({width}x{height}): esperado 320..=15360 x 240..=8640"
    )]
    InvalidCustomModeResolution { width: u32, height: u32 },
    #[error("taxa de atualizacao customizada invalida ({0} mHz): esperado 24000..=540000")]
    InvalidCustomModeRefresh(u32),
    #[error("valor de Digital Vibrance fora da faixa -1024..=1023: {0}")]
    InvalidVibrance(i32),
    #[error("calibracao de cor invalida: {0}")]
    InvalidColorCalibration(String),
    #[error("erro no calculo de timings CVT: {0}")]
    InvalidCvtTiming(String),
    #[error("nome de processo invalido '{0}': maximo 128 bytes sem caracteres de controle")]
    InvalidProcessName(String),
    #[error("configuracao Gamescope invalida: {0}")]
    InvalidGamescopeConfig(String),
    #[error("variavel de ambiente 3D invalida: {0}")]
    InvalidEnv3d(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Type)]
#[repr(u8)]
pub enum CoreMode {
    NvmlOffset = 0,
    NvApiVfCurve = 1,
}

impl Serialize for CoreMode {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        if serializer.is_human_readable() {
            let label = match self {
                Self::NvmlOffset => "NvmlOffset",
                Self::NvApiVfCurve => "NvApiVfCurve",
            };
            serializer.serialize_str(label)
        } else {
            serializer.serialize_u8(*self as u8)
        }
    }
}

impl<'de> Deserialize<'de> for CoreMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        if deserializer.is_human_readable() {
            struct CoreModeVisitor;

            impl serde::de::Visitor<'_> for CoreModeVisitor {
                type Value = CoreMode;

                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("string ('NvmlOffset' | 'NvApiVfCurve') ou inteiro u8 (0 | 1)")
                }

                fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                    match v {
                        "NvmlOffset" => Ok(CoreMode::NvmlOffset),
                        "NvApiVfCurve" => Ok(CoreMode::NvApiVfCurve),
                        other => Err(E::custom(format!("CoreMode invalido: {other}"))),
                    }
                }

                fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                    match v {
                        0 => Ok(CoreMode::NvmlOffset),
                        1 => Ok(CoreMode::NvApiVfCurve),
                        other => Err(E::custom(format!("CoreMode invalido: {other}"))),
                    }
                }

                fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                    match v {
                        0 => Ok(CoreMode::NvmlOffset),
                        1 => Ok(CoreMode::NvApiVfCurve),
                        other => Err(E::custom(format!("CoreMode invalido: {other}"))),
                    }
                }
            }

            deserializer.deserialize_any(CoreModeVisitor)
        } else {
            match u8::deserialize(deserializer)? {
                0 => Ok(Self::NvmlOffset),
                1 => Ok(Self::NvApiVfCurve),
                other => Err(serde::de::Error::custom(format!(
                    "CoreMode invalido no D-Bus: {other}"
                ))),
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CoreTuning {
    pub mode: CoreMode,
    pub offset_mhz: i32,
    pub locked_max_clock_mhz: u32,
    #[serde(with = "u8_key_map")]
    pub point_offsets_khz: BTreeMap<u8, i32>,
}

impl Default for CoreTuning {
    fn default() -> Self {
        Self {
            mode: CoreMode::NvmlOffset,
            offset_mhz: 0,
            locked_max_clock_mhz: 0,
            point_offsets_khz: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Type)]
#[repr(u8)]
pub enum FanMode {
    #[default]
    Auto = 0,
    Manual = 1,
    Curve = 2,
}

impl Serialize for FanMode {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        if serializer.is_human_readable() {
            let label = match self {
                Self::Auto => "Auto",
                Self::Manual => "Manual",
                Self::Curve => "Curve",
            };
            serializer.serialize_str(label)
        } else {
            serializer.serialize_u8(*self as u8)
        }
    }
}

impl<'de> Deserialize<'de> for FanMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        if deserializer.is_human_readable() {
            struct FanModeVisitor;

            impl serde::de::Visitor<'_> for FanModeVisitor {
                type Value = FanMode;

                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("string ('Auto' | 'Manual' | 'Curve') ou inteiro u8 (0 | 1 | 2)")
                }

                fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                    match v {
                        "Auto" => Ok(FanMode::Auto),
                        "Manual" => Ok(FanMode::Manual),
                        "Curve" => Ok(FanMode::Curve),
                        other => Err(E::custom(format!("FanMode invalido: {other}"))),
                    }
                }

                fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                    match v {
                        0 => Ok(FanMode::Auto),
                        1 => Ok(FanMode::Manual),
                        2 => Ok(FanMode::Curve),
                        other => Err(E::custom(format!("FanMode invalido: {other}"))),
                    }
                }

                fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                    match v {
                        0 => Ok(FanMode::Auto),
                        1 => Ok(FanMode::Manual),
                        2 => Ok(FanMode::Curve),
                        other => Err(E::custom(format!("FanMode invalido: {other}"))),
                    }
                }
            }

            deserializer.deserialize_any(FanModeVisitor)
        } else {
            match u8::deserialize(deserializer)? {
                0 => Ok(Self::Auto),
                1 => Ok(Self::Manual),
                2 => Ok(Self::Curve),
                other => Err(serde::de::Error::custom(format!(
                    "FanMode invalido no D-Bus: {other}"
                ))),
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FanTarget {
    pub mode: FanMode,
    pub speed_percent: u8,
}

impl Default for FanTarget {
    fn default() -> Self {
        Self {
            mode: FanMode::Auto,
            speed_percent: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FanCurvePoint {
    pub temp_c: u8,
    pub speed_percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FanCurveConfig {
    pub points: Vec<FanCurvePoint>,
    pub hysteresis_c: u8,
    pub critical_temp_c: u8,
}

impl Default for FanCurveConfig {
    fn default() -> Self {
        Self {
            points: vec![
                FanCurvePoint {
                    temp_c: 35,
                    speed_percent: 25,
                },
                FanCurvePoint {
                    temp_c: 50,
                    speed_percent: 40,
                },
                FanCurvePoint {
                    temp_c: 65,
                    speed_percent: 60,
                },
                FanCurvePoint {
                    temp_c: 75,
                    speed_percent: 80,
                },
                FanCurvePoint {
                    temp_c: 82,
                    speed_percent: 100,
                },
            ],
            hysteresis_c: 3,
            critical_temp_c: 85,
        }
    }
}

pub const MAX_PROFILE_NAME_LEN: usize = 64;
pub const MAX_FAN_CURVE_POINTS: usize = 32;
pub const MAX_VF_POINT_OFFSETS: usize = 255;
pub const CORE_OFFSET_MIN_MHZ: i32 = -1000;
pub const CORE_OFFSET_MAX_MHZ: i32 = 1000;
pub const MEM_OFFSET_MIN_MHZ: i32 = -2000;
pub const MEM_OFFSET_MAX_MHZ: i32 = 4000;

pub fn validate_profile_name(name: &str) -> Result<(), CoreError> {
    if name.is_empty()
        || name.len() > MAX_PROFILE_NAME_LEN
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(CoreError::InvalidProfileName(name.to_owned()));
    }
    Ok(())
}

impl FanCurveConfig {
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.points.is_empty() {
            return Err(CoreError::EmptyFanCurve);
        }
        if self.points.len() > MAX_FAN_CURVE_POINTS {
            return Err(CoreError::TooManyFanCurvePoints {
                count: self.points.len(),
                max: MAX_FAN_CURVE_POINTS,
            });
        }

        let mut prev_temp = 0u8;
        for (idx, p) in self.points.iter().enumerate() {
            if p.speed_percent > 100 {
                return Err(CoreError::InvalidFanSpeed(p.speed_percent));
            }
            if idx > 0 && p.temp_c <= prev_temp {
                return Err(CoreError::NonMonotonicFanCurve);
            }
            prev_temp = p.temp_c;
        }

        if self.critical_temp_c <= prev_temp {
            return Err(CoreError::InvalidCriticalTemp {
                critical: self.critical_temp_c,
                max_point: prev_temp,
            });
        }

        Ok(())
    }

    /// Calcula a velocidade alvo da ventoinha (0..=100%) de forma deterministica,
    /// aplicando trava critica em 100%, banda de histerese na descida e interpolacao
    /// linear entre pontos adjacentes.
    pub fn interpolate(
        &self,
        temp_c: u8,
        last_applied_temp_c: u8,
        last_speed_percent: u8,
    ) -> Result<u8, CoreError> {
        self.validate()?;

        if temp_c >= self.critical_temp_c {
            return Ok(100);
        }

        if temp_c < last_applied_temp_c && (last_applied_temp_c - temp_c) < self.hysteresis_c {
            return Ok(last_speed_percent.min(100));
        }

        let first = self.points[0];
        if temp_c <= first.temp_c {
            return Ok(first.speed_percent);
        }

        let last = self.points[self.points.len() - 1];
        if temp_c >= last.temp_c {
            return Ok(last.speed_percent);
        }

        for pair in self.points.windows(2) {
            let p0 = pair[0];
            let p1 = pair[1];
            if temp_c >= p0.temp_c && temp_c <= p1.temp_c {
                let span = f64::from(p1.temp_c - p0.temp_c);
                let progress = f64::from(temp_c - p0.temp_c) / span;
                let start = f64::from(p0.speed_percent);
                let end = f64::from(p1.speed_percent);
                let speed = (start + (end - start) * progress).round().clamp(0.0, 100.0) as u8;
                return Ok(speed);
            }
        }

        Ok(last.speed_percent)
    }
}

pub const MAX_PROCESS_NAME_LEN: usize = 128;
pub const MAX_ENV_3D_ENTRIES: usize = 64;
pub const MAX_ENV_3D_VALUE_LEN: usize = 512;

/// Chaves conhecidas de variaveis de ambiente 3D (OpenGL/Vulkan/DXVK/VKD3D) suportadas no Wayland.
pub const KNOWN_ENV_3D_KEYS: &[(&str, &str)] = &[
    (
        "__GL_SHADER_DISK_CACHE_SIZE",
        "Tamanho maximo em bytes do cache de shaders OpenGL/Vulkan da NVIDIA.",
    ),
    (
        "__GL_THREADED_OPTIMIZATIONS",
        "Ativa (1) ou desativa (0) otimizacoes multi-thread no driver OpenGL NVIDIA.",
    ),
    (
        "__GL_SYNC_TO_VBLANK",
        "Ativa (1) ou desativa (0) VSync no driver OpenGL NVIDIA.",
    ),
    (
        "__GL_MaxFramesAllowed",
        "Limite de quadros pre-renderizados (1..=4) para reduzir latencia OpenGL.",
    ),
    (
        "__GL_YIELD",
        "Estrategia de espera OpenGL (USLEEP, NOTHING ou padrao).",
    ),
    (
        "DXVK_FRAME_RATE",
        "Limita taxa de quadros no DXVK (0 = ilimitado).",
    ),
    (
        "DXVK_ASYNC",
        "Compilacao assincrona de pipelines quando suportada pelo build do DXVK.",
    ),
    (
        "VKD3D_CONFIG",
        "Opcoes de runtime VKD3D-Proton para jogos DirectX 12.",
    ),
    (
        "NV_PRIME_RENDER_OFFLOAD",
        "Forca offload de renderizacao na GPU NVIDIA (1).",
    ),
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[repr(u8)]
#[serde(try_from = "u8", into = "u8")]
pub enum ColorSpaceKind {
    #[default]
    Unknown = 0,
    Rgb = 1,
    YCbCr422 = 2,
    YCbCr444 = 3,
    YCbCr420 = 4,
}

impl ColorSpaceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Rgb => "RGB",
            Self::YCbCr422 => "YCbCr422",
            Self::YCbCr444 => "YCbCr444",
            Self::YCbCr420 => "YCbCr420",
        }
    }

    pub fn parse_str(raw: &str) -> Result<Self, CoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "rgb" => Ok(Self::Rgb),
            "ycbcr422" | "ycbcr4:2:2" => Ok(Self::YCbCr422),
            "ycbcr444" | "ycbcr4:4:4" => Ok(Self::YCbCr444),
            "ycbcr420" | "ycbcr4:2:0" => Ok(Self::YCbCr420),
            other => Err(CoreError::InvalidColorCalibration(format!(
                "color_space invalido '{other}': use rgb, ycbcr444 ou ycbcr422"
            ))),
        }
    }
}

impl From<ColorSpaceKind> for u8 {
    fn from(value: ColorSpaceKind) -> Self {
        value as u8
    }
}

impl TryFrom<u8> for ColorSpaceKind {
    type Error = String;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Unknown),
            1 => Ok(Self::Rgb),
            2 => Ok(Self::YCbCr422),
            3 => Ok(Self::YCbCr444),
            4 => Ok(Self::YCbCr420),
            other => Err(format!("ColorSpaceKind invalido: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[repr(u8)]
#[serde(try_from = "u8", into = "u8")]
pub enum ColorRangeKind {
    #[default]
    Unknown = 0,
    Full = 1,
    Limited = 2,
}

impl ColorRangeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Full => "Full",
            Self::Limited => "Limited",
        }
    }

    pub fn parse_str(raw: &str) -> Result<Self, CoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "full" => Ok(Self::Full),
            "limited" => Ok(Self::Limited),
            other => Err(CoreError::InvalidColorCalibration(format!(
                "color_range invalido '{other}': use full ou limited"
            ))),
        }
    }
}

impl From<ColorRangeKind> for u8 {
    fn from(value: ColorRangeKind) -> Self {
        value as u8
    }
}

impl TryFrom<u8> for ColorRangeKind {
    type Error = String;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Unknown),
            1 => Ok(Self::Full),
            2 => Ok(Self::Limited),
            other => Err(format!("ColorRangeKind invalido: {other}")),
        }
    }
}

/// Configuracao plana de Gamescope para resolucao esticada no Wayland.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
pub struct GamescopeConfig {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub refresh_hz: u32,
    pub stretch: bool,
}

impl GamescopeConfig {
    pub fn validate(&self) -> Result<(), CoreError> {
        if !self.enabled {
            return Ok(());
        }
        if !(320..=15_360).contains(&self.width) || !(240..=8_640).contains(&self.height) {
            return Err(CoreError::InvalidGamescopeConfig(format!(
                "resolucao interna invalida ({}x{}): esperado 320..=15360 x 240..=8640",
                self.width, self.height
            )));
        }
        if !(320..=15_360).contains(&self.output_width)
            || !(240..=8_640).contains(&self.output_height)
        {
            return Err(CoreError::InvalidGamescopeConfig(format!(
                "resolucao de saida invalida ({}x{}): esperado 320..=15360 x 240..=8640",
                self.output_width, self.output_height
            )));
        }
        if self.refresh_hz != 0 && !(24..=540).contains(&self.refresh_hz) {
            return Err(CoreError::InvalidGamescopeConfig(format!(
                "taxa de atualizacao invalida ({} Hz): esperado 0 ou 24..=540",
                self.refresh_hz
            )));
        }
        Ok(())
    }

    pub fn build_args(&self) -> Result<Vec<String>, CoreError> {
        self.validate()?;
        let mut args = vec![
            String::from("-w"),
            self.width.to_string(),
            String::from("-h"),
            self.height.to_string(),
            String::from("-W"),
            self.output_width.to_string(),
            String::from("-H"),
            self.output_height.to_string(),
        ];
        if self.stretch {
            args.push(String::from("-S"));
            args.push(String::from("stretch"));
        }
        if self.refresh_hz > 0 {
            args.push(String::from("-r"));
            args.push(self.refresh_hz.to_string());
        }
        Ok(args)
    }

    pub fn format_command(&self, game_cmd: &str) -> Result<String, CoreError> {
        let mut probe = self.clone();
        probe.enabled = true;
        let args = probe.build_args()?;
        let target = if game_cmd.trim().is_empty() {
            "%command%"
        } else {
            game_cmd.trim()
        };
        Ok(format!("gamescope {} -- {target}", args.join(" ")))
    }
}

pub fn validate_process_name(name: &str) -> Result<(), CoreError> {
    if name.len() > MAX_PROCESS_NAME_LEN || name.chars().any(char::is_control) {
        return Err(CoreError::InvalidProcessName(name.to_owned()));
    }
    Ok(())
}

/// Variaveis exatas de loader/shell/runtime bloqueadas por seguranca em `env_3d`.
const FORBIDDEN_ENV_3D_EXACT: &[&str] = &[
    "PATH",
    "IFS",
    "BASH_ENV",
    "ENV",
    "CDPATH",
    "GLOBIGNORE",
    "GCONV_PATH",
    "HOSTALIASES",
    "LOCPATH",
    "NLSPATH",
    "NODE_OPTIONS",
    "JAVA_TOOL_OPTIONS",
];

/// Prefixos de variaveis de loader/interpretadores bloqueados por seguranca em `env_3d`.
const FORBIDDEN_ENV_3D_PREFIXES: &[&str] =
    &["LD_", "PYTHON", "PERL", "RUBY", "DYLD_", "BASH_FUNC_"];

fn is_forbidden_env_3d_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    FORBIDDEN_ENV_3D_EXACT.contains(&upper.as_str())
        || FORBIDDEN_ENV_3D_PREFIXES
            .iter()
            .any(|prefix| upper.starts_with(prefix))
}

pub fn validate_env_3d(env: &BTreeMap<String, String>) -> Result<(), CoreError> {
    if env.len() > MAX_ENV_3D_ENTRIES {
        return Err(CoreError::InvalidEnv3d(format!(
            "excede o limite de {MAX_ENV_3D_ENTRIES} variaveis ({})",
            env.len()
        )));
    }
    for (key, value) in env {
        let bytes = key.as_bytes();
        let valid_key = !bytes.is_empty()
            && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
            && bytes
                .iter()
                .all(|&b| b.is_ascii_alphanumeric() || b == b'_');
        if !valid_key {
            return Err(CoreError::InvalidEnv3d(format!("chave invalida '{key}'")));
        }
        if is_forbidden_env_3d_key(key) {
            return Err(CoreError::InvalidEnv3d(format!(
                "variavel de ambiente bloqueada por seguranca '{key}'"
            )));
        }
        if value.len() > MAX_ENV_3D_VALUE_LEN || value.chars().any(char::is_control) {
            return Err(CoreError::InvalidEnv3d(format!(
                "valor invalido para '{key}'"
            )));
        }
    }
    Ok(())
}

pub const DEFAULT_FAN_UPDATE_INTERVAL_MS: u32 = 1000;
pub const CURRENT_PROFILE_SCHEMA_VERSION: u32 = 1;
pub const LEGACY_PROFILE_SCHEMA_VERSION: u32 = 1;

fn default_fan_update_interval_ms() -> u32 {
    DEFAULT_FAN_UPDATE_INTERVAL_MS
}

/// Result of parsing and migrating a `GpuProfile` TOML document to
/// `CURRENT_PROFILE_SCHEMA_VERSION`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigratedProfileToml {
    pub source_version: u32,
    pub target_version: u32,
    pub was_legacy_unversioned: bool,
    pub profile: GpuProfile,
}

#[derive(Serialize)]
struct VersionedProfileToml<'a> {
    schema_version: u32,
    #[serde(flatten)]
    profile: &'a GpuProfile,
}

/// Parses a `GpuProfile` TOML document, validates its `schema_version`
/// (defaulting legacy unversioned files to v1 and failing closed on unknown
/// future versions), runs any required sequential migrations, and validates
/// the resulting `GpuProfile`.
pub fn migrate_profile_toml(input: &str) -> Result<MigratedProfileToml, CoreError> {
    let mut table: toml::Table =
        toml::from_str(input).map_err(|err| CoreError::TomlDeserialize(err.to_string()))?;

    let (source_version, was_legacy_unversioned) = match table.remove("schema_version") {
        None => (LEGACY_PROFILE_SCHEMA_VERSION, true),
        Some(toml::Value::Integer(raw)) => {
            if raw < 0 {
                return Err(CoreError::TomlDeserialize(format!(
                    "invalid schema_version {raw}: expected a positive integer"
                )));
            }
            let version = u32::try_from(raw).unwrap_or(u32::MAX);
            if version == 0 || version > CURRENT_PROFILE_SCHEMA_VERSION {
                return Err(CoreError::UnsupportedProfileSchemaVersion {
                    found: version,
                    max_supported: CURRENT_PROFILE_SCHEMA_VERSION,
                });
            }
            (version, false)
        }
        Some(other) => {
            return Err(CoreError::TomlDeserialize(format!(
                "invalid schema_version type: expected integer, got {}",
                other.type_str()
            )));
        }
    };

    let mut current_version = source_version;
    while current_version < CURRENT_PROFILE_SCHEMA_VERSION {
        // Sequential migration hooks (e.g., 1 => migrate_v1_to_v2(&mut table)?) plug in here.
        current_version = current_version.saturating_add(1);
    }

    let profile: GpuProfile = toml::Value::Table(table)
        .try_into()
        .map_err(|err: toml::de::Error| CoreError::TomlDeserialize(err.to_string()))?;
    profile.validate()?;

    Ok(MigratedProfileToml {
        source_version,
        target_version: CURRENT_PROFILE_SCHEMA_VERSION,
        was_legacy_unversioned,
        profile,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GpuProfile {
    pub name: String,
    pub power_limit_mw: u32,
    #[serde(default)]
    pub temp_limit_c: u32,
    pub mem_offset_mhz: i32,
    pub core: CoreTuning,
    pub fan: FanTarget,
    pub fan_curve: FanCurveConfig,
    #[serde(default = "default_fan_update_interval_ms")]
    pub fan_update_interval_ms: u32,
    #[serde(default)]
    pub process_name: String,
    #[serde(default)]
    pub auto_switch: bool,
    #[serde(default)]
    pub has_vibrance_override: bool,
    #[serde(default)]
    pub vibrance_override: i32,
    #[serde(default)]
    pub gamescope: GamescopeConfig,
    #[serde(default)]
    pub env_3d: BTreeMap<String, String>,
}

impl Default for GpuProfile {
    fn default() -> Self {
        Self {
            name: String::from("default"),
            power_limit_mw: 0,
            temp_limit_c: 0,
            mem_offset_mhz: 0,
            core: CoreTuning::default(),
            fan: FanTarget::default(),
            fan_curve: FanCurveConfig::default(),
            fan_update_interval_ms: DEFAULT_FAN_UPDATE_INTERVAL_MS,
            process_name: String::new(),
            auto_switch: false,
            has_vibrance_override: false,
            vibrance_override: 0,
            gamescope: GamescopeConfig::default(),
            env_3d: BTreeMap::new(),
        }
    }
}

impl GpuProfile {
    /// Retorna um perfil neutro e seguro com valores padrao da placa
    /// (`power_limit_mw: 0` indica padrao de fabrica, offsets zerados, fan em Auto).
    pub fn stock_default() -> Self {
        Self {
            name: String::from("stock"),
            power_limit_mw: 0,
            temp_limit_c: 0,
            mem_offset_mhz: 0,
            core: CoreTuning {
                mode: CoreMode::NvmlOffset,
                offset_mhz: 0,
                locked_max_clock_mhz: 0,
                point_offsets_khz: BTreeMap::new(),
            },
            fan: FanTarget {
                mode: FanMode::Auto,
                speed_percent: 0,
            },
            fan_curve: FanCurveConfig::default(),
            fan_update_interval_ms: DEFAULT_FAN_UPDATE_INTERVAL_MS,
            process_name: String::new(),
            auto_switch: false,
            has_vibrance_override: false,
            vibrance_override: 0,
            gamescope: GamescopeConfig::default(),
            env_3d: BTreeMap::new(),
        }
    }

    /// Valida invariantes estruturais e faixas conservadoras do perfil
    /// (nome, ventoinha, curva, limites de pontos V/F, offsets, gamescope e env_3d).
    pub fn validate(&self) -> Result<(), CoreError> {
        validate_profile_name(&self.name)?;
        if self.fan.speed_percent > 100 {
            return Err(CoreError::InvalidFanSpeed(self.fan.speed_percent));
        }
        self.fan_curve.validate()?;
        if self.core.point_offsets_khz.len() > MAX_VF_POINT_OFFSETS {
            return Err(CoreError::TooManyVfPointOffsets {
                count: self.core.point_offsets_khz.len(),
                max: MAX_VF_POINT_OFFSETS,
            });
        }
        if !(CORE_OFFSET_MIN_MHZ..=CORE_OFFSET_MAX_MHZ).contains(&self.core.offset_mhz) {
            return Err(CoreError::InvalidCoreOffsetMhz {
                value: self.core.offset_mhz,
                min: CORE_OFFSET_MIN_MHZ,
                max: CORE_OFFSET_MAX_MHZ,
            });
        }
        if !(MEM_OFFSET_MIN_MHZ..=MEM_OFFSET_MAX_MHZ).contains(&self.mem_offset_mhz) {
            return Err(CoreError::InvalidMemOffsetMhz {
                value: self.mem_offset_mhz,
                min: MEM_OFFSET_MIN_MHZ,
                max: MEM_OFFSET_MAX_MHZ,
            });
        }
        if self.temp_limit_c != 0 && !(40..=110).contains(&self.temp_limit_c) {
            return Err(CoreError::InvalidTempLimitC {
                value: self.temp_limit_c,
                min: 40,
                max: 110,
            });
        }
        validate_process_name(&self.process_name)?;
        if self.has_vibrance_override {
            validate_vibrance(self.vibrance_override)?;
        }
        self.gamescope.validate()?;
        validate_env_3d(&self.env_3d)?;
        Ok(())
    }

    /// Serializa o perfil em TOML legivel com cabecalho `schema_version`.
    pub fn to_toml_string(&self) -> Result<String, CoreError> {
        let doc = VersionedProfileToml {
            schema_version: CURRENT_PROFILE_SCHEMA_VERSION,
            profile: self,
        };
        toml::to_string_pretty(&doc).map_err(|err| CoreError::TomlSerialize(err.to_string()))
    }

    /// Desserializa um perfil TOML via `migrate_profile_toml` e valida o perfil completo.
    pub fn from_toml_str(input: &str) -> Result<Self, CoreError> {
        migrate_profile_toml(input).map(|migrated| migrated.profile)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct VfPoint {
    pub index: u8,
    pub voltage_uv: u32,
    pub base_freq_khz: u32,
    pub effective_freq_khz: u32,
    pub offset_khz: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GpuTelemetry {
    pub gpu_index: u32,
    pub name: String,
    pub pci_bus_id: String,
    pub driver_version: String,
    pub pstate: u8,
    pub temp_c: u32,
    pub power_draw_mw: u32,
    pub power_limit_mw: u32,
    pub power_min_mw: u32,
    pub power_max_mw: u32,
    pub power_default_mw: u32,
    pub core_clock_mhz: u32,
    pub mem_clock_mhz: u32,
    pub core_offset_mhz: i32,
    pub mem_offset_mhz: i32,
    pub fan_speeds_percent: Vec<u8>,
    pub fan_control_policy: FanMode,
    pub fan_rpm: Vec<u32>,
    pub fan_min_speed_percent: u8,
    pub fan_max_speed_percent: u8,
    pub fan_target_speed_percent: u8,
    pub fan_update_interval_ms: u32,
    pub active_fan_curve: FanCurveConfig,
    pub temp_limit_c: u32,
    pub default_temp_limit_c: u32,
    pub temp_min_limit_c: u32,
    pub temp_max_limit_c: u32,
    pub vram_used_mb: u64,
    pub vram_total_mb: u64,
    pub active_profile: String,
    pub active_lease_count: u32,
}

impl Default for GpuTelemetry {
    fn default() -> Self {
        Self {
            gpu_index: 0,
            name: String::new(),
            pci_bus_id: String::new(),
            driver_version: String::new(),
            pstate: 0,
            temp_c: 0,
            power_draw_mw: 0,
            power_limit_mw: 0,
            power_min_mw: 0,
            power_max_mw: 0,
            power_default_mw: 0,
            core_clock_mhz: 0,
            mem_clock_mhz: 0,
            core_offset_mhz: 0,
            mem_offset_mhz: 0,
            fan_speeds_percent: Vec::new(),
            fan_control_policy: FanMode::Auto,
            fan_rpm: Vec::new(),
            fan_min_speed_percent: 0,
            fan_max_speed_percent: 100,
            fan_target_speed_percent: 0,
            fan_update_interval_ms: DEFAULT_FAN_UPDATE_INTERVAL_MS,
            active_fan_curve: FanCurveConfig::default(),
            temp_limit_c: 0,
            default_temp_limit_c: 0,
            temp_min_limit_c: 0,
            temp_max_limit_c: 0,
            vram_used_mb: 0,
            vram_total_mb: 0,
            active_profile: String::new(),
            active_lease_count: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
pub struct SystemDiagnostics {
    pub nvml_available: bool,
    pub nvapi_available: bool,
    pub vf_write_validated: bool,
    pub locked_clocks_supported: bool,
    pub vf_clock_divisor: u32,
    pub nvkms_device_accessible: bool,
    pub drm_modeset: bool,
    pub drm_fbdev: bool,
    pub safe_mode_active: bool,
    pub safe_mode_reason: String,
    pub daemon_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
pub struct LeaseInfo {
    pub lease_id: String,
    pub owner_bus_name: String,
    pub profile_name: String,
    pub pid: u32,
    pub acquired_unix_secs: u64,
}

pub const VIBRANCE_MIN: i32 = -1024;
pub const VIBRANCE_MAX: i32 = 1023;

pub const COLOR_BRIGHTNESS_MIN_MILLI: i32 = -500;
pub const COLOR_BRIGHTNESS_MAX_MILLI: i32 = 500;
pub const COLOR_CONTRAST_MIN_MILLI: u32 = 500;
pub const COLOR_CONTRAST_MAX_MILLI: u32 = 2000;
pub const COLOR_GAMMA_MIN_MILLI: u32 = 500;
pub const COLOR_GAMMA_MAX_MILLI: u32 = 3000;

pub fn validate_output_name(output_name: &str) -> Result<(), CoreError> {
    let bytes = output_name.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 32
        || !bytes[0].is_ascii_alphanumeric()
        || !bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(CoreError::InvalidOutputName(output_name.to_owned()));
    }
    Ok(())
}

pub fn validate_vibrance(value: i32) -> Result<(), CoreError> {
    if !(VIBRANCE_MIN..=VIBRANCE_MAX).contains(&value) {
        return Err(CoreError::InvalidVibrance(value));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[repr(u8)]
#[serde(try_from = "u8", into = "u8")]
pub enum TimingStandard {
    Reduced = 0,
    Full = 1,
    ReducedV2 = 2,
    NativeMatched = 3,
}

impl TimingStandard {
    /// Argumento de blanking aceito pelo `kscreen-doctor addCustomMode` (`reduced` ou `full`).
    pub fn as_kscreen_str(&self) -> &'static str {
        match self {
            Self::Reduced | Self::ReducedV2 | Self::NativeMatched => "reduced",
            Self::Full => "full",
        }
    }

    /// Identificador canonico para persistencia em `edid-modes.conf` e CLI.
    pub fn as_config_str(&self) -> &'static str {
        match self {
            Self::Reduced => "reduced",
            Self::Full => "full",
            Self::ReducedV2 => "cvt-rb2",
            Self::NativeMatched => "native",
        }
    }

    pub fn from_config_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "reduced" | "cvt-rb" | "cvt-rb1" | "rb1" => Some(Self::Reduced),
            "full" | "cvt-full" => Some(Self::Full),
            "cvt-rb2" | "rb2" | "reduced-v2" | "reduced2" => Some(Self::ReducedV2),
            "native" | "native-matched" => Some(Self::NativeMatched),
            _ => None,
        }
    }
}

impl From<TimingStandard> for u8 {
    fn from(value: TimingStandard) -> Self {
        value as u8
    }
}

impl TryFrom<u8> for TimingStandard {
    type Error = String;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Reduced),
            1 => Ok(Self::Full),
            2 => Ok(Self::ReducedV2),
            3 => Ok(Self::NativeMatched),
            other => Err(format!("TimingStandard invalido: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[repr(u8)]
#[serde(try_from = "u8", into = "u8")]
pub enum ColorProfileTarget {
    Sdr = 0,
    Hdr = 1,
}

impl From<ColorProfileTarget> for u8 {
    fn from(value: ColorProfileTarget) -> Self {
        value as u8
    }
}

impl TryFrom<u8> for ColorProfileTarget {
    type Error = String;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Sdr),
            1 => Ok(Self::Hdr),
            other => Err(format!("ColorProfileTarget invalido: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ColorCalibration {
    pub brightness_milli: i32,
    pub contrast_milli: u32,
    pub gamma_r_milli: u32,
    pub gamma_g_milli: u32,
    pub gamma_b_milli: u32,
}

impl Default for ColorCalibration {
    fn default() -> Self {
        Self::identity()
    }
}

impl ColorCalibration {
    pub const fn identity() -> Self {
        Self {
            brightness_milli: 0,
            contrast_milli: 1000,
            gamma_r_milli: 1000,
            gamma_g_milli: 1000,
            gamma_b_milli: 1000,
        }
    }

    pub const fn is_identity(&self) -> bool {
        self.brightness_milli == 0
            && self.contrast_milli == 1000
            && self.gamma_r_milli == 1000
            && self.gamma_g_milli == 1000
            && self.gamma_b_milli == 1000
    }

    pub fn validate(&self) -> Result<(), CoreError> {
        if !(COLOR_BRIGHTNESS_MIN_MILLI..=COLOR_BRIGHTNESS_MAX_MILLI)
            .contains(&self.brightness_milli)
        {
            return Err(CoreError::InvalidColorCalibration(format!(
                "brightness_milli={} fora da faixa {}..={}",
                self.brightness_milli, COLOR_BRIGHTNESS_MIN_MILLI, COLOR_BRIGHTNESS_MAX_MILLI
            )));
        }
        if !(COLOR_CONTRAST_MIN_MILLI..=COLOR_CONTRAST_MAX_MILLI).contains(&self.contrast_milli) {
            return Err(CoreError::InvalidColorCalibration(format!(
                "contrast_milli={} fora da faixa {}..={}",
                self.contrast_milli, COLOR_CONTRAST_MIN_MILLI, COLOR_CONTRAST_MAX_MILLI
            )));
        }
        for (channel, value) in [
            ("gamma_r_milli", self.gamma_r_milli),
            ("gamma_g_milli", self.gamma_g_milli),
            ("gamma_b_milli", self.gamma_b_milli),
        ] {
            if !(COLOR_GAMMA_MIN_MILLI..=COLOR_GAMMA_MAX_MILLI).contains(&value) {
                return Err(CoreError::InvalidColorCalibration(format!(
                    "{channel}={value} fora da faixa {COLOR_GAMMA_MIN_MILLI}..={COLOR_GAMMA_MAX_MILLI}"
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
pub struct DisplayModeInfo {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub refresh_mhz: u32,
    pub is_current: bool,
    pub is_preferred: bool,
    pub is_custom: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
pub struct DisplayOutputInfo {
    pub id: u32,
    pub name: String,
    pub enabled: bool,
    pub connected: bool,
    pub current_mode_id: String,
    pub scale_percent: u32,
    pub hdr_enabled: bool,
    pub sdr_icc_path: String,
    pub hdr_icc_path: String,
    pub color_profile_source: String,
    pub hdr_color_profile_source: String,
    pub color_space: ColorSpaceKind,
    pub color_range: ColorRangeKind,
    pub vibrance: i32,
    pub modes: Vec<DisplayModeInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CustomModeRequest {
    pub output_name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_mhz: u32,
    pub timing: TimingStandard,
}

pub fn validate_custom_mode_params(
    width: u32,
    height: u32,
    refresh_mhz: u32,
) -> Result<(), CoreError> {
    if !(320..=15_360).contains(&width) || !(240..=8_640).contains(&height) {
        return Err(CoreError::InvalidCustomModeResolution { width, height });
    }

    if !(24_000..=540_000).contains(&refresh_mhz) {
        return Err(CoreError::InvalidCustomModeRefresh(refresh_mhz));
    }

    Ok(())
}

impl CustomModeRequest {
    pub fn validate(&self) -> Result<(), CoreError> {
        validate_output_name(&self.output_name)?;
        validate_custom_mode_params(self.width, self.height, self.refresh_mhz)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
pub struct PendingDisplayChange {
    pub active: bool,
    pub token: String,
    pub output_name: String,
    pub summary: String,
    pub expires_unix_secs: u64,
}

impl PendingDisplayChange {
    pub fn none() -> Self {
        Self {
            active: false,
            token: String::new(),
            output_name: String::new(),
            summary: String::new(),
            expires_unix_secs: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
pub struct DisplayScalingCapabilities {
    pub output_name: String,
    pub kms_scaling_mode_supported: bool,
    pub kms_scaling_modes: Vec<String>,
    pub native_width: u32,
    pub native_height: u32,
    pub max_native_refresh_mhz: u32,
    pub max_native_hfreq_hz: u32,
    pub max_native_pclk_khz: u64,
    pub max_non_native_refresh_mhz: u32,
    pub native_matched_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
pub struct KdeDiagnostics {
    pub kscreen_available: bool,
    pub nvkms_available: bool,
    pub nvkms_abi_status: String,
    pub nvkms_driver_version: String,
    pub session_type: String,
}

pub fn enforce_monotonic_vf(points: &mut [VfPoint]) {
    let mut floor_freq = 0u32;
    for p in points.iter_mut() {
        if p.effective_freq_khz < floor_freq {
            let diff = i32::try_from(floor_freq - p.effective_freq_khz).unwrap_or(i32::MAX);
            p.effective_freq_khz = floor_freq;
            p.offset_khz = p.offset_khz.saturating_add(diff);
        } else {
            floor_freq = p.effective_freq_khz;
        }
    }
}

/// Adaptador serde para `BTreeMap<u8, i32>`:
/// - Em formatos legiveis por humanos (como TOML), converte chaves `u8` em strings
///   porque tabelas TOML exigem chaves textuais.
/// - Em formatos binarios (como o codec D-Bus do `zbus`, onde `is_human_readable() == false`),
///   serializa/desserializa `u8` diretamente para manter compatibilidade exata com `a{yi}`.
mod u8_key_map {
    use serde::de::{self, MapAccess, Visitor};
    use serde::ser::SerializeMap;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;
    use std::fmt;

    pub fn serialize<S>(map: &BTreeMap<u8, i32>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        if serializer.is_human_readable() {
            let mut m = serializer.serialize_map(Some(map.len()))?;
            for (k, v) in map {
                m.serialize_entry(&k.to_string(), v)?;
            }
            m.end()
        } else {
            map.serialize(serializer)
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<BTreeMap<u8, i32>, D::Error>
    where
        D: Deserializer<'de>,
    {
        if deserializer.is_human_readable() {
            struct StringKeyVisitor;

            impl<'de> Visitor<'de> for StringKeyVisitor {
                type Value = BTreeMap<u8, i32>;

                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("um mapa com chaves numericas u8 em string")
                }

                fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
                where
                    A: MapAccess<'de>,
                {
                    let mut map = BTreeMap::new();
                    while let Some((raw_k, v)) = access.next_entry::<String, i32>()? {
                        let k = raw_k.parse::<u8>().map_err(|_| {
                            de::Error::custom(format!("indice V/F invalido (esperado u8): {raw_k}"))
                        })?;
                        map.insert(k, v);
                    }
                    Ok(map)
                }
            }

            deserializer.deserialize_map(StringKeyVisitor)
        } else {
            BTreeMap::<u8, i32>::deserialize(deserializer)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vf_point(index: u8, voltage_uv: u32, base_freq_khz: u32, offset_khz: i32) -> VfPoint {
        let effective_freq_khz = (i64::from(base_freq_khz) + i64::from(offset_khz)).max(0) as u32;
        VfPoint {
            index,
            voltage_uv,
            base_freq_khz,
            effective_freq_khz,
            offset_khz,
        }
    }

    #[test]
    fn fan_curve_validate_rejects_empty_curve() {
        let cfg = FanCurveConfig {
            points: Vec::new(),
            hysteresis_c: 3,
            critical_temp_c: 85,
        };
        assert!(matches!(cfg.validate(), Err(CoreError::EmptyFanCurve)));
    }

    #[test]
    fn fan_curve_validate_rejects_non_monotonic_temperatures() {
        let equal_temps = FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 50,
                    speed_percent: 40,
                },
                FanCurvePoint {
                    temp_c: 50,
                    speed_percent: 60,
                },
            ],
            hysteresis_c: 2,
            critical_temp_c: 85,
        };
        assert!(matches!(
            equal_temps.validate(),
            Err(CoreError::NonMonotonicFanCurve)
        ));

        let decreasing_temps = FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 65,
                    speed_percent: 50,
                },
                FanCurvePoint {
                    temp_c: 60,
                    speed_percent: 70,
                },
            ],
            hysteresis_c: 2,
            critical_temp_c: 85,
        };
        assert!(matches!(
            decreasing_temps.validate(),
            Err(CoreError::NonMonotonicFanCurve)
        ));
    }

    #[test]
    fn fan_curve_validate_rejects_speed_above_100() {
        let cfg = FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 40,
                    speed_percent: 30,
                },
                FanCurvePoint {
                    temp_c: 70,
                    speed_percent: 101,
                },
            ],
            hysteresis_c: 3,
            critical_temp_c: 85,
        };
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::InvalidFanSpeed(101))
        ));
    }

    #[test]
    fn fan_curve_validate_rejects_critical_temp_less_or_equal_last_point() {
        let equal_critical = FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 40,
                    speed_percent: 30,
                },
                FanCurvePoint {
                    temp_c: 80,
                    speed_percent: 100,
                },
            ],
            hysteresis_c: 3,
            critical_temp_c: 80,
        };
        assert!(matches!(
            equal_critical.validate(),
            Err(CoreError::InvalidCriticalTemp {
                critical: 80,
                max_point: 80,
            })
        ));

        let lower_critical = FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 40,
                    speed_percent: 30,
                },
                FanCurvePoint {
                    temp_c: 80,
                    speed_percent: 100,
                },
            ],
            hysteresis_c: 3,
            critical_temp_c: 75,
        };
        assert!(matches!(
            lower_critical.validate(),
            Err(CoreError::InvalidCriticalTemp {
                critical: 75,
                max_point: 80,
            })
        ));
    }

    #[test]
    fn fan_curve_validate_accepts_valid_curve() {
        let default_cfg = FanCurveConfig::default();
        assert!(default_cfg.validate().is_ok());

        let custom_cfg = FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 35,
                    speed_percent: 0,
                },
                FanCurvePoint {
                    temp_c: 55,
                    speed_percent: 50,
                },
                FanCurvePoint {
                    temp_c: 78,
                    speed_percent: 100,
                },
            ],
            hysteresis_c: 2,
            critical_temp_c: 85,
        };
        assert!(custom_cfg.validate().is_ok());
    }

    #[test]
    fn fan_curve_interpolate_covers_clamping_linear_hysteresis_and_critical() {
        let cfg = FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 40,
                    speed_percent: 30,
                },
                FanCurvePoint {
                    temp_c: 60,
                    speed_percent: 50,
                },
                FanCurvePoint {
                    temp_c: 80,
                    speed_percent: 90,
                },
            ],
            hysteresis_c: 4,
            critical_temp_c: 85,
        };

        // Abaixo do primeiro ponto: clamp no primeiro ponto
        assert_eq!(cfg.interpolate(30, 30, 30).unwrap(), 30);

        // Interpolacao intermediaria exata: 50 C entre (40->30%) e (60->50%) => 40%
        assert_eq!(cfg.interpolate(50, 40, 30).unwrap(), 40);

        // Subida de temperatura: 70 C entre (60->50%) e (80->90%) => 70%
        assert_eq!(cfg.interpolate(70, 50, 40).unwrap(), 70);

        // Acima do ultimo ponto, mas abaixo de critical_temp_c: clamp no ultimo ponto (90%)
        assert_eq!(cfg.interpolate(82, 70, 70).unwrap(), 90);

        // Descida dentro da banda de histerese (70 -> 67, queda 3 < 4): mantem 70%
        assert_eq!(cfg.interpolate(67, 70, 70).unwrap(), 70);

        // Descida exatamente na banda de histerese (70 -> 66, queda 4 >= 4): recalcula => 62%
        assert_eq!(cfg.interpolate(66, 70, 70).unwrap(), 62);

        // Descida alem da banda de histerese (70 -> 60, queda 10 >= 4): recalcula => 50%
        assert_eq!(cfg.interpolate(60, 70, 70).unwrap(), 50);

        // Temperatura critica dispara 100% imediatamente, inclusive descendo de temp mais alta
        assert_eq!(cfg.interpolate(85, 88, 90).unwrap(), 100);
        assert_eq!(cfg.interpolate(90, 82, 90).unwrap(), 100);
    }

    #[test]
    fn gpu_profile_toml_roundtrip_and_validation() {
        let stock = GpuProfile::stock_default();
        assert_eq!(stock.power_limit_mw, 0);
        assert_eq!(stock.mem_offset_mhz, 0);
        assert_eq!(stock.core.mode, CoreMode::NvmlOffset);
        assert_eq!(stock.fan.mode, FanMode::Auto);
        assert!(stock.fan_curve.validate().is_ok());

        let stock_toml = stock.to_toml_string().unwrap();
        let parsed_stock = GpuProfile::from_toml_str(&stock_toml).unwrap();
        assert_eq!(parsed_stock, stock);

        let mut offsets = BTreeMap::new();
        offsets.insert(15, 50_000);
        offsets.insert(42, -25_000);

        let full_profile = GpuProfile {
            name: String::from("gaming-undervolt"),
            power_limit_mw: 130_000,
            mem_offset_mhz: 200,
            core: CoreTuning {
                mode: CoreMode::NvApiVfCurve,
                offset_mhz: 75,
                locked_max_clock_mhz: 1850,
                point_offsets_khz: offsets,
            },
            fan: FanTarget {
                mode: FanMode::Curve,
                speed_percent: 65,
            },
            fan_curve: FanCurveConfig {
                points: vec![
                    FanCurvePoint {
                        temp_c: 40,
                        speed_percent: 35,
                    },
                    FanCurvePoint {
                        temp_c: 65,
                        speed_percent: 65,
                    },
                    FanCurvePoint {
                        temp_c: 78,
                        speed_percent: 95,
                    },
                ],
                hysteresis_c: 3,
                critical_temp_c: 84,
            },
            ..Default::default()
        };

        let serialized = full_profile.to_toml_string().unwrap();
        let deserialized = GpuProfile::from_toml_str(&serialized).unwrap();
        assert_eq!(deserialized, full_profile);

        // Curva de fan invalida no TOML deve ser rejeitada
        let mut bad_profile = full_profile;
        bad_profile.fan_curve.critical_temp_c = 78;
        let bad_toml = bad_profile.to_toml_string().unwrap();
        assert!(matches!(
            GpuProfile::from_toml_str(&bad_toml),
            Err(CoreError::InvalidCriticalTemp {
                critical: 78,
                max_point: 78,
            })
        ));
    }

    #[test]
    fn dbus_constants_and_type_signatures_are_defined() {
        assert_eq!(dbus::DAEMON_BUS_NAME, "org.nvpanel.Daemon");
        assert_eq!(dbus::DAEMON_OBJECT_PATH, "/org/nvpanel/Daemon");
        assert_eq!(dbus::DAEMON_INTERFACE, "org.nvpanel.Daemon");
        assert_eq!(dbus::KDE_BUS_NAME, "org.nvpanel.Kde");
        assert_eq!(dbus::KDE_OBJECT_PATH, "/org/nvpanel/Kde");
        assert_eq!(dbus::KDE_INTERFACE, "org.nvpanel.Kde");

        assert!(!GpuTelemetry::SIGNATURE.to_string().is_empty());
        assert!(!SystemDiagnostics::SIGNATURE.to_string().is_empty());
        assert!(!LeaseInfo::SIGNATURE.to_string().is_empty());
        assert!(!GpuProfile::SIGNATURE.to_string().is_empty());
        assert!(!VfPoint::SIGNATURE.to_string().is_empty());

        let diag = SystemDiagnostics {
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
        };
        assert!(diag.drm_modeset);
        assert!(diag.drm_fbdev);
        assert!(!diag.safe_mode_active);
        assert!(diag.safe_mode_reason.is_empty());
    }

    #[test]
    fn gpu_profile_dbus_wire_roundtrip_matches_u8_enum_signatures() {
        assert_eq!(CoreMode::SIGNATURE.to_string(), "y");
        assert_eq!(FanMode::SIGNATURE.to_string(), "y");

        let ctxt = zbus::wire::serialized::Context::new(zbus::wire::Endian::Little, 0);
        let mut offsets = BTreeMap::new();
        offsets.insert(10, 45_000);
        offsets.insert(30, -15_000);

        for (core_mode, fan_mode) in [
            (CoreMode::NvmlOffset, FanMode::Auto),
            (CoreMode::NvmlOffset, FanMode::Manual),
            (CoreMode::NvApiVfCurve, FanMode::Curve),
        ] {
            let profile = GpuProfile {
                name: String::from("wire-check"),
                power_limit_mw: 132_000,
                mem_offset_mhz: 150,
                core: CoreTuning {
                    mode: core_mode,
                    offset_mhz: 60,
                    locked_max_clock_mhz: 0,
                    point_offsets_khz: offsets.clone(),
                },
                fan: FanTarget {
                    mode: fan_mode,
                    speed_percent: 55,
                },
                fan_curve: FanCurveConfig::default(),
                ..Default::default()
            };

            let encoded = zbus::wire::to_bytes(ctxt, &profile).unwrap();
            let (decoded, _): (GpuProfile, _) = encoded.deserialize().unwrap();
            assert_eq!(decoded, profile);

            // TOML continua legivel por humanos com nomes de variantes e suporta roundtrip.
            let toml_text = profile.to_toml_string().unwrap();
            assert_eq!(GpuProfile::from_toml_str(&toml_text).unwrap(), profile);
        }
    }

    #[test]
    fn enforce_monotonic_vf_handles_empty_slice() {
        let mut points: Vec<VfPoint> = Vec::new();
        enforce_monotonic_vf(&mut points);
        assert!(points.is_empty());
    }

    #[test]
    fn enforce_monotonic_vf_handles_single_point() {
        let mut points = vec![vf_point(0, 800_000, 1_500_000, 50_000)];
        let expected = points.clone();
        enforce_monotonic_vf(&mut points);
        assert_eq!(points, expected);
    }

    #[test]
    fn enforce_monotonic_vf_preserves_monotonic_curve() {
        let mut points = vec![
            vf_point(0, 800_000, 1_500_000, 0),
            vf_point(1, 825_000, 1_550_000, 25_000),
            vf_point(2, 850_000, 1_600_000, 25_000),
        ];
        let expected = points.clone();
        enforce_monotonic_vf(&mut points);
        assert_eq!(points, expected);
    }

    #[test]
    fn enforce_monotonic_vf_levels_intermediate_dip() {
        let mut points = vec![
            vf_point(0, 800_000, 1_600_000, 100_000), // effective: 1_700_000
            vf_point(1, 825_000, 1_650_000, 0),       // effective: 1_650_000 (dip -> 1_700_000)
            vf_point(2, 850_000, 1_680_000, -30_000), // effective: 1_650_000 (dip -> 1_700_000)
            vf_point(3, 875_000, 1_750_000, 0),       // effective: 1_750_000 (kept)
        ];

        enforce_monotonic_vf(&mut points);

        assert_eq!(points[0].effective_freq_khz, 1_700_000);
        assert_eq!(points[0].offset_khz, 100_000);

        assert_eq!(points[1].effective_freq_khz, 1_700_000);
        assert_eq!(points[1].offset_khz, 50_000);

        assert_eq!(points[2].effective_freq_khz, 1_700_000);
        assert_eq!(points[2].offset_khz, 20_000);

        assert_eq!(points[3].effective_freq_khz, 1_750_000);
        assert_eq!(points[3].offset_khz, 0);

        for pair in points.windows(2) {
            assert!(pair[0].effective_freq_khz <= pair[1].effective_freq_khz);
        }
    }

    #[test]
    fn display_and_color_types_have_valid_dbus_signatures_and_roundtrip() {
        assert!(!TimingStandard::SIGNATURE.to_string().is_empty());
        assert!(!ColorProfileTarget::SIGNATURE.to_string().is_empty());
        assert!(!DisplayModeInfo::SIGNATURE.to_string().is_empty());
        assert!(!DisplayOutputInfo::SIGNATURE.to_string().is_empty());
        assert!(!CustomModeRequest::SIGNATURE.to_string().is_empty());
        assert!(!PendingDisplayChange::SIGNATURE.to_string().is_empty());
        assert!(!KdeDiagnostics::SIGNATURE.to_string().is_empty());

        assert_eq!(TimingStandard::Reduced.as_kscreen_str(), "reduced");
        assert_eq!(TimingStandard::Full.as_kscreen_str(), "full");

        let none_pending = PendingDisplayChange::none();
        assert!(!none_pending.active);
        assert!(none_pending.token.is_empty());
        assert!(none_pending.output_name.is_empty());
        assert!(none_pending.summary.is_empty());
        assert_eq!(none_pending.expires_unix_secs, 0);

        // Verifica roundtrip binario D-Bus (inclui enums #[repr(u8)])
        let ctxt = zbus::wire::serialized::Context::new(zbus::wire::Endian::Little, 0);

        let target = ColorProfileTarget::Hdr;
        let encoded = zbus::wire::to_bytes(ctxt, &target).unwrap();
        let (decoded, _): (ColorProfileTarget, _) = encoded.deserialize().unwrap();
        assert_eq!(decoded, target);

        let req = CustomModeRequest {
            output_name: String::from("DP-1"),
            width: 1920,
            height: 1080,
            refresh_mhz: 180_000,
            timing: TimingStandard::Reduced,
        };
        let encoded = zbus::wire::to_bytes(ctxt, &req).unwrap();
        let (decoded, _): (CustomModeRequest, _) = encoded.deserialize().unwrap();
        assert_eq!(decoded, req);

        let output = DisplayOutputInfo {
            id: 1,
            name: String::from("DP-1"),
            enabled: true,
            connected: true,
            current_mode_id: String::from("2"),
            scale_percent: 100,
            hdr_enabled: false,
            sdr_icc_path: String::from("/home/user/monitor.icc"),
            hdr_icc_path: String::new(),
            color_profile_source: String::from("ICC"),
            hdr_color_profile_source: String::from("EDID"),
            color_space: ColorSpaceKind::Rgb,
            color_range: ColorRangeKind::Full,
            vibrance: 256,
            modes: vec![DisplayModeInfo {
                id: String::from("2"),
                width: 1920,
                height: 1080,
                refresh_mhz: 180_003,
                is_current: true,
                is_preferred: false,
                is_custom: false,
            }],
        };
        let encoded = zbus::wire::to_bytes(ctxt, &output).unwrap();
        let (decoded, _): (DisplayOutputInfo, _) = encoded.deserialize().unwrap();
        assert_eq!(decoded, output);

        let pending = PendingDisplayChange {
            active: true,
            token: String::from("disp-123"),
            output_name: String::from("DP-1"),
            summary: String::from("DP-1: 2 -> 1"),
            expires_unix_secs: 1_700_000_015,
        };
        let encoded = zbus::wire::to_bytes(ctxt, &pending).unwrap();
        let (decoded, _): (PendingDisplayChange, _) = encoded.deserialize().unwrap();
        assert_eq!(decoded, pending);

        let diag = KdeDiagnostics {
            kscreen_available: true,
            nvkms_available: false,
            nvkms_abi_status: String::from("pending_phase_2b_headers"),
            nvkms_driver_version: String::new(),
            session_type: String::from("wayland"),
        };
        let encoded = zbus::wire::to_bytes(ctxt, &diag).unwrap();
        let (decoded, _): (KdeDiagnostics, _) = encoded.deserialize().unwrap();
        assert_eq!(decoded, diag);
    }

    #[test]
    fn custom_mode_request_validation_accepts_bounds_and_rejects_invalid_inputs() {
        let min_valid = CustomModeRequest {
            output_name: String::from("A"),
            width: 320,
            height: 240,
            refresh_mhz: 24_000,
            timing: TimingStandard::Reduced,
        };
        assert!(min_valid.validate().is_ok());

        let max_valid = CustomModeRequest {
            output_name: String::from("DP_1-HDMI-A-12345678901234567890"),
            width: 15_360,
            height: 8_640,
            refresh_mhz: 540_000,
            timing: TimingStandard::Full,
        };
        assert_eq!(max_valid.output_name.len(), 32);
        assert!(max_valid.validate().is_ok());

        for bad_name in [
            "",
            "-DP1",
            "--help",
            "_DP1",
            "DP 1",
            "DP.1",
            "../DP-1",
            "DP/1",
            "a".repeat(33).as_str(),
        ] {
            let req = CustomModeRequest {
                output_name: bad_name.to_owned(),
                width: 1920,
                height: 1080,
                refresh_mhz: 60_000,
                timing: TimingStandard::Reduced,
            };
            assert!(matches!(
                req.validate(),
                Err(CoreError::InvalidOutputName(_))
            ));
        }

        for (w, h) in [(319, 1080), (15_361, 1080), (1920, 239), (1920, 8_641)] {
            let req = CustomModeRequest {
                output_name: String::from("DP-1"),
                width: w,
                height: h,
                refresh_mhz: 60_000,
                timing: TimingStandard::Reduced,
            };
            assert!(matches!(
                req.validate(),
                Err(CoreError::InvalidCustomModeResolution {
                    width,
                    height
                }) if width == w && height == h
            ));
        }

        for bad_hz in [0, 23_999, 540_001] {
            let req = CustomModeRequest {
                output_name: String::from("DP-1"),
                width: 1920,
                height: 1080,
                refresh_mhz: bad_hz,
                timing: TimingStandard::Full,
            };
            assert!(matches!(
                req.validate(),
                Err(CoreError::InvalidCustomModeRefresh(v)) if v == bad_hz
            ));
        }
    }

    #[test]
    fn vibrance_validation_checks_bounds() {
        assert!(validate_vibrance(-1024).is_ok());
        assert!(validate_vibrance(0).is_ok());
        assert!(validate_vibrance(1023).is_ok());
        assert!(matches!(
            validate_vibrance(-1025),
            Err(CoreError::InvalidVibrance(-1025))
        ));
        assert!(matches!(
            validate_vibrance(1024),
            Err(CoreError::InvalidVibrance(1024))
        ));
    }

    #[test]
    fn color_calibration_signature_roundtrip_and_bounds() {
        assert_eq!(ColorCalibration::SIGNATURE.to_string(), "(iuuuu)");

        let identity = ColorCalibration::identity();
        assert_eq!(identity, ColorCalibration::default());
        assert!(identity.is_identity());
        assert!(identity.validate().is_ok());

        let min_valid = ColorCalibration {
            brightness_milli: -500,
            contrast_milli: 500,
            gamma_r_milli: 500,
            gamma_g_milli: 500,
            gamma_b_milli: 500,
        };
        assert!(!min_valid.is_identity());
        assert!(min_valid.validate().is_ok());

        let max_valid = ColorCalibration {
            brightness_milli: 500,
            contrast_milli: 2000,
            gamma_r_milli: 3000,
            gamma_g_milli: 3000,
            gamma_b_milli: 3000,
        };
        assert!(!max_valid.is_identity());
        assert!(max_valid.validate().is_ok());

        let custom = ColorCalibration {
            brightness_milli: 50,
            contrast_milli: 1100,
            gamma_r_milli: 1200,
            gamma_g_milli: 1000,
            gamma_b_milli: 950,
        };
        let ctxt = zbus::wire::serialized::Context::new(zbus::wire::Endian::Little, 0);
        let encoded = zbus::wire::to_bytes(ctxt, &custom).unwrap();
        let (decoded, _): (ColorCalibration, _) = encoded.deserialize().unwrap();
        assert_eq!(decoded, custom);

        let invalid_cases = [
            ColorCalibration {
                brightness_milli: -501,
                ..identity
            },
            ColorCalibration {
                brightness_milli: 501,
                ..identity
            },
            ColorCalibration {
                contrast_milli: 499,
                ..identity
            },
            ColorCalibration {
                contrast_milli: 2001,
                ..identity
            },
            ColorCalibration {
                gamma_r_milli: 499,
                ..identity
            },
            ColorCalibration {
                gamma_r_milli: 3001,
                ..identity
            },
            ColorCalibration {
                gamma_g_milli: 499,
                ..identity
            },
            ColorCalibration {
                gamma_g_milli: 3001,
                ..identity
            },
            ColorCalibration {
                gamma_b_milli: 499,
                ..identity
            },
            ColorCalibration {
                gamma_b_milli: 3001,
                ..identity
            },
        ];

        for bad in invalid_cases {
            assert!(
                matches!(bad.validate(), Err(CoreError::InvalidColorCalibration(_))),
                "esperado erro InvalidColorCalibration para {bad:?}"
            );
        }
    }

    #[test]
    fn validate_output_name_rejects_leading_hyphen_and_underscore() {
        assert!(validate_output_name("DP-1").is_ok());
        assert!(validate_output_name("HDMI-A-1").is_ok());
        assert!(validate_output_name("0_out").is_ok());
        for bad in ["-", "--help", "-DP1", "_DP1", "_"] {
            assert!(
                matches!(
                    validate_output_name(bad),
                    Err(CoreError::InvalidOutputName(_))
                ),
                "esperado erro para {bad:?}"
            );
        }
    }

    #[test]
    fn gpu_profile_validate_rejects_all_invalid_bounds_and_from_toml_enforces_it() {
        // Nome invalido
        let mut p = GpuProfile::stock_default();
        p.name = String::from("../evil");
        assert!(matches!(
            p.validate(),
            Err(CoreError::InvalidProfileName(_))
        ));
        let toml_bad_name = p.to_toml_string().unwrap();
        assert!(matches!(
            GpuProfile::from_toml_str(&toml_bad_name),
            Err(CoreError::InvalidProfileName(_))
        ));

        // Fan speed > 100
        let mut p = GpuProfile::stock_default();
        p.fan.speed_percent = 101;
        assert!(matches!(p.validate(), Err(CoreError::InvalidFanSpeed(101))));
        let toml_bad_fan = p.to_toml_string().unwrap();
        assert!(matches!(
            GpuProfile::from_toml_str(&toml_bad_fan),
            Err(CoreError::InvalidFanSpeed(101))
        ));

        // Curva com mais de 32 pontos
        let mut p = GpuProfile::stock_default();
        p.fan_curve.points = (0..33u8)
            .map(|i| FanCurvePoint {
                temp_c: 20 + i,
                speed_percent: 50,
            })
            .collect();
        p.fan_curve.critical_temp_c = 90;
        assert!(matches!(
            p.validate(),
            Err(CoreError::TooManyFanCurvePoints { count: 33, max: 32 })
        ));

        // Mapa V/F com mais de 255 entradas (256 chaves u8: 0..=255)
        let mut p = GpuProfile::stock_default();
        for idx in 0..=255u8 {
            p.core.point_offsets_khz.insert(idx, 15_000);
        }
        assert!(matches!(
            p.validate(),
            Err(CoreError::TooManyVfPointOffsets {
                count: 256,
                max: 255
            })
        ));

        // Core offset fora de -1000..=1000 MHz
        for bad_core in [-1001, 1001] {
            let mut p = GpuProfile::stock_default();
            p.core.offset_mhz = bad_core;
            assert!(matches!(
                p.validate(),
                Err(CoreError::InvalidCoreOffsetMhz { value, .. }) if value == bad_core
            ));
        }

        // Mem offset fora de -2000..=4000 MHz
        for bad_mem in [-2001, 4001] {
            let mut p = GpuProfile::stock_default();
            p.mem_offset_mhz = bad_mem;
            assert!(matches!(
                p.validate(),
                Err(CoreError::InvalidMemOffsetMhz { value, .. }) if value == bad_mem
            ));
        }

        // Extremos validos passam
        let mut ok_profile = GpuProfile::stock_default();
        ok_profile.core.offset_mhz = CORE_OFFSET_MAX_MHZ;
        ok_profile.mem_offset_mhz = MEM_OFFSET_MAX_MHZ;
        ok_profile.fan.speed_percent = 100;
        assert!(ok_profile.validate().is_ok());
    }

    #[test]
    fn enforce_monotonic_vf_saturates_huge_diff_without_wrap() {
        let mut points = vec![
            VfPoint {
                index: 0,
                voltage_uv: 800_000,
                base_freq_khz: u32::MAX,
                effective_freq_khz: u32::MAX,
                offset_khz: 0,
            },
            VfPoint {
                index: 1,
                voltage_uv: 825_000,
                base_freq_khz: 0,
                effective_freq_khz: 0,
                offset_khz: 0,
            },
        ];
        enforce_monotonic_vf(&mut points);
        assert_eq!(points[1].effective_freq_khz, u32::MAX);
        assert_eq!(points[1].offset_khz, i32::MAX);
    }

    #[test]
    fn phase_3b_contracts_dbus_wire_roundtrip_and_flat_signatures() {
        let ctxt = zbus::wire::serialized::Context::new(zbus::wire::Endian::Little, 0);

        let mut profile = GpuProfile {
            name: String::from("jogo_eficiencia"),
            power_limit_mw: 110_000,
            mem_offset_mhz: 200,
            core: CoreTuning {
                mode: CoreMode::NvApiVfCurve,
                offset_mhz: 0,
                locked_max_clock_mhz: 0,
                point_offsets_khz: BTreeMap::from([(15u8, -15_000i32), (30u8, 30_000i32)]),
            },
            fan: FanTarget {
                mode: FanMode::Curve,
                speed_percent: 55,
            },
            fan_curve: FanCurveConfig::default(),
            ..Default::default()
        };
        profile.validate().unwrap();
        let profile_toml = profile.to_toml_string().unwrap();
        assert_eq!(GpuProfile::from_toml_str(&profile_toml).unwrap(), profile);
        let profile_sig = GpuProfile::SIGNATURE.to_string();
        assert!(
            !profile_sig.contains('v'),
            "assinatura dinamica em GpuProfile: {profile_sig}"
        );
        let profile_bytes = zbus::wire::to_bytes(ctxt, &profile).unwrap();
        let (decoded_profile, _): (GpuProfile, _) = profile_bytes.deserialize().unwrap();
        assert_eq!(decoded_profile, profile);
        profile.core.mode = CoreMode::NvmlOffset;
        assert!(profile.validate().is_ok());

        let vf_point = VfPoint {
            index: 15,
            voltage_uv: 875_000,
            base_freq_khz: 1_746_000,
            effective_freq_khz: 1_761_000,
            offset_khz: 15_000,
        };
        let vf_sig = VfPoint::SIGNATURE.to_string();
        assert!(
            !vf_sig.contains('v'),
            "assinatura dinamica em VfPoint: {vf_sig}"
        );
        let vf_bytes = zbus::wire::to_bytes(ctxt, &vf_point).unwrap();
        let (decoded_vf, _): (VfPoint, _) = vf_bytes.deserialize().unwrap();
        assert_eq!(decoded_vf, vf_point);

        let lease = LeaseInfo {
            lease_id: String::from("lease-1-1234"),
            owner_bus_name: String::from(":1.42"),
            profile_name: String::from("jogo_eficiencia"),
            pid: 1234,
            acquired_unix_secs: 1_760_000_000,
        };
        let lease_sig = LeaseInfo::SIGNATURE.to_string();
        assert!(
            !lease_sig.contains('v'),
            "assinatura dinamica em LeaseInfo: {lease_sig}"
        );
        let lease_bytes = zbus::wire::to_bytes(ctxt, &lease).unwrap();
        let (decoded_lease, _): (LeaseInfo, _) = lease_bytes.deserialize().unwrap();
        assert_eq!(decoded_lease, lease);

        let diag = SystemDiagnostics {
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
        };
        let diag_sig = SystemDiagnostics::SIGNATURE.to_string();
        assert!(
            !diag_sig.contains('v'),
            "assinatura dinamica em SystemDiagnostics: {diag_sig}"
        );
        let diag_bytes = zbus::wire::to_bytes(ctxt, &diag).unwrap();
        let (decoded_diag, _): (SystemDiagnostics, _) = diag_bytes.deserialize().unwrap();
        assert_eq!(decoded_diag, diag);

        let telemetry = GpuTelemetry {
            gpu_index: 0,
            name: String::from("NVIDIA GeForce GTX 1060 6GB"),
            pci_bus_id: String::from("0000:03:00.0"),
            driver_version: String::from("580.196.11"),
            pstate: 0,
            temp_c: 52,
            power_draw_mw: 42_500,
            power_limit_mw: 120_000,
            power_min_mw: 60_000,
            power_max_mw: 140_000,
            power_default_mw: 120_000,
            core_clock_mhz: 1506,
            mem_clock_mhz: 4006,
            core_offset_mhz: 75,
            mem_offset_mhz: 100,
            fan_speeds_percent: vec![45],
            fan_control_policy: FanMode::Manual,
            fan_rpm: vec![1200],
            fan_min_speed_percent: 38,
            fan_max_speed_percent: 100,
            fan_target_speed_percent: 45,
            fan_update_interval_ms: 1000,
            active_fan_curve: FanCurveConfig::default(),
            temp_limit_c: 83,
            default_temp_limit_c: 83,
            temp_min_limit_c: 60,
            temp_max_limit_c: 92,
            vram_used_mb: 1024,
            vram_total_mb: 6144,
            active_profile: String::from("jogo_eficiencia"),
            active_lease_count: 1,
        };
        let tel_sig = GpuTelemetry::SIGNATURE.to_string();
        assert!(
            !tel_sig.contains('v'),
            "assinatura dinamica em GpuTelemetry: {tel_sig}"
        );
        let tel_bytes = zbus::wire::to_bytes(ctxt, &telemetry).unwrap();
        let (decoded_tel, _): (GpuTelemetry, _) = tel_bytes.deserialize().unwrap();
        assert_eq!(decoded_tel, telemetry);
    }

    #[test]
    fn compute_cvt_timing_matches_reference_and_reduced_is_smaller_than_full() {
        let rb_1080p60 = compute_cvt_timing(1920, 1080, 60_000, TimingStandard::Reduced).unwrap();
        assert_eq!(rb_1080p60.h_total, 2080);
        assert_eq!(rb_1080p60.v_total, 1111);
        assert_eq!(rb_1080p60.h_blank, 160);
        assert_eq!(rb_1080p60.v_blank, 31);
        assert_eq!(rb_1080p60.pixel_clock_khz, 138_500);

        let full_1080p60 = compute_cvt_timing(1920, 1080, 60_000, TimingStandard::Full).unwrap();
        assert_eq!(full_1080p60.h_total, 2576);
        assert_eq!(full_1080p60.v_total, 1120);
        assert_eq!(full_1080p60.h_blank, 656);
        assert_eq!(full_1080p60.v_blank, 40);
        assert_eq!(full_1080p60.pixel_clock_khz, 173_000);

        for (w, h, refresh_mhz) in [
            (1920, 1080, 60_000),
            (1920, 1080, 180_000),
            (1280, 1024, 180_000),
            (2560, 1440, 144_000),
        ] {
            let rb = compute_cvt_timing(w, h, refresh_mhz, TimingStandard::Reduced).unwrap();
            let full = compute_cvt_timing(w, h, refresh_mhz, TimingStandard::Full).unwrap();

            assert!(
                rb.pixel_clock_khz < full.pixel_clock_khz,
                "{w}x{h}@{refresh_mhz}: RB pclk {} >= Full pclk {}",
                rb.pixel_clock_khz,
                full.pixel_clock_khz
            );
            assert!(rb.bandwidth_rgb8_mbps < full.bandwidth_rgb8_mbps);
            assert!(rb.bandwidth_rgb10_mbps < full.bandwidth_rgb10_mbps);
            assert!(rb.horizontal_freq_hz > 0);
            assert!(rb.actual_refresh_mhz > 0);
            assert!(full.horizontal_freq_hz > 0);
            assert!(full.actual_refresh_mhz > 0);
            assert_eq!(rb.h_total, w + rb.h_blank);
            assert_eq!(rb.v_total, h + rb.v_blank);
            assert_eq!(full.h_total, w + full.h_blank);
            assert_eq!(full.v_total, h + full.v_blank);
        }
    }

    #[test]
    fn compute_cvt_timing_handles_extremes_and_rejects_invalid_inputs() {
        for (w, h, r) in [(320, 240, 24_000), (15_360, 8_640, 540_000)] {
            for timing in [TimingStandard::Reduced, TimingStandard::Full] {
                let p = compute_cvt_timing(w, h, r, timing).unwrap();
                assert!(p.pixel_clock_khz > 0);
                assert!(p.bandwidth_rgb10_mbps >= p.bandwidth_rgb8_mbps);
                assert!(p.horizontal_freq_hz > 0);
                assert!(p.actual_refresh_mhz > 0);
            }
        }

        assert!(matches!(
            compute_cvt_timing(319, 1080, 60_000, TimingStandard::Reduced),
            Err(CoreError::InvalidCustomModeResolution { .. })
        ));
        assert!(matches!(
            compute_cvt_timing(1920, 8_641, 60_000, TimingStandard::Full),
            Err(CoreError::InvalidCustomModeResolution { .. })
        ));
        assert!(matches!(
            compute_cvt_timing(1920, 1080, 23_999, TimingStandard::Reduced),
            Err(CoreError::InvalidCustomModeRefresh(23_999))
        ));
        assert!(matches!(
            compute_cvt_timing(1920, 1080, 540_001, TimingStandard::Full),
            Err(CoreError::InvalidCustomModeRefresh(540_001))
        ));
    }

    #[test]
    fn cvt_timing_preview_dbus_wire_roundtrip_and_flat_signature() {
        let ctxt = zbus::wire::serialized::Context::new(zbus::wire::Endian::Little, 0);
        let preview = compute_cvt_timing(2560, 1440, 144_000, TimingStandard::Reduced).unwrap();
        let sig = CvtTimingPreview::SIGNATURE.to_string();
        assert!(
            !sig.contains('v'),
            "assinatura dinamica em CvtTimingPreview: {sig}"
        );
        let bytes = zbus::wire::to_bytes(ctxt, &preview).unwrap();
        let (decoded, _): (CvtTimingPreview, _) = bytes.deserialize().unwrap();
        assert_eq!(decoded, preview);
    }

    #[test]
    fn parse_decimal_to_milli_handles_custom_label_rounding_and_bounds() {
        assert_eq!(
            parse_decimal_to_milli("120", "Power Limit").unwrap(),
            120_000
        );
        assert_eq!(
            parse_decimal_to_milli("95,25", "Power Limit").unwrap(),
            95_250
        );
        assert_eq!(
            parse_decimal_to_milli("100.1235", "Power Limit").unwrap(),
            100_124
        );
        let empty_err = parse_decimal_to_milli("  ", "Power Limit").unwrap_err();
        assert!(empty_err.contains("Power Limit"));
        let zero_err = parse_decimal_to_milli("0.000", "Power Limit").unwrap_err();
        assert!(zero_err.contains("Power Limit"));
        let overflow_err = parse_decimal_to_milli("4294967.296", "Power Limit").unwrap_err();
        assert!(overflow_err.contains("Power Limit"));
        assert!(parse_decimal_to_milli("4294967.295", "Power Limit").is_ok());
    }

    #[test]
    fn parse_hz_to_mhz_supports_dot_comma_rounding_and_rejects_bad_input() {
        assert_eq!(parse_hz_to_mhz("60").unwrap(), 60_000);
        assert_eq!(parse_hz_to_mhz("143.998").unwrap(), 143_998);
        assert_eq!(parse_hz_to_mhz("143,998").unwrap(), 143_998);
        assert_eq!(parse_hz_to_mhz("59.9405").unwrap(), 59_941);
        assert!(parse_hz_to_mhz("").is_err());
        assert!(parse_hz_to_mhz("0").is_err());
        assert!(parse_hz_to_mhz("-60").is_err());
        assert!(parse_hz_to_mhz("120.5.1").is_err());
        assert!(parse_hz_to_mhz("120.").is_err());
        assert!(parse_hz_to_mhz(".5").is_err());
        assert!(parse_hz_to_mhz("120Hz").is_err());
    }

    #[test]
    fn bootloader_recovery_guide_contains_required_instructions_and_no_forbidden_chars() {
        let sections = bootloader_recovery_sections();
        assert_eq!(sections.len(), 3);

        let guide = bootloader_recovery_guide();
        let summary = bootloader_recovery_summary();
        for needle in [
            "systemd-boot",
            "/boot/loader/entries/*.conf",
            "nvpanel.safe=1",
            "GRUB",
            "/etc/default/grub",
            "grub-mkconfig",
            "nvpanel-daemon --reset",
            "/etc/nvpanel/boot.toml",
            "/var/lib/nvpanel/applying.lock.crashed",
        ] {
            assert!(guide.contains(needle), "item ausente no guia: {needle}");
        }
        assert!(summary.contains("nvpanel.safe=1"));
        assert!(summary.contains("nvpanel-daemon --reset"));

        for text in [guide.as_str(), summary] {
            assert!(!text.contains('\u{2013}'));
            assert!(!text.contains('\u{2014}'));
            assert!(!text
                .chars()
                .any(|c| (0x1F300..=0x1FAFF).contains(&(c as u32))));
        }
    }

    #[test]
    fn validate_profile_name_edge_cases() {
        let max_len_name = "a".repeat(MAX_PROFILE_NAME_LEN);
        for ok in [
            "a",
            "Z",
            "0",
            "AZaz09_-",
            "gaming-1080p_v2",
            max_len_name.as_str(),
        ] {
            assert!(validate_profile_name(ok).is_ok(), "esperava Ok para {ok:?}");
        }

        // Comportamento atual: validate_profile_name aceita '-' e '_' no primeiro byte,
        // ao contrario de validate_output_name.
        for leading_symbol in ["-foo", "_foo", "-", "_"] {
            assert!(
                validate_profile_name(leading_symbol).is_ok(),
                "contrato atual de validate_profile_name aceita {leading_symbol:?}"
            );
        }

        let too_long = "a".repeat(MAX_PROFILE_NAME_LEN + 1);
        for bad in [
            "",
            ".",
            "..",
            "../evil",
            "a/b",
            "a\\b",
            "foo bar",
            "perfil.toml",
            "a\nb",
            "a\0b",
            "cafe\u{0301}",
            "a:b",
            "a*b",
            "a?b",
            too_long.as_str(),
        ] {
            assert!(
                matches!(
                    validate_profile_name(bad),
                    Err(CoreError::InvalidProfileName(_))
                ),
                "esperava InvalidProfileName para {bad:?}"
            );
        }
    }

    #[test]
    fn gpu_profile_validate_and_toml_edge_cases() {
        let default_profile = GpuProfile::default();
        assert_eq!(default_profile.name, "default");
        assert_eq!(default_profile.power_limit_mw, 0);
        assert!(default_profile.validate().is_ok());

        // power_limit_mw = 0 (stock) e u32::MAX passam no core (faixa de watts e validada
        // contra os limites live da VBIOS no nvpanel-daemon).
        for power in [0u32, u32::MAX] {
            let mut p = GpuProfile::stock_default();
            p.power_limit_mw = power;
            assert!(p.validate().is_ok());
            let encoded = p.to_toml_string().unwrap();
            assert_eq!(GpuProfile::from_toml_str(&encoded).unwrap(), p);
        }

        // Offsets exatamente nos limites conservadores passam; fora por 1 ou extremos falham.
        for (core_off, mem_off) in [
            (CORE_OFFSET_MIN_MHZ, MEM_OFFSET_MIN_MHZ),
            (CORE_OFFSET_MAX_MHZ, MEM_OFFSET_MAX_MHZ),
            (0, 0),
        ] {
            let mut p = GpuProfile::stock_default();
            p.core.offset_mhz = core_off;
            p.mem_offset_mhz = mem_off;
            assert!(p.validate().is_ok());
        }

        for bad_core in [
            i32::MIN,
            CORE_OFFSET_MIN_MHZ - 1,
            CORE_OFFSET_MAX_MHZ + 1,
            i32::MAX,
        ] {
            let mut p = GpuProfile::stock_default();
            p.core.offset_mhz = bad_core;
            assert!(matches!(
                p.validate(),
                Err(CoreError::InvalidCoreOffsetMhz { value, .. }) if value == bad_core
            ));
            let toml_text = p.to_toml_string().unwrap();
            assert!(matches!(
                GpuProfile::from_toml_str(&toml_text),
                Err(CoreError::InvalidCoreOffsetMhz { value, .. }) if value == bad_core
            ));
        }

        for bad_mem in [
            i32::MIN,
            MEM_OFFSET_MIN_MHZ - 1,
            MEM_OFFSET_MAX_MHZ + 1,
            i32::MAX,
        ] {
            let mut p = GpuProfile::stock_default();
            p.mem_offset_mhz = bad_mem;
            assert!(matches!(
                p.validate(),
                Err(CoreError::InvalidMemOffsetMhz { value, .. }) if value == bad_mem
            ));
            let toml_text = p.to_toml_string().unwrap();
            assert!(matches!(
                GpuProfile::from_toml_str(&toml_text),
                Err(CoreError::InvalidMemOffsetMhz { value, .. }) if value == bad_mem
            ));
        }

        // Fan speed nos limites e acima de 100
        for ok_speed in [0u8, 100] {
            let mut p = GpuProfile::stock_default();
            p.fan.speed_percent = ok_speed;
            assert!(p.validate().is_ok());
        }
        for bad_speed in [101u8, 255] {
            let mut p = GpuProfile::stock_default();
            p.fan.speed_percent = bad_speed;
            assert!(matches!(
                p.validate(),
                Err(CoreError::InvalidFanSpeed(s)) if s == bad_speed
            ));
        }

        // Curva com 0, 1, 32 e 33 pontos + hysteresis_c extremos (0 e 255)
        let mut p_empty = GpuProfile::stock_default();
        p_empty.fan_curve.points.clear();
        assert!(matches!(p_empty.validate(), Err(CoreError::EmptyFanCurve)));
        assert!(matches!(
            GpuProfile::from_toml_str(&p_empty.to_toml_string().unwrap()),
            Err(CoreError::EmptyFanCurve)
        ));

        for hyst in [0u8, 255] {
            let mut p_one = GpuProfile::stock_default();
            p_one.fan_curve = FanCurveConfig {
                points: vec![FanCurvePoint {
                    temp_c: 50,
                    speed_percent: 40,
                }],
                hysteresis_c: hyst,
                critical_temp_c: 85,
            };
            assert!(p_one.validate().is_ok());
            assert_eq!(
                GpuProfile::from_toml_str(&p_one.to_toml_string().unwrap()).unwrap(),
                p_one
            );

            let mut p_32 = GpuProfile::stock_default();
            p_32.fan_curve = FanCurveConfig {
                points: (0..MAX_FAN_CURVE_POINTS as u8)
                    .map(|i| FanCurvePoint {
                        temp_c: 30 + i,
                        speed_percent: (i * 3).min(100),
                    })
                    .collect(),
                hysteresis_c: hyst,
                critical_temp_c: 90,
            };
            assert!(p_32.validate().is_ok());
            assert_eq!(
                GpuProfile::from_toml_str(&p_32.to_toml_string().unwrap()).unwrap(),
                p_32
            );
        }

        let mut p_33 = GpuProfile::stock_default();
        p_33.fan_curve.points = (0..33u8)
            .map(|i| FanCurvePoint {
                temp_c: 20 + i,
                speed_percent: 50,
            })
            .collect();
        p_33.fan_curve.critical_temp_c = 90;
        assert!(matches!(
            GpuProfile::from_toml_str(&p_33.to_toml_string().unwrap()),
            Err(CoreError::TooManyFanCurvePoints { count: 33, max: 32 })
        ));

        // point_offsets_khz: 255 entradas (1..=255) aceitas; 256 entradas (0..=255) rejeitadas no TOML.
        let mut p_255 = GpuProfile::stock_default();
        for idx in 1..=255u8 {
            p_255
                .core
                .point_offsets_khz
                .insert(idx, i32::from(idx) * 100);
        }
        assert!(p_255.validate().is_ok());
        assert_eq!(
            GpuProfile::from_toml_str(&p_255.to_toml_string().unwrap()).unwrap(),
            p_255
        );

        let mut p_256 = p_255;
        p_256.core.point_offsets_khz.insert(0, 0);
        assert!(matches!(
            GpuProfile::from_toml_str(&p_256.to_toml_string().unwrap()),
            Err(CoreError::TooManyVfPointOffsets {
                count: 256,
                max: 255
            })
        ));

        // TOML malformado, campos faltando e chaves/variantes invalidas
        assert!(matches!(
            GpuProfile::from_toml_str("not valid toml [[["),
            Err(CoreError::TomlDeserialize(_))
        ));
        assert!(matches!(
            GpuProfile::from_toml_str("name = \"incomplete\""),
            Err(CoreError::TomlDeserialize(_))
        ));

        let base_toml = GpuProfile::stock_default().to_toml_string().unwrap();
        let bad_core_mode_str = base_toml.replace("\"NvmlOffset\"", "\"UnknownMode\"");
        assert!(matches!(
            GpuProfile::from_toml_str(&bad_core_mode_str),
            Err(CoreError::TomlDeserialize(_))
        ));
        let bad_core_mode_num = base_toml.replace("\"NvmlOffset\"", "2");
        assert!(matches!(
            GpuProfile::from_toml_str(&bad_core_mode_num),
            Err(CoreError::TomlDeserialize(_))
        ));
        let neg_core_mode_num = base_toml.replace("\"NvmlOffset\"", "-1");
        assert!(matches!(
            GpuProfile::from_toml_str(&neg_core_mode_num),
            Err(CoreError::TomlDeserialize(_))
        ));
        let numeric_modes_toml = base_toml
            .replace("\"NvmlOffset\"", "1")
            .replace("\"Auto\"", "2");
        let parsed_numeric = GpuProfile::from_toml_str(&numeric_modes_toml).unwrap();
        assert_eq!(parsed_numeric.core.mode, CoreMode::NvApiVfCurve);
        assert_eq!(parsed_numeric.fan.mode, FanMode::Curve);

        let bad_fan_mode_str = base_toml.replace("\"Auto\"", "\"Turbo\"");
        assert!(matches!(
            GpuProfile::from_toml_str(&bad_fan_mode_str),
            Err(CoreError::TomlDeserialize(_))
        ));
        let bad_fan_mode_num = base_toml.replace("\"Auto\"", "3");
        assert!(matches!(
            GpuProfile::from_toml_str(&bad_fan_mode_num),
            Err(CoreError::TomlDeserialize(_))
        ));
        let neg_fan_mode_num = base_toml.replace("\"Auto\"", "-1");
        assert!(matches!(
            GpuProfile::from_toml_str(&neg_fan_mode_num),
            Err(CoreError::TomlDeserialize(_))
        ));

        let mut p_with_map = GpuProfile::stock_default();
        p_with_map.core.point_offsets_khz.insert(5, 1000);
        let map_toml = p_with_map.to_toml_string().unwrap();
        let needle = if map_toml.contains("\"5\" = 1000") {
            "\"5\" = 1000"
        } else {
            "5 = 1000"
        };
        assert!(
            map_toml.contains(needle),
            "formato TOML inesperado: {map_toml}"
        );
        for bad_key in ["abc", "256", "-1"] {
            let mutated = map_toml.replace(needle, &format!("\"{bad_key}\" = 1000"));
            assert_ne!(mutated, map_toml);
            assert!(
                matches!(
                    GpuProfile::from_toml_str(&mutated),
                    Err(CoreError::TomlDeserialize(_))
                ),
                "esperava TomlDeserialize para chave {bad_key:?}"
            );
        }
    }

    #[test]
    fn gpu_profile_dbus_wire_roundtrip_extremes_and_endianness() {
        let mut offsets = BTreeMap::new();
        for idx in 0..255u8 {
            let val = match idx {
                0 => i32::MIN,
                1 => i32::MAX,
                other => i32::from(other) * -100,
            };
            offsets.insert(idx, val);
        }

        let extreme_profile = GpuProfile {
            name: "a".repeat(MAX_PROFILE_NAME_LEN),
            power_limit_mw: u32::MAX,
            mem_offset_mhz: MEM_OFFSET_MAX_MHZ,
            core: CoreTuning {
                mode: CoreMode::NvApiVfCurve,
                offset_mhz: CORE_OFFSET_MIN_MHZ,
                locked_max_clock_mhz: u32::MAX,
                point_offsets_khz: offsets,
            },
            fan: FanTarget {
                mode: FanMode::Manual,
                speed_percent: 100,
            },
            fan_curve: FanCurveConfig {
                points: (0..MAX_FAN_CURVE_POINTS as u8)
                    .map(|i| FanCurvePoint {
                        temp_c: 30 + i,
                        speed_percent: (i * 3).min(100),
                    })
                    .collect(),
                hysteresis_c: u8::MAX,
                critical_temp_c: 95,
            },
            ..Default::default()
        };
        assert!(extreme_profile.validate().is_ok());

        for endian in [zbus::wire::Endian::Little, zbus::wire::Endian::Big] {
            let ctxt = zbus::wire::serialized::Context::new(endian, 0);
            for prof in [GpuProfile::stock_default(), extreme_profile.clone()] {
                let encoded = zbus::wire::to_bytes(ctxt, &prof).unwrap();
                let (decoded, _): (GpuProfile, _) = encoded.deserialize().unwrap();
                assert_eq!(decoded, prof);
            }
        }
    }

    #[test]
    fn enum_codecs_and_invalid_wire_values() {
        assert_eq!(u8::from(TimingStandard::Reduced), 0);
        assert_eq!(u8::from(TimingStandard::Full), 1);
        assert_eq!(u8::from(TimingStandard::ReducedV2), 2);
        assert_eq!(u8::from(TimingStandard::NativeMatched), 3);
        assert_eq!(
            TimingStandard::try_from(0).unwrap(),
            TimingStandard::Reduced
        );
        assert_eq!(TimingStandard::try_from(1).unwrap(), TimingStandard::Full);
        assert_eq!(
            TimingStandard::try_from(2).unwrap(),
            TimingStandard::ReducedV2
        );
        assert_eq!(
            TimingStandard::try_from(3).unwrap(),
            TimingStandard::NativeMatched
        );
        assert!(TimingStandard::try_from(4).is_err());
        assert!(TimingStandard::try_from(255).is_err());

        assert_eq!(u8::from(ColorProfileTarget::Sdr), 0);
        assert_eq!(u8::from(ColorProfileTarget::Hdr), 1);
        assert_eq!(
            ColorProfileTarget::try_from(0).unwrap(),
            ColorProfileTarget::Sdr
        );
        assert_eq!(
            ColorProfileTarget::try_from(1).unwrap(),
            ColorProfileTarget::Hdr
        );
        assert!(ColorProfileTarget::try_from(2).is_err());
        assert!(ColorProfileTarget::try_from(255).is_err());

        let ctxt = zbus::wire::serialized::Context::new(zbus::wire::Endian::Little, 0);
        for bad_byte in [2u8, 3u8, 255u8] {
            let raw = zbus::wire::to_bytes(ctxt, &bad_byte).unwrap();
            assert!(raw.deserialize::<CoreMode>().is_err());
            assert!(raw.deserialize::<ColorProfileTarget>().is_err());
        }
        for bad_timing in [4u8, 255u8] {
            let raw = zbus::wire::to_bytes(ctxt, &bad_timing).unwrap();
            assert!(raw.deserialize::<TimingStandard>().is_err());
        }
        for bad_fan in [3u8, 255u8] {
            let raw = zbus::wire::to_bytes(ctxt, &bad_fan).unwrap();
            assert!(raw.deserialize::<FanMode>().is_err());
        }
    }

    #[test]
    fn fan_curve_validate_boundary_and_duplicate_positions() {
        let one_ok = FanCurveConfig {
            points: vec![FanCurvePoint {
                temp_c: 50,
                speed_percent: 40,
            }],
            hysteresis_c: 0,
            critical_temp_c: 51,
        };
        assert!(one_ok.validate().is_ok());

        let one_critical_max = FanCurveConfig {
            points: vec![FanCurvePoint {
                temp_c: 255,
                speed_percent: 100,
            }],
            hysteresis_c: 255,
            critical_temp_c: 255,
        };
        assert!(matches!(
            one_critical_max.validate(),
            Err(CoreError::InvalidCriticalTemp {
                critical: 255,
                max_point: 255,
            })
        ));

        let dup_middle = FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 40,
                    speed_percent: 30,
                },
                FanCurvePoint {
                    temp_c: 55,
                    speed_percent: 50,
                },
                FanCurvePoint {
                    temp_c: 55,
                    speed_percent: 60,
                },
                FanCurvePoint {
                    temp_c: 70,
                    speed_percent: 80,
                },
            ],
            hysteresis_c: 2,
            critical_temp_c: 85,
        };
        assert!(matches!(
            dup_middle.validate(),
            Err(CoreError::NonMonotonicFanCurve)
        ));

        let dup_end = FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 40,
                    speed_percent: 30,
                },
                FanCurvePoint {
                    temp_c: 70,
                    speed_percent: 70,
                },
                FanCurvePoint {
                    temp_c: 70,
                    speed_percent: 90,
                },
            ],
            hysteresis_c: 2,
            critical_temp_c: 85,
        };
        assert!(matches!(
            dup_end.validate(),
            Err(CoreError::NonMonotonicFanCurve)
        ));
    }

    #[test]
    fn fan_curve_interpolate_comprehensive_edge_cases() {
        // Curva invalida propaga erro de validate()
        let empty = FanCurveConfig {
            points: Vec::new(),
            hysteresis_c: 2,
            critical_temp_c: 85,
        };
        assert!(matches!(
            empty.interpolate(50, 50, 50),
            Err(CoreError::EmptyFanCurve)
        ));

        // 1 ponto: abaixo, igual, acima (< critico), igual ao critico, acima do critico
        let single = FanCurveConfig {
            points: vec![FanCurvePoint {
                temp_c: 60,
                speed_percent: 45,
            }],
            hysteresis_c: 3,
            critical_temp_c: 85,
        };
        assert_eq!(single.interpolate(20, 20, 45).unwrap(), 45);
        assert_eq!(single.interpolate(60, 20, 45).unwrap(), 45);
        assert_eq!(single.interpolate(84, 60, 45).unwrap(), 45);
        assert_eq!(single.interpolate(85, 86, 45).unwrap(), 100);
        assert_eq!(single.interpolate(95, 84, 45).unwrap(), 100);

        // 32 pontos: igualdade exata em todos os nos + acima/abaixo + critico
        let thirty_two = FanCurveConfig {
            points: (0..MAX_FAN_CURVE_POINTS as u8)
                .map(|i| FanCurvePoint {
                    temp_c: 30 + i * 2,
                    speed_percent: 20 + i * 2,
                })
                .collect(),
            hysteresis_c: 0,
            critical_temp_c: 100,
        };
        assert_eq!(thirty_two.points.len(), 32);
        assert_eq!(thirty_two.interpolate(10, 10, 0).unwrap(), 20);
        for p in &thirty_two.points {
            assert_eq!(
                thirty_two.interpolate(p.temp_c, p.temp_c, 0).unwrap(),
                p.speed_percent
            );
        }
        assert_eq!(thirty_two.interpolate(99, 90, 82).unwrap(), 82);
        assert_eq!(thirty_two.interpolate(100, 99, 82).unwrap(), 100);
        assert_eq!(thirty_two.interpolate(120, 99, 82).unwrap(), 100);

        // Histerese 0: queda de 1 C ja recalcula imediatamente
        let hyst_zero = FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 40,
                    speed_percent: 20,
                },
                FanCurvePoint {
                    temp_c: 60,
                    speed_percent: 60,
                },
            ],
            hysteresis_c: 0,
            critical_temp_c: 85,
        };
        assert_eq!(hyst_zero.interpolate(59, 60, 60).unwrap(), 58);

        // Histerese 255: retem last_speed_percent.min(100) em qualquer queda abaixo do critico
        let hyst_max = FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 40,
                    speed_percent: 20,
                },
                FanCurvePoint {
                    temp_c: 80,
                    speed_percent: 80,
                },
            ],
            hysteresis_c: 255,
            critical_temp_c: 90,
        };
        // Sem underflow com last_applied_temp_c = 255:
        // queda 254 < 255 retem 77%, queda exata 255 >= 255 recalcula para 20%.
        assert_eq!(hyst_max.interpolate(1, 255, 77).unwrap(), 77);
        assert_eq!(hyst_max.interpolate(0, 255, 77).unwrap(), 20);
        // Saturacao de last_speed_percent > 100 dentro da banda de histerese
        assert_eq!(hyst_max.interpolate(50, 70, 150).unwrap(), 100);
        // Subindo nao retem velocidade antiga
        assert_eq!(hyst_max.interpolate(80, 50, 20).unwrap(), 80);
        // Temperatura igual recalcula pela curva
        assert_eq!(hyst_max.interpolate(60, 60, 10).unwrap(), 50);
        // Critico vence histerese mesmo descendo
        assert_eq!(hyst_max.interpolate(90, 95, 30).unwrap(), 100);

        // Arredondamento 0.5 e segmento com velocidade decrescente
        let rounding_cfg = FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 40,
                    speed_percent: 50,
                },
                FanCurvePoint {
                    temp_c: 42,
                    speed_percent: 51,
                },
                FanCurvePoint {
                    temp_c: 52,
                    speed_percent: 41,
                },
            ],
            hysteresis_c: 0,
            critical_temp_c: 80,
        };
        // 41 C -> 50.5% -> round() = 51%
        assert_eq!(rounding_cfg.interpolate(41, 40, 50).unwrap(), 51);
        // 47 C entre (42->51%) e (52->41%) -> 46%
        assert_eq!(rounding_cfg.interpolate(47, 42, 51).unwrap(), 46);
    }

    #[test]
    fn enforce_monotonic_vf_edge_cases_and_extreme_saturation() {
        // 1 ponto extremo permanece inalterado
        let mut single_max = vec![VfPoint {
            index: 7,
            voltage_uv: 1_200_000,
            base_freq_khz: u32::MAX,
            effective_freq_khz: u32::MAX,
            offset_khz: i32::MAX,
        }];
        let expected_single = single_max.clone();
        enforce_monotonic_vf(&mut single_max);
        assert_eq!(single_max, expected_single);

        // Multiplos picos e varios dips consecutivos
        let mut staircase = vec![
            vf_point(0, 700_000, 1_500_000, 0),
            vf_point(1, 725_000, 1_400_000, 0),
            vf_point(2, 750_000, 1_300_000, 0),
            vf_point(3, 775_000, 1_650_000, 0),
            vf_point(4, 800_000, 1_600_000, 0),
            vf_point(5, 825_000, 1_550_000, 0),
            vf_point(6, 850_000, 1_650_000, 0),
        ];
        enforce_monotonic_vf(&mut staircase);
        let effs: Vec<u32> = staircase.iter().map(|p| p.effective_freq_khz).collect();
        assert_eq!(
            effs,
            vec![1_500_000, 1_500_000, 1_500_000, 1_650_000, 1_650_000, 1_650_000, 1_650_000]
        );
        let offs: Vec<i32> = staircase.iter().map(|p| p.offset_khz).collect();
        assert_eq!(offs, vec![0, 100_000, 200_000, 0, 50_000, 100_000, 0]);
        // index, voltage_uv e base_freq_khz nao sao modificados
        assert_eq!(staircase[2].index, 2);
        assert_eq!(staircase[2].voltage_uv, 750_000);
        assert_eq!(staircase[2].base_freq_khz, 1_300_000);

        // Saturacao extrema: diff == i32::MAX, diff == i32::MAX + 1, offset i32::MAX e i32::MIN
        let mut extreme = vec![
            VfPoint {
                index: 0,
                voltage_uv: 700_000,
                base_freq_khz: i32::MAX as u32,
                effective_freq_khz: i32::MAX as u32,
                offset_khz: 0,
            },
            VfPoint {
                index: 1,
                voltage_uv: 725_000,
                base_freq_khz: 0,
                effective_freq_khz: 0,
                offset_khz: 10,
            },
            VfPoint {
                index: 2,
                voltage_uv: 750_000,
                base_freq_khz: (i32::MAX as u32) + 1,
                effective_freq_khz: (i32::MAX as u32) + 1,
                offset_khz: 0,
            },
            VfPoint {
                index: 3,
                voltage_uv: 775_000,
                base_freq_khz: 0,
                effective_freq_khz: 0,
                offset_khz: 0,
            },
        ];
        enforce_monotonic_vf(&mut extreme);
        // point 1: diff = i32::MAX, 10.saturating_add(i32::MAX) = i32::MAX
        assert_eq!(extreme[1].effective_freq_khz, i32::MAX as u32);
        assert_eq!(extreme[1].offset_khz, i32::MAX);
        // point 3: diff = i32::MAX + 1 (unwrap_or(i32::MAX))
        assert_eq!(extreme[3].effective_freq_khz, (i32::MAX as u32) + 1);
        assert_eq!(extreme[3].offset_khz, i32::MAX);

        let mut min_offset = vec![
            VfPoint {
                index: 0,
                voltage_uv: 700_000,
                base_freq_khz: 1_000,
                effective_freq_khz: 1_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 1,
                voltage_uv: 725_000,
                base_freq_khz: 500,
                effective_freq_khz: 500,
                offset_khz: i32::MIN,
            },
            VfPoint {
                index: 2,
                voltage_uv: 750_000,
                base_freq_khz: 1_000,
                effective_freq_khz: 1_000,
                offset_khz: i32::MIN,
            },
        ];
        enforce_monotonic_vf(&mut min_offset);
        assert_eq!(min_offset[1].effective_freq_khz, 1_000);
        assert_eq!(min_offset[1].offset_khz, i32::MIN + 500);
        assert_eq!(min_offset[2].effective_freq_khz, 1_000);
        assert_eq!(min_offset[2].offset_khz, i32::MIN);
    }

    #[test]
    fn all_dbus_contracts_have_flat_signatures_without_dynamic_variants() {
        let signatures = [
            ("CoreMode", CoreMode::SIGNATURE.to_string()),
            ("CoreTuning", CoreTuning::SIGNATURE.to_string()),
            ("FanMode", FanMode::SIGNATURE.to_string()),
            ("FanTarget", FanTarget::SIGNATURE.to_string()),
            ("FanCurvePoint", FanCurvePoint::SIGNATURE.to_string()),
            ("FanCurveConfig", FanCurveConfig::SIGNATURE.to_string()),
            ("GpuProfile", GpuProfile::SIGNATURE.to_string()),
            ("VfPoint", VfPoint::SIGNATURE.to_string()),
            ("GpuTelemetry", GpuTelemetry::SIGNATURE.to_string()),
            (
                "SystemDiagnostics",
                SystemDiagnostics::SIGNATURE.to_string(),
            ),
            ("LeaseInfo", LeaseInfo::SIGNATURE.to_string()),
            ("TimingStandard", TimingStandard::SIGNATURE.to_string()),
            (
                "ColorProfileTarget",
                ColorProfileTarget::SIGNATURE.to_string(),
            ),
            ("ColorCalibration", ColorCalibration::SIGNATURE.to_string()),
            ("DisplayModeInfo", DisplayModeInfo::SIGNATURE.to_string()),
            (
                "DisplayOutputInfo",
                DisplayOutputInfo::SIGNATURE.to_string(),
            ),
            (
                "CustomModeRequest",
                CustomModeRequest::SIGNATURE.to_string(),
            ),
            (
                "PendingDisplayChange",
                PendingDisplayChange::SIGNATURE.to_string(),
            ),
            ("KdeDiagnostics", KdeDiagnostics::SIGNATURE.to_string()),
            ("CvtTimingPreview", CvtTimingPreview::SIGNATURE.to_string()),
        ];

        for (name, sig) in signatures {
            assert!(!sig.is_empty(), "assinatura vazia para {name}");
            assert!(!sig.contains('v'), "variante dinamica em {name}: {sig}");
            assert!(!sig.contains('m'), "maybe/Option em {name}: {sig}");
        }
    }

    #[test]
    fn validators_and_color_calibration_identity_edge_cases() {
        let max_output = "A".repeat(32);
        assert!(validate_output_name(&max_output).is_ok());
        assert!(validate_output_name(&"A".repeat(33)).is_err());
        for bad in [
            "",
            "-",
            "_",
            "-DP1",
            "_DP1",
            "DP\\1",
            "DP/1",
            "DP\x001",
            "DP-\u{00e9}",
        ] {
            assert!(
                matches!(
                    validate_output_name(bad),
                    Err(CoreError::InvalidOutputName(_))
                ),
                "esperava erro para {bad:?}"
            );
        }

        for bad_vib in [i32::MIN, VIBRANCE_MIN - 1, VIBRANCE_MAX + 1, i32::MAX] {
            assert!(matches!(
                validate_vibrance(bad_vib),
                Err(CoreError::InvalidVibrance(v)) if v == bad_vib
            ));
        }

        let id = ColorCalibration::identity();
        assert!(!ColorCalibration {
            brightness_milli: 1,
            ..id
        }
        .is_identity());
        assert!(!ColorCalibration {
            contrast_milli: 1001,
            ..id
        }
        .is_identity());
        assert!(!ColorCalibration {
            gamma_r_milli: 1001,
            ..id
        }
        .is_identity());
        assert!(!ColorCalibration {
            gamma_g_milli: 1001,
            ..id
        }
        .is_identity());
        assert!(!ColorCalibration {
            gamma_b_milli: 1001,
            ..id
        }
        .is_identity());

        assert!(ColorCalibration {
            brightness_milli: i32::MIN,
            ..id
        }
        .validate()
        .is_err());
        assert!(ColorCalibration {
            brightness_milli: i32::MAX,
            ..id
        }
        .validate()
        .is_err());
        assert!(ColorCalibration {
            contrast_milli: 0,
            ..id
        }
        .validate()
        .is_err());
        assert!(ColorCalibration {
            contrast_milli: u32::MAX,
            ..id
        }
        .validate()
        .is_err());
        assert!(ColorCalibration {
            gamma_r_milli: 0,
            ..id
        }
        .validate()
        .is_err());
        assert!(ColorCalibration {
            gamma_g_milli: u32::MAX,
            ..id
        }
        .validate()
        .is_err());
        assert!(ColorCalibration {
            gamma_b_milli: u32::MAX,
            ..id
        }
        .validate()
        .is_err());

        assert!(validate_custom_mode_params(320, 240, 24_000).is_ok());
        assert!(validate_custom_mode_params(15_360, 8_640, 540_000).is_ok());
        assert!(validate_custom_mode_params(0, 240, 24_000).is_err());
        assert!(validate_custom_mode_params(320, 0, 24_000).is_err());
        assert!(validate_custom_mode_params(320, 240, 0).is_err());
        assert!(validate_custom_mode_params(u32::MAX, 240, 24_000).is_err());
        assert!(validate_custom_mode_params(320, u32::MAX, 24_000).is_err());
        assert!(validate_custom_mode_params(320, 240, u32::MAX).is_err());
    }

    #[test]
    fn adversarial_toml_fan_curve_monotonic_vf_and_color_boundaries() {
        // 1. TOML corrompido ou truncado
        for bad_toml in ["", "name = [broken", "power_limit_mw = \"abc\"\n"] {
            assert!(
                GpuProfile::from_toml_str(bad_toml).is_err(),
                "TOML invalido deveria falhar: {bad_toml:?}"
            );
        }

        // 2. Perfis TOML com offsets/fan/nomes fora dos limites permitidos
        let mut p = GpuProfile::stock_default();
        p.core.offset_mhz = CORE_OFFSET_MAX_MHZ + 1;
        assert!(GpuProfile::from_toml_str(&p.to_toml_string().unwrap()).is_err());
        p.core.offset_mhz = CORE_OFFSET_MIN_MHZ - 1;
        assert!(GpuProfile::from_toml_str(&p.to_toml_string().unwrap()).is_err());
        p.core.offset_mhz = 0;

        p.mem_offset_mhz = MEM_OFFSET_MAX_MHZ + 1;
        assert!(GpuProfile::from_toml_str(&p.to_toml_string().unwrap()).is_err());
        p.mem_offset_mhz = MEM_OFFSET_MIN_MHZ - 1;
        assert!(GpuProfile::from_toml_str(&p.to_toml_string().unwrap()).is_err());
        p.mem_offset_mhz = 0;

        p.fan.speed_percent = 101;
        assert!(GpuProfile::from_toml_str(&p.to_toml_string().unwrap()).is_err());
        p.fan.speed_percent = 0;

        for bad_name in ["../evil", "bad\nname", "bad\x00name", "bad name"] {
            p.name = bad_name.to_owned();
            assert!(
                p.validate().is_err(),
                "nome hostil deveria falhar: {bad_name:?}"
            );
        }

        // 3. Limites de FanCurveConfig (0, 1, 32, 33, fora de ordem, duplicados, critical <= max)
        let empty = FanCurveConfig {
            points: Vec::new(),
            hysteresis_c: 2,
            critical_temp_c: 90,
        };
        assert!(matches!(empty.validate(), Err(CoreError::EmptyFanCurve)));

        let one = FanCurveConfig {
            points: vec![FanCurvePoint {
                temp_c: 50,
                speed_percent: 40,
            }],
            hysteresis_c: 2,
            critical_temp_c: 51,
        };
        assert!(one.validate().is_ok());

        let thirty_two = FanCurveConfig {
            points: (0..MAX_FAN_CURVE_POINTS)
                .map(|i| FanCurvePoint {
                    temp_c: 20 + i as u8,
                    speed_percent: 30 + i as u8,
                })
                .collect(),
            hysteresis_c: 2,
            critical_temp_c: 90,
        };
        assert!(thirty_two.validate().is_ok());

        let mut thirty_three = thirty_two.clone();
        thirty_three.points.push(FanCurvePoint {
            temp_c: 80,
            speed_percent: 90,
        });
        assert!(matches!(
            thirty_three.validate(),
            Err(CoreError::TooManyFanCurvePoints { .. })
        ));

        let unsorted = FanCurveConfig {
            points: vec![
                FanCurvePoint {
                    temp_c: 60,
                    speed_percent: 50,
                },
                FanCurvePoint {
                    temp_c: 50,
                    speed_percent: 40,
                },
            ],
            hysteresis_c: 2,
            critical_temp_c: 90,
        };
        assert!(matches!(
            unsorted.validate(),
            Err(CoreError::NonMonotonicFanCurve)
        ));

        let bad_crit = FanCurveConfig {
            points: vec![FanCurvePoint {
                temp_c: 80,
                speed_percent: 80,
            }],
            hysteresis_c: 2,
            critical_temp_c: 80,
        };
        assert!(matches!(
            bad_crit.validate(),
            Err(CoreError::InvalidCriticalTemp { .. })
        ));

        // 4. enforce_monotonic_vf em extremos (vazio, 1 ponto, descida u32::MAX -> 0 com saturacao)
        let mut empty_vf: Vec<VfPoint> = Vec::new();
        enforce_monotonic_vf(&mut empty_vf);
        assert!(empty_vf.is_empty());

        let mut single_vf = vec![VfPoint {
            index: 0,
            voltage_uv: 700_000,
            base_freq_khz: 1_000_000,
            effective_freq_khz: 1_000_000,
            offset_khz: 0,
        }];
        enforce_monotonic_vf(&mut single_vf);
        assert_eq!(single_vf[0].effective_freq_khz, 1_000_000);

        let mut extreme_vf = vec![
            VfPoint {
                index: 0,
                voltage_uv: 800_000,
                base_freq_khz: u32::MAX,
                effective_freq_khz: u32::MAX,
                offset_khz: 0,
            },
            VfPoint {
                index: 1,
                voltage_uv: 850_000,
                base_freq_khz: 0,
                effective_freq_khz: 0,
                offset_khz: i32::MAX,
            },
        ];
        enforce_monotonic_vf(&mut extreme_vf);
        assert_eq!(extreme_vf[1].effective_freq_khz, u32::MAX);
        assert_eq!(extreme_vf[1].offset_khz, i32::MAX);

        // 5. ColorCalibration limites exatos e +/-1
        let min_cal = ColorCalibration {
            brightness_milli: COLOR_BRIGHTNESS_MIN_MILLI,
            contrast_milli: COLOR_CONTRAST_MIN_MILLI,
            gamma_r_milli: COLOR_GAMMA_MIN_MILLI,
            gamma_g_milli: COLOR_GAMMA_MIN_MILLI,
            gamma_b_milli: COLOR_GAMMA_MIN_MILLI,
        };
        let max_cal = ColorCalibration {
            brightness_milli: COLOR_BRIGHTNESS_MAX_MILLI,
            contrast_milli: COLOR_CONTRAST_MAX_MILLI,
            gamma_r_milli: COLOR_GAMMA_MAX_MILLI,
            gamma_g_milli: COLOR_GAMMA_MAX_MILLI,
            gamma_b_milli: COLOR_GAMMA_MAX_MILLI,
        };
        assert!(min_cal.validate().is_ok());
        assert!(max_cal.validate().is_ok());
        assert!(ColorCalibration {
            brightness_milli: COLOR_BRIGHTNESS_MIN_MILLI - 1,
            ..min_cal
        }
        .validate()
        .is_err());
        assert!(ColorCalibration {
            brightness_milli: COLOR_BRIGHTNESS_MAX_MILLI + 1,
            ..max_cal
        }
        .validate()
        .is_err());
        assert!(ColorCalibration {
            contrast_milli: COLOR_CONTRAST_MIN_MILLI - 1,
            ..min_cal
        }
        .validate()
        .is_err());
        assert!(ColorCalibration {
            contrast_milli: COLOR_CONTRAST_MAX_MILLI + 1,
            ..max_cal
        }
        .validate()
        .is_err());
        assert!(ColorCalibration {
            gamma_r_milli: COLOR_GAMMA_MIN_MILLI - 1,
            ..min_cal
        }
        .validate()
        .is_err());
        assert!(ColorCalibration {
            gamma_g_milli: COLOR_GAMMA_MAX_MILLI + 1,
            ..max_cal
        }
        .validate()
        .is_err());
        assert!(ColorCalibration {
            gamma_b_milli: COLOR_GAMMA_MAX_MILLI + 1,
            ..max_cal
        }
        .validate()
        .is_err());
    }

    #[test]
    fn phase_a_backward_compat_toml_gamescope_env3d_color_and_flat_dbus_signatures() {
        // 1. TOML legado sem novos campos da Fase A continua desserializando com defaults.
        let legacy_toml = r#"
name = "legacy_game"
power_limit_mw = 125000
mem_offset_mhz = 150

[core]
mode = "NvmlOffset"
offset_mhz = 60
locked_max_clock_mhz = 0

[core.point_offsets_khz]

[fan]
mode = "Auto"
speed_percent = 0

[fan_curve]
hysteresis_c = 3
critical_temp_c = 85

[[fan_curve.points]]
temp_c = 40
speed_percent = 30

[[fan_curve.points]]
temp_c = 80
speed_percent = 90
"#;
        let parsed = GpuProfile::from_toml_str(legacy_toml).unwrap();
        assert_eq!(parsed.name, "legacy_game");
        assert_eq!(parsed.process_name, "");
        assert!(!parsed.auto_switch);
        assert!(!parsed.has_vibrance_override);
        assert_eq!(parsed.vibrance_override, 0);
        assert!(!parsed.gamescope.enabled);
        assert!(parsed.env_3d.is_empty());

        // 2. GamescopeConfig: stretch, --no-stretch e validacao de dimensoes/Hz.
        let gs = GamescopeConfig {
            enabled: true,
            width: 1280,
            height: 1024,
            output_width: 1920,
            output_height: 1080,
            refresh_hz: 180,
            stretch: true,
        };
        assert_eq!(
            gs.build_args().unwrap(),
            vec![
                "-w", "1280", "-h", "1024", "-W", "1920", "-H", "1080", "-S", "stretch", "-r",
                "180"
            ]
        );
        assert_eq!(
            gs.format_command("%command%").unwrap(),
            "gamescope -w 1280 -h 1024 -W 1920 -H 1080 -S stretch -r 180 -- %command%"
        );

        let gs_no_stretch = GamescopeConfig {
            stretch: false,
            refresh_hz: 0,
            ..gs.clone()
        };
        assert_eq!(
            gs_no_stretch.build_args().unwrap(),
            vec!["-w", "1280", "-h", "1024", "-W", "1920", "-H", "1080"]
        );
        assert!(GamescopeConfig {
            width: 100,
            ..gs.clone()
        }
        .validate()
        .is_err());
        assert!(GamescopeConfig {
            output_height: 100,
            ..gs.clone()
        }
        .validate()
        .is_err());
        assert!(GamescopeConfig {
            refresh_hz: 1000,
            ..gs
        }
        .validate()
        .is_err());

        // 3. validate_env_3d: aceita chaves validas, rejeita invalida e controle.
        let ok_env = BTreeMap::from([
            (
                String::from("__GL_THREADED_OPTIMIZATIONS"),
                String::from("1"),
            ),
            (String::from("DXVK_FRAME_RATE"), String::from("180")),
        ]);
        assert!(validate_env_3d(&ok_env).is_ok());

        let bad_key = BTreeMap::from([(String::from("1INVALID"), String::from("1"))]);
        assert!(validate_env_3d(&bad_key).is_err());

        let bad_val = BTreeMap::from([(String::from("DXVK_FRAME_RATE"), String::from("60\n"))]);
        assert!(validate_env_3d(&bad_val).is_err());

        // 4. ColorSpaceKind e ColorRangeKind parse_str / as_str.
        assert_eq!(
            ColorSpaceKind::parse_str("rgb").unwrap(),
            ColorSpaceKind::Rgb
        );
        assert_eq!(
            ColorSpaceKind::parse_str("YCbCr4:4:4").unwrap(),
            ColorSpaceKind::YCbCr444
        );
        assert_eq!(
            ColorSpaceKind::parse_str("ycbcr422").unwrap(),
            ColorSpaceKind::YCbCr422
        );
        assert!(ColorSpaceKind::parse_str("invalid").is_err());

        assert_eq!(
            ColorRangeKind::parse_str("full").unwrap(),
            ColorRangeKind::Full
        );
        assert_eq!(
            ColorRangeKind::parse_str("Limited").unwrap(),
            ColorRangeKind::Limited
        );
        assert!(ColorRangeKind::parse_str("auto").is_err());

        // 5. Assinaturas D-Bus planas (sem variant 'v').
        for (name, sig) in [
            ("GpuProfile", GpuProfile::SIGNATURE.to_string()),
            ("GpuTelemetry", GpuTelemetry::SIGNATURE.to_string()),
            (
                "DisplayOutputInfo",
                DisplayOutputInfo::SIGNATURE.to_string(),
            ),
            ("GamescopeConfig", GamescopeConfig::SIGNATURE.to_string()),
        ] {
            assert!(!sig.contains('v'), "assinatura dinamica em {name}: {sig}");
        }
    }

    #[test]
    fn temp_limit_c_backward_compat_toml_roundtrip_and_bounds() {
        let legacy_toml = r#"
name = "legacy_oc"
power_limit_mw = 135000
mem_offset_mhz = 400
[core]
mode = "NvmlOffset"
offset_mhz = 100
locked_max_clock_mhz = 0
[core.point_offsets_khz]
[fan]
mode = "Auto"
speed_percent = 0
[fan_curve]
hysteresis_c = 3
critical_temp_c = 85
[[fan_curve.points]]
temp_c = 35
speed_percent = 25
"#;
        let parsed = GpuProfile::from_toml_str(legacy_toml).unwrap();
        assert_eq!(parsed.temp_limit_c, 0);

        let mut custom = GpuProfile::stock_default();
        custom.name = String::from("temp_85");
        custom.temp_limit_c = 85;
        let roundtrip = GpuProfile::from_toml_str(&custom.to_toml_string().unwrap()).unwrap();
        assert_eq!(roundtrip.temp_limit_c, 85);

        let mut bad_low = GpuProfile::stock_default();
        bad_low.temp_limit_c = 25;
        assert!(bad_low.validate().is_err());

        let mut bad_high = GpuProfile::stock_default();
        bad_high.temp_limit_c = 120;
        assert!(bad_high.validate().is_err());
    }

    #[test]
    fn validate_env_3d_blocks_dangerous_loader_shell_and_runtime_vars() {
        let blocked_keys = [
            "LD_PRELOAD",
            "ld_preload",
            "LD_LIBRARY_PATH",
            "Ld_Audit",
            "PATH",
            "path",
            "IFS",
            "ifs",
            "BASH_ENV",
            "bash_env",
            "ENV",
            "env",
            "CDPATH",
            "GLOBIGNORE",
            "GCONV_PATH",
            "HOSTALIASES",
            "LOCPATH",
            "NLSPATH",
            "PYTHONPATH",
            "pythonstartup",
            "PYTHONHOME",
            "PERL5OPT",
            "perl5lib",
            "RUBYOPT",
            "rubylib",
            "NODE_OPTIONS",
            "node_options",
            "JAVA_TOOL_OPTIONS",
            "java_tool_options",
            "DYLD_INSERT_LIBRARIES",
            "BASH_FUNC_evil",
        ];

        for key in blocked_keys {
            let env = BTreeMap::from([(String::from(key), String::from("1"))]);
            let err = validate_env_3d(&env).unwrap_err();
            assert!(
                matches!(err, CoreError::InvalidEnv3d(_)),
                "esperado bloqueio para '{key}', obtido: {err:?}"
            );
        }
    }

    #[test]
    fn validate_env_3d_allows_legitimate_graphics_variables() {
        let allowed = BTreeMap::from([
            (
                String::from("__GL_SHADER_DISK_CACHE_SIZE"),
                String::from("1073741824"),
            ),
            (
                String::from("__GL_THREADED_OPTIMIZATIONS"),
                String::from("1"),
            ),
            (String::from("__GL_MaxFramesAllowed"), String::from("1")),
            (String::from("DXVK_FRAME_RATE"), String::from("180")),
            (String::from("DXVK_ASYNC"), String::from("1")),
            (String::from("VKD3D_CONFIG"), String::from("dxr")),
            (
                String::from("VK_ICD_FILENAMES"),
                String::from("nvidia.json"),
            ),
            (
                String::from("MESA_VK_WSI_PRESENT_MODE"),
                String::from("fifo"),
            ),
            (String::from("PROTON_ENABLE_NVAPI"), String::from("1")),
            (String::from("NV_PRIME_RENDER_OFFLOAD"), String::from("1")),
            (String::from("MANGOHUD"), String::from("1")),
            (String::from("MANGOHUD_CONFIG"), String::from("fps_only")),
        ]);
        assert!(validate_env_3d(&allowed).is_ok());

        // Garantir que todas as chaves conhecidas da UI passam na validacao.
        let known: BTreeMap<String, String> = KNOWN_ENV_3D_KEYS
            .iter()
            .map(|(k, _)| ((*k).to_owned(), String::from("1")))
            .collect();
        assert!(validate_env_3d(&known).is_ok());
    }

    #[test]
    fn profile_toml_schema_version_migration_roundtrip_and_fail_closed() {
        // 1. Legacy unversioned TOML migrates cleanly as v1.
        let legacy = r#"
name = "legacy_v0"
power_limit_mw = 120000
mem_offset_mhz = 200
[core]
mode = "NvmlOffset"
offset_mhz = 50
locked_max_clock_mhz = 0
[core.point_offsets_khz]
[fan]
mode = "Auto"
speed_percent = 0
[fan_curve]
hysteresis_c = 3
critical_temp_c = 85
[[fan_curve.points]]
temp_c = 40
speed_percent = 30
"#;
        let migrated = migrate_profile_toml(legacy).unwrap();
        assert_eq!(migrated.source_version, 1);
        assert_eq!(migrated.target_version, CURRENT_PROFILE_SCHEMA_VERSION);
        assert!(migrated.was_legacy_unversioned);
        assert_eq!(migrated.profile.name, "legacy_v0");

        // 2. Roundtrip serialization writes explicit schema_version = 1 and parses as versioned.
        let serialized = migrated.profile.to_toml_string().unwrap();
        assert!(
            serialized.contains("schema_version = 1"),
            "serialized TOML must include schema_version = 1:\n{serialized}"
        );
        let roundtrip = migrate_profile_toml(&serialized).unwrap();
        assert_eq!(roundtrip.source_version, 1);
        assert!(!roundtrip.was_legacy_unversioned);
        assert_eq!(roundtrip.profile, migrated.profile);

        // 3. Unknown future schema versions fail closed without silent data loss.
        let future_toml = format!("schema_version = 99\n{legacy}");
        assert!(matches!(
            migrate_profile_toml(&future_toml),
            Err(CoreError::UnsupportedProfileSchemaVersion {
                found: 99,
                max_supported: CURRENT_PROFILE_SCHEMA_VERSION,
            })
        ));
        assert!(matches!(
            GpuProfile::from_toml_str(&future_toml),
            Err(CoreError::UnsupportedProfileSchemaVersion { found: 99, .. })
        ));

        // 4. Schema version 0, negative integers, and non-integers fail closed.
        let zero_toml = format!("schema_version = 0\n{legacy}");
        assert!(matches!(
            migrate_profile_toml(&zero_toml),
            Err(CoreError::UnsupportedProfileSchemaVersion { found: 0, .. })
        ));

        let neg_toml = format!("schema_version = -1\n{legacy}");
        assert!(matches!(
            migrate_profile_toml(&neg_toml),
            Err(CoreError::TomlDeserialize(_))
        ));

        let str_toml = format!("schema_version = \"1\"\n{legacy}");
        assert!(matches!(
            migrate_profile_toml(&str_toml),
            Err(CoreError::TomlDeserialize(_))
        ));
    }
}
