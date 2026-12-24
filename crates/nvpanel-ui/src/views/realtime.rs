//! Tela 2: Monitoramento em Tempo Real (toolbar + grid 2x2 de graficos live).

use crate::app::NvPanelApp;
use crate::state::{Message, PollingInterval, ServiceStatus};
use crate::theme;
use crate::views::{offline_service_banner, section_card_with_right};
use crate::widgets::RealtimeLineChart;
use iced::widget::{button, canvas::Canvas, column, container, row, text, Space};
use iced::{Alignment, Element, Length};

fn realtime_chart_card<'a>(
    title: &'static str,
    values: Vec<f32>,
    unit: &'static str,
    color: iced::Color,
    y_min: f32,
    y_max: f32,
    cache: &'a iced::widget::canvas::Cache,
) -> Element<'a, Message> {
    let mut finite_vals = values.iter().copied().filter(|v| v.is_finite());
    let (cur, mm) = if let Some(first) = finite_vals.next() {
        let mut lo = first;
        let mut hi = first;
        let mut last = first;
        for v in finite_vals {
            lo = lo.min(v);
            hi = hi.max(v);
            last = v;
        }
        (
            format!("{last:.0} {unit}"),
            format!("Min {lo:.0} / Max {hi:.0} {unit}"),
        )
    } else {
        (format!("-- {unit}"), String::from("Sem amostras"))
    };

    let header_right: Element<'a, Message> = row![
        text(mm)
            .font(theme::font_mono())
            .size(theme::TEXT_MICRO)
            .color(theme::TEXT_MUTED),
        text(cur)
            .font(theme::font_mono_semibold())
            .size(theme::TEXT_BODY)
            .color(color),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into();

    let chart = Canvas::new(RealtimeLineChart {
        values,
        y_min,
        y_max,
        unit,
        line_color: color,
        cache,
    })
    .width(Length::Fill)
    .height(Length::Fixed(185.0));

    section_card_with_right(title, Some(header_right), chart)
}

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    let chart_card = realtime_chart_card;
    if let ServiceStatus::Offline(err) = &app.daemon_status {
        return offline_service_banner(
            "Daemon GPU (org.nvpanel.Daemon) indisponivel",
            err,
            "O monitoramento em tempo real exige org.nvpanel.Daemon ativo.",
            Message::ReconnectDaemon,
        );
    }

    let pause_label = if app.telemetry_paused {
        "Retomar Telemetria"
    } else {
        "Pausar Telemetria"
    };

    let mut polling_row = row![text("Intervalo")
        .font(theme::font_ui())
        .size(theme::TEXT_LABEL)
        .color(theme::TEXT_MUTED),]
    .spacing(6)
    .align_y(Alignment::Center);

    for iv in PollingInterval::ALL {
        let active = app.polling_interval == iv;
        polling_row = polling_row.push(
            button(
                text(iv.label())
                    .font(theme::font_mono_medium())
                    .size(theme::TEXT_LABEL),
            )
            .padding([4.0, 10.0])
            .style(theme::segmented_button_style(active))
            .on_press(Message::SelectPollingInterval(iv)),
        );
    }

    let toolbar = container(
        row![
            button(
                text(pause_label)
                    .font(theme::font_ui_medium())
                    .size(theme::TEXT_BODY),
            )
            .padding([5.0, 12.0])
            .style(if app.telemetry_paused {
                theme::primary_button_style
            } else {
                theme::secondary_button_style
            })
            .on_press(Message::ToggleTelemetryPause),
            button(
                text("Limpar Historico")
                    .font(theme::font_ui_medium())
                    .size(theme::TEXT_BODY),
            )
            .padding([5.0, 12.0])
            .style(theme::secondary_button_style)
            .on_press(Message::ClearTelemetryHistory),
            Space::with_width(Length::Fill),
            polling_row,
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding(10)
    .width(Length::Fill)
    .style(theme::card_style);

    let temp_vals: Vec<f32> = app.history.samples.iter().map(|s| s.temp_c).collect();
    let core_vals: Vec<f32> = app
        .history
        .samples
        .iter()
        .map(|s| s.core_clock_mhz)
        .collect();
    let pwr_vals: Vec<f32> = app.history.samples.iter().map(|s| s.power_watts).collect();
    let vram_vals: Vec<f32> = app.history.samples.iter().map(|s| s.vram_used_mb).collect();

    let vram_total = app
        .telemetry
        .as_ref()
        .map(|t| t.vram_total_mb as f32)
        .filter(|&v| v > 0.0)
        .unwrap_or(6144.0);
    let power_max = app
        .telemetry
        .as_ref()
        .map(|t| f64::from(t.power_max_mw) as f32 / 1000.0)
        .filter(|&v| v > 0.0)
        .unwrap_or(140.0);

    let row1 = row![
        chart_card(
            "Temperatura GPU",
            temp_vals,
            "C",
            theme::CHART_TEMP,
            20.0,
            95.0,
            &app.chart_caches.rt_temp,
        ),
        chart_card(
            "Clock Core",
            core_vals,
            "MHz",
            theme::ACCENT_NV,
            0.0,
            2200.0,
            &app.chart_caches.rt_core,
        ),
    ]
    .spacing(12)
    .width(Length::Fill);

    let row2 = row![
        chart_card(
            "Consumo de Energia",
            pwr_vals,
            "W",
            theme::CHART_POWER,
            0.0,
            power_max.max(60.0),
            &app.chart_caches.rt_power,
        ),
        chart_card(
            "Uso de VRAM",
            vram_vals,
            "MB",
            theme::CHART_VRAM,
            0.0,
            vram_total,
            &app.chart_caches.rt_vram,
        ),
    ]
    .spacing(12)
    .width(Length::Fill);

    column![toolbar, row1, row2]
        .spacing(14)
        .width(Length::Fill)
        .into()
}
