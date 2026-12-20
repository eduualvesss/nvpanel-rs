//! Aba Diagnostico: status dos servicos D-Bus, seguranca/watchdog, parametros
//! de kernel NVIDIA, capacidades VBIOS/ABI, saidas de display e relatorio copiavel.

use crate::app::{format_vibrance_percent, Message, NvPanelApp, ServiceStatus};
use crate::theme::{self, BadgeTone};
use crate::views::{metric_tile, section_card, status_badge, yes_no};
use iced::widget::{button, column, container, row, text, Space};
use iced::{Alignment, Element, Length};
use nvpanel_core::DisplayOutputInfo;

fn output_mode_and_icc_labels(out: &DisplayOutputInfo) -> (String, &str, &str) {
    let mode_str = out
        .modes
        .iter()
        .find(|m| m.id == out.current_mode_id)
        .map(|m| {
            format!(
                "{}x{} @ {:.3} Hz",
                m.width,
                m.height,
                f64::from(m.refresh_mhz) / 1000.0
            )
        })
        .unwrap_or_else(|| String::from("N/D"));
    let sdr = if out.sdr_icc_path.is_empty() {
        "sRGB"
    } else {
        out.sdr_icc_path.as_str()
    };
    let hdr = if out.hdr_icc_path.is_empty() {
        "EDID"
    } else {
        out.hdr_icc_path.as_str()
    };
    (mode_str, sdr, hdr)
}

fn service_tone(status: &ServiceStatus) -> BadgeTone {
    match status {
        ServiceStatus::Connected => BadgeTone::Success,
        ServiceStatus::Connecting => BadgeTone::Warning,
        ServiceStatus::Offline(_) => BadgeTone::Danger,
    }
}

