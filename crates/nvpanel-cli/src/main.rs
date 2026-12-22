//! Cliente CLI puro de `org.nvpanel.Daemon` (System D-Bus) e `org.nvpanel.Kde` (Session D-Bus), sem root.

use anyhow::{bail, Context, Result};
use nvpanel_cli::display::{execute_display_command, parse_display_args};
use nvpanel_cli::kde_proxy::connect_kde;
use nvpanel_cli::proxy::{connect_daemon, format_dbus_error};
use nvpanel_cli::runner::{execute_with_lease, parse_run_args};
use nvpanel_cli::tools::{run_cvt_command, run_recovery_guide_command};
use nvpanel_core::{FanMode, GamescopeConfig};

fn daemon_dbus_err(action: &str, err: zbus::Error) -> anyhow::Error {
    format_dbus_error(
        "org.nvpanel.Daemon",
        "systemctl status nvpanel-daemon.service",
        action,
        err,
    )
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    match args.first().map(String::as_str) {
        Some("status") => run_status().await,
        Some("vf-curve") => run_vf_curve().await,
        Some("profiles") => run_profiles(&args[1..]).await,
        Some("leases") => run_leases().await,
        Some("logs") => run_logs(&args[1..]).await,
        Some("gamescope") => run_gamescope(&args[1..]),
        Some("reset") => run_reset().await,
        Some("display") => {
            let cmd = parse_display_args(&args[1..])?;
            execute_display_command(cmd).await
        }
        Some("run") => {
            let parsed = parse_run_args(&args[1..])?;
            let code = execute_with_lease(&parsed).await?;
            std::process::exit(code);
        }
        Some("cvt") => run_cvt_command(&args[1..]),
        Some("recovery-guide") => run_recovery_guide_command(&args[1..]),
        Some("--help") | Some("-h") | Some("help") | None => {
            print_usage();
            Ok(())
        }
        Some(other) => {
            print_usage();
            bail!("subcomando desconhecido: {other}");
        }
    }
}

fn print_usage() {
    println!("Uso:");
    println!("  nvpanel-cli status");
    println!("  nvpanel-cli vf-curve");
    println!("  nvpanel-cli profiles list");
    println!("  nvpanel-cli profiles show <name>");
    println!("  nvpanel-cli profiles apply <name>");
    println!("  nvpanel-cli profiles delete <name>");
    println!("  nvpanel-cli leases");
    println!("  nvpanel-cli logs [--daemon|--kde]");
    println!("  nvpanel-cli gamescope <w> <h> <out_w> <out_h> <hz> [--no-stretch] [-- <cmd...>]");
    println!("  nvpanel-cli reset");
    println!("  nvpanel-cli run --profile <name> -- <cmd> [args...]");
    println!("  nvpanel-cli display list");
    println!("  nvpanel-cli display diagnostics");
    println!("  nvpanel-cli display pending");
    println!("  nvpanel-cli display add-mode <output> <width> <height> <refresh_mhz> [--timing reduced|full]");
    println!("  nvpanel-cli display remove-mode <output> <index>");
    println!("  nvpanel-cli display apply-mode <output> <mode_id>");
    println!("  nvpanel-cli display confirm <token>");
    println!("  nvpanel-cli display revert");
    println!("  nvpanel-cli display set-icc <output> <sdr|hdr> <path|--reset>");
    println!("  nvpanel-cli display set-vibrance <output> <value>");
    println!(
        "  nvpanel-cli display set-color-output <output> <rgb|ycbcr444|ycbcr422> <full|limited>"
    );
    println!("  nvpanel-cli display calibrate <output> [--target sdr|hdr] [--brightness <F>] [--contrast <F>] [--gamma <F>] [--gamma-r <F>] [--gamma-g <F>] [--gamma-b <F>] [--reset]");
    println!("  nvpanel-cli display reapply-color");
    println!("  nvpanel-cli cvt <width> <height> <refresh_hz> [--timing reduced|full]");
    println!("  nvpanel-cli recovery-guide");
}

