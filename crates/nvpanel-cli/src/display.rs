//! Parsing e execucao dos subcomandos `nvpanel-cli display ...` via Session D-Bus.

use crate::kde_proxy::connect_kde;
use crate::proxy::format_dbus_error;
use anyhow::{bail, Context, Result};
use nvpanel_core::{
    ColorCalibration, ColorProfileTarget, ColorRangeKind, ColorSpaceKind, CustomModeRequest,
    DisplayModeInfo, TimingStandard,
};
use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayCommand {
    List,
    Diagnostics,
    Pending,
    AddMode(CustomModeRequest),
    RemoveMode {
        output_name: String,
        mode_index: u32,
    },
    ApplyMode {
        output_name: String,
        mode_id: String,
    },
    Confirm {
        token: String,
    },
    Revert,
    SetIcc {
        output_name: String,
        target: ColorProfileTarget,
        icc_path: String,
    },
    SetVibrance {
        output_name: String,
        value: i32,
    },
    SetColorOutput {
        output_name: String,
        color_space: ColorSpaceKind,
        color_range: ColorRangeKind,
    },
    Calibrate {
        output_name: String,
        target: ColorProfileTarget,
        calibration: ColorCalibration,
    },
    ReapplyColor,
}

pub fn parse_display_args(args: &[String]) -> Result<DisplayCommand> {
    match args.first().map(String::as_str) {
        Some("list") => {
            if args.len() != 1 {
                bail!("uso: nvpanel-cli display list");
            }
            Ok(DisplayCommand::List)
        }
        Some("diagnostics") => {
            if args.len() != 1 {
                bail!("uso: nvpanel-cli display diagnostics");
            }
            Ok(DisplayCommand::Diagnostics)
        }
        Some("pending") => {
            if args.len() != 1 {
                bail!("uso: nvpanel-cli display pending");
            }
            Ok(DisplayCommand::Pending)
        }
        Some("add-mode") => parse_add_mode(&args[1..]),
        Some("remove-mode") => {
            if args.len() != 3 {
                bail!("uso: nvpanel-cli display remove-mode <output> <index>");
            }
            let output_name = args[1].clone();
            let mode_index: u32 = args[2]
                .parse()
                .with_context(|| format!("indice de modo customizado invalido: '{}'", args[2]))?;
            Ok(DisplayCommand::RemoveMode {
                output_name,
                mode_index,
            })
        }
        Some("apply-mode") => {
            if args.len() != 3 {
                bail!("uso: nvpanel-cli display apply-mode <output> <mode_id>");
            }
            Ok(DisplayCommand::ApplyMode {
                output_name: args[1].clone(),
                mode_id: args[2].clone(),
            })
        }
        Some("confirm") => {
            if args.len() != 2 {
                bail!("uso: nvpanel-cli display confirm <token>");
            }
            Ok(DisplayCommand::Confirm {
                token: args[1].clone(),
            })
        }
        Some("revert") => {
            if args.len() != 1 {
                bail!("uso: nvpanel-cli display revert");
            }
            Ok(DisplayCommand::Revert)
        }
        Some("set-icc") => parse_set_icc(&args[1..]),
        Some("set-vibrance") => {
            if args.len() != 3 {
                bail!("uso: nvpanel-cli display set-vibrance <output> <value>");
            }
            let output_name = args[1].clone();
            let value: i32 = args[2]
                .parse()
                .with_context(|| format!("valor de vibrance invalido: '{}'", args[2]))?;
            Ok(DisplayCommand::SetVibrance { output_name, value })
        }
        Some("set-color-output") => {
            if args.len() != 4 {
                bail!("uso: nvpanel-cli display set-color-output <output> <rgb|ycbcr444|ycbcr422> <full|limited>");
            }
            let color_space = ColorSpaceKind::parse_str(&args[2])?;
            let color_range = ColorRangeKind::parse_str(&args[3])?;
            Ok(DisplayCommand::SetColorOutput {
                output_name: args[1].clone(),
                color_space,
                color_range,
            })
        }
        Some("calibrate") => parse_calibrate(&args[1..]),
        Some("reapply-color") => {
            if args.len() != 1 {
                bail!("uso: nvpanel-cli display reapply-color");
            }
            Ok(DisplayCommand::ReapplyColor)
        }
        _ => bail!(
            "uso: nvpanel-cli display <list|diagnostics|pending|add-mode|remove-mode|apply-mode|confirm|revert|set-icc|set-vibrance|set-color-output|calibrate|reapply-color>"
        ),
    }
}

