//! In-memory fault-injecting hardware backend for E2E tests and rollback/safe-mode
//! validation. Compiled exclusively with `--features test-backend`.

use crate::hw::backend::{FanSnapshot, GpuBackend, GpuLimits, HardwareSnapshot, HwError};
use crate::hw::nvapi::{NvApiError, VfCurveReading};
use nvpanel_core::{FanMode, GpuTelemetry, VfPoint};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::warn;

/// Auditable symbol used by CI to guarantee production builds never enable `test-backend`.
#[no_mangle]
pub static NVPANEL_TEST_BACKEND_ACTIVE: u8 = 1;

pub const ENV_TEST_BACKEND_CONFIG: &str = "NVPANEL_TEST_BACKEND_CONFIG";
pub const ENV_TEST_USE_FAKE_HW: &str = "NVPANEL_TEST_USE_FAKE_HW";

const DEFAULT_TEMP_C: u32 = 45;
const DEFAULT_FAN_SPEED_PERCENT: u8 = 35;
const DEFAULT_VF_POINTS_COUNT: usize = 80;
const MAX_FAN_COUNT: u32 = 4;
const MAX_OPS_HISTORY: usize = 200;

static DUMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
struct HardwarePresetSpec {
    gpu_name: String,
    vram_total_mb: u64,
    limits: GpuLimits,
    vf_clock_divisor: u32,
    vf_min_khz: u32,
    vf_max_khz: u32,
}

impl HardwarePresetSpec {
    fn pascal_gtx1060() -> Self {
        Self {
            gpu_name: String::from("NVIDIA GeForce GTX 1060 6GB (FaultInjectingBackend)"),
            vram_total_mb: 6144,
            limits: GpuLimits {
                power_min_mw: 60_000,
                power_max_mw: 140_000,
                power_default_mw: 120_000,
                temp_min_c: 60,
                temp_max_c: 92,
                temp_default_c: 83,
                fan_count: 1,
                fan_min_speed_percent: 0,
                fan_max_speed_percent: 100,
                locked_clocks_supported: false,
            },
            vf_clock_divisor: 2,
            vf_min_khz: 139_000,
            vf_max_khz: 1_911_000,
        }
    }

    fn turing_rtx2060() -> Self {
        Self {
            gpu_name: String::from("NVIDIA GeForce RTX 2060 (FaultInjectingBackend)"),
            vram_total_mb: 6144,
            limits: GpuLimits {
                power_min_mw: 125_000,
                power_max_mw: 190_000,
                power_default_mw: 160_000,
                temp_min_c: 65,
                temp_max_c: 88,
                temp_default_c: 83,
                fan_count: 2,
                fan_min_speed_percent: 0,
                fan_max_speed_percent: 100,
                locked_clocks_supported: true,
            },
            vf_clock_divisor: 1,
            vf_min_khz: 300_000,
            vf_max_khz: 1_950_000,
        }
    }

    fn ampere_rtx3080() -> Self {
        Self {
            gpu_name: String::from("NVIDIA GeForce RTX 3080 (FaultInjectingBackend)"),
            vram_total_mb: 10240,
            limits: GpuLimits {
                power_min_mw: 100_000,
                power_max_mw: 370_000,
                power_default_mw: 320_000,
                temp_min_c: 65,
                temp_max_c: 91,
                temp_default_c: 83,
                fan_count: 3,
                fan_min_speed_percent: 0,
                fan_max_speed_percent: 100,
                locked_clocks_supported: true,
            },
            vf_clock_divisor: 1,
            vf_min_khz: 210_000,
            vf_max_khz: 2_100_000,
        }
    }

    fn ada_rtx4070() -> Self {
        Self {
            gpu_name: String::from("NVIDIA GeForce RTX 4070 (FaultInjectingBackend)"),
            vram_total_mb: 12288,
            limits: GpuLimits {
                power_min_mw: 100_000,
                power_max_mw: 220_000,
                power_default_mw: 200_000,
                temp_min_c: 65,
                temp_max_c: 88,
                temp_default_c: 84,
                fan_count: 3,
                fan_min_speed_percent: 0,
                fan_max_speed_percent: 100,
                locked_clocks_supported: true,
            },
            vf_clock_divisor: 1,
            vf_min_khz: 210_000,
            vf_max_khz: 2_610_000,
        }
    }

