//! Tela 4: Curva Tensao / Frequencia (V/F) com Canvas interativo e Inspetor do Ponto.

use crate::app::NvPanelApp;
use crate::state::{Message, ServiceStatus};
use crate::theme::{self, BadgeTone};
use crate::views::{kv_row, offline_service_banner, section_card, status_badge};
use crate::widgets::{effective_vf_khz, InteractiveVfCurveChart};
use iced::widget::{button, canvas::Canvas, column, container, row, text, Space};
use iced::{Alignment, Element, Length};

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    if let ServiceStatus::Offline(err) = &app.daemon_status {
        return offline_service_banner(
            "Daemon GPU (org.nvpanel.Daemon) indisponivel",
            err,
            "A leitura da curva V/F exige org.nvpanel.Daemon ativo.",
            Message::ReconnectDaemon,
        );
    }

    let editable = app
        .daemon_diagnostics
        .as_ref()
        .is_some_and(|d| d.vf_write_validated);

    let mut content = column![].spacing(12).width(Length::Fill);

    if !editable {
        content = content.push(
            container(
                row![
                    status_badge("Somente Leitura", BadgeTone::Warning),
                    text("VF_WRITE_VALIDATED=false: leitura NvAPI real ativa, mas escrita travada ate validacao empirica como root na GTX 1060.")
                        .font(theme::font_ui())
                        .size(theme::TEXT_LABEL)
                        .color(theme::TEXT_PRIMARY)
                        .width(Length::Fill),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding(10)
            .width(Length::Fill)
            .style(theme::warning_banner_style),
        );
    }

    if app.staged.tuning.core_offset_mhz != 0 {
        content = content.push(
            container(
                row![
                    status_badge("Offset Global Ativo", BadgeTone::Warning),
                    text(format!(
                        "Clocks & Energia aplica {:+} MHz global (NvmlOffset). Editar a curva V/F zera esse offset global para evitar conflito.",
                        app.staged.tuning.core_offset_mhz
                    ))
                    .font(theme::font_ui())
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_PRIMARY)
                    .width(Length::Fill),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding(10)
            .width(Length::Fill)
            .style(theme::warning_banner_style),
        );
    }

    let toolbar = container(
        row![
            button(text("Achatar a partir de 900 mV").size(theme::TEXT_LABEL))
                .padding([5.0, 10.0])
                .style(theme::secondary_button_style)
                .on_press_maybe(editable.then_some(Message::VfFlattenFrom900Mv)),
            button(
                text("Deslocar Tudo +12.5 MHz")
                    .font(theme::font_mono())
                    .size(theme::TEXT_LABEL)
            )
            .padding([5.0, 10.0])
            .style(theme::secondary_button_style)
            .on_press_maybe(editable.then_some(Message::VfShiftAllKhz(12_500))),
            button(
                text("Deslocar Tudo -12.5 MHz")
                    .font(theme::font_mono())
                    .size(theme::TEXT_LABEL)
            )
            .padding([5.0, 10.0])
            .style(theme::secondary_button_style)
            .on_press_maybe(editable.then_some(Message::VfShiftAllKhz(-12_500))),
            Space::with_width(Length::Fill),
            button(text("Resetar Curva Stock").size(theme::TEXT_LABEL))
                .padding([5.0, 10.0])
                .style(theme::secondary_button_style)
                .on_press_maybe(editable.then_some(Message::VfResetCurve)),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding(10)
    .width(Length::Fill)
    .style(theme::card_style);
    content = content.push(toolbar);

    let chart_widget = Canvas::new(InteractiveVfCurveChart {
        points: &app.vf_curve,
        staged_offsets: &app.staged.tuning.vf_offsets_khz,
        selected_idx: app.selected_vf_point_idx,
        editable,
        cache: &app.chart_caches.vf_curve,
    })
    .width(Length::Fill)
    .height(Length::Fixed(340.0));

    let divisor = app
        .daemon_diagnostics
        .as_ref()
        .map(|d| d.vf_clock_divisor)
        .unwrap_or(2);

    let legend = row![
        text(format!(
            "{} pontos validos | divisor {divisor}x (GPCCLK)",
            app.vf_curve.len()
        ))
        .font(theme::font_mono())
        .size(theme::TEXT_MICRO)
        .color(theme::TEXT_MUTED),
        Space::with_width(Length::Fill),
        text("--- Stock")
            .font(theme::font_mono())
            .size(theme::TEXT_MICRO)
            .color(theme::CHART_REF_LINE),
        text("--- Ativa")
            .font(theme::font_mono())
            .size(theme::TEXT_MICRO)
            .color(theme::ACCENT_NV),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let chart_title = if editable {
        "Curva V/F (Clique para inspecionar; arraste pontos para ajustar)"
    } else {
        "Curva V/F (Somente leitura; clique para inspecionar)"
    };
    let chart_panel = section_card(
        chart_title,
        column![chart_widget, legend].spacing(8).width(Length::Fill),
    );

    let inspector_body: Element<'_, Message> = if let Some(idx) = app.selected_vf_point_idx {
        if let Some(p) = app.vf_curve.get(idx) {
            let eff_khz = effective_vf_khz(p, &app.staged.tuning.vf_offsets_khz);
            let delta_khz = i64::from(eff_khz) - i64::from(p.base_freq_khz);
            column![
                kv_row("Indice", format!("#{}", p.index), true),
                kv_row(
                    "Tensao",
                    format!("{:.2} mV", f64::from(p.voltage_uv) / 1000.0),
                    true
                ),
                kv_row(
                    "Stock",
                    format!("{:.1} MHz", f64::from(p.base_freq_khz) / 1000.0),
                    true
                ),
                kv_row(
                    "Ativo",
                    format!("{:.1} MHz", f64::from(eff_khz) / 1000.0),
                    true
                ),
                kv_row(
                    "Delta",
                    format!("{:+.1} MHz", delta_khz as f64 / 1000.0),
                    true
                ),
                Space::with_height(Length::Fixed(8.0)),
                row![
                    button(
                        text("-12.5 MHz")
                            .font(theme::font_mono())
                            .size(theme::TEXT_LABEL)
                    )
                    .padding([5.0, 10.0])
                    .width(Length::Fill)
                    .style(theme::secondary_button_style)
                    .on_press_maybe(editable.then_some(Message::VfPointStepDeltaKhz(-12_500))),
                    button(
                        text("+12.5 MHz")
                            .font(theme::font_mono())
                            .size(theme::TEXT_LABEL)
                    )
                    .padding([5.0, 10.0])
                    .width(Length::Fill)
                    .style(theme::secondary_button_style)
                    .on_press_maybe(editable.then_some(Message::VfPointStepDeltaKhz(12_500))),
                ]
                .spacing(8)
                .width(Length::Fill),
            ]
            .spacing(4)
            .width(Length::Fill)
            .into()
        } else {
            text("Ponto selecionado invalido.")
                .size(theme::TEXT_LABEL)
                .color(theme::TEXT_MUTED)
                .into()
        }
    } else {
        text("Clique em qualquer ponto da curva ao lado para inspecionar tensao, clock base e offset.")
            .font(theme::font_ui())
            .size(theme::TEXT_LABEL)
            .color(theme::TEXT_SECONDARY)
            .into()
    };

    let main_grid = row![
        container(chart_panel).width(Length::FillPortion(3)),
        container(section_card("Inspetor do Ponto", inspector_body)).width(Length::FillPortion(1)),
    ]
    .spacing(12)
    .width(Length::Fill);

    content = content.push(main_grid);
    content.into()
}