fn parse_add_mode(args: &[String]) -> Result<DisplayCommand> {
    if args.len() < 4 {
        bail!(
            "uso: nvpanel-cli display add-mode <output> <width> <height> <refresh_mhz> [--timing reduced|full]"
        );
    }

    let output_name = args[0].clone();
    let width: u32 = args[1]
        .parse()
        .with_context(|| format!("largura invalida: '{}'", args[1]))?;
    let height: u32 = args[2]
        .parse()
        .with_context(|| format!("altura invalida: '{}'", args[2]))?;
    let refresh_mhz: u32 = args[3]
        .parse()
        .with_context(|| format!("refresh_mhz invalido: '{}'", args[3]))?;

    let mut timing = TimingStandard::Reduced;
    let rest = &args[4..];
    match rest {
        [] => {}
        [flag, val] if flag == "--timing" => {
            timing = parse_timing(val)?;
        }
        [single] if single.starts_with("--timing=") => {
            timing = parse_timing(&single["--timing=".len()..])?;
        }
        _ => {
            bail!(
                "uso: nvpanel-cli display add-mode <output> <width> <height> <refresh_mhz> [--timing reduced|full]"
            );
        }
    }

    Ok(DisplayCommand::AddMode(CustomModeRequest {
        output_name,
        width,
        height,
        refresh_mhz,
        timing,
    }))
}

fn parse_timing(raw: &str) -> Result<TimingStandard> {
    match raw.to_ascii_lowercase().as_str() {
        "reduced" => Ok(TimingStandard::Reduced),
        "full" => Ok(TimingStandard::Full),
        _ => bail!("timing invalido '{raw}': use 'reduced' ou 'full'"),
    }
}

fn parse_set_icc(args: &[String]) -> Result<DisplayCommand> {
    if args.len() != 3 {
        bail!("uso: nvpanel-cli display set-icc <output> <sdr|hdr> <path|--reset>");
    }

    let output_name = args[0].clone();
    let target = match args[1].to_ascii_lowercase().as_str() {
        "sdr" => ColorProfileTarget::Sdr,
        "hdr" => ColorProfileTarget::Hdr,
        other => bail!("alvo de cor invalido '{other}': use 'sdr' ou 'hdr'"),
    };

    let icc_path = if args[2] == "--reset" {
        String::new()
    } else if args[2].starts_with("--") {
        bail!("opcao desconhecida '{}': use <path> ou --reset", args[2]);
    } else {
        args[2].clone()
    };

    Ok(DisplayCommand::SetIcc {
        output_name,
        target,
        icc_path,
    })
}

fn parse_target_flag(raw: &str) -> Result<ColorProfileTarget> {
    match raw.to_ascii_lowercase().as_str() {
        "sdr" => Ok(ColorProfileTarget::Sdr),
        "hdr" => Ok(ColorProfileTarget::Hdr),
        other => bail!("alvo de cor invalido '{other}': use 'sdr' ou 'hdr'"),
    }
}

fn parse_milli_i32(flag: &str, raw: &str) -> Result<i32> {
    let val: f64 = raw
        .parse()
        .with_context(|| format!("valor invalido para {flag}: '{raw}'"))?;
    if !val.is_finite() {
        bail!("valor nao finito para {flag}: '{raw}'");
    }
    let scaled = (val * 1000.0).round();
    if scaled < f64::from(i32::MIN) || scaled > f64::from(i32::MAX) {
        bail!("valor fora de escala para {flag}: '{raw}'");
    }
    Ok(scaled as i32)
}

fn parse_milli_u32(flag: &str, raw: &str) -> Result<u32> {
    let val: f64 = raw
        .parse()
        .with_context(|| format!("valor invalido para {flag}: '{raw}'"))?;
    if !val.is_finite() || val < 0.0 {
        bail!("valor invalido para {flag}: '{raw}'");
    }
    let scaled = (val * 1000.0).round();
    if scaled > f64::from(u32::MAX) {
        bail!("valor fora de escala para {flag}: '{raw}'");
    }
    Ok(scaled as u32)
}