fn format_pstate(pstate: u8) -> String {
    if pstate == u8::MAX {
        String::from("Unknown")
    } else {
        format!("P{pstate}")
    }
}

async fn run_status() -> Result<()> {
    let (_conn, proxy) = connect_daemon().await?;
    let telemetry = proxy
        .get_telemetry()
        .await
        .map_err(|err| daemon_dbus_err("falha ao consultar GetTelemetry no nvpanel-daemon", err))?;
    let diag = proxy.get_diagnostics().await.map_err(|err| {
        daemon_dbus_err("falha ao consultar GetDiagnostics no nvpanel-daemon", err)
    })?;

    println!("=== Telemetria GPU ===");
    println!(
        "GPU #{}:           {} ({})",
        telemetry.gpu_index, telemetry.name, telemetry.pci_bus_id
    );
    println!("Driver:           {}", telemetry.driver_version);
    println!("Perfil ativo:     {}", telemetry.active_profile);
    println!("Leases ativos:    {}", telemetry.active_lease_count);
    println!("P-State:          {}", format_pstate(telemetry.pstate));
    if telemetry.temp_max_limit_c > 0 && telemetry.temp_min_limit_c > 0 {
        println!(
            "Temperatura:      {} C (limite {} C / padrao {} C | faixa {}..={} C)",
            telemetry.temp_c,
            telemetry.temp_limit_c,
            telemetry.default_temp_limit_c,
            telemetry.temp_min_limit_c,
            telemetry.temp_max_limit_c
        );
    } else {
        println!(
            "Temperatura:      {} C (limite {} C / padrao {} C)",
            telemetry.temp_c, telemetry.temp_limit_c, telemetry.default_temp_limit_c
        );
    }
    println!(
        "VRAM:             {} MiB / {} MiB",
        telemetry.vram_used_mb, telemetry.vram_total_mb
    );
    let fan_policy = match telemetry.fan_control_policy {
        FanMode::Auto => "Auto",
        FanMode::Manual => "Manual",
        FanMode::Curve => "Curve",
    };
    println!("Fan Policy:       {fan_policy}");
    println!(
        "Consumo / Limite: {:.1} W / {:.1} W (padrao {:.1} W | faixa {:.1} W .. {:.1} W)",
        f64::from(telemetry.power_draw_mw) / 1000.0,
        f64::from(telemetry.power_limit_mw) / 1000.0,
        f64::from(telemetry.power_default_mw) / 1000.0,
        f64::from(telemetry.power_min_mw) / 1000.0,
        f64::from(telemetry.power_max_mw) / 1000.0
    );
    println!(
        "Clocks:           Core {} MHz ({:+} MHz) | Mem {} MHz ({:+} MHz)",
        telemetry.core_clock_mhz,
        telemetry.core_offset_mhz,
        telemetry.mem_clock_mhz,
        telemetry.mem_offset_mhz
    );
    if telemetry.fan_speeds_percent.is_empty() {
        println!("Ventoinhas:       nenhuma reportada");
    } else {
        let fans: Vec<String> = telemetry
            .fan_speeds_percent
            .iter()
            .enumerate()
            .map(|(i, pct)| format!("#{i}={pct}%"))
            .collect();
        println!("Ventoinhas:       {}", fans.join(", "));
    }

    println!();
    println!("=== Diagnostico do Sistema ===");
    println!("Daemon versao:    {}", diag.daemon_version);
    println!("NVML disponivel:  {}", diag.nvml_available);
    println!("NvAPI disponivel: {}", diag.nvapi_available);
    println!("VF write valid.:  {}", diag.vf_write_validated);
    println!("Locked clocks:    {}", diag.locked_clocks_supported);
    println!("VF clock divisor: {}x", diag.vf_clock_divisor);
    println!("NVKMS acessivel:  {}", diag.nvkms_device_accessible);
    println!("drm_modeset:      {}", diag.drm_modeset);
    println!("drm_fbdev:        {}", diag.drm_fbdev);
    println!("safe_mode_active: {}", diag.safe_mode_active);
    if !diag.safe_mode_reason.is_empty() {
        println!("safe_mode_reason: {}", diag.safe_mode_reason);
    }

    Ok(())
}

