//! Tela 4: Curva Tensao / Frequencia (V/F) com Canvas interativo e Inspetor do Ponto.

use crate::app::{format_vf_voltage_mv, parse_vf_cap_uv, NvPanelApp};
use crate::state::{Message, ServiceStatus};
use crate::theme::{self, BadgeTone};
use crate::views::{kv_row, offline_service_banner, section_card, status_badge};
use crate::widgets::{effective_vf_khz, view_vf_curve_chart};
use iced::widget::{button, column, container, row, text, text_input, Space};
use iced::{Alignment, Element, Length};
use nvpanel_core::{
    find_vf_anchor_point_uv, format_vf_clock_step_mhz, reachable_vf_cap_range_for_anchor_khz,
    CoreMode,
};

pub(crate) const VF_READONLY_NOTICE: &str = "Escrita da curva V/F desabilitada pelo daemon em execucao (vf_write_validated = false). Leitura e inspecao NvAPI permanecem disponiveis.";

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
                    text(VF_READONLY_NOTICE)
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
                        "Clocks & Energia aplica {:+} MHz global (NvmlOffset). Ao editar ou achatar a curva V/F, esse offset sera incorporado nos pontos da curva (preservando o boost/underclock) enquanto o offset global NVML e zerado para evitar conflito.",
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

    if let Some(ref err) = app.vf_curve_error {
        content = content.push(
            container(
                row![
                    status_badge("Erro V/F", BadgeTone::Danger),
                    text(err)
                        .font(theme::font_mono())
                        .size(theme::TEXT_LABEL)
                        .color(theme::TEXT_PRIMARY)
                        .width(Length::Fill),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding(10)
            .width(Length::Fill)
            .style(theme::error_banner_style),
        );
    }

    let staged_mode = app.current_staged_core_mode();
    let mode_badge = match staged_mode {
        CoreMode::NvApiVfCurve => status_badge("Modo Staging: V/F", BadgeTone::Accent),
        CoreMode::NvmlOffset => status_badge("Modo Staging: NVML", BadgeTone::Neutral),
    };
    let adjusted_count = app
        .vf_curve
        .iter()
        .filter(|p| effective_vf_khz(p, &app.staged.tuning.vf_offsets_khz) != p.base_freq_khz)
        .count();

    let mut status_row = row![
        mode_badge,
        status_badge(
            format!("{adjusted_count} pts ajustados"),
            BadgeTone::Neutral
        ),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    if let Some(cap) = app.vf_active_cap {
        status_row = status_row.push(status_badge(
            format!(
                "Teto: {:.1} MHz @ {} mV ({} pts)",
                f64::from(cap.cap_freq_khz) / 1000.0,
                format_vf_voltage_mv(cap.anchor_voltage_uv),
                cap.flattened_point_count
            ),
            BadgeTone::Success,
        ));
        if cap.incorporated_global_offset_khz != 0 {
            status_row = status_row.push(status_badge(
                format!(
                    "OC {:+.1} MHz incorporado",
                    f64::from(cap.incorporated_global_offset_khz) / 1000.0
                ),
                BadgeTone::Accent,
            ));
        }
    }

    status_row = status_row.push(Space::with_width(Length::Fill)).push(
        button(text("Resetar Curva Stock").size(theme::TEXT_LABEL))
            .padding([5.0, 10.0])
            .style(theme::secondary_button_style)
            .on_press_maybe(editable.then_some(Message::VfResetCurve)),
    );

    let mut v_cap_input = text_input("875", &app.vf_cap_mv_input)
        .font(theme::font_mono())
        .size(theme::TEXT_BODY)
        .padding([5.0, 8.0])
        .width(Length::Fixed(86.0))
        .style(theme::text_input_style);
    if editable {
        v_cap_input = v_cap_input.on_input(Message::VfCapMvInputChanged);
    }

    let mut f_cap_input = text_input("Opcional", &app.vf_cap_mhz_input)
        .font(theme::font_mono())
        .size(theme::TEXT_BODY)
        .padding([5.0, 8.0])
        .width(Length::Fixed(106.0))
        .style(theme::text_input_style);
    if editable {
        f_cap_input = f_cap_input.on_input(Message::VfCapMhzInputChanged);
    }

    let flatten_row = row![
        text("V_cap (mV)")
            .font(theme::font_ui_medium())
            .size(theme::TEXT_LABEL)
            .color(theme::TEXT_SECONDARY),
        v_cap_input,
        text("F_cap (MHz)")
            .font(theme::font_ui_medium())
            .size(theme::TEXT_LABEL)
            .color(theme::TEXT_SECONDARY),
        f_cap_input,
        button(text("Usar Ponto Selecionado").size(theme::TEXT_LABEL))
            .padding([5.0, 10.0])
            .style(theme::secondary_button_style)
            .on_press_maybe(
                (editable && app.selected_vf_point_idx.is_some())
                    .then_some(Message::VfFillCapFromSelected),
            ),
        Space::with_width(Length::Fill),
        button(
            text("Achatar Curva (V_cap / F_cap)")
                .font(theme::font_ui_semibold())
                .size(theme::TEXT_LABEL),
        )
        .padding([5.0, 12.0])
        .style(theme::primary_button_style)
        .on_press_maybe(editable.then_some(Message::VfFlattenConfigured)),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let range_hint = build_reachable_range_hint(app);
    let clock_step_khz = app.vf_clock_step_khz();
    let step_label = format_vf_clock_step_mhz(clock_step_khz);

    let quick_row = row![
        button(text("Achatar 900 mV").size(theme::TEXT_LABEL))
            .padding([5.0, 10.0])
            .style(theme::secondary_button_style)
            .on_press_maybe(editable.then_some(Message::VfFlattenFrom900Mv)),
        button(
            text(format!("Deslocar Tudo +{step_label} MHz"))
                .font(theme::font_mono())
                .size(theme::TEXT_LABEL)
        )
        .padding([5.0, 10.0])
        .style(theme::secondary_button_style)
        .on_press_maybe(editable.then_some(Message::VfShiftAllKhz(clock_step_khz))),
        button(
            text(format!("Deslocar Tudo -{step_label} MHz"))
                .font(theme::font_mono())
                .size(theme::TEXT_LABEL)
        )
        .padding([5.0, 10.0])
        .style(theme::secondary_button_style)
        .on_press_maybe(editable.then_some(Message::VfShiftAllKhz(-clock_step_khz))),
        Space::with_width(Length::Fill),
        text(range_hint)
            .font(theme::font_mono())
            .size(theme::TEXT_MICRO)
            .color(theme::TEXT_SECONDARY),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let toolbar = container(
        column![status_row, flatten_row, quick_row]
            .spacing(8)
            .width(Length::Fill),
    )
    .padding(10)
    .width(Length::Fill)
    .style(theme::card_style);
    content = content.push(toolbar);

    let chart_widget = view_vf_curve_chart(
        &app.vf_curve,
        &app.staged.tuning.vf_offsets_khz,
        app.selected_vf_point_idx,
        editable,
        clock_step_khz,
        &app.chart_caches.vf_curve,
    );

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
        text("Stock (tracejada)")
            .font(theme::font_mono())
            .size(theme::TEXT_MICRO)
            .color(theme::CHART_REF_LINE),
        text("Ativa (solida)")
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
            let mut col = column![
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
            ]
            .spacing(4)
            .width(Length::Fill);

            if app.staged.tuning.core_offset_mhz != 0 {
                col = col.push(kv_row(
                    "Global NVML",
                    format!("{:+} MHz", app.staged.tuning.core_offset_mhz),
                    true,
                ));
            }

            col = col
                .push(Space::with_height(Length::Fixed(8.0)))
                .push(
                    row![
                        button(
                            text(format!("-{step_label} MHz"))
                                .font(theme::font_mono())
                                .size(theme::TEXT_LABEL)
                        )
                        .padding([5.0, 10.0])
                        .width(Length::Fill)
                        .style(theme::secondary_button_style)
                        .on_press_maybe(
                            editable.then_some(Message::VfPointStepDeltaKhz(-clock_step_khz))
                        ),
                        button(
                            text(format!("+{step_label} MHz"))
                                .font(theme::font_mono())
                                .size(theme::TEXT_LABEL)
                        )
                        .padding([5.0, 10.0])
                        .width(Length::Fill)
                        .style(theme::secondary_button_style)
                        .on_press_maybe(
                            editable.then_some(Message::VfPointStepDeltaKhz(clock_step_khz))
                        ),
                    ]
                    .spacing(8)
                    .width(Length::Fill),
                )
                .push(
                    button(text("Definir como V_cap / F_cap").size(theme::TEXT_LABEL))
                        .padding([5.0, 10.0])
                        .width(Length::Fill)
                        .style(theme::secondary_button_style)
                        .on_press_maybe(editable.then_some(Message::VfFillCapFromSelected)),
                );
            col.into()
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

pub(crate) fn build_reachable_range_hint(app: &NvPanelApp) -> String {
    if app.vf_curve.is_empty() {
        return String::from("Curva V/F indisponivel");
    }
    if let Ok(v_cap_uv) = parse_vf_cap_uv(&app.vf_cap_mv_input) {
        let anchor_opt = app
            .vf_cap_anchor_index
            .and_then(|idx| {
                app.vf_curve
                    .iter()
                    .find(|p| p.index == idx && p.voltage_uv == v_cap_uv)
                    .copied()
            })
            .or_else(|| find_vf_anchor_point_uv(&app.vf_curve, v_cap_uv).ok());
        if let Some(anchor) = anchor_opt {
            if let Ok((min_khz, max_khz)) =
                reachable_vf_cap_range_for_anchor_khz(&app.vf_curve, anchor.index)
            {
                return format!(
                    "Ancora #{} ({} mV) | Alcance: {:.1} a {:.1} MHz",
                    anchor.index,
                    format_vf_voltage_mv(anchor.voltage_uv),
                    f64::from(min_khz) / 1000.0,
                    f64::from(max_khz) / 1000.0
                );
            }
        }
    }
    let mut min_uv = u32::MAX;
    let mut max_uv = 0u32;
    for p in &app.vf_curve {
        min_uv = min_uv.min(p.voltage_uv);
        max_uv = max_uv.max(p.voltage_uv);
    }
    let step_label = format_vf_clock_step_mhz(app.vf_clock_step_khz());
    format!(
        "Faixa curva: {} a {} mV | Passo {step_label} MHz",
        min_uv / 1_000,
        max_uv.div_ceil(1_000)
    )
}

#[cfg(test)]
mod tests {
    use super::VF_READONLY_NOTICE;

    #[test]
    fn vf_readonly_notice_is_neutral_and_hardware_agnostic() {
        assert!(VF_READONLY_NOTICE.contains("vf_write_validated = false"));
        assert!(!VF_READONLY_NOTICE.to_ascii_lowercase().contains("1060"));
        assert!(!VF_READONLY_NOTICE.to_ascii_lowercase().contains("empiric"));
        assert!(!VF_READONLY_NOTICE.contains('\u{2013}'));
        assert!(!VF_READONLY_NOTICE.contains('\u{2014}'));
    }
}
