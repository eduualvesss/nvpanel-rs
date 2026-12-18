//! Implementacao real de `GpuBackend` combinando NVML (`nvml-wrapper`) e
//! `Option<NvApi>` em modo best-effort.

use crate::hw::backend::{FanSnapshot, GpuBackend, GpuLimits, HardwareSnapshot, HwError};
use crate::hw::nvapi::{NvApi, VfCurveReading};
use nvml_wrapper::enum_wrappers::device::{Clock, PerformanceState, TemperatureSensor};
use nvml_wrapper::enums::device::{DeviceArchitecture, FanControlPolicy};
use nvml_wrapper::{Device, Nvml};
use nvpanel_core::GpuTelemetry;
use std::fs;
use std::path::Path;
use tracing::warn;

/// Backend real da GPU integrando NVML (obrigatorio) e NvAPI (best-effort).
pub struct RealGpuBackend {
    nvml: Nvml,
    gpu_index: u32,
    nvapi: Option<NvApi>,
}

impl RealGpuBackend {
    pub fn new(gpu_index: u32) -> Result<Self, HwError> {
        let nvml = Nvml::init().map_err(|err| HwError::Nvml(err.to_string()))?;
        // Valida que o indice existe antes de aceitar o backend.
        let _ = nvml
            .device_by_index(gpu_index)
            .map_err(|err| HwError::Nvml(err.to_string()))?;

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
            nvapi,
        })
    }

    pub fn has_nvapi(&self) -> bool {
        self.nvapi.is_some()
    }

    fn device(&self) -> Result<Device<'_>, HwError> {
        self.nvml
            .device_by_index(self.gpu_index)
            .map_err(|err| HwError::Nvml(err.to_string()))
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
        let pstate = dev.performance_state().map(pstate_to_u8).unwrap_or(u8::MAX);
        let temp_c = dev
            .temperature(TemperatureSensor::Gpu)
            .map_err(|err| HwError::Nvml(err.to_string()))?;
        let power_draw_mw = dev.power_usage().unwrap_or(0);
        let power_limit_mw = dev.power_management_limit().unwrap_or(0);
        let power_default_mw = dev.power_management_limit_default().unwrap_or(0);
        let (power_min_mw, power_max_mw) = match dev.power_management_limit_constraints() {
            Ok(c) => (c.min_limit, c.max_limit),
            Err(_) => (0, 0),
        };
        let core_clock_mhz = dev.clock_info(Clock::Graphics).unwrap_or(0);
        let mem_clock_mhz = dev.clock_info(Clock::Memory).unwrap_or(0);
        let core_offset_mhz = dev.gpc_clock_vf_offset().unwrap_or(0);
        let mem_offset_mhz = dev.mem_clock_vf_offset().unwrap_or(0);

        let num_fans = dev.num_fans().unwrap_or(0);
        let mut fan_speeds_percent = Vec::with_capacity(num_fans as usize);
        for idx in 0..num_fans {
            let speed = dev.fan_speed(idx).unwrap_or(0).min(100) as u8;
            fan_speeds_percent.push(speed);
        }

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
            active_profile: active_profile.to_owned(),
            active_lease_count,
        })
    }

    fn read_limits(&mut self) -> Result<GpuLimits, HwError> {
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

        Ok(GpuLimits {
            power_min_mw: constraints.min_limit,
            power_max_mw: constraints.max_limit,
            power_default_mw,
            fan_count,
            locked_clocks_supported,
        })
    }

    fn read_vf_curve(&mut self) -> Result<VfCurveReading, HwError> {
        let reference_max_clock_khz = self
            .device()
            .ok()
            .and_then(|dev| dev.max_clock_info(Clock::Graphics).ok())
            .map(|mhz| mhz.saturating_mul(1000));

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
        let core_offset_mhz = dev.gpc_clock_vf_offset().unwrap_or(0);
        let mem_offset_mhz = dev.mem_clock_vf_offset().unwrap_or(0);

        let fan_count = dev
            .num_fans()
            .map_err(|err| HwError::Nvml(err.to_string()))?;
        let mut fans = Vec::with_capacity(fan_count as usize);
        for fan_index in 0..fan_count {
            let manual = matches!(
                dev.fan_control_policy(fan_index),
                Ok(FanControlPolicy::Manual)
            );
            let speed_percent = dev.fan_speed(fan_index).unwrap_or(0).min(100) as u8;
            fans.push(FanSnapshot {
                fan_index,
                manual,
                speed_percent,
            });
        }

        Ok(HardwareSnapshot {
            power_limit_mw,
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

    fn restore_snapshot(&mut self, snap: &HardwareSnapshot) -> Result<(), HwError> {
        let mut first_err: Option<HwError> = None;

        if let Err(err) = self.set_power_limit_mw(snap.power_limit_mw) {
            first_err.get_or_insert(err);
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
        if let Err(err) = self.set_core_offset_mhz(0) {
            first_err.get_or_insert(err);
        }
        if let Err(err) = self.set_mem_offset_mhz(0) {
            first_err.get_or_insert(err);
        }
        if let Err(err) = self.set_fan_auto() {
            first_err.get_or_insert(err);
        }
        if limits.locked_clocks_supported {
            if let Ok(mut dev) = self.device() {
                if let Err(err) = dev.reset_gpu_locked_clocks() {
                    first_err.get_or_insert(HwError::Nvml(err.to_string()));
                }
            }
        }

        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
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
}