async fn run_vf_curve() -> Result<()> {
    let (_conn, proxy) = connect_daemon().await?;
    let points = proxy
        .get_vf_curve()
        .await
        .map_err(|err| daemon_dbus_err("falha ao consultar GetVfCurve no nvpanel-daemon", err))?;
    let diag = match proxy.get_diagnostics().await {
        Ok(d) => Some(d),
        Err(err) => {
            eprintln!(
                "nvpanel-cli: aviso: {}",
                daemon_dbus_err("falha ao consultar GetDiagnostics no nvpanel-daemon", err)
            );
            None
        }
    };

    println!("=== Curva V/F (normalizada GPCCLK) ===");
    if let Some(d) = diag {
        println!("Divisor dominio:  {}x", d.vf_clock_divisor);
    }
    println!("Pontos validos:   {}", points.len());

    if points.is_empty() {
        println!("Nenhum ponto V/F retornado.");
        return Ok(());
    }

    println!();
    println!("idx | voltage_mV | base_MHz | effective_MHz | offset_MHz");
    println!("----+------------+----------+---------------+-----------");
    for p in &points {
        println!(
            "{:>3} | {:>10.2} | {:>8.1} | {:>13.1} | {:>+10.1}",
            p.index,
            f64::from(p.voltage_uv) / 1000.0,
            f64::from(p.base_freq_khz) / 1000.0,
            f64::from(p.effective_freq_khz) / 1000.0,
            f64::from(p.offset_khz) / 1000.0
        );
    }

    Ok(())
}

async fn run_profiles(args: &[String]) -> Result<()> {
    let (_conn, proxy) = connect_daemon().await?;

    match args.first().map(String::as_str) {
        Some("list") => {
            let names = proxy
                .list_profiles()
                .await
                .map_err(|err| daemon_dbus_err("falha ao listar perfis", err))?;
            if names.is_empty() {
                println!("Nenhum perfil salvo.");
            } else {
                for name in names {
                    println!("{name}");
                }
            }
            Ok(())
        }
        Some("show") => {
            let name = args
                .get(1)
                .context("uso: nvpanel-cli profiles show <name>")?;
            let profile = proxy.get_profile(name).await.map_err(|err| {
                daemon_dbus_err(&format!("falha ao carregar perfil '{name}'"), err)
            })?;
            let toml = profile
                .to_toml_string()
                .context("falha ao formatar perfil em TOML")?;
            print!("{toml}");
            Ok(())
        }
        Some("apply") => {
            let name = args
                .get(1)
                .context("uso: nvpanel-cli profiles apply <name>")?;
            proxy.apply_saved_profile(name).await.map_err(|err| {
                daemon_dbus_err(&format!("falha ao aplicar perfil '{name}'"), err)
            })?;
            println!("Perfil '{name}' aplicado.");
            Ok(())
        }
        Some("delete") => {
            let name = args
                .get(1)
                .context("uso: nvpanel-cli profiles delete <name>")?;
            proxy.delete_profile(name).await.map_err(|err| {
                daemon_dbus_err(&format!("falha ao remover perfil '{name}'"), err)
            })?;
            println!("Perfil '{name}' removido.");
            Ok(())
        }
        _ => bail!("uso: nvpanel-cli profiles <list|show <name>|apply <name>|delete <name>>"),
    }
}

async fn run_leases() -> Result<()> {
    let (_conn, proxy) = connect_daemon().await?;
    let leases = proxy
        .list_leases()
        .await
        .map_err(|err| daemon_dbus_err("falha ao listar leases ativos", err))?;

    if leases.is_empty() {
        println!("Nenhum lease ativo.");
        return Ok(());
    }

    println!("lease_id | profile | pid | owner | acquired_unix");
    println!("---------+---------+-----+-------+--------------");
    for lease in leases {
        println!(
            "{} | {} | {} | {} | {}",
            lease.lease_id,
            lease.profile_name,
            lease.pid,
            lease.owner_bus_name,
            lease.acquired_unix_secs
        );
    }

    Ok(())
}

