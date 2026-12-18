//! Parsing e execucao dos subcomandos `nvpanel-cli display ...` via Session D-Bus.

use crate::kde_proxy::connect_kde;
use anyhow::{bail, Context, Result};
use nvpanel_core::{ColorProfileTarget, CustomModeRequest, DisplayModeInfo, TimingStandard};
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
        _ => bail!(
            "uso: nvpanel-cli display <list|diagnostics|pending|add-mode|remove-mode|apply-mode|confirm|revert|set-icc|set-vibrance>"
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

pub async fn execute_display_command(cmd: DisplayCommand) -> Result<()> {
    let (_conn, proxy) = connect_kde().await?;

    match cmd {
        DisplayCommand::List => {
            let outputs = proxy
                .list_outputs()
                .await
                .context("falha ao consultar ListOutputs no nvpanel-kde")?;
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
                        "(nenhum / sRGB)"
                    } else {
                        out.hdr_icc_path.as_str()
                    }
                );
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
            let diag = proxy
                .get_diagnostics()
                .await
                .context("falha ao consultar GetDiagnostics no nvpanel-kde")?;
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
            let pending = proxy
                .get_pending_change()
                .await
                .context("falha ao consultar GetPendingChange no nvpanel-kde")?;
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
            proxy
                .add_custom_mode(&req)
                .await
                .context("falha ao adicionar modo customizado no nvpanel-kde")?;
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
                .context("falha ao remover modo customizado no nvpanel-kde")?;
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
                .context("falha ao aplicar modo de display no nvpanel-kde")?;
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
            proxy
                .confirm_display_change(&token)
                .await
                .context("falha ao confirmar mudanca de display no nvpanel-kde")?;
            println!("Mudanca de display confirmada (token {token}).");
            Ok(())
        }
        DisplayCommand::Revert => {
            proxy
                .revert_display_change()
                .await
                .context("falha ao reverter mudanca de display no nvpanel-kde")?;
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
            proxy
                .set_icc_profile(&output_name, target, &icc_path)
                .await
                .context("falha ao configurar perfil ICC no nvpanel-kde")?;
            if icc_path.is_empty() {
                println!(
                    "Perfil de cor {target_label} da saida {output_name} restaurado para sRGB."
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
                .context("falha ao ajustar Digital Vibrance no nvpanel-kde")?;
            println!("Digital Vibrance da saida {output_name} ajustado para {value}.");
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
}
