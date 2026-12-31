//! Subcomandos puros somente leitura de apoio (`cvt` e `recovery-guide`).
//!
//! Nao usam D-Bus, nao acessam disco do sistema e nao escrevem em hardware.

use anyhow::{bail, Context, Result};
use nvpanel_core::{
    bootloader_recovery_guide, compute_cvt_timing, parse_hz_to_mhz, CoreMode, CvtTimingPreview,
    FanMode, GamescopeConfig, GpuProfile, TimingStandard,
};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

const CVT_USAGE: &str =
    "uso: nvpanel-cli cvt <width> <height> <refresh_hz> [--timing native|cvt-rb2|reduced|full]";
const GAMESCOPE_USAGE: &str =
    "uso: nvpanel-cli gamescope <w> <h> <out_w> <out_h> <hz> [--no-stretch] [-- <cmd...>]";
const PROFILE_VALIDATE_USAGE: &str = "usage: nvpanel-cli profiles validate <path.toml>";
const MAX_PROFILE_TOML_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileValidateCliAction {
    Help,
    Validate(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GamescopeCliAction {
    Help,
    Format {
        config: GamescopeConfig,
        command_parts: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CvtCliAction {
    Help,
    Compute {
        width: u32,
        height: u32,
        refresh_mhz: u32,
        timing: TimingStandard,
    },
}

fn parse_timing(raw: &str) -> Result<TimingStandard> {
    TimingStandard::from_config_str(raw).ok_or_else(|| {
        anyhow::anyhow!("timing invalido '{raw}': use 'native', 'cvt-rb2', 'reduced' ou 'full'")
    })
}

pub fn parse_cvt_args(args: &[String]) -> Result<CvtCliAction> {
    if matches!(
        args.first().map(String::as_str),
        Some("--help") | Some("-h") | Some("help")
    ) {
        return Ok(CvtCliAction::Help);
    }

    if args.len() < 3 {
        bail!("{CVT_USAGE}");
    }

    let width: u32 = args[0]
        .parse()
        .with_context(|| format!("largura invalida: '{}'", args[0]))?;
    let height: u32 = args[1]
        .parse()
        .with_context(|| format!("altura invalida: '{}'", args[1]))?;
    let refresh_mhz =
        parse_hz_to_mhz(&args[2]).map_err(|err| anyhow::anyhow!("refresh invalido: {err}"))?;

    let timing = match &args[3..] {
        [] => TimingStandard::ReducedV2,
        [flag, val] if flag == "--timing" => parse_timing(val)?,
        [single] if single.starts_with("--timing=") => parse_timing(&single["--timing=".len()..])?,
        _ => bail!("{CVT_USAGE}"),
    };

    Ok(CvtCliAction::Compute {
        width,
        height,
        refresh_mhz,
        timing,
    })
}

pub fn format_cvt_preview(preview: &CvtTimingPreview) -> String {
    let standard = match preview.timing {
        TimingStandard::Reduced => "CVT-RB v1 (reduced)",
        TimingStandard::Full => "CVT 1.2 (full)",
        TimingStandard::ReducedV2 => "CVT-RB v2 (cvt-rb2)",
        TimingStandard::NativeMatched => "Native-Matched (fallback CVT-RB v2 sem EDID)",
    };

    [
        String::from("=== Preview de Timings CVT (Informativo) ==="),
        format!(
            "Modo solicitado:  {}x{} @ {:.3} Hz",
            preview.width,
            preview.height,
            f64::from(preview.refresh_mhz) / 1000.0
        ),
        format!("Padrao:           {standard}"),
        format!(
            "Pixel Clock:      {:.3} MHz ({} kHz)",
            preview.pixel_clock_khz as f64 / 1000.0,
            preview.pixel_clock_khz
        ),
        format!(
            "Freq. Horizontal: {:.3} kHz ({} Hz)",
            f64::from(preview.horizontal_freq_hz) / 1000.0,
            preview.horizontal_freq_hz
        ),
        format!(
            "Refresh efetivo:  {:.3} Hz",
            f64::from(preview.actual_refresh_mhz) / 1000.0
        ),
        format!(
            "H Total / Blank:  {} / {} px",
            preview.h_total, preview.h_blank
        ),
        format!(
            "V Total / Blank:  {} / {} linhas",
            preview.v_total, preview.v_blank
        ),
        format!(
            "Bandwidth RGB 8b: {:.2} Gbps ({} Mbps)",
            preview.bandwidth_rgb8_mbps as f64 / 1000.0,
            preview.bandwidth_rgb8_mbps
        ),
        format!(
            "Bandwidth RGB10b: {:.2} Gbps ({} Mbps)",
            preview.bandwidth_rgb10_mbps as f64 / 1000.0,
            preview.bandwidth_rgb10_mbps
        ),
        String::from(
            "Nota: o KWin 6 calcula os timings finais ao executar kscreen-doctor addCustomMode.",
        ),
    ]
    .join("\n")
}

pub fn run_cvt_command(args: &[String]) -> Result<()> {
    match parse_cvt_args(args)? {
        CvtCliAction::Help => {
            println!("{CVT_USAGE}");
            Ok(())
        }
        CvtCliAction::Compute {
            width,
            height,
            refresh_mhz,
            timing,
        } => {
            let preview = compute_cvt_timing(width, height, refresh_mhz, timing)
                .map_err(|err| anyhow::anyhow!("{err}"))?;
            println!("{}", format_cvt_preview(&preview));
            Ok(())
        }
    }
}

pub fn run_recovery_guide_command(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("--help") | Some("-h") | Some("help") => {
            println!("uso: nvpanel-cli recovery-guide");
            Ok(())
        }
        None => {
            println!("{}", bootloader_recovery_guide());
            Ok(())
        }
        Some(other) => bail!("argumento desconhecido para recovery-guide: '{other}'"),
    }
}

fn parse_gamescope_hz(raw: &str) -> Result<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("taxa Hz invalida: '{raw}'");
    }
    let lower = trimmed.to_ascii_lowercase();
    let num_part = if lower.ends_with("hz") && !lower.ends_with("mhz") {
        trimmed[..trimmed.len() - 2].trim()
    } else {
        trimmed
    };
    if num_part == "0" {
        return Ok(0);
    }
    if num_part.contains('.') || num_part.contains(',') {
        let mhz = parse_hz_to_mhz(num_part)
            .map_err(|err| anyhow::anyhow!("taxa Hz invalida '{raw}': {err}"))?;
        let rounded = ((u64::from(mhz) + 500) / 1000) as u32;
        return Ok(rounded);
    }
    num_part
        .parse::<u32>()
        .with_context(|| format!("taxa Hz invalida: '{raw}'"))
}

fn format_shell_token(arg: &str) -> String {
    if arg == "%command%" {
        return arg.to_owned();
    }
    let needs_quotes = arg.is_empty()
        || arg.chars().any(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '\'' | '"' | '\\' | '$' | '`' | ';' | '&' | '|' | '<' | '>' | '(' | ')'
                )
        });
    if !needs_quotes {
        return arg.to_owned();
    }
    let escaped = arg.replace('\'', "'\\''");
    format!("'{escaped}'")
}