    fn from_preset_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "turing_rtx2060" | "turing" | "rtx2060" => Self::turing_rtx2060(),
            "ampere_rtx3080" | "ampere" | "rtx3080" => Self::ampere_rtx3080(),
            "ada_rtx4070" | "ada" | "rtx4070" => Self::ada_rtx4070(),
            "pascal_gtx1060" | "pascal" | "gtx1060" | "" => Self::pascal_gtx1060(),
            other => {
                warn!(
                    preset = other,
                    "test-backend preset desconhecido; usando pascal_gtx1060"
                );
                Self::pascal_gtx1060()
            }
        }
    }

    fn from_json_value(value: &Value) -> Self {
        let mut spec = value
            .get("preset")
            .and_then(Value::as_str)
            .map(Self::from_preset_name)
            .unwrap_or_else(Self::pascal_gtx1060);

        if let Some(name) = value
            .get("gpu_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            spec.gpu_name = name.to_owned();
        }
        if let Some(vram) = value.get("vram_total_mb").and_then(Value::as_u64) {
            if vram > 0 {
                spec.vram_total_mb = vram;
            }
        }
        if let Some(fans) = value.get("fan_count").and_then(Value::as_u64) {
            if let Ok(fc) = u32::try_from(fans) {
                spec.limits.fan_count = fc.clamp(1, MAX_FAN_COUNT);
            }
        }
        if let Some(locked) = value
            .get("locked_clocks_supported")
            .and_then(Value::as_bool)
        {
            spec.limits.locked_clocks_supported = locked;
        }
        if let Some(div) = value.get("vf_clock_divisor").and_then(Value::as_u64) {
            if matches!(div, 1 | 2) {
                spec.vf_clock_divisor = div as u32;
            }
        }
        if let Some(pw) = value.get("power_min_mw").and_then(Value::as_u64) {
            if let Ok(v) = u32::try_from(pw) {
                if v > 0 {
                    spec.limits.power_min_mw = v;
                }
            }
        }
        if let Some(pw) = value.get("power_max_mw").and_then(Value::as_u64) {
            if let Ok(v) = u32::try_from(pw) {
                if v >= spec.limits.power_min_mw {
                    spec.limits.power_max_mw = v;
                }
            }
        }
        if let Some(pw) = value.get("power_default_mw").and_then(Value::as_u64) {
            if let Ok(v) = u32::try_from(pw) {
                if (spec.limits.power_min_mw..=spec.limits.power_max_mw).contains(&v) {
                    spec.limits.power_default_mw = v;
                }
            }
        }

        spec
    }
}

#[derive(Debug, Default, Clone)]
struct FaultFlags {
    fail_power_limit: bool,
    fail_core_offset: bool,
    fail_mem_offset: bool,
    fail_fan_manual: bool,
    fail_fan_auto: bool,
    fail_restore_snapshot: bool,
    fail_telemetry: bool,
    fail_vf_write: bool,
    fail_locked_clocks: bool,
    temp_c_override: Option<u32>,
    state_dump_path: Option<PathBuf>,
}

impl FaultFlags {
    fn from_json_value(value: &Value) -> Self {
        let get_bool = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
        let state_dump_path = value
            .get("state_dump_path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let temp_c_override = value
            .get("temp_c")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|&v| v > 0 && v <= 120);
        Self {
            fail_power_limit: get_bool("fail_power_limit"),
            fail_core_offset: get_bool("fail_core_offset"),
            fail_mem_offset: get_bool("fail_mem_offset"),
            fail_fan_manual: get_bool("fail_fan_manual"),
            fail_fan_auto: get_bool("fail_fan_auto"),
            fail_restore_snapshot: get_bool("fail_restore_snapshot"),
            fail_telemetry: get_bool("fail_telemetry"),
            fail_vf_write: get_bool("fail_vf_write"),
            fail_locked_clocks: get_bool("fail_locked_clocks"),
            temp_c_override,
            state_dump_path,
        }
    }
}