fn parse_calibrate(args: &[String]) -> Result<DisplayCommand> {
    const USAGE: &str = "uso: nvpanel-cli display calibrate <output> [--target sdr|hdr] [--brightness <F>] [--contrast <F>] [--gamma <F>] [--gamma-r <F>] [--gamma-g <F>] [--gamma-b <F>] [--reset]";

    if args.is_empty() || args[0].starts_with("--") {
        bail!("{USAGE}");
    }

    let output_name = args[0].clone();
    let mut target = ColorProfileTarget::Sdr;
    let mut reset = false;
    let mut brightness: Option<i32> = None;
    let mut contrast: Option<u32> = None;
    let mut gamma_all: Option<u32> = None;
    let mut gamma_r: Option<u32> = None;
    let mut gamma_g: Option<u32> = None;
    let mut gamma_b: Option<u32> = None;

    let mut i = 1;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--reset" {
            reset = true;
            i += 1;
            continue;
        }

        let (flag, value) = if let Some((f, v)) = arg.split_once('=') {
            (f, v)
        } else {
            if i + 1 >= args.len() {
                bail!("valor ausente para {arg}\n{USAGE}");
            }
            i += 1;
            (arg, args[i].as_str())
        };

        match flag {
            "--target" => target = parse_target_flag(value)?,
            "--brightness" => brightness = Some(parse_milli_i32(flag, value)?),
            "--contrast" => contrast = Some(parse_milli_u32(flag, value)?),
            "--gamma" => gamma_all = Some(parse_milli_u32(flag, value)?),
            "--gamma-r" => gamma_r = Some(parse_milli_u32(flag, value)?),
            "--gamma-g" => gamma_g = Some(parse_milli_u32(flag, value)?),
            "--gamma-b" => gamma_b = Some(parse_milli_u32(flag, value)?),
            other => bail!("opcao desconhecida '{other}'\n{USAGE}"),
        }

        i += 1;
    }

    let has_adjustments = brightness.is_some()
        || contrast.is_some()
        || gamma_all.is_some()
        || gamma_r.is_some()
        || gamma_g.is_some()
        || gamma_b.is_some();

    if reset && has_adjustments {
        bail!("--reset nao pode ser combinado com --brightness/--contrast/--gamma");
    }

    let calibration = if reset {
        ColorCalibration::identity()
    } else {
        let base_gamma = gamma_all.unwrap_or(1000);
        ColorCalibration {
            brightness_milli: brightness.unwrap_or(0),
            contrast_milli: contrast.unwrap_or(1000),
            gamma_r_milli: gamma_r.unwrap_or(base_gamma),
            gamma_g_milli: gamma_g.unwrap_or(base_gamma),
            gamma_b_milli: gamma_b.unwrap_or(base_gamma),
        }
    };

    calibration
        .validate()
        .map_err(|err| anyhow::anyhow!("{err}"))?;

    Ok(DisplayCommand::Calibrate {
        output_name,
        target,
        calibration,
    })
}

fn default_color_source_label(target: ColorProfileTarget) -> &'static str {
    match target {
        ColorProfileTarget::Sdr => "sRGB",
        ColorProfileTarget::Hdr => "EDID",
    }
}

fn kde_dbus_err(action: &str, err: zbus::Error) -> anyhow::Error {
    format_dbus_error(
        "org.nvpanel.Kde",
        "systemctl --user status nvpanel-kde.service",
        action,
        err,
    )
}

