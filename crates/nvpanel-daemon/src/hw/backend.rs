//! Abstracao de backend de hardware da GPU para permitir isolamento na thread
//! dedicada de hardware e testes unitarios deterministicos via mock.

use crate::hw::nvapi::{NvApiError, VfCurveReading};
use nvpanel_core::{CoreError, GpuTelemetry};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HwError {
    #[error("erro NVML: {0}")]
    Nvml(String),
    #[error("erro NvAPI: {0}")]
    NvApi(#[from] NvApiError),
    #[error("NvAPI indisponivel nesta sessao")]
    NvApiUnavailable,
    #[error("power limit fora da faixa suportada pela VBIOS: solicitado {requested_mw} mW (faixa {min_mw}..={max_mw} mW)")]
    PowerLimitOutOfRange {
        requested_mw: u32,
        min_mw: u32,
        max_mw: u32,
    },
    #[error("limite de temperatura fora da faixa suportada pela VBIOS: solicitado {requested_c} C (faixa {min_c}..={max_c} C)")]
    TempLimitOutOfRange {
        requested_c: u32,
        min_c: u32,
        max_c: u32,
    },
    #[error("ajuste de limite de temperatura nao suportado pelo driver/VBIOS nesta GPU")]
    TempLimitUnsupported,
    #[error("velocidade de ventoinha fora da faixa 0..=100: {0}")]
    InvalidFanSpeed(u8),
    #[error("perfil invalido: {0}")]
    InvalidProfile(#[from] CoreError),
    #[error("escrita na curva V/F bloqueada: VF_WRITE_VALIDATED e false")]
    VfWriteNotValidated,
    #[error("curva V/F nao monotonica: ponto idx={index} ({freq_khz} kHz) abaixo do ponto anterior idx={prev_index} ({prev_freq_khz} kHz)")]
    NonMonotonicVfCurve {
        index: u8,
        prev_index: u8,
        prev_freq_khz: u32,
        freq_khz: u32,
    },
    #[error("locked clocks nao suportado nesta GPU")]
    LockedClocksUnsupported,
    #[error("fila da thread dedicada de hardware lotada (capacidade {capacity})")]
    WorkerQueueFull { capacity: usize },
    #[error("canal da thread dedicada de hardware encerrado")]
    WorkerChannelClosed,
    #[error("falha ao aplicar configuracao ({apply_error}) e falha no rollback atomico ({rollback_error})")]
    RollbackFailed {
        apply_error: String,
        rollback_error: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanSnapshot {
    pub fan_index: u32,
    pub manual: bool,
    pub speed_percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HardwareSnapshot {
    pub power_limit_mw: u32,
    pub temp_limit_c: u32,
    pub core_offset_mhz: i32,
    pub mem_offset_mhz: i32,
    pub fans: Vec<FanSnapshot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuLimits {
    pub power_min_mw: u32,
    pub power_max_mw: u32,
    pub power_default_mw: u32,
    pub temp_min_c: u32,
    pub temp_max_c: u32,
    pub temp_default_c: u32,
    pub fan_count: u32,
    pub fan_min_speed_percent: u8,
    pub fan_max_speed_percent: u8,
    pub locked_clocks_supported: bool,
}

/// Interface sincrona executada exclusivamente na thread dedicada de hardware.
pub trait GpuBackend: Send {
    fn read_telemetry(
        &mut self,
        active_profile: &str,
        active_lease_count: u32,
    ) -> Result<GpuTelemetry, HwError>;

    fn read_limits(&mut self) -> Result<GpuLimits, HwError>;

    fn read_vf_curve(&mut self) -> Result<VfCurveReading, HwError>;

    fn snapshot(&mut self) -> Result<HardwareSnapshot, HwError>;

    fn set_power_limit_mw(&mut self, mw: u32) -> Result<(), HwError>;

    fn set_temp_limit_c(&mut self, temp_c: u32) -> Result<(), HwError>;

    fn set_core_offset_mhz(&mut self, mhz: i32) -> Result<(), HwError>;

    fn set_mem_offset_mhz(&mut self, mhz: i32) -> Result<(), HwError>;

    fn set_fan_manual(&mut self, speed_percent: u8) -> Result<(), HwError>;

    fn set_fan_auto(&mut self) -> Result<(), HwError>;

    fn apply_vf_point_offsets(
        &mut self,
        _point_offsets_khz: &std::collections::BTreeMap<u8, i32>,
    ) -> Result<(), HwError> {
        Err(HwError::VfWriteNotValidated)
    }

    fn reset_vf_point_offsets(&mut self) -> Result<(), HwError> {
        Ok(())
    }

    fn locked_max_clock_mhz(&self) -> u32 {
        0
    }

    fn set_locked_max_clock_mhz(&mut self, max_clock_mhz: u32) -> Result<(), HwError> {
        let _ = max_clock_mhz;
        Err(HwError::LockedClocksUnsupported)
    }

    fn reset_locked_clocks(&mut self) -> Result<(), HwError> {
        Ok(())
    }

    fn restore_snapshot(&mut self, snap: &HardwareSnapshot) -> Result<(), HwError>;

    fn reset_to_stock(&mut self) -> Result<(), HwError>;
}

pub use self::GpuBackend as HardwareBackend;