/// Configurable fake GPU backend (defaults to Pascal GTX 1060; supports Turing,
/// Ampere, and Ada presets) with dynamic fault injection via JSON file pointed
/// to by `NVPANEL_TEST_BACKEND_CONFIG`.
pub struct FaultInjectingBackend {
    config_path: Option<PathBuf>,
    flags: FaultFlags,
    gpu_name: String,
    vram_total_mb: u64,
    limits: GpuLimits,
    vf_clock_divisor: u32,
    vf_min_khz: u32,
    vf_max_khz: u32,
    power_limit_mw: u32,
    temp_limit_c: u32,
    core_offset_mhz: i32,
    mem_offset_mhz: i32,
    locked_max_clock_mhz: u32,
    fans_manual: Vec<bool>,
    fan_speeds_percent: Vec<u8>,
    temp_c: u32,
    vf_offsets_khz: BTreeMap<u8, i32>,
    ops_history: Vec<String>,
}

impl FaultInjectingBackend {
    pub fn from_env() -> Self {
        let config_path = env::var(ENV_TEST_BACKEND_CONFIG)
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        Self::new(config_path)
    }

    pub fn new(config_path: Option<PathBuf>) -> Self {
        let initial_json = config_path
            .as_ref()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());

        let spec = initial_json
            .as_ref()
            .map(HardwarePresetSpec::from_json_value)
            .unwrap_or_else(HardwarePresetSpec::pascal_gtx1060);
        let fan_count = spec.limits.fan_count.max(1) as usize;

        let mut backend = Self {
            config_path,
            flags: FaultFlags::default(),
            gpu_name: spec.gpu_name,
            vram_total_mb: spec.vram_total_mb,
            power_limit_mw: spec.limits.power_default_mw,
            temp_limit_c: spec.limits.temp_default_c,
            limits: spec.limits,
            vf_clock_divisor: spec.vf_clock_divisor,
            vf_min_khz: spec.vf_min_khz,
            vf_max_khz: spec.vf_max_khz,
            core_offset_mhz: 0,
            mem_offset_mhz: 0,
            locked_max_clock_mhz: 0,
            fans_manual: vec![false; fan_count],
            fan_speeds_percent: vec![DEFAULT_FAN_SPEED_PERCENT; fan_count],
            temp_c: DEFAULT_TEMP_C,
            vf_offsets_khz: BTreeMap::new(),
            ops_history: Vec::new(),
        };
        backend.reload_config();
        backend.dump_state_if_configured();
        backend
    }

    fn reload_config(&mut self) {
        let Some(ref path) = self.config_path else {
            return;
        };
        let raw = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(err) => {
                warn!(
                    path = %path.display(),
                    "test-backend nao conseguiu ler arquivo de configuracao: {err}"
                );
                return;
            }
        };
        match serde_json::from_str::<Value>(&raw) {
            Ok(value) => {
                self.flags = FaultFlags::from_json_value(&value);
                if let Some(temp) = self.flags.temp_c_override {
                    self.temp_c = temp;
                }
            }
            Err(err) => {
                warn!(
                    path = %path.display(),
                    "test-backend JSON invalido no arquivo de configuracao: {err}"
                );
            }
        }
    }

    fn record_op(&mut self, op: impl Into<String>) {
        if self.ops_history.len() >= MAX_OPS_HISTORY {
            self.ops_history.remove(0);
        }
        self.ops_history.push(op.into());
        self.dump_state_if_configured();
    }

    fn any_fan_manual(&self) -> bool {
        self.fans_manual.iter().copied().any(|m| m)
    }

    fn primary_fan_speed(&self) -> u8 {
        self.fan_speeds_percent
            .first()
            .copied()
            .unwrap_or(DEFAULT_FAN_SPEED_PERCENT)
    }

    fn dump_state_if_configured(&self) {
        let Some(ref path) = self.flags.state_dump_path else {
            return;
        };
        let payload = json!({
            "power_limit_mw": self.power_limit_mw,
            "core_offset_mhz": self.core_offset_mhz,
            "mem_offset_mhz": self.mem_offset_mhz,
            "fan_manual": self.any_fan_manual(),
            "fan_speed_percent": self.primary_fan_speed(),
            "fan_speeds_percent": self.fan_speeds_percent,
            "fan_count": self.limits.fan_count,
            "locked_clocks_supported": self.limits.locked_clocks_supported,
            "locked_max_clock_mhz": self.locked_max_clock_mhz,
            "vf_clock_divisor": self.vf_clock_divisor,
            "temp_c": self.temp_c,
            "vf_offsets_khz": self.vf_offsets_khz,
            "ops_history": self.ops_history,
        });
        let encoded = match serde_json::to_string_pretty(&payload) {
            Ok(s) => s,
            Err(err) => {
                warn!("test-backend falha ao serializar state_dump_path: {err}");
                return;
            }
        };
        if let Err(err) = atomic_write_json(path, &encoded) {
            warn!(
                path = %path.display(),
                "test-backend falha ao gravar state_dump_path: {err}"
            );
        }
    }

    fn build_vf_points(&self) -> Vec<VfPoint> {
        let mut points = Vec::with_capacity(DEFAULT_VF_POINTS_COUNT);
        let max_idx = (DEFAULT_VF_POINTS_COUNT.saturating_sub(1)) as u32;
        let span_khz = self.vf_max_khz.saturating_sub(self.vf_min_khz);
        for idx in 0..DEFAULT_VF_POINTS_COUNT {
            let i = idx as u32;
            let voltage_uv = 450_000 + (i.saturating_mul(793_750)) / max_idx;
            let base_freq_khz = self.vf_min_khz + (i.saturating_mul(span_khz)) / max_idx;
            let idx_u8 = idx as u8;
            let offset_khz = self.vf_offsets_khz.get(&idx_u8).copied().unwrap_or(0);
            let effective_freq_khz = if offset_khz >= 0 {
                base_freq_khz.saturating_add(offset_khz as u32)
            } else {
                base_freq_khz.saturating_sub(offset_khz.unsigned_abs())
            };
            points.push(VfPoint {
                index: idx_u8,
                voltage_uv,
                base_freq_khz,
                effective_freq_khz,
                offset_khz,
            });
        }
        points
    }
}