pub fn parse_gamescope_args(args: &[String]) -> Result<GamescopeCliAction> {
    if matches!(
        args.first().map(String::as_str),
        Some("--help") | Some("-h") | Some("help")
    ) {
        return Ok(GamescopeCliAction::Help);
    }
    if args.len() < 5 {
        bail!("{GAMESCOPE_USAGE}");
    }
    let width: u32 = args[0].trim().parse().context("largura interna invalida")?;
    let height: u32 = args[1].trim().parse().context("altura interna invalida")?;
    let output_width: u32 = args[2]
        .trim()
        .parse()
        .context("largura de saida invalida")?;
    let output_height: u32 = args[3].trim().parse().context("altura de saida invalida")?;
    let refresh_hz = parse_gamescope_hz(&args[4])?;

    let mut stretch = true;
    let mut command_parts: Vec<String> = Vec::new();
    let mut idx = 5;
    while idx < args.len() {
        match args[idx].as_str() {
            "--no-stretch" => {
                stretch = false;
                idx += 1;
            }
            "--" => {
                command_parts.extend(args[idx + 1..].iter().cloned());
                break;
            }
            other => bail!("opcao desconhecida para gamescope: {other}"),
        }
    }

    let config = GamescopeConfig {
        enabled: true,
        width,
        height,
        output_width,
        output_height,
        refresh_hz,
        stretch,
    };
    config.validate().map_err(|err| anyhow::anyhow!("{err}"))?;
    if command_parts
        .iter()
        .any(|part| part.chars().any(char::is_control))
    {
        bail!("comando gamescope nao pode conter caracteres de controle");
    }

    Ok(GamescopeCliAction::Format {
        config,
        command_parts,
    })
}

