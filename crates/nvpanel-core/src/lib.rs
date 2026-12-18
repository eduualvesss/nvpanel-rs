use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;
use zbus::zvariant::Type;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("curva de ventoinha vazia")]
    EmptyFanCurve,
    #[error("curva de ventoinha fora de ordem crescente de temperatura")]
    NonMonotonicFanCurve,
    #[error("velocidade de ventoinha fora da faixa 0..=100: {0}")]
    InvalidFanSpeed(u8),
    #[error("temperatura critica ({critical} C) menor que o maior ponto da curva ({max_point} C)")]
    InvalidCriticalTemp { critical: u8, max_point: u8 },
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
                FanCurvePoint { temp_c: 40, speed_percent: 30 },
                FanCurvePoint { temp_c: 60, speed_percent: 55 },
                FanCurvePoint { temp_c: 75, speed_percent: 80 },
                FanCurvePoint { temp_c: 82, speed_percent: 100 },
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

        if self.critical_temp_c < prev_temp {
            return Err(CoreError::InvalidCriticalTemp {
                critical: self.critical_temp_c,
                max_point: prev_temp,
            });
        }

        Ok(())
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct VfPoint {
    pub index: u8,
    pub voltage_uv: u32,
    pub base_freq_khz: u32,
    pub effective_freq_khz: u32,
    pub offset_khz: i32,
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