fn atomic_write_json(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let nanos = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos(),
        Err(_) => 0,
    };
    let seq = DUMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("state.json");
    let tmp_path = path.with_file_name(format!(
        ".{file_name}.tmp.{}.{seq}.{nanos}",
        std::process::id()
    ));

    let res = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if let Err(err) = res {
        if let Err(rm_err) = fs::remove_file(&tmp_path) {
            warn!(
                path = %tmp_path.display(),
                "test-backend falha ao remover temporario apos erro: {rm_err}"
            );
        }
        return Err(err);
    }
    Ok(())
}

impl GpuBackend for FaultInjectingBackend {
    fn read_telemetry(
        &mut self,
        active_profile: &str,
        active_lease_count: u32,
    ) -> Result<GpuTelemetry, HwError> {
        self.reload_config();
        if self.flags.fail_telemetry {
            self.record_op("read_telemetry:ERR");
            return Err(HwError::Nvml(String::from(
                "falha injetada em read_telemetry",
            )));
        }
        let fan_policy = if self.any_fan_manual() {
            FanMode::Manual
        } else {
            FanMode::Auto
        };
        let fan_rpm: Vec<u32> = self
            .fan_speeds_percent
            .iter()
            .map(|&pct| u32::from(pct).saturating_mul(32))
            .collect();
        Ok(GpuTelemetry {
            gpu_index: 0,
            name: self.gpu_name.clone(),
            pci_bus_id: String::from("0000:03:00.0"),
            driver_version: String::from("580.196.11"),
            pstate: 0,
            temp_c: self.temp_c,
            power_draw_mw: 55_000,
            power_limit_mw: self.power_limit_mw,
            power_min_mw: self.limits.power_min_mw,
            power_max_mw: self.limits.power_max_mw,
            power_default_mw: self.limits.power_default_mw,
            core_clock_mhz: 139,
            mem_clock_mhz: 4006,
            core_offset_mhz: self.core_offset_mhz,
            mem_offset_mhz: self.mem_offset_mhz,
            fan_speeds_percent: self.fan_speeds_percent.clone(),
            fan_control_policy: fan_policy,
            fan_rpm,
            temp_limit_c: self.temp_limit_c,
            default_temp_limit_c: self.limits.temp_default_c,
            temp_min_limit_c: self.limits.temp_min_c,
            temp_max_limit_c: self.limits.temp_max_c,
            vram_used_mb: 512,
            vram_total_mb: self.vram_total_mb,
            active_profile: active_profile.to_owned(),
            active_lease_count,
            ..Default::default()
        })
    }

