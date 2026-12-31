//! Implementacao real de `GpuBackend` combinando NVML (`nvml-wrapper`) e
//! `Option<NvApi>` em modo best-effort.

use crate::hw::backend::{FanSnapshot, GpuBackend, GpuLimits, HardwareSnapshot, HwError};
use crate::hw::nvapi::{NvApi, VfCurveReading};
use nvml_wrapper::enum_wrappers::device::{
    Clock, PerformanceState, TemperatureSensor, TemperatureThreshold,
};
use nvml_wrapper::enums::device::{DeviceArchitecture, FanControlPolicy, GpuLockedClocksSetting};
use nvml_wrapper::error::NvmlError;
use nvml_wrapper::{Device, Nvml};
use nvpanel_core::{FanMode, GpuTelemetry};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use tracing::{debug, info, warn};

fn log_nvml_read<T: Default>(field: &str, res: Result<T, NvmlError>) -> T {
    match res {
        Ok(val) => val,
        Err(NvmlError::NotSupported) => {
            debug!("NVML leitura '{field}' nao suportada nesta GPU");
            T::default()
        }
        Err(err) => {
            warn!("NVML falha ao ler '{field}': {err}");
            T::default()
        }
    }
}

/// Faixa sanitaria absoluta (em C) aceita para o baseline persistido de `stock_temp_limit_c`.
pub const STOCK_TEMP_LIMIT_MIN_C: u32 = 40;
pub const STOCK_TEMP_LIMIT_MAX_C: u32 = 110;

/// Valida um candidato a baseline termico stock contra a faixa sanitaria absoluta
/// (`40..=110` C) e a faixa suportada pela VBIOS (`min_c..=max_c`).
pub fn validate_stock_temp_limit_c(candidate_c: u32, min_c: u32, max_c: u32) -> Option<u32> {
    if min_c == 0 || max_c == 0 || min_c > max_c {
        return None;
    }
    ((STOCK_TEMP_LIMIT_MIN_C..=STOCK_TEMP_LIMIT_MAX_C).contains(&candidate_c)
        && (min_c..=max_c).contains(&candidate_c))
    .then_some(candidate_c)
}

/// Atualiza o cache em memoria do baseline termico stock antes de qualquer mutacao
/// de hardware. Em falha temporaria de leitura da faixa (`min_c == 0 || max_c == 0`),
/// preserva o candidato ja cacheado para revalidacao posterior.
pub fn capture_stock_temp_limit_baseline(
    current_cached: Option<u32>,
    acoustic_curr: u32,
    min_c: u32,
    max_c: u32,
) -> Option<u32> {
    if min_c == 0 || max_c == 0 || min_c > max_c {
        return current_cached;
    }
    if let Some(cached) = current_cached {
        if validate_stock_temp_limit_c(cached, min_c, max_c).is_some() {
            return Some(cached);
        }
    }
    validate_stock_temp_limit_c(acoustic_curr, min_c, max_c)
}

/// Indica se `restore_snapshot` precisa executar escrita termica no hardware.
/// Evita escrita desnecessaria ou erro quando o snapshot nao contem limite (`0`)
/// ou quando o valor atual da GPU ja coincide com o valor salvo no snapshot.
pub fn should_restore_temp_limit(
    current_temp_limit_c: Option<u32>,
    snapshot_temp_limit_c: u32,
) -> bool {
    if snapshot_temp_limit_c == 0 {
        return false;
    }
    current_temp_limit_c != Some(snapshot_temp_limit_c)
}

/// Resolve o `default_temp_limit_c` do backend combinando o baseline persistido
/// em disco com o valor atual e a faixa reportada pela VBIOS (`AcousticMin..=AcousticMax`).
pub fn resolve_default_temp_limit_c(
    persisted: Option<u32>,
    acoustic_curr: u32,
    min_c: u32,
    max_c: u32,
) -> u32 {
    if min_c == 0 || max_c == 0 || min_c > max_c {
        return 0;
    }
    if let Some(v) = persisted {
        if validate_stock_temp_limit_c(v, min_c, max_c).is_some() {
            return v;
        }
    }
    acoustic_curr
}

/// Backend real da GPU integrando NVML (obrigatorio) e NvAPI (best-effort).
pub struct RealGpuBackend {
    nvml: Nvml,
    gpu_index: u32,
    gpu_identity: Option<String>,
    nvapi: Option<NvApi>,
    persisted_stock_temp_limit_c: Option<u32>,
    locked_max_clock_mhz: u32,
}