/// Gera relatorio tecnico consolidado em texto plano (sem emojis e sem travessoes longos).
pub fn build_diagnostics_report(app: &NvPanelApp) -> String {
    let mut lines = Vec::new();
    lines.push(String::from("=== nvpanel-rs Diagnostics Report ==="));

    match &app.daemon_status {
        ServiceStatus::Connected => lines.push(String::from("org.nvpanel.Daemon: Conectado")),
        ServiceStatus::Connecting => lines.push(String::from("org.nvpanel.Daemon: Conectando")),
        ServiceStatus::Offline(err) => {
            lines.push(format!("org.nvpanel.Daemon: Offline ({err})"));
        }
    }

    match &app.kde_status {
        ServiceStatus::Connected => lines.push(String::from("org.nvpanel.Kde: Conectado")),
        ServiceStatus::Connecting => lines.push(String::from("org.nvpanel.Kde: Conectando")),
        ServiceStatus::Offline(err) => {
            lines.push(format!("org.nvpanel.Kde: Offline ({err})"));
        }
    }

    lines.push(String::new());
    lines.push(String::from("[Seguranca, Kernel e Ambiente NVIDIA]"));
    if let Some(d) = &app.daemon_diagnostics {
        lines.push(format!("daemon_version: {}", d.daemon_version));
        lines.push(format!("safe_mode_active: {}", yes_no(d.safe_mode_active)));
        if !d.safe_mode_reason.is_empty() {
            lines.push(format!("safe_mode_reason: {}", d.safe_mode_reason));
        }
        lines.push(format!("nvidia_drm.modeset: {}", yes_no(d.drm_modeset)));
        lines.push(format!("nvidia_drm.fbdev: {}", yes_no(d.drm_fbdev)));
        lines.push(format!(
            "nvkms_device_accessible: {}",
            yes_no(d.nvkms_device_accessible)
        ));
        lines.push(format!("nvml_available: {}", yes_no(d.nvml_available)));
        lines.push(format!("nvapi_available: {}", yes_no(d.nvapi_available)));
        lines.push(format!(
            "locked_clocks_supported: {}",
            yes_no(d.locked_clocks_supported)
        ));
        let vf_state_label = if d.vf_write_validated {
            "habilitada"
        } else {
            "somente leitura"
        };
        lines.push(format!(
            "vf_write_validated: {} ({vf_state_label})",
            yes_no(d.vf_write_validated)
        ));
        lines.push(format!("vf_clock_divisor: {}x", d.vf_clock_divisor));
    } else {
        lines.push(String::from("daemon_diagnostics: indisponivel"));
    }

    if let Some(k) = &app.kde_diagnostics {
        lines.push(format!("kscreen_available: {}", yes_no(k.kscreen_available)));
        lines.push(format!("nvkms_available: {}", yes_no(k.nvkms_available)));
        lines.push(format!("nvkms_abi_status: {}", k.nvkms_abi_status));
        lines.push(format!("nvkms_driver_version: {}", k.nvkms_driver_version));
        lines.push(format!("session_type: {}", k.session_type));
    } else {
        lines.push(String::from("kde_diagnostics: indisponivel"));
    }

    lines.push(String::new());
    lines.push(String::from("[Hardware, VBIOS e Telemetria]"));
    lines.push(format!("vf_curve_points: {}", app.vf_curve.len()));
    if let Some(t) = &app.telemetry {
        lines.push(format!("gpu_name: {}", t.name));
        lines.push(format!("pci_bus_id: {}", t.pci_bus_id));
        lines.push(format!("driver_version: {}", t.driver_version));
        lines.push(format!(
            "power_vbios_w: min={:.1} default={:.1} max={:.1}",
            f64::from(t.power_min_mw) / 1000.0,
            f64::from(t.power_default_mw) / 1000.0,
            f64::from(t.power_max_mw) / 1000.0
        ));
        lines.push(format!(
            "power_current_w: draw={:.1} limit={:.1}",
            f64::from(t.power_draw_mw) / 1000.0,
            f64::from(t.power_limit_mw) / 1000.0
        ));
        lines.push(format!("temp_c: {}", t.temp_c));
        lines.push(format!(
            "clocks_mhz: core={} (offset {:+}) mem={} (offset {:+})",
            t.core_clock_mhz, t.core_offset_mhz, t.mem_clock_mhz, t.mem_offset_mhz
        ));
        lines.push(format!("fan_count: {}", t.fan_speeds_percent.len()));
        lines.push(format!("active_profile: {}", t.active_profile));
        lines.push(format!("active_leases: {}", t.active_lease_count));
    } else {
        lines.push(String::from("telemetry: indisponivel"));
    }

    lines.push(String::new());
    lines.push(String::from("[Saidas de Display]"));
    if app.outputs.is_empty() {
        lines.push(String::from("outputs: nenhuma"));
    } else {
        for out in &app.outputs {
            let (mode_desc, sdr, hdr) = output_mode_and_icc_labels(out);
            lines.push(format!(
                "{} | connected={} | mode={} | hdr={} | vibrance={} ({}) | sdr_icc={} | hdr_icc={}",
                out.name,
                yes_no(out.connected),
                mode_desc,
                yes_no(out.hdr_enabled),
                out.vibrance,
                format_vibrance_percent(out.vibrance),
                sdr,
                hdr
            ));
        }
    }

    lines.push(String::new());
    lines.push(String::from("[Recuperacao de Bootloader]"));
    lines.push(String::from(nvpanel_core::bootloader_recovery_summary()));

    lines.join("\n")
}

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    column![
        view_services_section(app),
        view_security_kernel_section(app),
        view_recovery_guide_section(),
        view_hardware_section(app),
        view_telemetry_and_outputs_section(app),
        Space::with_height(Length::Fixed(theme::SPACE_XS)),
    ]
    .spacing(theme::SPACE_LG)
    .width(Length::Fill)
    .into()
}

