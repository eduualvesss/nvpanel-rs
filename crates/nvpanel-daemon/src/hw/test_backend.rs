//! Backend de fault injection em memoria para testes E2E e validacao de rollback
//! e modo seguro. Compilado exclusivamente com `--features test-backend`.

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

/// Simbolo auditavel que permite verificar estaticamente se um binario foi
/// compilado com `feature = "test-backend"`.
#[no_mangle]
pub static NVPANEL_TEST_BACKEND_ACTIVE: u8 = 1;

pub const ENV_TEST_BACKEND_CONFIG: &str = "NVPANEL_TEST_BACKEND_CONFIG";
pub const ENV_TEST_USE_FAKE_HW: &str = "NVPANEL_TEST_USE_FAKE_HW";

const DEFAULT_POWER_MIN_MW: u32 = 60_000;
const DEFAULT_POWER_MAX_MW: u32 = 140_000;
const DEFAULT_POWER_DEFAULT_MW: u32 = 120_000;
const DEFAULT_TEMP_C: u32 = 45;
const DEFAULT_FAN_SPEED_PERCENT: u8 = 35;
const DEFAULT_VF_POINTS_COUNT: usize = 80;
const MAX_OPS_HISTORY: usize = 200;

static DUMP_SEQ: AtomicU64 = AtomicU64::new(0);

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
        Self {
            fail_power_limit: get_bool("fail_power_limit"),
            fail_core_offset: get_bool("fail_core_offset"),
            fail_mem_offset: get_bool("fail_mem_offset"),
            fail_fan_manual: get_bool("fail_fan_manual"),
            fail_fan_auto: get_bool("fail_fan_auto"),
            fail_restore_snapshot: get_bool("fail_restore_snapshot"),
            fail_telemetry: get_bool("fail_telemetry"),
            fail_vf_write: get_bool("fail_vf_write"),
            state_dump_path,
        }
    }
}

/// Backend fake realista (perfil GTX 1060) com injecao dinamica de falhas via
/// arquivo JSON apontado por `NVPANEL_TEST_BACKEND_CONFIG`.
pub struct FaultInjectingBackend {
    config_path: Option<PathBuf>,
    flags: FaultFlags,
    limits: GpuLimits,
    power_limit_mw: u32,
    temp_limit_c: u32,
    core_offset_mhz: i32,
    mem_offset_mhz: i32,
    fan_manual: bool,
    fan_speed_percent: u8,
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
        let mut backend = Self {
            config_path,
            flags: FaultFlags::default(),
            limits: GpuLimits {
                power_min_mw: DEFAULT_POWER_MIN_MW,
                power_max_mw: DEFAULT_POWER_MAX_MW,
                power_default_mw: DEFAULT_POWER_DEFAULT_MW,
                temp_min_c: 60,
                temp_max_c: 92,
                temp_default_c: 83,
                fan_count: 1,
                fan_min_speed_percent: 0,
                fan_max_speed_percent: 100,
                locked_clocks_supported: false,
            },
            power_limit_mw: DEFAULT_POWER_DEFAULT_MW,
            temp_limit_c: 83,
            core_offset_mhz: 0,
            mem_offset_mhz: 0,
            fan_manual: false,
            fan_speed_percent: DEFAULT_FAN_SPEED_PERCENT,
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

    fn dump_state_if_configured(&self) {
        let Some(ref path) = self.flags.state_dump_path else {
            return;
        };
        let payload = json!({
            "power_limit_mw": self.power_limit_mw,
            "core_offset_mhz": self.core_offset_mhz,
            "mem_offset_mhz": self.mem_offset_mhz,
            "fan_manual": self.fan_manual,
            "fan_speed_percent": self.fan_speed_percent,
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
        for idx in 0..DEFAULT_VF_POINTS_COUNT {
            let i = idx as u32;
            let voltage_uv = 450_000 + (i.saturating_mul(793_750)) / max_idx;
            let base_freq_khz = 139_000 + (i.saturating_mul(1_772_000)) / max_idx;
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
        let fan_policy = if self.fan_manual {
            FanMode::Manual
        } else {
            FanMode::Auto
        };
        let fan_rpm = u32::from(self.fan_speed_percent).saturating_mul(32);
        Ok(GpuTelemetry {
            gpu_index: 0,
            name: String::from("NVIDIA GeForce GTX 1060 6GB (FaultInjectingBackend)"),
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
            fan_speeds_percent: vec![self.fan_speed_percent],
            fan_control_policy: fan_policy,
            fan_rpm: vec![fan_rpm],
            temp_limit_c: self.temp_limit_c,
            default_temp_limit_c: self.limits.temp_default_c,
            temp_min_limit_c: self.limits.temp_min_c,
            temp_max_limit_c: self.limits.temp_max_c,
            vram_used_mb: 512,
            vram_total_mb: 6144,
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
            clock_domain_divisor: 2,
        })
    }

    fn snapshot(&mut self) -> Result<HardwareSnapshot, HwError> {
        self.reload_config();
        Ok(HardwareSnapshot {
            power_limit_mw: self.power_limit_mw,
            temp_limit_c: self.temp_limit_c,
            core_offset_mhz: self.core_offset_mhz,
            mem_offset_mhz: self.mem_offset_mhz,
            fans: vec![FanSnapshot {
                fan_index: 0,
                manual: self.fan_manual,
                speed_percent: self.fan_speed_percent,
            }],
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
        self.fan_manual = true;
        self.fan_speed_percent = speed_percent;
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
        self.fan_manual = false;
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
        if let Some(fan) = snap.fans.first() {
            self.fan_manual = fan.manual;
            self.fan_speed_percent = fan.speed_percent;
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
        self.fan_manual = false;
        self.fan_speed_percent = DEFAULT_FAN_SPEED_PERCENT;
        self.vf_offsets_khz.clear();
        self.record_op("reset_to_stock:OK");
        Ok(())
    }
}