impl RealGpuBackend {
    pub fn new(gpu_index: u32, persisted_stock_temp_limit_c: Option<u32>) -> Result<Self, HwError> {
        let nvml = Nvml::init().map_err(|err| HwError::Nvml(err.to_string()))?;
        // Valida que o indice existe e captura identidade + baseline termico
        // em memoria antes de qualquer mutacao de hardware.
        let (gpu_identity, cached_stock_temp_limit_c) = {
            let dev = nvml
                .device_by_index(gpu_index)
                .map_err(|err| HwError::Nvml(err.to_string()))?;
            let id = Self::read_gpu_identity(&dev);
            let (temp_min_c, temp_max_c) = Self::read_temp_limit_range(&dev);
            let acoustic_curr = log_nvml_read(
                "temperature_threshold(AcousticCurr)",
                dev.temperature_threshold(TemperatureThreshold::AcousticCurr),
            );
            let cached = capture_stock_temp_limit_baseline(
                persisted_stock_temp_limit_c,
                acoustic_curr,
                temp_min_c,
                temp_max_c,
            );
            (id, cached)
        };
        let nvapi = match NvApi::new() {
            Ok(api) => Some(api),
            Err(err) => {
                warn!("NvAPI indisponivel (continuando apenas com NVML): {err}");
                None
            }
        };

        Ok(Self {
            nvml,
            gpu_index,
            gpu_identity,
            nvapi,
            persisted_stock_temp_limit_c: cached_stock_temp_limit_c,
            locked_max_clock_mhz: 0,
        })
    }

    pub fn gpu_identity(&self) -> Option<&str> {
        self.gpu_identity.as_deref()
    }

    /// Aplica no cache em memoria um baseline termico persistido associado a
    /// identidade da GPU atual. Se a faixa da VBIOS estiver temporariamente
    /// indisponivel (`0..=0`), preserva o candidato para revalidacao posterior.
    pub fn apply_persisted_stock_temp_limit_c(&mut self, persisted_c: u32) -> bool {
        if !(STOCK_TEMP_LIMIT_MIN_C..=STOCK_TEMP_LIMIT_MAX_C).contains(&persisted_c) {
            return false;
        }
        let range = self
            .device()
            .ok()
            .map(|dev| Self::read_temp_limit_range(&dev))
            .unwrap_or((0, 0));
        match range {
            (0, _) | (_, 0) => {
                self.persisted_stock_temp_limit_c = Some(persisted_c);
                true
            }
            (min_c, max_c) => {
                if validate_stock_temp_limit_c(persisted_c, min_c, max_c).is_some() {
                    self.persisted_stock_temp_limit_c = Some(persisted_c);
                    true
                } else {
                    false
                }
            }
        }
    }

    fn read_gpu_identity(dev: &Device<'_>) -> Option<String> {
        match dev.uuid() {
            Ok(uuid) => {
                let trimmed = uuid.trim();
                if !trimmed.is_empty() && !trimmed.chars().any(char::is_control) {
                    return Some(trimmed.to_owned());
                }
            }
            Err(err) => {
                warn!("NVML falha ao ler 'uuid' da GPU; tentando pci_info: {err}");
            }
        }
        match dev.pci_info() {
            Ok(pci) => {
                let bus_id = pci.bus_id.trim();
                if !bus_id.is_empty() && !bus_id.chars().any(char::is_control) {
                    let name = dev.name().unwrap_or_default();
                    let name_trimmed = name.trim();
                    if name_trimmed.is_empty() || name_trimmed.chars().any(char::is_control) {
                        return Some(format!("pci:{bus_id}"));
                    }
                    return Some(format!("pci:{bus_id}|{name_trimmed}"));
                }
            }
            Err(err) => {
                warn!("NVML falha ao ler 'pci_info' para identidade da GPU: {err}");
            }
        }
        None
    }

    fn read_temp_limit_range(dev: &Device<'_>) -> (u32, u32) {
        let min_c = match dev.temperature_threshold(TemperatureThreshold::AcousticMin) {
            Ok(v) => v,
            Err(NvmlError::NotSupported) => 0,
            Err(err) => {
                warn!("NVML falha ao ler 'temperature_threshold(AcousticMin)': {err}");
                0
            }
        };
        let max_c = match dev.temperature_threshold(TemperatureThreshold::AcousticMax) {
            Ok(v) => v,
            Err(NvmlError::NotSupported) => 0,
            Err(err) => {
                warn!("NVML falha ao ler 'temperature_threshold(AcousticMax)': {err}");
                0
            }
        };
        if min_c > 0 && max_c >= min_c {
            (min_c, max_c)
        } else {
            (0, 0)
        }
    }

    pub fn has_nvapi(&self) -> bool {
        self.nvapi.is_some()
    }

    fn device(&self) -> Result<Device<'_>, HwError> {
        self.nvml
            .device_by_index(self.gpu_index)
            .map_err(|err| HwError::Nvml(err.to_string()))
    }

    fn read_reference_max_clock_khz(&self) -> Option<u32> {
        let dev = match self.device() {
            Ok(dev) => dev,
            Err(err) => {
                warn!("NVML falha ao obter device para referencia de clock V/F: {err}");
                return None;
            }
        };
        match dev.max_clock_info(Clock::Graphics) {
            Ok(mhz) => Some(mhz.saturating_mul(1000)),
            Err(err) => {
                warn!("NVML falha ao ler max_clock_info(Graphics) para referencia V/F: {err}");
                None
            }
        }
    }
}

