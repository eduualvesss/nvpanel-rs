//! Tela 10: Servico nvpaneld & Logs (faixa 3 camadas + filtros + console monospace real).

use crate::app::NvPanelApp;
use crate::state::{format_timestamp_hms, LogFilter, Message, ServiceStatus};
use crate::theme::{self, BadgeTone};
use crate::views::{section_card, status_badge, yes_no};
use iced::widget::{button, column, container, row, scrollable, text, Space};
use iced::{Alignment, Element, Length};

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    let layer_card = |title: &'static str, detail: String, tone: BadgeTone, label: &'static str| {
        container(
            column![
                row![
                    text(title)
                        .font(theme::font_mono_semibold())
                        .size(theme::TEXT_BODY)
                        .color(theme::TEXT_PRIMARY),
                    Space::with_width(Length::Fill),
                    status_badge(label, tone),
                ]
                .align_y(Alignment::Center),
                text(detail)
                    .font(theme::font_mono())
                    .size(theme::TEXT_MICRO)
                    .color(theme::TEXT_SECONDARY),
            ]
            .spacing(6),
        )
        .padding(12)
        .width(Length::Fill)
        .style(theme::card_style)
    };

    let (d_tone, d_lbl, d_det) = match &app.daemon_status {
        ServiceStatus::Connected => (
            BadgeTone::Success,
            "Ativo",
            format!(
                "v{}",
                app.daemon_diagnostics
                    .as_ref()
                    .map(|d| d.daemon_version.as_str())
                    .unwrap_or("0.1.0")
            ),
        ),
        ServiceStatus::Connecting => (
            BadgeTone::Warning,
            "Conectando",
            String::from("System D-Bus"),
        ),
        ServiceStatus::Offline(_) => (
            BadgeTone::Danger,
            "Offline",
            String::from("nvpanel-daemon.service"),
        ),
    };
    let (k_tone, k_lbl, k_det) = match &app.kde_status {
        ServiceStatus::Connected => (
            BadgeTone::Success,
            "Ativo",
            app.kde_diagnostics
                .as_ref()
                .map(|k| format!("NVKMS {}", k.nvkms_abi_status))
                .unwrap_or_else(|| String::from("Session D-Bus")),
        ),
        ServiceStatus::Connecting => (
            BadgeTone::Warning,
            "Conectando",
            String::from("Session D-Bus"),
        ),
        ServiceStatus::Offline(_) => (
            BadgeTone::Danger,
            "Offline",
            String::from("nvpanel-kde.service"),
        ),
    };
    let ipc_ok = matches!(app.daemon_status, ServiceStatus::Connected)
        && matches!(app.kde_status, ServiceStatus::Connected);

    let status_strip = row![
        layer_card("nvpanel-daemon", d_det, d_tone, d_lbl),
        layer_card(
            "zbus (IPC)",
            String::from("org.nvpanel.{Daemon,Kde}"),
            if ipc_ok {
                BadgeTone::Success
            } else {
                BadgeTone::Warning
            },
            if ipc_ok { "OK" } else { "Parcial" },
        ),
        layer_card("nvpanel-kde", k_det, k_tone, k_lbl),
    ]
    .spacing(12)
    .width(Length::Fill);

    // Toolbar de filtros + acoes
    let mut filter_row = row![].spacing(6).align_y(Alignment::Center);
    for f in LogFilter::ALL {
        let active = app.log_filter == f;
        filter_row = filter_row.push(
            button(
                text(f.label())
                    .font(if active {
                        theme::font_ui_semibold()
                    } else {
                        theme::font_ui()
                    })
                    .size(theme::TEXT_LABEL),
            )
            .padding([4.0, 10.0])
            .style(theme::segmented_button_style(active))
            .on_press(Message::SelectLogFilter(f)),
        );
    }

    let toolbar = container(
        row![
            filter_row,
            Space::with_width(Length::Fill),
            button(text("Atualizar").size(theme::TEXT_LABEL))
                .padding([5.0, 10.0])
                .style(theme::secondary_button_style)
                .on_press(Message::RefreshLogs),
            button(text("Reconectar IPC").size(theme::TEXT_LABEL))
                .padding([5.0, 10.0])
                .style(theme::secondary_button_style)
                .on_press(Message::ReconnectAll),
            button(text("Exportar Diagnostico").size(theme::TEXT_LABEL))
                .padding([5.0, 10.0])
                .style(theme::secondary_button_style)
                .on_press(Message::ExportDiagnostics),
            button(text("Limpar Logs").size(theme::TEXT_LABEL))
                .padding([5.0, 10.0])
                .style(theme::secondary_button_style)
                .on_press(Message::ClearLogs),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding(10)
    .width(Length::Fill)
    .style(theme::card_style);

    // Console monospace rolavel alimentado por GetRecentLogs()
    let filtered: Vec<_> = app
        .logs
        .iter()
        .filter(|entry| app.log_filter.matches(entry))
        .collect();

    let mut log_lines = column![].spacing(4).width(Length::Fill);
    if filtered.is_empty() {
        log_lines = log_lines.push(
            text("Nenhum evento registrado para o filtro atual.")
                .font(theme::font_mono())
                .size(theme::TEXT_LABEL)
                .color(theme::TEXT_MUTED),
        );
    } else {
        for entry in filtered {
            let cat_color = if entry.category.eq_ignore_ascii_case("Aviso") {
                theme::SEMANTIC_WARN
            } else if entry.category.eq_ignore_ascii_case("NVML")
                || entry.category.eq_ignore_ascii_case("NVKMS")
            {
                theme::ACCENT_NV
            } else {
                theme::SEMANTIC_OK
            };
            log_lines = log_lines.push(
                row![
                    text(format_timestamp_hms(entry.ts_ms))
                        .font(theme::font_mono())
                        .size(theme::TEXT_MICRO)
                        .color(theme::TEXT_MUTED),
                    text(format!("[{}]", entry.source))
                        .font(theme::font_mono())
                        .size(theme::TEXT_MICRO)
                        .color(theme::TEXT_SECONDARY),
                    text(format!("[{}]", entry.category))
                        .font(theme::font_mono_semibold())
                        .size(theme::TEXT_MICRO)
                        .color(cat_color),
                    text(&entry.message)
                        .font(theme::font_mono())
                        .size(theme::TEXT_LABEL)
                        .color(theme::TEXT_PRIMARY)
                        .width(Length::Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Start)
                .width(Length::Fill),
            );
        }
    }

    let console_card = section_card(
        "Console de Logs (GetRecentLogs)",
        container(
            scrollable(container(log_lines).padding(10).width(Length::Fill))
                .height(Length::Fixed(310.0))
                .width(Length::Fill)
                .style(theme::scrollable_style),
        )
        .width(Length::Fill)
        .style(theme::canvas_frame_style),
    );

    // Resumo compacto de recuperacao de bootloader
    let recovery_card = section_card(
        "Recuperacao de Bootloader e Relatorio",
        row![
            text(nvpanel_core::bootloader_recovery_summary())
                .font(theme::font_ui())
                .size(theme::TEXT_LABEL)
                .color(theme::TEXT_SECONDARY)
                .width(Length::Fill),
            button(text("Copiar Guia").size(theme::TEXT_LABEL))
                .padding([5.0, 12.0])
                .style(theme::secondary_button_style)
                .on_press(Message::CopyRecoveryGuide),
            button(text("Copiar Relatorio").size(theme::TEXT_LABEL))
                .padding([5.0, 12.0])
                .style(theme::secondary_button_style)
                .on_press(Message::CopyDiagnosticsReport),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    );

    column![status_strip, toolbar, console_card, recovery_card]
        .spacing(14)
        .width(Length::Fill)
        .into()
}

/// Gera relatorio tecnico consolidado em texto plano (sem emojis e sem travessoes longos).
pub fn build_diagnostics_report(app: &NvPanelApp) -> String {
    let mut lines = Vec::new();
    lines.push(String::from("=== nvpanel-rs Diagnostics Report ==="));
    match &app.daemon_status {
        ServiceStatus::Connected => lines.push(String::from("org.nvpanel.Daemon: Conectado")),
        ServiceStatus::Connecting => lines.push(String::from("org.nvpanel.Daemon: Conectando")),
        ServiceStatus::Offline(err) => lines.push(format!("org.nvpanel.Daemon: Offline ({err})")),
    }
    match &app.kde_status {
        ServiceStatus::Connected => lines.push(String::from("org.nvpanel.Kde: Conectado")),
        ServiceStatus::Connecting => lines.push(String::from("org.nvpanel.Kde: Conectando")),
        ServiceStatus::Offline(err) => lines.push(format!("org.nvpanel.Kde: Offline ({err})")),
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
        let vf_state = if d.vf_write_validated {
            "habilitada"
        } else {
            "somente leitura"
        };
        lines.push(format!(
            "vf_write_validated: {} ({vf_state})",
            yes_no(d.vf_write_validated)
        ));
        lines.push(format!("vf_clock_divisor: {}x", d.vf_clock_divisor));
    }
    if let Some(k) = &app.kde_diagnostics {
        lines.push(format!(
            "kscreen_available: {}",
            yes_no(k.kscreen_available)
        ));
        lines.push(format!("nvkms_available: {}", yes_no(k.nvkms_available)));
        lines.push(format!("nvkms_abi_status: {}", k.nvkms_abi_status));
        lines.push(format!("nvkms_driver_version: {}", k.nvkms_driver_version));
        lines.push(format!("session_type: {}", k.session_type));
    }
    lines.push(String::new());
    lines.push(String::from("[Hardware e Telemetria]"));
    lines.push(format!("vf_curve_points: {}", app.vf_curve.len()));
    if let Some(t) = &app.telemetry {
        lines.push(format!("gpu_name: {}", t.name));
        lines.push(format!("pci_bus_id: {}", t.pci_bus_id));
        lines.push(format!("driver_version: {}", t.driver_version));
        lines.push(format!("temp_c: {}", t.temp_c));
        lines.push(format!("vram_mb: {}/{}", t.vram_used_mb, t.vram_total_mb));
        lines.push(format!(
            "power_vbios_w: min={:.1} default={:.1} max={:.1}",
            f64::from(t.power_min_mw) / 1000.0,
            f64::from(t.power_default_mw) / 1000.0,
            f64::from(t.power_max_mw) / 1000.0
        ));
    }
    lines.push(String::new());
    lines.push(nvpanel_core::bootloader_recovery_guide());
    lines.push(String::new());
    lines.push(format!("[Logs Recentes ({})]", app.logs.len()));
    for entry in &app.logs {
        lines.push(format!(
            "[{}] [{}] [{}] {}",
            format_timestamp_hms(entry.ts_ms),
            entry.source,
            entry.category,
            entry.message
        ));
    }
    lines.join("\n")
}