pub async fn execute_display_command(cmd: DisplayCommand) -> Result<()> {
    let (_conn, proxy) = connect_kde().await?;

    match cmd {
        DisplayCommand::List => {
            let outputs = proxy.list_outputs().await.map_err(|err| {
                kde_dbus_err("falha ao consultar ListOutputs no nvpanel-kde", err)
            })?;
            if outputs.is_empty() {
                println!("Nenhuma saida de video reportada.");
                return Ok(());
            }

            for out in outputs {
                println!(
                    "=== Saida #{}: {} (enabled={}, connected={}) ===",
                    out.id, out.name, out.enabled, out.connected
                );
                println!("Modo atual:       {}", out.current_mode_id);
                println!("Escala:           {}%", out.scale_percent);
                println!("HDR ativo:        {}", out.hdr_enabled);
                println!(
                    "ICC SDR:          {}",
                    if out.sdr_icc_path.is_empty() {
                        "(nenhum / sRGB)"
                    } else {
                        out.sdr_icc_path.as_str()
                    }
                );
                println!(
                    "ICC HDR:          {}",
                    if out.hdr_icc_path.is_empty() {
                        "(nenhum / EDID)"
                    } else {
                        out.hdr_icc_path.as_str()
                    }
                );
                println!(
                    "Color Source SDR: {}",
                    if out.color_profile_source.is_empty() {
                        "(desconhecido)"
                    } else {
                        out.color_profile_source.as_str()
                    }
                );
                println!(
                    "Color Source HDR: {}",
                    if out.hdr_color_profile_source.is_empty() {
                        "(desconhecido)"
                    } else {
                        out.hdr_color_profile_source.as_str()
                    }
                );
                println!("Color Space:      {}", out.color_space.as_str());
                println!("Color Range:      {}", out.color_range.as_str());
                println!("Digital Vibrance: {}", out.vibrance);
                let modes = sort_display_modes(&out.modes);
                println!("Modos ({}):", modes.len());
                for mode in modes {
                    let mut flags = Vec::new();
                    if mode.is_current {
                        flags.push("atual");
                    }
                    if mode.is_preferred {
                        flags.push("preferido");
                    }
                    if mode.is_custom {
                        flags.push("custom");
                    }
                    let flag_str = if flags.is_empty() {
                        String::new()
                    } else {
                        format!(" [{}]", flags.join(", "))
                    };
                    println!(
                        "  {:>4} : {}x{}@{:.3} Hz{}",
                        mode.id,
                        mode.width,
                        mode.height,
                        f64::from(mode.refresh_mhz) / 1000.0,
                        flag_str
                    );
                }
            }
            Ok(())
        }
        DisplayCommand::Diagnostics => {
            let diag = proxy.get_diagnostics().await.map_err(|err| {
                kde_dbus_err("falha ao consultar GetDiagnostics no nvpanel-kde", err)
            })?;
            println!("=== Diagnostico nvpanel-kde ===");
            println!("kscreen disponivel:   {}", diag.kscreen_available);
            println!("nvkms disponivel:     {}", diag.nvkms_available);
            println!("nvkms ABI status:     {}", diag.nvkms_abi_status);
            println!(
                "nvkms driver versao:  {}",
                if diag.nvkms_driver_version.is_empty() {
                    "(indisponivel)"
                } else {
                    diag.nvkms_driver_version.as_str()
                }
            );
            println!(
                "Sessao (XDG):         {}",
                if diag.session_type.is_empty() {
                    "(desconhecida)"
                } else {
                    diag.session_type.as_str()
                }
            );
            Ok(())
        }
        DisplayCommand::Pending => {
            let pending = proxy.get_pending_change().await.map_err(|err| {
                kde_dbus_err("falha ao consultar GetPendingChange no nvpanel-kde", err)
            })?;
            if !pending.active {
                println!("Nenhuma mudanca de display pendente.");
            } else {
                println!("Mudanca de display pendente:");
                println!("  Saida:      {}", pending.output_name);
                println!("  Resumo:     {}", pending.summary);
                println!("  Token:      {}", pending.token);
                println!("  Expira em:  {} (unix)", pending.expires_unix_secs);
                println!(
                    "Confirme com: nvpanel-cli display confirm {}",
                    pending.token
                );
            }
            Ok(())
        }
        DisplayCommand::AddMode(req) => {
            proxy.add_custom_mode(&req).await.map_err(|err| {
                kde_dbus_err("falha ao adicionar modo customizado no nvpanel-kde", err)
            })?;
            println!(
                "Modo customizado adicionado em {}: {}x{}@{} mHz ({}).",
                req.output_name,
                req.width,
                req.height,
                req.refresh_mhz,
                req.timing.as_kscreen_str()
            );
            Ok(())
        }
        DisplayCommand::RemoveMode {
            output_name,
            mode_index,
        } => {
            proxy
                .remove_custom_mode(&output_name, mode_index)
                .await
                .map_err(|err| {
                    kde_dbus_err("falha ao remover modo customizado no nvpanel-kde", err)
                })?;
            println!("Modo customizado #{mode_index} removido da saida {output_name}.");
            Ok(())
        }
        DisplayCommand::ApplyMode {
            output_name,
            mode_id,
        } => {
            let pending = proxy
                .apply_mode(&output_name, &mode_id)
                .await
                .map_err(|err| {
                    kde_dbus_err("falha ao aplicar modo de display no nvpanel-kde", err)
                })?;
            println!(
                "Modo aplicado em {} ({}).",
                pending.output_name, pending.summary
            );
            println!("Token de confirmacao: {}", pending.token);
            println!(
                "AVISO: a configuracao sera revertida automaticamente em 15 segundos caso nao seja confirmada."
            );
            println!(
                "Para confirmar: nvpanel-cli display confirm {}",
                pending.token
            );
            println!("Para reverter agora: nvpanel-cli display revert");
            Ok(())
        }
        DisplayCommand::Confirm { token } => {
            proxy.confirm_display_change(&token).await.map_err(|err| {
                kde_dbus_err("falha ao confirmar mudanca de display no nvpanel-kde", err)
            })?;
            println!("Mudanca de display confirmada (token {token}).");
            Ok(())
        }
        DisplayCommand::Revert => {
            proxy.revert_display_change().await.map_err(|err| {
                kde_dbus_err("falha ao reverter mudanca de display no nvpanel-kde", err)
            })?;
            println!("Mudanca de display revertida para o modo anterior.");
            Ok(())
        }
        DisplayCommand::SetIcc {
            output_name,
            target,
            icc_path,
        } => {
            let target_label = match target {
                ColorProfileTarget::Sdr => "SDR",
                ColorProfileTarget::Hdr => "HDR",
            };
            let default_source = default_color_source_label(target);
            proxy
                .set_icc_profile(&output_name, target, &icc_path)
                .await
                .map_err(|err| {
                    kde_dbus_err("falha ao configurar perfil ICC no nvpanel-kde", err)
                })?;
            if icc_path.is_empty() {
                println!(
                    "Perfil de cor {target_label} da saida {output_name} restaurado para {default_source}."
                );
            } else {
                println!("Perfil ICC {target_label} aplicado na saida {output_name}: {icc_path}");
            }
            Ok(())
        }
        DisplayCommand::SetVibrance { output_name, value } => {
            proxy
                .set_vibrance(&output_name, value)
                .await
                .map_err(|err| {
                    kde_dbus_err("falha ao ajustar Digital Vibrance no nvpanel-kde", err)
                })?;
            println!("Digital Vibrance da saida {output_name} ajustado para {value}.");
            Ok(())
        }
        DisplayCommand::SetColorOutput {
            output_name,
            color_space,
            color_range,
        } => {
            proxy
                .set_color_output(&output_name, color_space, color_range)
                .await
                .map_err(|err| {
                    kde_dbus_err("falha ao configurar saida de cor no nvpanel-kde", err)
                })?;
            println!(
                "Saida de cor de {output_name} configurada para {} / {}.",
                color_space.as_str(),
                color_range.as_str()
            );
            Ok(())
        }
        DisplayCommand::Calibrate {
            output_name,
            target,
            calibration,
        } => {
            let target_label = match target {
                ColorProfileTarget::Sdr => "SDR",
                ColorProfileTarget::Hdr => "HDR",
            };
            let default_source = default_color_source_label(target);
            let generated = proxy
                .apply_color_calibration(&output_name, target, &calibration)
                .await
                .map_err(|err| {
                    kde_dbus_err("falha ao aplicar calibracao de cor no nvpanel-kde", err)
                })?;
            if generated.is_empty() {
                println!(
                    "Calibracao de cor {target_label} da saida {output_name} restaurada para {default_source}."
                );
            } else {
                println!(
                    "Calibracao de cor {target_label} aplicada na saida {output_name} (ICC: {generated})."
                );
            }
            Ok(())
        }
        DisplayCommand::ReapplyColor => {
            let count = proxy.reapply_saved_color().await.map_err(|err| {
                kde_dbus_err(
                    "falha ao reaplicar configuracoes salvas de cor no nvpanel-kde",
                    err,
                )
            })?;
            println!("Digital Vibrance salvo reaplicado em {count} saida(s) conectada(s).");
            Ok(())
        }
    }
}