/// Le um parametro booleano de sysfs (ex.: `/sys/module/nvidia_drm/parameters/modeset`),
/// aceitando `"Y"`, `"1"` e `"true"` (case-insensitive) sem entrar em panic em erro de I/O.
pub fn read_sysfs_bool(path: &Path) -> bool {
    match fs::read_to_string(path) {
        Ok(content) => matches!(
            content.trim().to_ascii_lowercase().as_str(),
            "y" | "1" | "true"
        ),
        Err(_) => false,
    }
}

fn pstate_to_u8(pstate: PerformanceState) -> u8 {
    match pstate {
        PerformanceState::Zero => 0,
        PerformanceState::One => 1,
        PerformanceState::Two => 2,
        PerformanceState::Three => 3,
        PerformanceState::Four => 4,
        PerformanceState::Five => 5,
        PerformanceState::Six => 6,
        PerformanceState::Seven => 7,
        PerformanceState::Eight => 8,
        PerformanceState::Nine => 9,
        PerformanceState::Ten => 10,
        PerformanceState::Eleven => 11,
        PerformanceState::Twelve => 12,
        PerformanceState::Thirteen => 13,
        PerformanceState::Fourteen => 14,
        PerformanceState::Fifteen => 15,
        PerformanceState::Unknown => u8::MAX,
    }
}

fn arch_supports_locked_clocks(arch: DeviceArchitecture) -> bool {
    matches!(
        arch,
        DeviceArchitecture::Volta
            | DeviceArchitecture::Turing
            | DeviceArchitecture::Ampere
            | DeviceArchitecture::Ada
            | DeviceArchitecture::Hopper
            | DeviceArchitecture::Blackwell
    )
}

impl GpuBackend for RealGpuBackend {
    fn read_telemetry(
        &mut self,
        active_profile: &str,
        active_lease_count: u32,
    ) -> Result<GpuTelemetry, HwError> {
        let dev = self.device()?;

        let name = dev.name().map_err(|err| HwError::Nvml(err.to_string()))?;
        let pci = dev
            .pci_info()
            .map_err(|err| HwError::Nvml(err.to_string()))?;
        let driver_version = self
            .nvml
            .sys_driver_version()
            .map_err(|err| HwError::Nvml(err.to_string()))?;
        let pstate = match dev.performance_state() {
            Ok(p) => pstate_to_u8(p),
            Err(err) => {
                warn!("NVML falha ao ler 'performance_state': {err}");
                u8::MAX
            }
        };
        let temp_c = dev
            .temperature(TemperatureSensor::Gpu)
            .map_err(|err| HwError::Nvml(err.to_string()))?;
        let power_draw_mw = log_nvml_read("power_usage", dev.power_usage());
        let power_limit_mw = log_nvml_read("power_management_limit", dev.power_management_limit());
        let power_default_mw = log_nvml_read(
            "power_management_limit_default",
            dev.power_management_limit_default(),
        );
        let (power_min_mw, power_max_mw) = match dev.power_management_limit_constraints() {
            Ok(c) => (c.min_limit, c.max_limit),
            Err(err) => {
                warn!("NVML falha ao ler 'power_management_limit_constraints': {err}");
                (0, 0)
            }
        };
        let core_clock_mhz = log_nvml_read("clock_info(Graphics)", dev.clock_info(Clock::Graphics));
        let mem_clock_mhz = log_nvml_read("clock_info(Memory)", dev.clock_info(Clock::Memory));
        let core_offset_mhz = log_nvml_read("gpc_clock_vf_offset", dev.gpc_clock_vf_offset());
        let mem_offset_mhz = log_nvml_read("mem_clock_vf_offset", dev.mem_clock_vf_offset());

        let (vram_used_mb, vram_total_mb) = match dev.memory_info() {
            Ok(info) => (info.used / (1024 * 1024), info.total / (1024 * 1024)),
            Err(err) => {
                warn!("NVML falha ao ler 'memory_info': {err}");
                (0, 0)
            }
        };
        let temp_limit_c = log_nvml_read(
            "temperature_threshold(AcousticCurr)",
            dev.temperature_threshold(TemperatureThreshold::AcousticCurr),
        );
        let (temp_min_limit_c, temp_max_limit_c) = Self::read_temp_limit_range(&dev);
        let default_temp_limit_c = resolve_default_temp_limit_c(
            self.persisted_stock_temp_limit_c,
            temp_limit_c,
            temp_min_limit_c,
            temp_max_limit_c,
        );

        let num_fans = log_nvml_read("num_fans", dev.num_fans());
        let mut fan_speeds_percent = Vec::with_capacity(num_fans as usize);
        let mut fan_rpm = Vec::with_capacity(num_fans as usize);
        let mut fan_control_policy = FanMode::Auto;
        for idx in 0..num_fans {
            let speed = log_nvml_read("fan_speed", dev.fan_speed(idx)).min(100) as u8;
            fan_speeds_percent.push(speed);
            let rpm = log_nvml_read("fan_speed_rpm", dev.fan_speed_rpm(idx));
            fan_rpm.push(rpm);
            if idx == 0 {
                fan_control_policy = match dev.fan_control_policy(idx) {
                    Ok(FanControlPolicy::Manual) => FanMode::Manual,
                    Ok(FanControlPolicy::TemperatureContinousSw) => FanMode::Auto,
                    Err(NvmlError::NotSupported) => FanMode::Auto,
                    Err(err) => {
                        warn!("NVML falha ao ler 'fan_control_policy(0)': {err}");
                        FanMode::Auto
                    }
                };
            }
        }

        let (fan_min_speed_percent, fan_max_speed_percent) = match dev.min_max_fan_speed() {
            Ok((min_s, max_s)) => (
                u8::try_from(min_s).unwrap_or(0).min(100),
                u8::try_from(max_s).unwrap_or(100).min(100),
            ),
            Err(NvmlError::NotSupported) => (0, 100),
            Err(err) => {
                warn!("NVML falha ao ler 'min_max_fan_speed': {err}");
                (0, 100)
            }
        };

        Ok(GpuTelemetry {
            gpu_index: self.gpu_index,
            name,
            pci_bus_id: pci.bus_id,
            driver_version,
            pstate,
            temp_c,
            power_draw_mw,
            power_limit_mw,
            power_min_mw,
            power_max_mw,
            power_default_mw,
            core_clock_mhz,
            mem_clock_mhz,
            core_offset_mhz,
            mem_offset_mhz,
            fan_speeds_percent,
            fan_control_policy,
            fan_rpm,
            fan_min_speed_percent,
            fan_max_speed_percent,
            fan_target_speed_percent: 0,
            fan_update_interval_ms: nvpanel_core::DEFAULT_FAN_UPDATE_INTERVAL_MS,
            active_fan_curve: nvpanel_core::FanCurveConfig::default(),
            temp_limit_c,
            default_temp_limit_c,
            temp_min_limit_c,
            temp_max_limit_c,
            vram_used_mb,
            vram_total_mb,
            active_profile: active_profile.to_owned(),
            active_lease_count,
        })
    }

