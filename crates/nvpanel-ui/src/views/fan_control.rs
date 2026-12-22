//! Tela 5: Controle de Ventoinhas (segmentado Auto/Manual/Curva + canvas 5 nos arrastaveis).

use crate::app::NvPanelApp;
use crate::staged::fan_mode_label;
use crate::state::{Message, ServiceStatus};
use crate::theme::{self, BadgeTone};
use crate::views::{kv_row, offline_service_banner, section_card, status_badge};
use crate::widgets::InteractiveFanCurveChart;
use iced::widget::{
    button, canvas::Canvas, column, container, pick_list, row, slider, text, toggler, Space,
};
use iced::{Alignment, Element, Length};
use nvpanel_core::FanMode;

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    if let ServiceStatus::Offline(err) = &app.daemon_status {
        return offline_service_banner(
            "Daemon GPU (org.nvpanel.Daemon) indisponivel",
            err,
            "O controle de ventoinhas exige org.nvpanel.Daemon ativo.",
            Message::ReconnectDaemon,
        );
    }

    let live_temp = app.telemetry.as_ref().map(|t| t.temp_c);
    let live_pct = app
        .telemetry
        .as_ref()
        .and_then(|t| t.fan_speeds_percent.first().copied());
    let live_rpm = app
        .telemetry
        .as_ref()
        .and_then(|t| t.fan_rpm.first().copied());
    let policy_str = app
        .telemetry
        .as_ref()
        .map(|t| fan_mode_label(t.fan_control_policy))
        .unwrap_or("N/D");

    let seg_btn = |mode: FanMode, label: &'static str| {
        let active = app.staged.tuning.fan_mode == mode;
        button(
            text(label)
                .font(if active {
                    theme::font_ui_semibold()
                } else {
                    theme::font_ui()
                })
                .size(theme::TEXT_BODY),
        )
        .padding([6.0, 12.0])
        .style(theme::segmented_button_style(active))
        .on_press(Message::FanModeSelected(mode))
    };

    let live_text = format!(
        "{}% | {} | {} C | {}",
        live_pct
            .map(|v| v.to_string())
            .unwrap_or_else(|| String::from("--")),
        live_rpm
            .map(|r| format!("{r} RPM"))
            .unwrap_or_else(|| String::from("RPM N/D")),
        live_temp
            .map(|v| v.to_string())
            .unwrap_or_else(|| String::from("--")),
        policy_str
    );

    let top_bar = container(
        row![
            seg_btn(FanMode::Auto, "Automatico (VBIOS)"),
            seg_btn(FanMode::Manual, "Manual (Fixo)"),
            seg_btn(FanMode::Curve, "Curva Personalizada"),
            Space::with_width(Length::Fill),
            status_badge(live_text, BadgeTone::Accent),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding(10)
    .width(Length::Fill)
    .style(theme::card_style);

    let body: Element<'_, Message> = match app.staged.tuning.fan_mode {
        FanMode::Auto => section_card(
            "Modo Automatico (VBIOS)",
            column![
                text("A curva de rotacao e controlada diretamente pelo firmware da placa de video.")
                    .font(theme::font_ui())
                    .size(theme::TEXT_BODY)
                    .color(theme::TEXT_SECONDARY),
                text("Selecione 'Manual (Fixo)' ou 'Curva Personalizada' acima para assumir o controle via nvpanel-daemon.")
                    .font(theme::font_ui())
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_MUTED),
            ]
            .spacing(8),
        ),
        FanMode::Manual => {
            let eff_speed = if app.staged.tuning.zero_rpm {
                0
            } else {
                app.staged.tuning.manual_fan_speed
            };
            let (vbios_min, vbios_max) = app
                .telemetry
                .as_ref()
                .map(|t| (t.fan_min_speed_percent, t.fan_max_speed_percent))
                .unwrap_or((0, 100));
            section_card(
                "Velocidade Manual Fixa",
                column![
                    row![
                        text("Velocidade alvo")
                            .font(theme::font_ui_medium())
                            .size(theme::TEXT_BODY)
                            .color(theme::TEXT_PRIMARY),
                        Space::with_width(Length::Fill),
                        text(format!("{eff_speed}%"))
                            .font(theme::font_mono_semibold())
                            .size(theme::TEXT_APP_TITLE)
                            .color(theme::ACCENT_NV),
                    ]
                    .align_y(Alignment::Center),
                    slider(
                        0.0..=100.0,
                        f32::from(eff_speed),
                        |v| Message::ManualFanSpeedChanged(v.round() as u8),
                    )
                    .step(1.0_f32)
                    .width(Length::Fill)
                    .style(theme::slider_style),
                    toggler(app.staged.tuning.zero_rpm)
                        .label("Zero RPM (forca 0% em baixa carga; monitore temperaturas)")
                        .on_toggle(Message::ToggleZeroRpm)
                        .text_size(theme::TEXT_BODY)
                        .style(theme::toggler_style),
                    text(format!(
                        "Faixa declarada pelo VBIOS: {}%..{}%.",
                        vbios_min, vbios_max
                    ))
                    .font(theme::font_mono())
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_MUTED),
                ]
                .spacing(12)
                .width(Length::Fill),
            )
        }
        FanMode::Curve => {
            let chart = Canvas::new(InteractiveFanCurveChart {
                points: &app.staged.tuning.fan_curve.points,
                critical_temp_c: app.staged.tuning.fan_curve.critical_temp_c,
                live_temp_c: live_temp,
                live_fan_percent: live_pct,
                cache: &app.chart_caches.fan_curve,
            })
            .width(Length::Fill)
            .height(Length::Fixed(310.0));

            let intervals = vec![500u32, 1000, 2000];
            let side = column![
                column![
                    row![
                        text("Histerese")
                            .font(theme::font_ui_medium())
                            .size(theme::TEXT_BODY)
                            .color(theme::TEXT_PRIMARY),
                        Space::with_width(Length::Fill),
                        text(format!("{} C", app.staged.tuning.fan_curve.hysteresis_c))
                            .font(theme::font_mono_semibold())
                            .size(theme::TEXT_BODY)
                            .color(theme::ACCENT_NV),
                    ],
                    slider(
                        2.0..=8.0,
                        f32::from(app.staged.tuning.fan_curve.hysteresis_c),
                        |v| Message::FanHysteresisChanged(v.round() as u8),
                    )
                    .step(1.0_f32)
                    .width(Length::Fill)
                    .style(theme::slider_style),
                ]
                .spacing(6),
                column![
                    text("Intervalo de Atualizacao (ms)")
                        .font(theme::font_ui_medium())
                        .size(theme::TEXT_BODY)
                        .color(theme::TEXT_PRIMARY),
                    pick_list(
                        intervals,
                        Some(app.staged.tuning.fan_update_interval_ms),
                        Message::FanUpdateIntervalSelected,
                    )
                    .text_size(theme::TEXT_BODY)
                    .padding(6)
                    .width(Length::Fill)
                    .style(theme::pick_list_style)
                    .menu_style(theme::pick_list_menu_style),
                ]
                .spacing(4),
                column![
                    row![
                        text("Temperatura Critica (100%)")
                            .font(theme::font_ui_medium())
                            .size(theme::TEXT_BODY)
                            .color(theme::TEXT_PRIMARY),
                        Space::with_width(Length::Fill),
                        text(format!("{} C", app.staged.tuning.fan_curve.critical_temp_c))
                            .font(theme::font_mono_semibold())
                            .size(theme::TEXT_BODY)
                            .color(theme::SEMANTIC_ERR),
                    ],
                    slider(
                        {
                            let min_c = app
                                .staged
                                .tuning
                                .fan_curve
                                .points
                                .last()
                                .map(|p| p.temp_c.saturating_add(1))
                                .unwrap_or(83)
                                .clamp(83, 94);
                            f32::from(min_c)..=f32::from(min_c.max(95))
                        },
                        {
                            let min_c = app
                                .staged
                                .tuning
                                .fan_curve
                                .points
                                .last()
                                .map(|p| p.temp_c.saturating_add(1))
                                .unwrap_or(83)
                                .clamp(83, 94);
                            f32::from(
                                app.staged
                                    .tuning
                                    .fan_curve
                                    .critical_temp_c
                                    .clamp(min_c, min_c.max(95)),
                            )
                        },
                        |v| Message::FanCriticalTempChanged(v.round() as u8),
                    )
                    .step(1.0_f32)
                    .width(Length::Fill)
                    .style(theme::slider_style),
                ]
                .spacing(6),
                kv_row("Nos ativos", format!("{}", app.staged.tuning.fan_curve.points.len()), true),
                kv_row(
                    "Faixa VBIOS",
                    app.telemetry
                        .as_ref()
                        .map(|t| format!("{}%..{}%", t.fan_min_speed_percent, t.fan_max_speed_percent))
                        .unwrap_or_else(|| String::from("--")),
                    true,
                ),
            ]
            .spacing(12)
            .width(Length::Fill);

            row![
                container(section_card(
                    "Curva Temperatura x Velocidade (arraste os nos)",
                    chart,
                ))
                .width(Length::FillPortion(3)),
                container(section_card("Parametros", side)).width(Length::FillPortion(1)),
            ]
            .spacing(12)
            .width(Length::Fill)
            .into()
        }
    };

    column![top_bar, body]
        .spacing(14)
        .width(Length::Fill)
        .into()
}