pub fn format_gamescope_command(
    config: &GamescopeConfig,
    command_parts: &[String],
) -> Result<String> {
    let target = command_parts
        .iter()
        .map(|part| format_shell_token(part))
        .collect::<Vec<_>>()
        .join(" ");
    config
        .format_command(&target)
        .map_err(|err| anyhow::anyhow!("{err}"))
}

pub fn run_gamescope_command(args: &[String]) -> Result<()> {
    match parse_gamescope_args(args)? {
        GamescopeCliAction::Help => {
            println!("{GAMESCOPE_USAGE}");
            Ok(())
        }
        GamescopeCliAction::Format {
            config,
            command_parts,
        } => {
            let line = format_gamescope_command(&config, &command_parts)?;
            println!("{line}");
            Ok(())
        }
    }
}

pub fn parse_profile_validate_args(args: &[String]) -> Result<ProfileValidateCliAction> {
    match args {
        [flag] if matches!(flag.as_str(), "--help" | "-h" | "help") => {
            Ok(ProfileValidateCliAction::Help)
        }
        [path] if !path.trim().is_empty() && !path.starts_with('-') => {
            Ok(ProfileValidateCliAction::Validate(PathBuf::from(path)))
        }
        _ => bail!("{PROFILE_VALIDATE_USAGE}"),
    }
}

pub fn format_profile_validation_summary(path: &Path, profile: &GpuProfile) -> String {
    let power_str = if profile.power_limit_mw == 0 {
        String::from("default (VBIOS)")
    } else {
        format!("{:.1} W", f64::from(profile.power_limit_mw) / 1000.0)
    };
    let temp_str = if profile.temp_limit_c == 0 {
        String::from("default (VBIOS)")
    } else {
        format!("{} C", profile.temp_limit_c)
    };
    let core_str = match profile.core.mode {
        CoreMode::NvmlOffset => {
            if profile.core.locked_max_clock_mhz > 0 {
                format!(
                    "NvmlOffset ({:+} MHz, locked max {} MHz)",
                    profile.core.offset_mhz, profile.core.locked_max_clock_mhz
                )
            } else {
                format!("NvmlOffset ({:+} MHz)", profile.core.offset_mhz)
            }
        }
        CoreMode::NvApiVfCurve => format!(
            "NvApiVfCurve ({} point offsets, base {:+} MHz)",
            profile.core.point_offsets_khz.len(),
            profile.core.offset_mhz
        ),
    };
    let fan_str = match profile.fan.mode {
        FanMode::Auto => String::from("Auto"),
        FanMode::Manual => format!("Manual ({}%)", profile.fan.speed_percent),
        FanMode::Curve => format!(
            "Curve ({} points, hysteresis {} C, critical {} C)",
            profile.fan_curve.points.len(),
            profile.fan_curve.hysteresis_c,
            profile.fan_curve.critical_temp_c
        ),
    };

    let mut lines = vec![
        format!("Profile valid: {}", path.display()),
        format!("  Name:        {}", profile.name),
        format!("  Power Limit: {power_str}"),
        format!("  Temp Limit:  {temp_str}"),
        format!("  Core:        {core_str}"),
        format!("  Mem Offset:  {:+} MHz", profile.mem_offset_mhz),
        format!("  Fan:         {fan_str}"),
        format!("  env_3d vars: {}", profile.env_3d.len()),
    ];

    if profile.auto_switch || !profile.process_name.is_empty() {
        lines.push(format!(
            "  Auto-switch: {} (process: '{}')",
            profile.auto_switch, profile.process_name
        ));
    }
    if profile.has_vibrance_override {
        lines.push(format!("  Vibrance:    {}", profile.vibrance_override));
    }
    if profile.gamescope.enabled {
        lines.push(format!(
            "  Gamescope:   {}x{} -> {}x{} @ {} Hz (stretch={})",
            profile.gamescope.width,
            profile.gamescope.height,
            profile.gamescope.output_width,
            profile.gamescope.output_height,
            profile.gamescope.refresh_hz,
            profile.gamescope.stretch
        ));
    }

    lines.join("\n")
}

