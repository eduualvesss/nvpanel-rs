//! Subcomandos puros somente leitura de apoio (`cvt` e `recovery-guide`).
//!
//! Nao usam D-Bus, nao acessam disco do sistema e nao escrevem em hardware.

use anyhow::{bail, Context, Result};
use nvpanel_core::{
    bootloader_recovery_guide, compute_cvt_timing, parse_hz_to_mhz, CvtTimingPreview,
    TimingStandard,
};

const CVT_USAGE: &str =
    "uso: nvpanel-cli cvt <width> <height> <refresh_hz> [--timing reduced|full]";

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
    match raw.to_ascii_lowercase().as_str() {
        "reduced" => Ok(TimingStandard::Reduced),
        "full" => Ok(TimingStandard::Full),
        other => bail!("timing invalido '{other}': use 'reduced' ou 'full'"),
    }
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
        [] => TimingStandard::Reduced,
        [flag, val] if flag == "--timing" => parse_timing(val)?,
        [single] if single.starts_with("--timing=") => {
            parse_timing(&single["--timing=".len()..])?
        }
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
        TimingStandard::Reduced => "CVT-RB (reduced)",
        TimingStandard::Full => "CVT 1.2 (full)",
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
                timing: TimingStandard::Reduced,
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
            "CVT-RB (reduced)",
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
}