    fn read_limits(&mut self) -> Result<GpuLimits, HwError> {
        self.reload_config();
        Ok(self.limits)
    }

    fn read_vf_curve(&mut self) -> Result<VfCurveReading, HwError> {
        self.reload_config();
        Ok(VfCurveReading {
            points: self.build_vf_points(),
            clock_domain_divisor: self.vf_clock_divisor,
        })
    }

    fn snapshot(&mut self) -> Result<HardwareSnapshot, HwError> {
        self.reload_config();
        let fans = self
            .fans_manual
            .iter()
            .zip(self.fan_speeds_percent.iter())
            .enumerate()
            .map(|(idx, (&manual, &speed_percent))| FanSnapshot {
                fan_index: idx as u32,
                manual,
                speed_percent,
            })
            .collect();
        Ok(HardwareSnapshot {
            power_limit_mw: self.power_limit_mw,
            temp_limit_c: self.temp_limit_c,
            core_offset_mhz: self.core_offset_mhz,
            mem_offset_mhz: self.mem_offset_mhz,
            fans,
        })
    }

    fn set_power_limit_mw(&mut self, mw: u32) -> Result<(), HwError> {
        self.reload_config();
        if self.flags.fail_power_limit {
            self.record_op(format!("set_power_limit_mw({mw}):ERR"));
            return Err(HwError::Nvml(String::from(
                "falha injetada em set_power_limit_mw",
            )));
        }
        self.power_limit_mw = mw;
        self.record_op(format!("set_power_limit_mw({mw}):OK"));
        Ok(())
    }

    fn set_temp_limit_c(&mut self, temp_c: u32) -> Result<(), HwError> {
        self.reload_config();
        self.temp_limit_c = temp_c;
        self.record_op(format!("set_temp_limit_c({temp_c}):OK"));
        Ok(())
    }

    fn set_core_offset_mhz(&mut self, mhz: i32) -> Result<(), HwError> {
        self.reload_config();
        if self.flags.fail_core_offset {
            self.record_op(format!("set_core_offset_mhz({mhz}):ERR"));
            return Err(HwError::Nvml(String::from(
                "falha injetada em set_core_offset_mhz",
            )));
        }
        self.core_offset_mhz = mhz;
        self.record_op(format!("set_core_offset_mhz({mhz}):OK"));
        Ok(())
    }

    fn set_mem_offset_mhz(&mut self, mhz: i32) -> Result<(), HwError> {
        self.reload_config();
        if self.flags.fail_mem_offset {
            self.record_op(format!("set_mem_offset_mhz({mhz}):ERR"));
            return Err(HwError::Nvml(String::from(
                "falha injetada em set_mem_offset_mhz",
            )));
        }
        self.mem_offset_mhz = mhz;
        self.record_op(format!("set_mem_offset_mhz({mhz}):OK"));
        Ok(())
    }

    fn set_fan_manual(&mut self, speed_percent: u8) -> Result<(), HwError> {
        self.reload_config();
        if speed_percent > 100 {
            return Err(HwError::InvalidFanSpeed(speed_percent));
        }
        if self.flags.fail_fan_manual {
            self.record_op(format!("set_fan_manual({speed_percent}):ERR"));
            return Err(HwError::Nvml(String::from(
                "falha injetada em set_fan_manual",
            )));
        }
        for manual in &mut self.fans_manual {
            *manual = true;
        }
        for speed in &mut self.fan_speeds_percent {
            *speed = speed_percent;
        }
        self.record_op(format!("set_fan_manual({speed_percent}):OK"));
        Ok(())
    }