    fn read_limits(&mut self) -> Result<GpuLimits, HwError> {
        let (
            constraints,
            power_default_mw,
            fan_count,
            locked_clocks_supported,
            fan_min_speed_percent,
            fan_max_speed_percent,
            temp_min_c,
            temp_max_c,
            acoustic_curr,
        ) = {
            let dev = self.device()?;
            let constraints = dev
                .power_management_limit_constraints()
                .map_err(|err| HwError::Nvml(err.to_string()))?;
            let power_default_mw = dev
                .power_management_limit_default()
                .map_err(|err| HwError::Nvml(err.to_string()))?;
            let fan_count = dev.num_fans().unwrap_or(0);
            let locked_clocks_supported = dev
                .architecture()
                .map(arch_supports_locked_clocks)
                .unwrap_or(false);

            let (fan_min_speed_percent, fan_max_speed_percent) = match dev.min_max_fan_speed() {
                Ok((min_s, max_s)) => (
                    u8::try_from(min_s).unwrap_or(0).min(100),
                    u8::try_from(max_s).unwrap_or(100).min(100),
                ),
                Err(NvmlError::NotSupported) => (0, 100),
                Err(err) => {
                    warn!("NVML falha ao ler 'min_max_fan_speed' em read_limits: {err}");
                    (0, 100)
                }
            };

            let (temp_min_c, temp_max_c) = Self::read_temp_limit_range(&dev);
            let acoustic_curr = log_nvml_read(
                "temperature_threshold(AcousticCurr)",
                dev.temperature_threshold(TemperatureThreshold::AcousticCurr),
            );
            (
                constraints,
                power_default_mw,
                fan_count,
                locked_clocks_supported,
                fan_min_speed_percent,
                fan_max_speed_percent,
                temp_min_c,
                temp_max_c,
                acoustic_curr,
            )
        };
        self.persisted_stock_temp_limit_c = capture_stock_temp_limit_baseline(
            self.persisted_stock_temp_limit_c,
            acoustic_curr,
            temp_min_c,
            temp_max_c,
        );
        let temp_default_c = resolve_default_temp_limit_c(
            self.persisted_stock_temp_limit_c,
            acoustic_curr,
            temp_min_c,
            temp_max_c,
        );

        Ok(GpuLimits {
            power_min_mw: constraints.min_limit,
            power_max_mw: constraints.max_limit,
            power_default_mw,
            temp_min_c,
            temp_max_c,
            temp_default_c,
            fan_count,
            fan_min_speed_percent,
            fan_max_speed_percent,
            locked_clocks_supported,
        })
    }

