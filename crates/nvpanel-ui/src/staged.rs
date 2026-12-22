//! Modelo de estado `Applied vs Staged` do `nvpanel-ui`.
//! Nenhuma alteracao em controles dispara D-Bus diretamente; tudo atualiza `staged`
//! e calcula o diff exato exibido na barra inferior e no card de resumo.

use nvpanel_core::{
    ColorCalibration, ColorProfileTarget, ColorRangeKind, ColorSpaceKind, CoreMode, CoreTuning,
    FanCurveConfig, FanMode, FanTarget, GpuProfile, GpuTelemetry,
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuningState {
    pub profile_name: String,
    pub core_offset_mhz: i32,
    pub mem_offset_mhz: i32,
    pub power_limit_mw: u32,
    pub temp_limit_c: u32,
    pub persist_boot: bool,
    pub fan_mode: FanMode,
    pub manual_fan_speed: u8,
    pub zero_rpm: bool,
    pub fan_curve: FanCurveConfig,
    pub fan_update_interval_ms: u32,
    pub vf_offsets_khz: BTreeMap<u8, i32>,
}

impl Default for TuningState {
    fn default() -> Self {
        Self {
            profile_name: String::from("stock"),
            core_offset_mhz: 0,
            mem_offset_mhz: 0,
            power_limit_mw: 120_000,
            temp_limit_c: 83,
            persist_boot: false,
            fan_mode: FanMode::Auto,
            manual_fan_speed: 50,
            zero_rpm: false,
            fan_curve: default_5_point_curve(),
            fan_update_interval_ms: 1000,
            vf_offsets_khz: BTreeMap::new(),
        }
    }
}

pub fn default_5_point_curve() -> FanCurveConfig {
    FanCurveConfig::default()
}

impl TuningState {
    pub fn from_telemetry(t: &GpuTelemetry, boot_profile_name: Option<&str>) -> Self {
        let power_limit_mw = if t.power_limit_mw > 0 {
            t.power_limit_mw
        } else if t.power_default_mw > 0 {
            t.power_default_mw
        } else {
            120_000
        };
        let profile_name = if t.active_profile.is_empty() {
            String::from("stock")
        } else {
            t.active_profile.clone()
        };
        let persist_boot = boot_profile_name.is_some_and(|b| b == profile_name && b != "stock");
        let manual_fan_speed = if t.fan_control_policy == FanMode::Manual {
            t.fan_target_speed_percent.min(100)
        } else {
            t.fan_speeds_percent.first().copied().unwrap_or(50).min(100)
        };
        let fan_curve = if t.active_fan_curve.points.is_empty() {
            FanCurveConfig::default()
        } else {
            t.active_fan_curve.clone()
        };
        let fan_update_interval_ms = if t.fan_update_interval_ms == 0 {
            nvpanel_core::DEFAULT_FAN_UPDATE_INTERVAL_MS
        } else {
            t.fan_update_interval_ms
        };
        Self {
            profile_name,
            core_offset_mhz: t.core_offset_mhz,
            mem_offset_mhz: t.mem_offset_mhz,
            power_limit_mw,
            temp_limit_c: if t.temp_limit_c > 0 {
                t.temp_limit_c
            } else if t.default_temp_limit_c > 0 {
                t.default_temp_limit_c
            } else {
                83
            },
            persist_boot,
            fan_mode: t.fan_control_policy,
            manual_fan_speed,
            zero_rpm: manual_fan_speed == 0 && t.fan_control_policy == FanMode::Manual,
            fan_curve,
            fan_update_interval_ms,
            vf_offsets_khz: BTreeMap::new(),
        }
    }

    pub fn from_profile(
        profile: &GpuProfile,
        default_power_mw: u32,
        default_temp_limit_c: u32,
        persist_boot: bool,
    ) -> Self {
        let power_limit_mw = if profile.power_limit_mw > 0 {
            profile.power_limit_mw
        } else if default_power_mw > 0 {
            default_power_mw
        } else {
            120_000
        };
        let fallback_temp_c = if default_temp_limit_c > 0 {
            default_temp_limit_c
        } else {
            83
        };
        let mut curve = profile.fan_curve.clone();
        if curve.points.is_empty() {
            curve = default_5_point_curve();
        }
        Self {
            profile_name: profile.name.clone(),
            core_offset_mhz: profile.core.offset_mhz,
            mem_offset_mhz: profile.mem_offset_mhz,
            power_limit_mw,
            temp_limit_c: if profile.temp_limit_c > 0 {
                profile.temp_limit_c
            } else {
                fallback_temp_c
            },
            persist_boot,
            fan_mode: profile.fan.mode,
            manual_fan_speed: profile.fan.speed_percent.min(100),
            zero_rpm: profile.fan.mode == FanMode::Manual && profile.fan.speed_percent == 0,
            fan_curve: curve,
            fan_update_interval_ms: if profile.fan_update_interval_ms == 0 {
                nvpanel_core::DEFAULT_FAN_UPDATE_INTERVAL_MS
            } else {
                profile.fan_update_interval_ms
            },
            vf_offsets_khz: profile.core.point_offsets_khz.clone(),
        }
    }

    pub fn build_profile(
        &self,
        target_name: &str,
        vf_write_validated: bool,
    ) -> Result<GpuProfile, String> {
        self.build_profile_with_temp(target_name, vf_write_validated, self.temp_limit_c > 0)
    }

    pub fn build_profile_with_temp(
        &self,
        target_name: &str,
        vf_write_validated: bool,
        temp_limit_supported: bool,
    ) -> Result<GpuProfile, String> {
        let core_mode = if vf_write_validated && !self.vf_offsets_khz.is_empty() {
            CoreMode::NvApiVfCurve
        } else {
            CoreMode::NvmlOffset
        };
        let speed_percent = match self.fan_mode {
            FanMode::Manual => {
                if self.zero_rpm {
                    0
                } else {
                    self.manual_fan_speed.min(100)
                }
            }
            FanMode::Auto | FanMode::Curve => 0,
        };
        let profile = GpuProfile {
            name: target_name.to_owned(),
            power_limit_mw: self.power_limit_mw,
            temp_limit_c: if temp_limit_supported {
                self.temp_limit_c
            } else {
                0
            },
            mem_offset_mhz: self.mem_offset_mhz,
            core: CoreTuning {
                mode: core_mode,
                offset_mhz: self.core_offset_mhz,
                locked_max_clock_mhz: 0,
                point_offsets_khz: if vf_write_validated {
                    self.vf_offsets_khz.clone()
                } else {
                    BTreeMap::new()
                },
            },
            fan: FanTarget {
                mode: self.fan_mode,
                speed_percent,
            },
            fan_curve: self.fan_curve.clone(),
            fan_update_interval_ms: self.fan_update_interval_ms,
            ..GpuProfile::default()
        };
        profile.validate().map_err(|err| err.to_string())?;
        Ok(profile)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColorState {
    pub vibrance: i32,
    pub target: ColorProfileTarget,
    pub calibration: ColorCalibration,
    pub color_space: ColorSpaceKind,
    pub color_range: ColorRangeKind,
}

impl Default for ColorState {
    fn default() -> Self {
        Self {
            vibrance: 0,
            target: ColorProfileTarget::Sdr,
            calibration: ColorCalibration::identity(),
            color_space: ColorSpaceKind::Rgb,
            color_range: ColorRangeKind::Full,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DisplayState {
    pub selected_mode_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreeDState {
    pub env_3d: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppSettingsSnapshot {
    pub tuning: TuningState,
    pub color: ColorState,
    pub display: DisplayState,
    pub three_d: ThreeDState,
}

impl AppSettingsSnapshot {
    pub fn stock_defaults(default_power_mw: u32) -> Self {
        let mut s = Self::default();
        s.tuning.profile_name = String::from("stock");
        s.tuning.power_limit_mw = if default_power_mw > 0 {
            default_power_mw
        } else {
            120_000
        };
        s
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChangeDomain {
    Tuning,
    VfCurve,
    Fan,
    Display,
    Color,
    ColorOutput,
    ThreeD,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedChange {
    pub domain: ChangeDomain,
    pub label: String,
    pub from: String,
    pub to: String,
}

pub fn fan_mode_label(mode: FanMode) -> &'static str {
    match mode {
        FanMode::Auto => "Automatico (VBIOS)",
        FanMode::Manual => "Manual (Fixo)",
        FanMode::Curve => "Curva Personalizada",
    }
}

pub fn compute_diff(
    applied: &AppSettingsSnapshot,
    staged: &AppSettingsSnapshot,
) -> Vec<StagedChange> {
    let mut changes = Vec::new();

    if applied.tuning.profile_name != staged.tuning.profile_name {
        changes.push(StagedChange {
            domain: ChangeDomain::Tuning,
            label: String::from("Perfil Ativo"),
            from: applied.tuning.profile_name.clone(),
            to: staged.tuning.profile_name.clone(),
        });
    }
    if applied.tuning.core_offset_mhz != staged.tuning.core_offset_mhz {
        changes.push(StagedChange {
            domain: ChangeDomain::Tuning,
            label: String::from("Core Offset"),
            from: format!("{:+} MHz", applied.tuning.core_offset_mhz),
            to: format!("{:+} MHz", staged.tuning.core_offset_mhz),
        });
    }
    if applied.tuning.mem_offset_mhz != staged.tuning.mem_offset_mhz {
        changes.push(StagedChange {
            domain: ChangeDomain::Tuning,
            label: String::from("Mem Offset"),
            from: format!("{:+} MHz", applied.tuning.mem_offset_mhz),
            to: format!("{:+} MHz", staged.tuning.mem_offset_mhz),
        });
    }
    if applied.tuning.power_limit_mw != staged.tuning.power_limit_mw {
        changes.push(StagedChange {
            domain: ChangeDomain::Tuning,
            label: String::from("Power Limit"),
            from: format!("{:.1} W", f64::from(applied.tuning.power_limit_mw) / 1000.0),
            to: format!("{:.1} W", f64::from(staged.tuning.power_limit_mw) / 1000.0),
        });
    }
    if applied.tuning.temp_limit_c != staged.tuning.temp_limit_c {
        changes.push(StagedChange {
            domain: ChangeDomain::Tuning,
            label: String::from("Temp Limit"),
            from: format!("{} C", applied.tuning.temp_limit_c),
            to: format!("{} C", staged.tuning.temp_limit_c),
        });
    }
    if applied.tuning.persist_boot != staged.tuning.persist_boot {
        changes.push(StagedChange {
            domain: ChangeDomain::Tuning,
            label: String::from("Persistir no Boot"),
            from: String::from(if applied.tuning.persist_boot {
                "Sim"
            } else {
                "Nao"
            }),
            to: String::from(if staged.tuning.persist_boot {
                "Sim"
            } else {
                "Nao"
            }),
        });
    }
    if applied.tuning.vf_offsets_khz != staged.tuning.vf_offsets_khz {
        changes.push(StagedChange {
            domain: ChangeDomain::VfCurve,
            label: String::from("Curva V/F"),
            from: format!("{} pontos", applied.tuning.vf_offsets_khz.len()),
            to: format!("{} pontos", staged.tuning.vf_offsets_khz.len()),
        });
    }
    if applied.tuning.fan_mode != staged.tuning.fan_mode {
        changes.push(StagedChange {
            domain: ChangeDomain::Fan,
            label: String::from("Modo Ventoinha"),
            from: String::from(fan_mode_label(applied.tuning.fan_mode)),
            to: String::from(fan_mode_label(staged.tuning.fan_mode)),
        });
    } else if staged.tuning.fan_mode == FanMode::Manual
        && (applied.tuning.manual_fan_speed != staged.tuning.manual_fan_speed
            || applied.tuning.zero_rpm != staged.tuning.zero_rpm)
    {
        let a_pct = if applied.tuning.zero_rpm {
            0
        } else {
            applied.tuning.manual_fan_speed
        };
        let s_pct = if staged.tuning.zero_rpm {
            0
        } else {
            staged.tuning.manual_fan_speed
        };
        changes.push(StagedChange {
            domain: ChangeDomain::Fan,
            label: String::from("Ventoinha Manual"),
            from: format!("{a_pct}%"),
            to: format!("{s_pct}%"),
        });
    } else if staged.tuning.fan_mode == FanMode::Curve
        && (applied.tuning.fan_curve != staged.tuning.fan_curve
            || applied.tuning.fan_update_interval_ms != staged.tuning.fan_update_interval_ms)
    {
        changes.push(StagedChange {
            domain: ChangeDomain::Fan,
            label: String::from("Curva de Ventoinha"),
            from: format!(
                "{} pts / {} C",
                applied.tuning.fan_curve.points.len(),
                applied.tuning.fan_curve.hysteresis_c
            ),
            to: format!(
                "{} pts / {} C",
                staged.tuning.fan_curve.points.len(),
                staged.tuning.fan_curve.hysteresis_c
            ),
        });
    }

    if !applied.display.selected_mode_id.is_empty()
        && !staged.display.selected_mode_id.is_empty()
        && applied.display.selected_mode_id != staged.display.selected_mode_id
    {
        changes.push(StagedChange {
            domain: ChangeDomain::Display,
            label: String::from("Modo de Video"),
            from: format!("#{}", applied.display.selected_mode_id),
            to: format!("#{}", staged.display.selected_mode_id),
        });
    }

    if applied.color.vibrance != staged.color.vibrance {
        changes.push(StagedChange {
            domain: ChangeDomain::Color,
            label: String::from("Digital Vibrance"),
            from: format!("{}", applied.color.vibrance),
            to: format!("{}", staged.color.vibrance),
        });
    }
    if applied.color.calibration != staged.color.calibration {
        changes.push(StagedChange {
            domain: ChangeDomain::Color,
            label: String::from("Calibracao ICC"),
            from: format!(
                "G {:.2}",
                f64::from(applied.color.calibration.gamma_g_milli) / 1000.0
            ),
            to: format!(
                "G {:.2}",
                f64::from(staged.color.calibration.gamma_g_milli) / 1000.0
            ),
        });
    }
    if applied.color.color_space != staged.color.color_space
        || applied.color.color_range != staged.color.color_range
    {
        changes.push(StagedChange {
            domain: ChangeDomain::ColorOutput,
            label: String::from("Saida de Cor"),
            from: format!(
                "{} / {}",
                applied.color.color_space.as_str(),
                applied.color.color_range.as_str()
            ),
            to: format!(
                "{} / {}",
                staged.color.color_space.as_str(),
                staged.color.color_range.as_str()
            ),
        });
    }

    for (k, v) in &staged.three_d.env_3d {
        if applied.three_d.env_3d.get(k) != Some(v) {
            changes.push(StagedChange {
                domain: ChangeDomain::ThreeD,
                label: k.clone(),
                from: applied
                    .three_d
                    .env_3d
                    .get(k)
                    .cloned()
                    .unwrap_or_else(|| String::from("Padrao")),
                to: if v.is_empty() {
                    String::from("Padrao")
                } else {
                    v.clone()
                },
            });
        }
    }
    for k in applied.three_d.env_3d.keys() {
        if !staged.three_d.env_3d.contains_key(k) {
            changes.push(StagedChange {
                domain: ChangeDomain::ThreeD,
                label: k.clone(),
                from: applied.three_d.env_3d.get(k).cloned().unwrap_or_default(),
                to: String::from("Padrao"),
            });
        }
    }

    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_detects_tuning_color_fan_display_and_three_d_changes() {
        let applied = AppSettingsSnapshot::stock_defaults(120_000);
        let mut staged = applied.clone();
        assert!(compute_diff(&applied, &staged).is_empty());

        staged.tuning.core_offset_mhz = 100;
        staged.tuning.mem_offset_mhz = 200;
        staged.tuning.power_limit_mw = 135_000;
        staged.color.vibrance = 300;
        staged.tuning.fan_mode = FanMode::Manual;
        staged.tuning.manual_fan_speed = 70;
        staged.three_d.env_3d.insert(
            String::from("__GL_THREADED_OPTIMIZATIONS"),
            String::from("1"),
        );

        let diff = compute_diff(&applied, &staged);
        assert_eq!(diff.len(), 6);
        assert!(diff
            .iter()
            .any(|c| c.domain == ChangeDomain::Tuning && c.label == "Core Offset"));
        assert!(diff
            .iter()
            .any(|c| c.domain == ChangeDomain::Color && c.label == "Digital Vibrance"));
        assert!(diff.iter().any(|c| c.domain == ChangeDomain::Fan));
        assert!(diff.iter().any(|c| c.domain == ChangeDomain::ThreeD));
    }
}