pub fn validate_profile_file(path: &Path) -> Result<GpuProfile> {
    let file = File::open(path)
        .with_context(|| format!("failed to open profile file '{}'", path.display()))?;
    let mut raw = String::new();
    let read_bytes = file
        .take(MAX_PROFILE_TOML_BYTES + 1)
        .read_to_string(&mut raw)
        .with_context(|| format!("failed to read profile file '{}'", path.display()))?;
    if (read_bytes as u64) > MAX_PROFILE_TOML_BYTES {
        bail!(
            "profile file '{}' exceeds maximum size of {} bytes",
            path.display(),
            MAX_PROFILE_TOML_BYTES
        );
    }
    GpuProfile::from_toml_str(&raw)
        .map_err(|err| anyhow::anyhow!("invalid profile '{}': {err}", path.display()))
}

pub fn run_profiles_validate_command(args: &[String]) -> Result<()> {
    match parse_profile_validate_args(args)? {
        ProfileValidateCliAction::Help => {
            println!("{PROFILE_VALIDATE_USAGE}");
            Ok(())
        }
        ProfileValidateCliAction::Validate(path) => {
            let profile = validate_profile_file(&path)?;
            println!("{}", format_profile_validation_summary(&path, &profile));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|i| (*i).to_owned()).collect()
    }

    #[test]
    fn parse_cvt_args_supports_reduced_full_decimals_and_help() {
        assert_eq!(parse_cvt_args(&s(&["--help"])).unwrap(), CvtCliAction::Help);
        assert_eq!(
            parse_cvt_args(&s(&["1920", "1080", "143,998"])).unwrap(),
            CvtCliAction::Compute {
                width: 1920,
                height: 1080,
                refresh_mhz: 143_998,
                timing: TimingStandard::ReducedV2,
            }
        );
        assert_eq!(
            parse_cvt_args(&s(&["1920", "1080", "180", "--timing", "native"])).unwrap(),
            CvtCliAction::Compute {
                width: 1920,
                height: 1080,
                refresh_mhz: 180_000,
                timing: TimingStandard::NativeMatched,
            }
        );
        assert_eq!(
            parse_cvt_args(&s(&["1920", "1080", "180", "--timing", "full"])).unwrap(),
            CvtCliAction::Compute {
                width: 1920,
                height: 1080,
                refresh_mhz: 180_000,
                timing: TimingStandard::Full,
            }
        );
        assert_eq!(
            parse_cvt_args(&s(&["2560", "1440", "144", "--timing=reduced"])).unwrap(),
            CvtCliAction::Compute {
                width: 2560,
                height: 1440,
                refresh_mhz: 144_000,
                timing: TimingStandard::Reduced,
            }
        );
        assert!(parse_cvt_args(&s(&["1920", "1080"])).is_err());
        assert!(parse_cvt_args(&s(&["1920", "1080", "60", "--timing", "gtf"])).is_err());
    }

    #[test]
    fn format_cvt_preview_contains_expected_fields_without_forbidden_chars() {
        let preview = compute_cvt_timing(1920, 1080, 60_000, TimingStandard::Reduced).unwrap();
        let text = format_cvt_preview(&preview);
        for needle in [
            "CVT-RB v1 (reduced)",
            "138.500 MHz",
            "2080 / 160 px",
            "1111 / 31 linhas",
            "Bandwidth RGB 8b:",
            "Bandwidth RGB10b:",
            "kscreen-doctor addCustomMode",
        ] {
            assert!(text.contains(needle), "campo ausente: '{needle}'\n{text}");
        }
        assert!(!text.contains('\u{2013}'));
        assert!(!text.contains('\u{2014}'));
    }

    #[test]
    fn parse_and_format_gamescope_accepts_hz_suffix_decimals_and_safe_quoting() {
        assert_eq!(
            parse_gamescope_args(&s(&["--help"])).unwrap(),
            GamescopeCliAction::Help
        );

        let GamescopeCliAction::Format {
            config,
            command_parts,
        } = parse_gamescope_args(&s(&[
            "1280",
            "1080",
            "1920",
            "1080",
            "170Hz",
            "--",
            "%command%",
        ]))
        .unwrap()
        else {
            panic!("esperava Format");
        };
        assert_eq!(config.refresh_hz, 170);
        assert_eq!(
            format_gamescope_command(&config, &command_parts).unwrap(),
            "gamescope -w 1280 -h 1080 -W 1920 -H 1080 -S stretch -r 170 -- %command%"
        );

        let GamescopeCliAction::Format {
            config: dec_cfg,
            command_parts: dec_parts,
        } = parse_gamescope_args(&s(&[
            "1280",
            "1080",
            "1920",
            "1080",
            "169.908",
            "--no-stretch",
            "--",
            "meu jogo",
            "--flag",
        ]))
        .unwrap()
        else {
            panic!("esperava Format");
        };
        assert_eq!(dec_cfg.refresh_hz, 170);
        assert!(!dec_cfg.stretch);
        assert_eq!(
            format_gamescope_command(&dec_cfg, &dec_parts).unwrap(),
            "gamescope -w 1280 -h 1080 -W 1920 -H 1080 -r 170 -- 'meu jogo' --flag"
        );

        assert!(parse_gamescope_args(&s(&["1280", "1080", "1920", "1080"])).is_err());
        assert!(parse_gamescope_args(&s(&["1280", "1080", "1920", "1080", "abc"])).is_err());
        assert!(parse_gamescope_args(&s(&["1280", "1080", "1920", "1080", "10"])).is_err());
    }

    #[test]
    fn parse_and_validate_profile_file_handles_valid_and_invalid_profiles() {
        assert_eq!(
            parse_profile_validate_args(&s(&["--help"])).unwrap(),
            ProfileValidateCliAction::Help
        );
        assert!(parse_profile_validate_args(&s(&[])).is_err());
        assert!(parse_profile_validate_args(&s(&["a.toml", "b.toml"])).is_err());
        assert!(parse_profile_validate_args(&s(&["--unknown"])).is_err());

        let dir =
            std::env::temp_dir().join(format!("nvpanel-cli-validate-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let valid_path = dir.join("valid.toml");
        let mut prof = GpuProfile::stock_default();
        prof.name = String::from("gaming");
        prof.power_limit_mw = 135_000;
        prof.core.offset_mhz = 75;
        prof.mem_offset_mhz = 300;
        prof.env_3d
            .insert(String::from("DXVK_FRAME_RATE"), String::from("144"));
        std::fs::write(&valid_path, prof.to_toml_string().unwrap()).unwrap();

        let loaded = validate_profile_file(&valid_path).unwrap();
        assert_eq!(loaded.name, "gaming");
        let summary = format_profile_validation_summary(&valid_path, &loaded);
        assert!(summary.contains("Profile valid:"));
        assert!(summary.contains("Name:        gaming"));
        assert!(summary.contains("135.0 W"));
        assert!(summary.contains("env_3d vars: 1"));

        let bad_fan_path = dir.join("bad_fan.toml");
        let bad_fan_toml = prof
            .to_toml_string()
            .unwrap()
            .replace("speed_percent = 0", "speed_percent = 150");
        std::fs::write(&bad_fan_path, bad_fan_toml).unwrap();
        let fan_err = validate_profile_file(&bad_fan_path).unwrap_err();
        assert!(fan_err.to_string().contains("150"));

        let bad_env_path = dir.join("bad_env.toml");
        let bad_env_toml = prof
            .to_toml_string()
            .unwrap()
            .replace("DXVK_FRAME_RATE", "LD_PRELOAD");
        std::fs::write(&bad_env_path, bad_env_toml).unwrap();
        let env_err = validate_profile_file(&bad_env_path).unwrap_err();
        assert!(env_err.to_string().contains("LD_PRELOAD"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