    fn read_vf_curve(&mut self) -> Result<VfCurveReading, HwError> {
        let reference_max_clock_khz = self.read_reference_max_clock_khz();

        let nvapi = self.nvapi.as_ref().ok_or(HwError::NvApiUnavailable)?;
        nvapi
            .read_vf_curve_with_reference(self.gpu_index as usize, reference_max_clock_khz)
            .map_err(HwError::from)
    }

    fn snapshot(&mut self) -> Result<HardwareSnapshot, HwError> {
        let dev = self.device()?;
        let power_limit_mw = dev
            .power_management_limit()
            .map_err(|err| HwError::Nvml(err.to_string()))?;
        let core_offset_mhz =
            log_nvml_read("snapshot.gpc_clock_vf_offset", dev.gpc_clock_vf_offset());
        let mem_offset_mhz =
            log_nvml_read("snapshot.mem_clock_vf_offset", dev.mem_clock_vf_offset());
        let temp_limit_c = log_nvml_read(
            "snapshot.temperature_threshold(AcousticCurr)",
            dev.temperature_threshold(TemperatureThreshold::AcousticCurr),
        );

        let fan_count = dev
            .num_fans()
            .map_err(|err| HwError::Nvml(err.to_string()))?;
        let mut fans = Vec::with_capacity(fan_count as usize);
        for fan_index in 0..fan_count {
            let manual = match dev.fan_control_policy(fan_index) {
                Ok(FanControlPolicy::Manual) => true,
                Ok(FanControlPolicy::TemperatureContinousSw) => false,
                Err(NvmlError::NotSupported) => false,
                Err(err) => {
                    warn!("NVML snapshot falha ao ler fan_control_policy({fan_index}): {err}");
                    false
                }
            };
            let speed_percent =
                log_nvml_read("snapshot.fan_speed", dev.fan_speed(fan_index)).min(100) as u8;
            fans.push(FanSnapshot {
                fan_index,
                manual,
                speed_percent,
            });
        }

        Ok(HardwareSnapshot {
            power_limit_mw,
            temp_limit_c,
            core_offset_mhz,
            mem_offset_mhz,
            fans,
        })
    }

    fn set_power_limit_mw(&mut self, mw: u32) -> Result<(), HwError> {
        let mut dev = self.device()?;
        dev.set_power_management_limit(mw)
            .map_err(|err| HwError::Nvml(err.to_string()))
    }

    fn set_temp_limit_c(&mut self, temp_c: u32) -> Result<(), HwError> {
        let target = i32::try_from(temp_c)
            .map_err(|_| HwError::Nvml(format!("temp_limit_c fora da faixa i32: {temp_c}")))?;
        let dev = self.device()?;
        let (min_c, max_c) = Self::read_temp_limit_range(&dev);
        if min_c == 0 || max_c == 0 {
            return Err(HwError::TempLimitUnsupported);
        }
        if temp_c < min_c || temp_c > max_c {
            return Err(HwError::TempLimitOutOfRange {
                requested_c: temp_c,
                min_c,
                max_c,
            });
        }
        dev.set_temperature_threshold(TemperatureThreshold::AcousticCurr, target)
            .map_err(|err| match err {
                NvmlError::NotSupported => HwError::TempLimitUnsupported,
                other => HwError::Nvml(other.to_string()),
            })
    }

    fn set_core_offset_mhz(&mut self, mhz: i32) -> Result<(), HwError> {
        let dev = self.device()?;
        dev.set_gpc_clock_vf_offset(mhz)
            .map_err(|err| HwError::Nvml(err.to_string()))
    }

    fn set_mem_offset_mhz(&mut self, mhz: i32) -> Result<(), HwError> {
        // Decisao da Fase 0: `mem_offset_mhz` e repassado diretamente a NVML sem
        // multiplicar/dividir (preservando simetria `get == set`).
        let dev = self.device()?;
        dev.set_mem_clock_vf_offset(mhz)
            .map_err(|err| HwError::Nvml(err.to_string()))
    }

    fn set_fan_manual(&mut self, speed_percent: u8) -> Result<(), HwError> {
        if speed_percent > 100 {
            return Err(HwError::InvalidFanSpeed(speed_percent));
        }

        let mut dev = self.device()?;
        let fan_count = dev
            .num_fans()
            .map_err(|err| HwError::Nvml(err.to_string()))?;
        for fan_index in 0..fan_count {
            dev.set_fan_speed(fan_index, u32::from(speed_percent))
                .map_err(|err| HwError::Nvml(err.to_string()))?;
        }
        Ok(())
    }