fn compare_mode_ids(a: &str, b: &str) -> Ordering {
    match (a.parse::<u32>(), b.parse::<u32>()) {
        (Ok(na), Ok(nb)) => na.cmp(&nb).then_with(|| a.cmp(b)),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    }
}

pub(crate) fn sort_display_modes(modes: &[DisplayModeInfo]) -> Vec<&DisplayModeInfo> {
    let mut ordered: Vec<&DisplayModeInfo> = modes.iter().collect();
    ordered.sort_by(|a, b| compare_mode_ids(&a.id, &b.id));
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|i| (*i).to_owned()).collect()
    }

    #[test]
    fn parse_display_args_handles_all_subcommands() {
        assert_eq!(
            parse_display_args(&s(&["list"])).unwrap(),
            DisplayCommand::List
        );
        assert_eq!(
            parse_display_args(&s(&["diagnostics"])).unwrap(),
            DisplayCommand::Diagnostics
        );
        assert_eq!(
            parse_display_args(&s(&["pending"])).unwrap(),
            DisplayCommand::Pending
        );
        assert_eq!(
            parse_display_args(&s(&["revert"])).unwrap(),
            DisplayCommand::Revert
        );

        assert_eq!(
            parse_display_args(&s(&["add-mode", "DP-1", "1920", "1080", "75000"])).unwrap(),
            DisplayCommand::AddMode(CustomModeRequest {
                output_name: String::from("DP-1"),
                width: 1920,
                height: 1080,
                refresh_mhz: 75_000,
                timing: TimingStandard::Reduced,
            })
        );

        assert_eq!(
            parse_display_args(&s(&[
                "add-mode", "DP-1", "2560", "1440", "144000", "--timing", "full"
            ]))
            .unwrap(),
            DisplayCommand::AddMode(CustomModeRequest {
                output_name: String::from("DP-1"),
                width: 2560,
                height: 1440,
                refresh_mhz: 144_000,
                timing: TimingStandard::Full,
            })
        );

        assert_eq!(
            parse_display_args(&s(&[
                "add-mode",
                "DP-1",
                "1920",
                "1080",
                "120000",
                "--timing=reduced"
            ]))
            .unwrap(),
            DisplayCommand::AddMode(CustomModeRequest {
                output_name: String::from("DP-1"),
                width: 1920,
                height: 1080,
                refresh_mhz: 120_000,
                timing: TimingStandard::Reduced,
            })
        );

        assert_eq!(
            parse_display_args(&s(&["remove-mode", "DP-1", "0"])).unwrap(),
            DisplayCommand::RemoveMode {
                output_name: String::from("DP-1"),
                mode_index: 0,
            }
        );

        assert_eq!(
            parse_display_args(&s(&["apply-mode", "DP-1", "2"])).unwrap(),
            DisplayCommand::ApplyMode {
                output_name: String::from("DP-1"),
                mode_id: String::from("2"),
            }
        );

        assert_eq!(
            parse_display_args(&s(&["confirm", "disp-abc-1"])).unwrap(),
            DisplayCommand::Confirm {
                token: String::from("disp-abc-1"),
            }
        );

        assert_eq!(
            parse_display_args(&s(&["set-icc", "DP-1", "sdr", "/tmp/cal.icc"])).unwrap(),
            DisplayCommand::SetIcc {
                output_name: String::from("DP-1"),
                target: ColorProfileTarget::Sdr,
                icc_path: String::from("/tmp/cal.icc"),
            }
        );

        assert_eq!(
            parse_display_args(&s(&["set-icc", "DP-1", "hdr", "--reset"])).unwrap(),
            DisplayCommand::SetIcc {
                output_name: String::from("DP-1"),
                target: ColorProfileTarget::Hdr,
                icc_path: String::new(),
            }
        );

        assert_eq!(
            parse_display_args(&s(&["set-vibrance", "DP-1", "-256"])).unwrap(),
            DisplayCommand::SetVibrance {
                output_name: String::from("DP-1"),
                value: -256,
            }
        );

        assert_eq!(
            parse_display_args(&s(&["reapply-color"])).unwrap(),
            DisplayCommand::ReapplyColor
        );

        assert_eq!(
            parse_display_args(&s(&[
                "calibrate",
                "DP-1",
                "--brightness",
                "0.05",
                "--contrast",
                "1.1",
                "--gamma",
                "1.2",
                "--gamma-r",
                "1.35",
                "--gamma-b=0.95",
                "--target",
                "hdr",
            ]))
            .unwrap(),
            DisplayCommand::Calibrate {
                output_name: String::from("DP-1"),
                target: ColorProfileTarget::Hdr,
                calibration: ColorCalibration {
                    brightness_milli: 50,
                    contrast_milli: 1100,
                    gamma_r_milli: 1350,
                    gamma_g_milli: 1200,
                    gamma_b_milli: 950,
                },
            }
        );

        // Ordem invertida: --gamma-r antes de --gamma continua prevalecendo para o canal R
        assert_eq!(
            parse_display_args(&s(&[
                "calibrate",
                "DP-1",
                "--gamma-r",
                "1.05",
                "--gamma",
                "1.25",
            ]))
            .unwrap(),
            DisplayCommand::Calibrate {
                output_name: String::from("DP-1"),
                target: ColorProfileTarget::Sdr,
                calibration: ColorCalibration {
                    brightness_milli: 0,
                    contrast_milli: 1000,
                    gamma_r_milli: 1050,
                    gamma_g_milli: 1250,
                    gamma_b_milli: 1250,
                },
            }
        );

        assert_eq!(
            parse_display_args(&s(&["calibrate", "DP-1", "--target", "sdr", "--reset"])).unwrap(),
            DisplayCommand::Calibrate {
                output_name: String::from("DP-1"),
                target: ColorProfileTarget::Sdr,
                calibration: ColorCalibration::identity(),
            }
        );
    }

    #[test]
    fn parse_display_args_rejects_invalid_inputs() {
        assert!(parse_display_args(&s(&[])).is_err());
        assert!(parse_display_args(&s(&["add-mode", "DP-1", "1920"])).is_err());
        assert!(parse_display_args(&s(&[
            "add-mode", "DP-1", "1920", "1080", "60000", "--timing", "invalid"
        ]))
        .is_err());
        assert!(parse_display_args(&s(&["set-icc", "DP-1", "p3", "/a.icc"])).is_err());
        assert!(parse_display_args(&s(&["set-icc", "DP-1", "sdr", "--unknown"])).is_err());
        assert!(parse_display_args(&s(&["set-vibrance", "DP-1", "abc"])).is_err());
        assert!(parse_display_args(&s(&["reapply-color", "extra"])).is_err());
        assert!(parse_display_args(&s(&["calibrate"])).is_err());
        assert!(
            parse_display_args(&s(&["calibrate", "DP-1", "--reset", "--gamma", "1.2"])).is_err()
        );
        assert!(parse_display_args(&s(&["calibrate", "DP-1", "--brightness", "0.9"])).is_err());
        assert!(parse_display_args(&s(&["calibrate", "DP-1", "--gamma", "NaN"])).is_err());
    }

    #[test]
    fn sort_display_modes_orders_numerically_with_lexicographical_fallback() {
        let make_mode = |id: &str| DisplayModeInfo {
            id: id.to_owned(),
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
            is_current: false,
            is_preferred: false,
            is_custom: false,
        };

        let modes = vec![
            make_mode("10"),
            make_mode("custom-b"),
            make_mode("2"),
            make_mode("1"),
            make_mode("20"),
            make_mode("custom-a"),
            make_mode("9"),
        ];

        let sorted_ids: Vec<&str> = sort_display_modes(&modes)
            .into_iter()
            .map(|m| m.id.as_str())
            .collect();
        assert_eq!(
            sorted_ids,
            vec!["1", "2", "9", "10", "20", "custom-a", "custom-b"]
        );
    }

    #[test]
    fn default_color_source_label_distinguishes_sdr_srgb_from_hdr_edid() {
        assert_eq!(default_color_source_label(ColorProfileTarget::Sdr), "sRGB");
        assert_eq!(default_color_source_label(ColorProfileTarget::Hdr), "EDID");
    }
}