fn view_services_section(app: &NvPanelApp) -> Element<'_, Message> {
    let daemon_card = service_card(
        "org.nvpanel.Daemon (System D-Bus)",
        &app.daemon_status,
        "systemctl status nvpanel-daemon.service",
    );
    let kde_card = service_card(
        "org.nvpanel.Kde (Session D-Bus)",
        &app.kde_status,
        "systemctl --user status nvpanel-kde.service",
    );

    let actions_row_1 = row![
        button(text("Reconectar Daemon").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
            .style(theme::secondary_button_style)
            .on_press(Message::ReconnectDaemon),
        button(text("Reconectar KDE").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
            .style(theme::secondary_button_style)
            .on_press(Message::ReconnectKde),
        button(text("Atualizar Tudo").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
            .style(theme::secondary_button_style)
            .on_press(Message::ReconnectAll),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let actions_row_2 = row![
        text("Relatorio tecnico plano sem dados sensiveis.")
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fill),
        button(text("Copiar Relatorio").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
            .style(theme::primary_button_style)
            .on_press(Message::CopyDiagnosticsReport),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    section_card(
        "Status dos Servicos e Reconexao",
        column![
            row![daemon_card, kde_card]
                .spacing(theme::SPACE_MD)
                .width(Length::Fill),
            actions_row_1,
            actions_row_2,
        ]
        .spacing(theme::SPACE_MD)
        .width(Length::Fill),
    )
}

fn service_card<'a>(
    title: &'a str,
    status: &'a ServiceStatus,
    unit_hint: &'a str,
) -> Element<'a, Message> {
    let mut col = column![
        row![
            text(title).size(theme::TEXT_SM).color(theme::TEXT_PRIMARY).width(Length::Fill),
            status_badge(status.short_label(), service_tone(status)),
        ]
        .spacing(theme::SPACE_SM)
        .align_y(Alignment::Center)
        .width(Length::Fill),
        text(format!("Unit: {unit_hint}"))
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY),
    ]
    .spacing(theme::SPACE_XS)
    .width(Length::Fill);

    if let ServiceStatus::Offline(err) = status {
        col = col.push(
            text(err.clone())
                .size(theme::TEXT_XS)
                .color(theme::ACCENT_DANGER)
                .width(Length::Fill),
        );
    }

    container(col)
        .padding(theme::SPACE_MD)
        .width(Length::Fill)
        .style(theme::elevated_card_style)
        .into()
}

fn view_security_kernel_section(app: &NvPanelApp) -> Element<'_, Message> {
    let mut col = column![].spacing(theme::SPACE_MD).width(Length::Fill);

    if let Some(d) = &app.daemon_diagnostics {
        if d.safe_mode_active {
            col = col.push(
                container(
                    column![
                        text(format!("Watchdog em modo seguro: {}", d.safe_mode_reason))
                            .size(theme::TEXT_SM)
                            .color(theme::ACCENT_WARNING),
                        text("Verifique /var/lib/nvpanel/applying.lock.crashed e /etc/nvpanel/boot.toml antes de reaplicar um perfil de boot.")
                            .size(theme::TEXT_XS)
                            .color(theme::TEXT_PRIMARY)
                            .width(Length::Fill),
                    ]
                    .spacing(theme::SPACE_XS)
                    .width(Length::Fill),
                )
                .padding(theme::SPACE_MD)
                .width(Length::Fill)
                .style(theme::warning_banner_style),
            );
        }

        col = col.push(
            row![
                metric_tile(
                    "Watchdog Anti-Bootloop",
                    String::from(if d.safe_mode_active {
                        "MODO SEGURO"
                    } else {
                        "Normal"
                    }),
                    format!("Daemon v{}", d.daemon_version),
                ),
                metric_tile(
                    "Parametros Kernel DRM",
                    format!(
                        "modeset={} | fbdev={}",
                        yes_no(d.drm_modeset),
                        yes_no(d.drm_fbdev)
                    ),
                    String::from("Lidos via nvpanel-daemon (sysfs)"),
                ),
                metric_tile(
                    "/dev/nvidia-modeset",
                    String::from(if d.nvkms_device_accessible {
                        "Acessivel"
                    } else {
                        "Indisponivel"
                    }),
                    String::from("Permissao char device verificada"),
                ),
            ]
            .spacing(theme::SPACE_MD)
            .width(Length::Fill),
        );
    } else {
        col = col.push(
            text("Diagnostico do daemon indisponivel no momento.")
                .size(theme::TEXT_SM)
                .color(theme::TEXT_SECONDARY),
        );
    }

    if let Some(k) = &app.kde_diagnostics {
        col = col.push(
            row![
                metric_tile(
                    "Backend NVKMS",
                    String::from(if k.nvkms_available {
                        "Compativel"
                    } else {
                        "Degradado"
                    }),
                    format!("ABI: {}", k.nvkms_abi_status),
                ),
                metric_tile(
                    "Driver NVIDIA (NVKMS)",
                    if k.nvkms_driver_version.is_empty() {
                        String::from("N/D")
                    } else {
                        k.nvkms_driver_version.clone()
                    },
                    format!("Sessao: {}", k.session_type),
                ),
                metric_tile(
                    "KScreen / KWin 6",
                    String::from(if k.kscreen_available {
                        "Disponivel"
                    } else {
                        "Ausente"
                    }),
                    String::from("kscreen-doctor (execve sem shell)"),
                ),
            ]
            .spacing(theme::SPACE_MD)
            .width(Length::Fill),
        );
    }

    section_card("Seguranca, Kernel e Ambiente NVIDIA", col)
}