    fn set_fan_auto(&mut self) -> Result<(), HwError> {
        self.reload_config();
        if self.flags.fail_fan_auto {
            self.record_op("set_fan_auto:ERR");
            return Err(HwError::Nvml(String::from(
                "falha injetada em set_fan_auto",
            )));
        }
        for manual in &mut self.fans_manual {
            *manual = false;
        }
        self.record_op("set_fan_auto:OK");
        Ok(())
    }

    fn apply_vf_point_offsets(
        &mut self,
        point_offsets_khz: &BTreeMap<u8, i32>,
    ) -> Result<(), HwError> {
        self.reload_config();
        if self.flags.fail_vf_write {
            if self.flags.fail_restore_snapshot {
                self.record_op("apply_vf_point_offsets:ROLLBACK_ERR");
                return Err(HwError::NvApi(NvApiError::RollbackFailed {
                    apply_status: String::from("falha injetada em apply_vf_point_offsets"),
                    rollback_status: String::from("falha injetada no rollback V/F"),
                }));
            }
            self.record_op("apply_vf_point_offsets:ERR");
            return Err(HwError::NvApi(NvApiError::ApiStatus {
                call: "FaultInjectingBackend::apply_vf_point_offsets",
                status: -137,
            }));
        }
        for (&idx, &off) in point_offsets_khz {
            self.vf_offsets_khz.insert(idx, off);
        }
        self.record_op(format!(
            "apply_vf_point_offsets({} pontos):OK",
            point_offsets_khz.len()
        ));
        Ok(())
    }

    fn reset_vf_point_offsets(&mut self) -> Result<(), HwError> {
        self.reload_config();
        self.vf_offsets_khz.clear();
        self.record_op("reset_vf_point_offsets:OK");
        Ok(())
    }

    fn locked_max_clock_mhz(&self) -> u32 {
        self.locked_max_clock_mhz
    }

    fn set_locked_max_clock_mhz(&mut self, max_clock_mhz: u32) -> Result<(), HwError> {
        self.reload_config();
        if !self.limits.locked_clocks_supported {
            self.record_op(format!(
                "set_locked_max_clock_mhz({max_clock_mhz}):UNSUPPORTED"
            ));
            return Err(HwError::LockedClocksUnsupported);
        }
        if self.flags.fail_locked_clocks {
            self.record_op(format!("set_locked_max_clock_mhz({max_clock_mhz}):ERR"));
            return Err(HwError::Nvml(String::from(
                "falha injetada em set_locked_max_clock_mhz",
            )));
        }
        self.locked_max_clock_mhz = max_clock_mhz;
        self.record_op(format!("set_locked_max_clock_mhz({max_clock_mhz}):OK"));
        Ok(())
    }

    fn reset_locked_clocks(&mut self) -> Result<(), HwError> {
        self.reload_config();
        if !self.limits.locked_clocks_supported {
            return Ok(());
        }
        if self.flags.fail_locked_clocks {
            self.record_op("reset_locked_clocks:ERR");
            return Err(HwError::Nvml(String::from(
                "falha injetada em reset_locked_clocks",
            )));
        }
        self.locked_max_clock_mhz = 0;
        self.record_op("reset_locked_clocks:OK");
        Ok(())
    }

    fn restore_snapshot(&mut self, snap: &HardwareSnapshot) -> Result<(), HwError> {
        self.reload_config();
        if self.flags.fail_restore_snapshot {
            self.record_op("restore_snapshot:ERR");
            return Err(HwError::Nvml(String::from(
                "falha injetada em restore_snapshot",
            )));
        }
        self.power_limit_mw = snap.power_limit_mw;
        if snap.temp_limit_c > 0 {
            self.temp_limit_c = snap.temp_limit_c;
        }
        self.core_offset_mhz = snap.core_offset_mhz;
        self.mem_offset_mhz = snap.mem_offset_mhz;
        for fan in &snap.fans {
            let idx = fan.fan_index as usize;
            if idx < self.fans_manual.len() {
                self.fans_manual[idx] = fan.manual;
            }
            if idx < self.fan_speeds_percent.len() {
                self.fan_speeds_percent[idx] = fan.speed_percent;
            }
        }
        self.record_op("restore_snapshot:OK");
        Ok(())
    }

