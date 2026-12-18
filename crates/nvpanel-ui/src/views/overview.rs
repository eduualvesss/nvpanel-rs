//! Aba Visao Geral: telemetria sob demanda de `org.nvpanel.Daemon`.

use crate::app::{Message, NvPanelApp, ServiceStatus};
use crate::theme;
use crate::views::{metric_tile, section_card};
use iced::widget::{button, column, container, row, text, Space};
use iced::{Alignment, Element, Length};

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    let controls = row![
        text(if app.telemetry_paused {
            "Telemetria pausada (polling 1s desativado)"
        } else {
            "Telemetria sob demanda (polling 1s ativo nesta aba)"
        })
        .size(13)
        .color(theme::TEXT_SECONDARY),
        Space::with_width(Length::Fill),
        button(
            text(if app.telemetry_paused {
                "Retomar telemetria"
            } else {
                "Pausar telemetria"
            })
            .size(13),
        )
        .padding([6, 12])
        .style(theme::secondary_button_style)
        .on_press(Message::ToggleTelemetryPause),
        button(text("Atualizar agora").size(13))
            .padding([6, 12])
            .style(theme::primary_button_style)
            .on_press_maybe(
                (matches!(app.daemon_status, ServiceStatus::Connected) && !app.telemetry_in_flight)
                    .then_some(Message::RefreshTelemetryNow),
            ),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    match &app.daemon_status {
        ServiceStatus::Offline(err) => {
            let offline_panel = container(
                column![
                    text("Daemon GPU (org.nvpanel.Daemon) indisponivel")
                        .size(16)
                        .color(theme::ACCENT_DANGER),
                    text(err).size(13).color(theme::TEXT_SECONDARY),
                    text("As demais abas que dependem apenas do agente KDE continuam funcionando normalmente.")
                        .size(12)
                        .color(theme::TEXT_SECONDARY),
                    button(text("Tentar reconectar").size(13))
                        .padding([8, 14])
                        .style(theme::primary_button_style)
                        .on_press(Message::ReconnectDaemon),
                ]
                .spacing(10),
            )
            .padding(16)
            .width(Length::Fill)
            .style(theme::error_banner_style);

            return column![controls, offline_panel]
                .spacing(14)
                .width(Length::Fill)
                .into();
        }
        ServiceStatus::Connecting => {
            let loading = section_card(
                "Status da Conexao",
                text("Conectando ao servico System D-Bus org.nvpanel.Daemon...")
                    .size(13)
                    .color(theme::TEXT_SECONDARY),
            );
            return column![controls, loading]
                .spacing(14)
                .width(Length::Fill)
                .into();
        }
        ServiceStatus::Connected => {}
    }

    let Some(t) = &app.telemetry else {
        let empty = section_card(
            "Telemetria",
            text("Aguardando primeira leitura de telemetria da GPU...")
                .size(13)
                .color(theme::TEXT_SECONDARY),
        );
        return column![controls, empty]
            .spacing(14)
            .width(Length::Fill)
            .into();
    };

    let pstate_label = if t.pstate == u8::MAX {
        String::from("Desconhecido")
    } else {
        format!("P{}", t.pstate)
    };

    let fans_value = if t.fan_speeds_percent.is_empty() {
        String::from("N/D")
    } else {
        t.fan_speeds_percent
            .iter()
            .enumerate()
            .map(|(idx, pct)| format!("#{idx}: {pct}%"))
            .collect::<Vec<_>>()
            .join(" | ")
    };

    let gpu_header = section_card(
        "Dispositivo GPU",
        row![
            metric_tile(
                "Modelo",
                if t.name.is_empty() {
                    String::from("GPU NVIDIA")
                } else {
                    t.name.clone()
                },
                format!("Indice #{} | PCI {}", t.gpu_index, t.pci_bus_id),
            ),
            metric_tile(
                "Driver e Estado",
                format!("Driver {}", t.driver_version),
                format!("Performance State: {pstate_label}"),
            ),
        ]
        .spacing(12)
        .width(Length::Fill),
    );

    let metrics_row_1 = row![
        metric_tile(
            "Temperatura",
            format!("{} C", t.temp_c),
            String::from("Sensor termico NVML"),
        ),
        metric_tile(
            "Potencia Atual / Limite",
            format!(
                "{:.1} W / {:.1} W",
                f64::from(t.power_draw_mw) / 1000.0,
                f64::from(t.power_limit_mw) / 1000.0
            ),
            format!(
                "VBIOS {:.0}..{:.0} W (padrao {:.0} W)",
                f64::from(t.power_min_mw) / 1000.0,
                f64::from(t.power_max_mw) / 1000.0,
                f64::from(t.power_default_mw) / 1000.0
            ),
        ),
        metric_tile(
            "Ventoinhas",
            fans_value,
            format!("{} ventoinha(s) reportada(s)", t.fan_speeds_percent.len()),
        ),
    ]
    .spacing(12)
    .width(Length::Fill);

    let metrics_row_2 = row![
        metric_tile(
            "Clock de Nucleo (GPC)",
            format!("{} MHz", t.core_clock_mhz),
            format!("Offset aplicado: {:+} MHz", t.core_offset_mhz),
        ),
        metric_tile(
            "Clock de VRAM",
            format!("{} MHz", t.mem_clock_mhz),
            format!("Offset NVML: {:+} MHz", t.mem_offset_mhz),
        ),
        metric_tile(
            "Perfil e Leases",
            if t.active_profile.is_empty() {
                String::from("stock")
            } else {
                t.active_profile.clone()
            },
            format!(
                "{} lease(s) ativo(s) | {} perfil(is) salvo(s)",
                t.active_lease_count,
                app.saved_profiles.len()
            ),
        ),
    ]
    .spacing(12)
    .width(Length::Fill);

    let metrics_card = section_card(
        "Telemetria em Tempo Real",
        column![metrics_row_1, metrics_row_2]
            .spacing(12)
            .width(Length::Fill),
    );

    let mut page = column![controls, gpu_header, metrics_card]
        .spacing(14)
        .width(Length::Fill);

    if let Some(diag) = &app.daemon_diagnostics {
        let safety_text = if diag.safe_mode_active {
            format!("MODO SEGURO ATIVO ({})", diag.safe_mode_reason)
        } else {
            String::from("Operacao normal (watchdog ativo)")
        };

        let diag_summary = section_card(
            "Resumo de Sistema (Daemon)",
            row![
                metric_tile(
                    "Watchdog / Boot",
                    safety_text,
                    format!("Daemon v{}", diag.daemon_version),
                ),
                metric_tile(
                    "Parametros DRM",
                    format!(
                        "modeset={} | fbdev={}",
                        yes_no(diag.drm_modeset),
                        yes_no(diag.drm_fbdev)
                    ),
                    format!(
                        "NvAPI={} (divisor {}x) | VF write={}",
                        yes_no(diag.nvapi_available),
                        diag.vf_clock_divisor,
                        yes_no(diag.vf_write_validated)
                    ),
                ),
            ]
            .spacing(12)
            .width(Length::Fill),
        );
        page = page.push(diag_summary);
    }

    page.into()
}

fn yes_no(flag: bool) -> &'static str {
    if flag {
        "sim"
    } else {
        "nao"
    }
}