fn view_recovery_guide_section() -> Element<'static, Message> {
    let header_bar = row![
        text("Instrucoes somente leitura. O nvpanel-rs nunca altera /boot ou /etc/default/grub.")
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fill),
        button(text("Copiar guia de recuperacao").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
            .style(theme::secondary_button_style)
            .on_press(Message::CopyRecoveryGuide),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut content = column![header_bar]
        .spacing(theme::SPACE_MD)
        .width(Length::Fill);

    for section in nvpanel_core::bootloader_recovery_sections() {
        let mut steps_col = column![text(section.title)
            .size(theme::TEXT_SM)
            .color(theme::TEXT_PRIMARY)]
        .spacing(theme::SPACE_XS)
        .width(Length::Fill);

        for (idx, step) in section.steps.iter().enumerate() {
            steps_col = steps_col.push(
                text(format!("{}. {step}", idx + 1))
                    .size(theme::TEXT_XS)
                    .color(theme::TEXT_SECONDARY)
                    .width(Length::Fill),
            );
        }

        content = content.push(
            container(steps_col)
                .padding(theme::SPACE_MD)
                .width(Length::Fill)
                .style(theme::inset_box_style),
        );
    }

    section_card("Recuperacao de Bootloader e Modo Seguro", content)
}

fn view_hardware_section(app: &NvPanelApp) -> Element<'_, Message> {
    let mut col = column![].spacing(theme::SPACE_MD).width(Length::Fill);

    if let Some(t) = &app.telemetry {
        col = col.push(
            row![
                metric_tile(
                    "Modelo GPU",
                    if t.name.is_empty() {
                        String::from("GPU NVIDIA")
                    } else {
                        t.name.clone()
                    },
                    format!("PCI {} | Driver {}", t.pci_bus_id, t.driver_version),
                ),
                metric_tile(
                    "Limites VBIOS",
                    format!(
                        "{:.0} / {:.0} / {:.0} W",
                        f64::from(t.power_min_mw) / 1000.0,
                        f64::from(t.power_default_mw) / 1000.0,
                        f64::from(t.power_max_mw) / 1000.0
                    ),
                    String::from("minimo / padrao / maximo"),
                ),
                metric_tile(
                    "Ventoinhas",
                    format!("{}", t.fan_speeds_percent.len()),
                    String::from("Reportadas via NVML"),
                ),
            ]
            .spacing(theme::SPACE_MD)
            .width(Length::Fill),
        );
    }

    if let Some(d) = &app.daemon_diagnostics {
        col = col.push(
            row![
                metric_tile(
                    "Locked Clocks",
                    String::from(if d.locked_clocks_supported {
                        "Suportado"
                    } else {
                        "Nao suportado"
                    }),
                    format!("NVML={} | NvAPI={}", yes_no(d.nvml_available), yes_no(d.nvapi_available)),
                ),
                metric_tile(
                    "Escrita V/F",
                    format!("VF_WRITE_VALIDATED={}", d.vf_write_validated),
                    String::from(if d.vf_write_validated {
                        "Validada em hardware"
                    } else {
                        "Somente leitura (validacao empirica pendente)"
                    }),
                ),
                metric_tile(
                    "Curva V/F (NvAPI)",
                    format!("{} pontos", app.vf_curve.len()),
                    format!("Divisor de dominio: {}x", d.vf_clock_divisor),
                ),
            ]
            .spacing(theme::SPACE_MD)
            .width(Length::Fill),
        );
    }

    col = col.push(
        row![
            Space::with_width(Length::Fill),
            button(text("Atualizar Curva V/F").size(theme::TEXT_SM))
                .padding([theme::SPACE_XS + 2.0, theme::SPACE_MD])
                .style(theme::secondary_button_style)
                .on_press_maybe(
                    (matches!(app.daemon_status, ServiceStatus::Connected) && !app.vf_curve_in_flight)
                        .then_some(Message::RefreshVfCurve),
                ),
        ]
        .width(Length::Fill),
    );

    section_card("Hardware, VBIOS e Capacidades", col)
}