    fn reset_to_stock(&mut self) -> Result<(), HwError> {
        self.reload_config();
        self.power_limit_mw = self.limits.power_default_mw;
        self.temp_limit_c = self.limits.temp_default_c;
        self.core_offset_mhz = 0;
        self.mem_offset_mhz = 0;
        self.locked_max_clock_mhz = 0;
        for manual in &mut self.fans_manual {
            *manual = false;
        }
        for speed in &mut self.fan_speeds_percent {
            *speed = DEFAULT_FAN_SPEED_PERCENT;
        }
        self.vf_offsets_khz.clear();
        self.record_op("reset_to_stock:OK");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_specs_cover_pascal_turing_ampere_ada_and_overrides() {
        let pascal = HardwarePresetSpec::from_json_value(&json!({}));
        assert_eq!(pascal.limits.fan_count, 1);
        assert!(!pascal.limits.locked_clocks_supported);
        assert_eq!(pascal.vf_clock_divisor, 2);

        let turing = HardwarePresetSpec::from_json_value(&json!({ "preset": "turing_rtx2060" }));
        assert_eq!(turing.limits.fan_count, 2);
        assert!(turing.limits.locked_clocks_supported);
        assert_eq!(turing.vf_clock_divisor, 1);

        let ampere = HardwarePresetSpec::from_json_value(&json!({ "preset": "ampere_rtx3080" }));
        assert_eq!(ampere.limits.fan_count, 3);
        assert!(ampere.limits.locked_clocks_supported);
        assert_eq!(ampere.vf_clock_divisor, 1);

        let ada = HardwarePresetSpec::from_json_value(&json!({
            "preset": "ada_rtx4070",
            "fan_count": 2,
            "vf_clock_divisor": 1,
            "locked_clocks_supported": true
        }));
        assert_eq!(ada.limits.fan_count, 2);
        assert!(ada.limits.locked_clocks_supported);
        assert_eq!(ada.vf_clock_divisor, 1);
        assert_eq!(ada.vram_total_mb, 12288);
    }

    #[test]
    fn multifan_and_locked_clocks_roundtrip_and_restore_snapshot() {
        let dir = std::env::temp_dir().join(format!("nvpanel-tb-preset-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let cfg = dir.join("cfg.json");
        fs::write(&cfg, r#"{"preset":"ada_rtx4070","temp_c":62}"#).unwrap();

        let mut backend = FaultInjectingBackend::new(Some(cfg.clone()));
        let limits = backend.read_limits().unwrap();
        assert_eq!(limits.fan_count, 3);
        assert!(limits.locked_clocks_supported);

        let vf = backend.read_vf_curve().unwrap();
        assert_eq!(vf.clock_domain_divisor, 1);
        assert_eq!(vf.points.len(), 80);

        backend.set_fan_manual(68).unwrap();
        backend.set_locked_max_clock_mhz(2400).unwrap();
        let tel = backend.read_telemetry("ada-test", 0).unwrap();
        assert_eq!(tel.fan_speeds_percent, vec![68, 68, 68]);
        assert_eq!(tel.fan_rpm.len(), 3);
        assert_eq!(tel.temp_c, 62);
        assert_eq!(backend.locked_max_clock_mhz(), 2400);

        let snap = backend.snapshot().unwrap();
        assert_eq!(snap.fans.len(), 3);

        backend.set_fan_manual(90).unwrap();
        backend.restore_snapshot(&snap).unwrap();
        let tel_restored = backend.read_telemetry("ada-test", 0).unwrap();
        assert_eq!(tel_restored.fan_speeds_percent, vec![68, 68, 68]);

        backend.reset_to_stock().unwrap();
        assert_eq!(backend.locked_max_clock_mhz(), 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