async fn run_logs(args: &[String]) -> Result<()> {
    let (show_daemon, show_kde) = match args.first().map(String::as_str) {
        None => (true, true),
        Some("--daemon") if args.len() == 1 => (true, false),
        Some("--kde") if args.len() == 1 => (false, true),
        _ => bail!("uso: nvpanel-cli logs [--daemon|--kde]"),
    };

    if show_daemon {
        println!("=== Logs nvpanel-daemon ===");
        match connect_daemon().await {
            Ok((_conn, proxy)) => match proxy.get_recent_logs().await {
                Ok(entries) if entries.is_empty() => println!("(nenhum evento recente)"),
                Ok(entries) => {
                    for (ts_ms, cat, msg) in entries {
                        println!("[{ts_ms}] [{cat}] {msg}");
                    }
                }
                Err(err) => println!(
                    "Erro: {}",
                    daemon_dbus_err("falha ao consultar GetRecentLogs", err)
                ),
            },
            Err(err) => println!("Daemon indisponivel: {err}"),
        }
    }

    if show_kde {
        if show_daemon {
            println!();
        }
        println!("=== Logs nvpanel-kde ===");
        match connect_kde().await {
            Ok((_conn, proxy)) => match proxy.get_recent_logs().await {
                Ok(entries) if entries.is_empty() => println!("(nenhum evento recente)"),
                Ok(entries) => {
                    for (ts_ms, cat, msg) in entries {
                        println!("[{ts_ms}] [{cat}] {msg}");
                    }
                }
                Err(err) => println!(
                    "Erro: {}",
                    format_dbus_error(
                        "org.nvpanel.Kde",
                        "systemctl --user status nvpanel-kde.service",
                        "falha ao consultar GetRecentLogs",
                        err,
                    )
                ),
            },
            Err(err) => println!("Agente KDE indisponivel: {err}"),
        }
    }

    Ok(())
}

fn run_gamescope(args: &[String]) -> Result<()> {
    if args.len() < 5 {
        bail!(
            "uso: nvpanel-cli gamescope <w> <h> <out_w> <out_h> <hz> [--no-stretch] [-- <cmd...>]"
        );
    }
    let width: u32 = args[0].parse().context("largura interna invalida")?;
    let height: u32 = args[1].parse().context("altura interna invalida")?;
    let output_width: u32 = args[2].parse().context("largura de saida invalida")?;
    let output_height: u32 = args[3].parse().context("altura de saida invalida")?;
    let refresh_hz: u32 = args[4].parse().context("taxa Hz invalida")?;

    let mut stretch = true;
    let mut cmd_parts: Vec<String> = Vec::new();
    let mut idx = 5;
    while idx < args.len() {
        match args[idx].as_str() {
            "--no-stretch" => {
                stretch = false;
                idx += 1;
            }
            "--" => {
                cmd_parts.extend(args[idx + 1..].iter().cloned());
                break;
            }
            other => bail!("opcao desconhecida para gamescope: {other}"),
        }
    }

    let cfg = GamescopeConfig {
        enabled: true,
        width,
        height,
        output_width,
        output_height,
        refresh_hz,
        stretch,
    };
    let target = cmd_parts.join(" ");
    let line = cfg.format_command(&target)?;
    println!("{line}");
    Ok(())
}

async fn run_reset() -> Result<()> {
    let (_conn, proxy) = connect_daemon().await?;
    proxy
        .reset_to_stock()
        .await
        .map_err(|err| daemon_dbus_err("falha ao executar ResetToStock no nvpanel-daemon", err))?;
    println!("GPU restaurada para configuracoes de fabrica (stock).");
    Ok(())
}