fn view_telemetry_and_outputs_section(app: &NvPanelApp) -> Element<'_, Message> {
    let mut col = column![].spacing(theme::SPACE_SM).width(Length::Fill);

    if let Some(t) = &app.telemetry {
        col = col.push(
            container(
                text(format!(
                    "Telemetria: Temp {}C | Potencia {:.1}W / {:.1}W | Core {} MHz ({:+} MHz) | VRAM {} MHz ({:+} MHz) | Perfil '{}' | Leases {}",
                    t.temp_c,
                    f64::from(t.power_draw_mw) / 1000.0,
                    f64::from(t.power_limit_mw) / 1000.0,
                    t.core_clock_mhz,
                    t.core_offset_mhz,
                    t.mem_clock_mhz,
                    t.mem_offset_mhz,
                    t.active_profile,
                    t.active_lease_count
                ))
                .size(theme::TEXT_XS)
                .color(theme::TEXT_PRIMARY)
                .width(Length::Fill),
            )
            .padding(theme::SPACE_MD)
            .width(Length::Fill)
            .style(theme::elevated_card_style),
        );
    }

    if app.outputs.is_empty() {
        col = col.push(
            text("Nenhuma saida de display reportada pelo agente KDE.")
                .size(theme::TEXT_SM)
                .color(theme::TEXT_SECONDARY),
        );
    } else {
        for out in &app.outputs {
            let (mode_str, sdr, hdr) = output_mode_and_icc_labels(out);

            col = col.push(
                container(
                    column![
                        row![
                            text(out.name.clone())
                                .size(theme::TEXT_SM)
                                .color(theme::TEXT_PRIMARY)
                                .width(Length::Fill),
                            status_badge(
                                if out.connected {
                                    "Conectada"
                                } else {
                                    "Desconectada"
                                },
                                if out.connected {
                                    BadgeTone::Success
                                } else {
                                    BadgeTone::Neutral
                                },
                            ),
                        ]
                        .spacing(theme::SPACE_SM)
                        .align_y(Alignment::Center)
                        .width(Length::Fill),
                        text(format!(
                            "Modo: {mode_str} | HDR: {} | Vibrance: {} ({})",
                            yes_no(out.hdr_enabled),
                            out.vibrance,
                            format_vibrance_percent(out.vibrance)
                        ))
                        .size(theme::TEXT_XS)
                        .color(theme::TEXT_SECONDARY)
                        .width(Length::Fill),
                        text(format!("Cor SDR: {sdr} | Cor HDR: {hdr}"))
                            .size(theme::TEXT_XS)
                            .color(theme::TEXT_SECONDARY)
                            .width(Length::Fill),
                    ]
                    .spacing(theme::SPACE_XS)
                    .width(Length::Fill),
                )
                .padding(theme::SPACE_MD)
                .width(Length::Fill)
                .style(theme::elevated_card_style),
            );
        }
    }

    section_card("Telemetria Atual e Saidas de Display", col)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvpanel_core::{GpuTelemetry, KdeDiagnostics, SystemDiagnostics};

    #[test]
    fn diagnostics_report_contains_key_fields_and_no_forbidden_chars() {
        let mut app = NvPanelApp::new_headless();
        app.daemon_status = ServiceStatus::Connected;
        app.kde_status = ServiceStatus::Connected;
        app.daemon_diagnostics = Some(SystemDiagnostics {
            nvml_available: true,
            nvapi_available: true,
            vf_write_validated: false,
            locked_clocks_supported: false,
            vf_clock_divisor: 2,
            nvkms_device_accessible: true,
            drm_modeset: true,
            drm_fbdev: true,
            safe_mode_active: true,
            safe_mode_reason: String::from("applying.lock present"),
            daemon_version: String::from("0.1.0"),
        });
        app.kde_diagnostics = Some(KdeDiagnostics {
            kscreen_available: true,
            nvkms_available: true,
            nvkms_abi_status: String::from("ok"),
            nvkms_driver_version: String::from("580.196.11"),
            session_type: String::from("wayland"),
        });
        app.telemetry = Some(GpuTelemetry {
            name: String::from("NVIDIA GeForce GTX 1060 6GB"),
            pci_bus_id: String::from("0000:03:00.0"),
            driver_version: String::from("580.196.11"),
            power_min_mw: 60_000,
            power_default_mw: 120_000,
            power_max_mw: 140_000,
            ..GpuTelemetry::default()
        });

        let report = build_diagnostics_report(&app);
        for needle in [
            "org.nvpanel.Daemon: Conectado",
            "org.nvpanel.Kde: Conectado",
            "safe_mode_active: sim",
            "nvidia_drm.modeset: sim",
            "nvidia_drm.fbdev: sim",
            "vf_write_validated: nao (somente leitura)",
            "vf_clock_divisor: 2x",
            "580.196.11",
            "NVIDIA GeForce GTX 1060 6GB",
            "[Recuperacao de Bootloader]",
            "nvpanel.safe=1",
            "nvpanel-daemon --reset",
        ] {
            assert!(
                report.contains(needle),
                "campo esperado ausente no relatorio: '{needle}'\n{report}"
            );
        }
        assert!(!report.contains('\u{2013}'));
        assert!(!report.contains('\u{2014}'));
        assert!(!report.contains("Fase 4"));

        // Valida tambem o rotulo quando vf_write_validated == true
        if let Some(diag) = app.daemon_diagnostics.as_mut() {
            diag.vf_write_validated = true;
        }
        let report_enabled = build_diagnostics_report(&app);
        assert!(report_enabled.contains("vf_write_validated: sim (habilitada)"));
        assert!(!report_enabled.contains("somente leitura"));
    }
}