    fn set_fan_auto(&mut self) -> Result<(), HwError> {
        let mut dev = self.device()?;
        let fan_count = dev
            .num_fans()
            .map_err(|err| HwError::Nvml(err.to_string()))?;
        for fan_index in 0..fan_count {
            dev.set_default_fan_speed(fan_index)
                .map_err(|err| HwError::Nvml(err.to_string()))?;
        }
        Ok(())
    }

    fn apply_vf_point_offsets(
        &mut self,
        point_offsets_khz: &BTreeMap<u8, i32>,
    ) -> Result<(), HwError> {
        if !crate::hw::nvapi::VF_WRITE_VALIDATED {
            return Err(HwError::VfWriteNotValidated);
        }
        let reference_max_clock_khz = self.read_reference_max_clock_khz();
        let nvapi = self.nvapi.as_ref().ok_or(HwError::NvApiUnavailable)?;
        nvapi
            .apply_vf_point_offsets(
                self.gpu_index as usize,
                point_offsets_khz,
                reference_max_clock_khz,
            )
            .map_err(HwError::from)
    }

    fn reset_vf_point_offsets(&mut self) -> Result<(), HwError> {
        if !crate::hw::nvapi::VF_WRITE_VALIDATED {
            return Ok(());
        }
        if let Some(nvapi) = &self.nvapi {
            nvapi
                .reset_vf_point_offsets(self.gpu_index as usize)
                .map_err(HwError::from)?;
        }
        Ok(())
    }

    fn locked_max_clock_mhz(&self) -> u32 {
        self.locked_max_clock_mhz
    }

    fn set_locked_max_clock_mhz(&mut self, max_clock_mhz: u32) -> Result<(), HwError> {
        let mut dev = self.device()?;
        match dev.set_gpu_locked_clocks(GpuLockedClocksSetting::Numeric {
            min_clock_mhz: 0,
            max_clock_mhz,
        }) {
            Ok(()) => {
                self.locked_max_clock_mhz = max_clock_mhz;
                Ok(())
            }
            Err(NvmlError::NotSupported) => Err(HwError::LockedClocksUnsupported),
            Err(err) => Err(HwError::Nvml(err.to_string())),
        }
    }

    fn reset_locked_clocks(&mut self) -> Result<(), HwError> {
        let mut dev = self.device()?;
        match dev.reset_gpu_locked_clocks() {
            Ok(()) => {
                self.locked_max_clock_mhz = 0;
                Ok(())
            }
            Err(NvmlError::NotSupported) => {
                self.locked_max_clock_mhz = 0;
                Ok(())
            }
            Err(err) => Err(HwError::Nvml(err.to_string())),
        }
    }

