//! Tela 1: Visao Geral do Sistema (5 KPI cards, 2 tabelas tecnicas, 3 colunas arquitetura).

use crate::app::NvPanelApp;
use crate::staged::fan_mode_label;
use crate::state::{read_kernel_release, ServiceStatus};
use crate::theme::{self, BadgeTone};
use crate::views::{kpi_card, kv_row, offline_service_banner, section_card, status_badge, yes_no};
use iced::widget::{column, container, row, text};
use iced::{Alignment, Element, Length};
use nvpanel_core::FanMode;

pub fn view(app: &NvPanelApp) -> Element<'_, crate::state::Message> {
    if let ServiceStatus::Offline(err) = &app.daemon_status {
        return offline_service_banner(
            "Daemon GPU (org.nvpanel.Daemon) indisponivel",
            err,
            "Verifique `systemctl status nvpanel-daemon.service` para habilitar telemetria real.",
            crate::state::Message::ReconnectDaemon,
        );
    }

    let (
        temp_str,
        temp_detail,
        core_str,
        core_detail,
        mem_str,
        mem_detail,
        pwr_str,
        pwr_detail,
        fan_str,
        fan_detail,
    ) = if let Some(t) = &app.telemetry {
        let fan_pct = t.fan_speeds_percent.first().copied().unwrap_or(0);
        let fan_rpm = t
            .fan_rpm
            .first()
            .map(|r| format!("{r} RPM"))
            .unwrap_or_else(|| String::from("RPM N/D"));
        let fan_mode = match t.fan_control_policy {
            FanMode::Auto => "Auto",
            FanMode::Manual => "Manual",
            FanMode::Curve => "Curva",
        };
        (
            format!("{} C", t.temp_c),
            format!("Limite {} C", t.temp_limit_c),
            format!("{} MHz", t.core_clock_mhz),
            format!("{:+} MHz offset", t.core_offset_mhz),
            format!("{} MHz", t.mem_clock_mhz),
            format!("{:+} MHz offset", t.mem_offset_mhz),
            format!("{:.1} W", f64::from(t.power_draw_mw) / 1000.0),
            format!("Limite {:.1} W", f64::from(t.power_limit_mw) / 1000.0),
            format!("{fan_pct}%"),
            format!("{fan_rpm} | {fan_mode}"),
        )
    } else {
        (
            String::from("-- C"),
            String::from("Lendo NVML..."),
            String::from("-- MHz"),
            String::new(),
            String::from("-- MHz"),
            String::new(),
            String::from("-- W"),
            String::new(),
            String::from("--%"),
            String::new(),
        )
    };

    let kpi_row = row![
        kpi_card("Temperatura GPU", temp_str, temp_detail, false),
        kpi_card("Clock Core", core_str, core_detail, true),
        kpi_card("Clock Memoria", mem_str, mem_detail, false),
        kpi_card("Consumo Atual", pwr_str, pwr_detail, false),
        kpi_card("Ventoinha", fan_str, fan_detail, false),
    ]
    .spacing(12)
    .width(Length::Fill);

    // Tabelas tecnicas lado a lado
    let gpu_table = if let Some(t) = &app.telemetry {
        let pstate = if t.pstate == u8::MAX {
            String::from("N/D")
        } else {
            format!("P{}", t.pstate)
        };
        column![
            kv_row("Modelo", t.name.clone(), false),
            kv_row("Barramento PCI", t.pci_bus_id.clone(), true),
            kv_row("Driver NVIDIA", t.driver_version.clone(), true),
            kv_row(
                "VRAM",
                format!("{} / {} MiB", t.vram_used_mb, t.vram_total_mb),
                true
            ),
            kv_row(
                "Faixa Power Limit",
                format!(
                    "{:.0} W .. {:.0} W (padrao {:.0} W)",
                    f64::from(t.power_min_mw) / 1000.0,
                    f64::from(t.power_max_mw) / 1000.0,
                    f64::from(t.power_default_mw) / 1000.0
                ),
                true,
            ),
            kv_row(
                "P-State / Fan",
                format!("{pstate} / {}", fan_mode_label(t.fan_control_policy)),
                true
            ),
            kv_row("Perfil Ativo", t.active_profile.clone(), true),
        ]
        .width(Length::Fill)
    } else {
        column![text("Carregando dados da GPU...")
            .size(theme::TEXT_BODY)
            .color(theme::TEXT_SECONDARY)]
    };

    let active_output = app
        .outputs
        .iter()
        .find(|o| o.connected && o.enabled)
        .or_else(|| app.outputs.first());
    let output_label = active_output
        .map(|o| {
            let mode = o
                .modes
                .iter()
                .find(|m| m.id == o.current_mode_id)
                .map(|m| {
                    format!(
                        "{}x{} @ {:.0} Hz",
                        m.width,
                        m.height,
                        f64::from(m.refresh_mhz) / 1000.0
                    )
                })
                .unwrap_or_else(|| String::from("N/D"));
            format!("{} ({mode})", o.name)
        })
        .unwrap_or_else(|| String::from("Nenhuma saida"));

    let kernel = read_kernel_release();
    let session = app
        .kde_diagnostics
        .as_ref()
        .map(|k| k.session_type.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("wayland");
    let abi_status = app
        .kde_diagnostics
        .as_ref()
        .map(|k| k.nvkms_abi_status.as_str())
        .unwrap_or("N/D");
    let drm_modeset = app
        .daemon_diagnostics
        .as_ref()
        .map(|d| yes_no(d.drm_modeset))
        .unwrap_or("N/D");
    let drm_fbdev = app
        .daemon_diagnostics
        .as_ref()
        .map(|d| yes_no(d.drm_fbdev))
        .unwrap_or("N/D");
    let vf_status = app
        .daemon_diagnostics
        .as_ref()
        .map(|d| {
            if d.vf_write_validated {
                "Leitura/Escrita"
            } else {
                "Somente leitura"
            }
        })
        .unwrap_or("N/D");

    let linux_table = column![
        kv_row("Kernel", kernel, true),
        kv_row("Sessao Grafica", format!("KDE Plasma 6 / {session}"), false),
        kv_row("Saida Principal", output_label, true),
        kv_row("nvidia_drm.modeset", String::from(drm_modeset), true),
        kv_row("nvidia_drm.fbdev", String::from(drm_fbdev), true),
        kv_row("ABI NVKMS", String::from(abi_status), true),
        kv_row("Curva V/F (NvAPI)", String::from(vf_status), false),
    ]
    .width(Length::Fill);

    let tables_row = row![
        section_card("Placa de Video", gpu_table),
        section_card("Ambiente Linux", linux_table),
    ]
    .spacing(12)
    .width(Length::Fill);

    // Arquitetura de Processos (3 colunas)
    let daemon_tone = match app.daemon_status {
        ServiceStatus::Connected => BadgeTone::Success,
        ServiceStatus::Connecting => BadgeTone::Warning,
        ServiceStatus::Offline(_) => BadgeTone::Danger,
    };
    let kde_tone = match app.kde_status {
        ServiceStatus::Connected => BadgeTone::Success,
        ServiceStatus::Connecting => BadgeTone::Warning,
        ServiceStatus::Offline(_) => BadgeTone::Danger,
    };

    let proc_card = |title: &'static str,
                     role: &'static str,
                     desc: &'static str,
                     badge: &'static str,
                     tone: BadgeTone| {
        container(
            column![
                row![
                    text(title)
                        .font(theme::font_mono_semibold())
                        .size(theme::TEXT_BODY)
                        .color(theme::TEXT_PRIMARY),
                    iced::widget::Space::with_width(Length::Fill),
                    status_badge(badge, tone),
                ]
                .align_y(Alignment::Center),
                text(role)
                    .font(theme::font_mono())
                    .size(theme::TEXT_MICRO)
                    .color(theme::ACCENT_NV),
                text(desc)
                    .font(theme::font_ui())
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_SECONDARY),
            ]
            .spacing(6)
            .width(Length::Fill),
        )
        .padding(12)
        .width(Length::Fill)
        .style(theme::inset_surface_style)
    };

    let arch_card = section_card(
        "Arquitetura de Processos",
        row![
            proc_card(
                "nvpanel-daemon",
                "root · systemd · NVML/NvAPI",
                "Aplica clocks, power limit, fan curve e leases com autorizacao Polkit.",
                match app.daemon_status {
                    ServiceStatus::Connected => "Ativo",
                    ServiceStatus::Connecting => "Conectando",
                    ServiceStatus::Offline(_) => "Offline",
                },
                daemon_tone,
            ),
            proc_card(
                "nvpanel-kde",
                "usuario · Wayland · NVKMS/KWin",
                "Controla Digital Vibrance, calibracao ICC v2.4, modos e rollback 15s.",
                match app.kde_status {
                    ServiceStatus::Connected => "Ativo",
                    ServiceStatus::Connecting => "Conectando",
                    ServiceStatus::Offline(_) => "Offline",
                },
                kde_tone,
            ),
            proc_card(
                "nvpanel-ui",
                "usuario · Iced 0.13 · zbus",
                "Interface grafica sem privilegios com estado Applied vs Staged.",
                "Ativo",
                BadgeTone::Accent,
            ),
        ]
        .spacing(12)
        .width(Length::Fill),
    );

    column![kpi_row, tables_row, arch_card]
        .spacing(16)
        .width(Length::Fill)
        .into()
}
