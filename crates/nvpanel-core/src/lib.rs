use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;
use zbus::zvariant::Type;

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
    #[error("curva de ventoinha fora de ordem crescente de temperatura")]
    NonMonotonicFanCurve,
    #[error("velocidade de ventoinha fora da faixa 0..=100: {0}")]
    InvalidFanSpeed(u8),
    #[error(
        "temperatura critica ({critical} C) menor ou igual ao maior ponto da curva ({max_point} C)"
    )]
    InvalidCriticalTemp { critical: u8, max_point: u8 },
    #[error("falha ao serializar perfil TOML: {0}")]
    TomlSerialize(String),
    #[error("falha ao desserializar perfil TOML: {0}")]
    TomlDeserialize(String),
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[repr(u8)]
pub enum CoreMode {
    NvmlOffset = 0,
    NvApiVfCurve = 1,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[repr(u8)]
pub enum FanMode {
    Auto = 0,
    Manual = 1,
    Curve = 2,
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
                    temp_c: 40,
                    speed_percent: 30,
                },
                FanCurvePoint {
                    temp_c: 60,
                    speed_percent: 55,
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

impl FanCurveConfig {
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.points.is_empty() {
            return Err(CoreError::EmptyFanCurve);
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GpuProfile {
    pub name: String,
    pub power_limit_mw: u32,
    pub mem_offset_mhz: i32,
    pub core: CoreTuning,
    pub fan: FanTarget,
    pub fan_curve: FanCurveConfig,
}

impl Default for GpuProfile {
    fn default() -> Self {
        Self {
            name: String::from("default"),
            power_limit_mw: 0,
            mem_offset_mhz: 0,
            core: CoreTuning::default(),
            fan: FanTarget::default(),
            fan_curve: FanCurveConfig::default(),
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
        }
    }

    /// Serializa o perfil em TOML legivel.
    pub fn to_toml_string(&self) -> Result<String, CoreError> {
        toml::to_string_pretty(self).map_err(|err| CoreError::TomlSerialize(err.to_string()))
    }

    /// Desserializa um perfil TOML e valida sua curva de ventoinha antes de retornar.
    pub fn from_toml_str(input: &str) -> Result<Self, CoreError> {
        let profile: Self =
            toml::from_str(input).map_err(|err| CoreError::TomlDeserialize(err.to_string()))?;
        profile.fan_curve.validate()?;
        Ok(profile)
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

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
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
    pub active_profile: String,
    pub active_lease_count: u32,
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
    if output_name.is_empty()
        || output_name.len() > 32
        || !output_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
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
}

impl TimingStandard {
    pub fn as_kscreen_str(&self) -> &'static str {
        match self {
            Self::Reduced => "reduced",
            Self::Full => "full",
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

impl CustomModeRequest {
    pub fn validate(&self) -> Result<(), CoreError> {
        validate_output_name(&self.output_name)?;

        if !(320..=15_360).contains(&self.width) || !(240..=8_640).contains(&self.height) {
            return Err(CoreError::InvalidCustomModeResolution {
                width: self.width,
                height: self.height,
            });
        }

        if !(24_000..=540_000).contains(&self.refresh_mhz) {
            return Err(CoreError::InvalidCustomModeRefresh(self.refresh_mhz));
        }

        Ok(())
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
            let diff = (floor_freq - p.effective_freq_khz) as i32;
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
}