    fn restore_snapshot(&mut self, snap: &HardwareSnapshot) -> Result<(), HwError> {
        let mut first_err: Option<HwError> = None;

        if let Err(err) = self.set_power_limit_mw(snap.power_limit_mw) {
            first_err.get_or_insert(err);
        }
        if snap.temp_limit_c > 0 {
            let current_temp = self.device().ok().and_then(|dev| {
                match dev.temperature_threshold(TemperatureThreshold::AcousticCurr) {
                    Ok(v) => Some(v),
                    Err(NvmlError::NotSupported) => None,
                    Err(err) => {
                        warn!("NVML restore_snapshot falha ao ler AcousticCurr: {err}");
                        None
                    }
                }
            });
            if should_restore_temp_limit(current_temp, snap.temp_limit_c) {
                if let Err(err) = self.set_temp_limit_c(snap.temp_limit_c) {
                    first_err.get_or_insert(err);
                }
            }
        }
        if let Err(err) = self.set_core_offset_mhz(snap.core_offset_mhz) {
            first_err.get_or_insert(err);
        }
        if let Err(err) = self.set_mem_offset_mhz(snap.mem_offset_mhz) {
            first_err.get_or_insert(err);
        }

        match self.device() {
            Ok(mut dev) => {
                for fan in &snap.fans {
                    let res = if fan.manual {
                        dev.set_fan_speed(fan.fan_index, u32::from(fan.speed_percent))
                    } else {
                        dev.set_default_fan_speed(fan.fan_index)
                    };
                    if let Err(err) = res {
                        first_err.get_or_insert(HwError::Nvml(err.to_string()));
                    }
                }
            }
            Err(err) => {
                first_err.get_or_insert(err);
            }
        }

        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn reset_to_stock(&mut self) -> Result<(), HwError> {
        let limits = self.read_limits()?;
        let mut first_err: Option<HwError> = None;

        if let Err(err) = self.set_power_limit_mw(limits.power_default_mw) {
            first_err.get_or_insert(err);
        }
        if limits.temp_default_c > 0 && limits.temp_max_c > 0 {
            if let Err(err) = self.set_temp_limit_c(limits.temp_default_c) {
                if !matches!(err, HwError::TempLimitUnsupported) {
                    first_err.get_or_insert(err);
                }
            }
        }
        if let Err(err) = self.set_core_offset_mhz(0) {
            first_err.get_or_insert(err);
        }
        if let Err(err) = self.set_mem_offset_mhz(0) {
            first_err.get_or_insert(err);
        }
        if let Err(err) = self.set_fan_auto() {
            first_err.get_or_insert(err);
        }
        let mut vf_verified_points: Option<usize> = None;
        if crate::hw::nvapi::VF_WRITE_VALIDATED {
            if self.nvapi.is_none() {
                warn!(
                    "NvAPI indisponivel durante reset_to_stock; offsets da curva V/F nao puderam ser verificados/zerados"
                );
            } else {
                match verify_vf_reset_with_retry(
                    self,
                    GpuBackend::reset_vf_point_offsets,
                    |backend| backend.read_vf_curve(),
                ) {
                    Ok(points) => vf_verified_points = points,
                    Err(err) => {
                        first_err.get_or_insert(err);
                    }
                }
            }
        }
        if limits.locked_clocks_supported {
            if let Ok(mut dev) = self.device() {
                if let Err(err) = dev.reset_gpu_locked_clocks() {
                    first_err.get_or_insert(HwError::Nvml(err.to_string()));
                } else {
                    self.locked_max_clock_mhz = 0;
                }
            }
        }

        match first_err {
            Some(err) => Err(err),
            None => {
                if let Some(vf_points) = vf_verified_points {
                    info!(
                        power_default_mw = limits.power_default_mw,
                        vf_points, "reset_to_stock verificado (power/core/mem/fan/VF em stock)"
                    );
                }
                Ok(())
            }
        }
    }
}

fn verify_vf_reset_with_retry<C, FReset, FRead>(
    ctx: &mut C,
    mut reset_fn: FReset,
    mut read_fn: FRead,
) -> Result<Option<usize>, HwError>
where
    FReset: FnMut(&mut C) -> Result<(), HwError>,
    FRead: FnMut(&mut C) -> Result<VfCurveReading, HwError>,
{
    reset_fn(ctx)?;
    match read_fn(ctx) {
        Ok(reading) => {
            let nonzero = reading.points.iter().filter(|p| p.offset_khz != 0).count();
            if nonzero == 0 {
                return Ok(Some(reading.points.len()));
            }
            warn!(
                nonzero_vf_points = nonzero,
                "offsets V/F nao-zero persistiram apos reset_vf_point_offsets; tentando novamente"
            );
            reset_fn(ctx)?;
            match read_fn(ctx) {
                Ok(retry_reading) => {
                    let remaining = retry_reading
                        .points
                        .iter()
                        .filter(|p| p.offset_khz != 0)
                        .count();
                    if remaining > 0 {
                        Err(HwError::Nvml(format!(
                            "reset V/F incompleto: {remaining} ponto(s) ainda com offset != 0"
                        )))
                    } else {
                        Ok(Some(retry_reading.points.len()))
                    }
                }
                Err(err) => {
                    warn!("nao foi possivel verificar readback V/F apos retry do reset: {err}");
                    Ok(None)
                }
            }
        }
        Err(err) => {
            warn!("nao foi possivel verificar readback V/F apos reset_to_stock: {err}");
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_file(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "nvpanel_sysfs_{label}_{}_{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn read_sysfs_bool_parses_truthy_falsy_and_missing_files() {
        let path = unique_temp_file("modeset");

        for val in ["Y\n", "y", "1\n", "true", "TRUE\n"] {
            fs::write(&path, val).unwrap();
            assert!(read_sysfs_bool(&path), "esperado true para {val:?}");
        }

        for val in ["N\n", "0", "false", "", "yes"] {
            fs::write(&path, val).unwrap();
            assert!(!read_sysfs_bool(&path), "esperado false para {val:?}");
        }

        fs::remove_file(&path).unwrap();
        assert!(!read_sysfs_bool(&path));
    }

    #[test]
    fn resolve_default_temp_limit_c_validates_persisted_range_and_fallbacks() {
        // Baseline persistido valido dentro de 40..=110 e min..=max prevalece sobre acoustic_curr
        assert_eq!(resolve_default_temp_limit_c(Some(83), 87, 60, 92), 83);
        assert_eq!(resolve_default_temp_limit_c(Some(60), 87, 60, 92), 60);
        assert_eq!(resolve_default_temp_limit_c(Some(92), 87, 60, 92), 92);

        // Persistido fora da faixa da VBIOS (< min ou > max) faz fallback para acoustic_curr
        assert_eq!(resolve_default_temp_limit_c(Some(59), 85, 60, 92), 85);
        assert_eq!(resolve_default_temp_limit_c(Some(93), 85, 60, 92), 85);

        // Persistido fora da faixa sanitaria absoluta (< 40 ou > 110) faz fallback para acoustic_curr
        assert_eq!(resolve_default_temp_limit_c(Some(39), 83, 30, 92), 83);
        assert_eq!(resolve_default_temp_limit_c(Some(111), 83, 60, 120), 83);

        // Persistido ausente faz fallback para acoustic_curr
        assert_eq!(resolve_default_temp_limit_c(None, 83, 60, 92), 83);

        // GPU sem suporte ou faixa invalida (min == 0, max == 0 ou min > max) retorna 0
        assert_eq!(resolve_default_temp_limit_c(Some(83), 83, 0, 92), 0);
        assert_eq!(resolve_default_temp_limit_c(Some(83), 83, 60, 0), 0);
        assert_eq!(resolve_default_temp_limit_c(Some(83), 83, 0, 0), 0);
        assert_eq!(resolve_default_temp_limit_c(Some(83), 83, 95, 60), 0);

        // A temporary range-read failure does not consume the persisted candidate;
        // it is validated again once the range becomes available.
        assert_eq!(resolve_default_temp_limit_c(Some(83), 83, 0, 0), 0);
        assert_eq!(resolve_default_temp_limit_c(Some(83), 87, 60, 92), 83);
    }

    #[test]
    fn capture_stock_temp_limit_baseline_caches_and_preserves_across_states() {
        // Sem valor persistido: captura acoustic_curr valido no backend em memoria
        assert_eq!(
            capture_stock_temp_limit_baseline(None, 83, 60, 92),
            Some(83)
        );
        // Com valor valido ja cacheado: preserva mesmo se acoustic_curr mudar depois
        assert_eq!(
            capture_stock_temp_limit_baseline(Some(83), 70, 60, 92),
            Some(83)
        );
        // Valor persistido invalido e substituido por acoustic_curr valido
        assert_eq!(
            capture_stock_temp_limit_baseline(Some(99), 83, 60, 92),
            Some(83)
        );
        assert_eq!(
            capture_stock_temp_limit_baseline(Some(35), 83, 30, 92),
            Some(83)
        );
        // Falha temporaria de leitura da faixa preserva cache existente (ou None)
        assert_eq!(
            capture_stock_temp_limit_baseline(Some(83), 70, 0, 0),
            Some(83)
        );
        assert_eq!(capture_stock_temp_limit_baseline(None, 83, 0, 0), None);
        // Sem suporte (acoustic_curr == 0) permanece None
        assert_eq!(capture_stock_temp_limit_baseline(None, 0, 60, 92), None);
    }

    #[test]
    fn should_restore_temp_limit_skips_zero_and_unchanged_values() {
        assert!(!should_restore_temp_limit(Some(83), 0));
        assert!(!should_restore_temp_limit(None, 0));
        assert!(!should_restore_temp_limit(Some(83), 83));
        assert!(should_restore_temp_limit(Some(75), 83));
        assert!(should_restore_temp_limit(None, 83));
    }

    #[test]
    fn verify_vf_reset_with_retry_covers_clean_retry_success_and_persistent_failure() {
        let mk_reading = |offset_khz: i32| VfCurveReading {
            points: vec![nvpanel_core::VfPoint {
                index: 10,
                voltage_uv: 900_000,
                base_freq_khz: 1_800_000,
                effective_freq_khz: (1_800_000i64 + i64::from(offset_khz)) as u32,
                offset_khz,
            }],
            clock_domain_divisor: 2,
        };

        // 1) Ja zerado na primeira leitura -> 1 reset, 1 leitura, Ok(Some(1))
        let mut resets = 0;
        let out = verify_vf_reset_with_retry(
            &mut (),
            |_| {
                resets += 1;
                Ok(())
            },
            |_| Ok(mk_reading(0)),
        )
        .unwrap();
        assert_eq!(resets, 1);
        assert_eq!(out, Some(1));

        // 2) Primeiro readback encontra offset != 0; retry zera com sucesso -> 2 resets, Ok(Some(1))
        let mut resets = 0;
        let mut reads = 0;
        let out = verify_vf_reset_with_retry(
            &mut (),
            |_| {
                resets += 1;
                Ok(())
            },
            |_| {
                reads += 1;
                Ok(mk_reading(if reads == 1 { 50_000 } else { 0 }))
            },
        )
        .unwrap();
        assert_eq!(resets, 2);
        assert_eq!(reads, 2);
        assert_eq!(out, Some(1));

        // 3) Offset persiste mesmo apos retry -> retorna erro explicito
        let mut resets = 0;
        let err = verify_vf_reset_with_retry(
            &mut (),
            |_| {
                resets += 1;
                Ok(())
            },
            |_| Ok(mk_reading(25_000)),
        )
        .unwrap_err();
        assert_eq!(resets, 2);
        assert!(err.to_string().contains("reset V/F incompleto"));

        // 4) Falha de leitura de readback nao mascarada como "verificado" -> Ok(None)
        let out = verify_vf_reset_with_retry(
            &mut (),
            |_| Ok(()),
            |_| Err(HwError::Nvml(String::from("readback unavailable"))),
        )
        .unwrap();
        assert_eq!(out, None);
    }
}
