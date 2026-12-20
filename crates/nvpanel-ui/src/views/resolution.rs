//! Tela 6: Mudar Resolucao (diagrama do monitor + 2/3 lista/form CVT+EDID + 1/3 refresh/escala).

use crate::app::NvPanelApp;
use crate::state::{sort_display_modes, Message, ServiceStatus, TimingChoice};
use crate::theme::{self, BadgeTone};
use crate::views::{offline_service_banner, section_card, status_badge};
use iced::widget::{button, column, container, pick_list, row, text, text_input, Space};
use iced::{Alignment, Element, Length};
use nvpanel_core::{compute_cvt_timing, max_cvt_refresh_mhz_for_limits, GamescopeConfig};
use std::collections::BTreeSet;

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    if let ServiceStatus::Offline(err) = &app.kde_status {
        return offline_service_banner(
            "Agente KDE (org.nvpanel.Kde) indisponivel",
            err,
            "Verifique `systemctl --user status nvpanel-kde.service` para controlar resolucoes.",
            Message::ReconnectKde,
        );
    }

    if app.outputs.is_empty() {
        return section_card(
            "Nenhuma saida detectada",
            text("Aguardando leitura das saidas de video via kscreen-doctor.")
                .size(theme::TEXT_BODY)
                .color(theme::TEXT_SECONDARY),
        );
    }

    // 1. Diagrama visual dos monitores
    let mut monitors_row = row![].spacing(12).width(Length::Fill);
    for out in &app.outputs {
        if !out.connected && app.outputs.len() > 1 {
            continue;
        }
        let selected = app.selected_output.as_deref() == Some(out.name.as_str());
        let cur_mode_str = out
            .modes
            .iter()
            .find(|m| m.id == out.current_mode_id)
            .map(|m| {
                format!(
                    "{}x{} @ {:.0} Hz",
                    m.width,
                    m.height,
                    f64::from(m.refresh_mhz) / 1000.0
                )
            })
            .unwrap_or_else(|| String::from("Sem modo"));
        let role_label = if out.enabled {
            format!("{} · {} · Principal", out.id, out.name)
        } else {
            format!("{} · {} · Desativado", out.id, out.name)
        };
        let card = button(
            container(
                column![
                    row![
                        text(role_label)
                            .font(theme::font_mono_semibold())
                            .size(theme::TEXT_BODY)
                            .color(if selected { theme::ACCENT_NV } else { theme::TEXT_PRIMARY }),
                        Space::with_width(Length::Fill),
                        if out.hdr_enabled {
                            status_badge("HDR", BadgeTone::Accent)
                        } else {
                            status_badge("SDR", BadgeTone::Neutral)
                        },
                    ]
                    .align_y(Alignment::Center),
                    text(cur_mode_str)
                        .font(theme::font_mono())
                        .size(theme::TEXT_LABEL)
                        .color(theme::TEXT_SECONDARY),
                ]
                .spacing(6)
                .width(Length::Fill),
            )
            .padding(14)
            .width(Length::Fixed(280.0))
            .style(theme::monitor_card_style(selected)),
        )
        .padding(0)
        .style(theme::ghost_button_style(false))
        .on_press(Message::SelectOutput(out.name.clone()));

        monitors_row = monitors_row.push(card);
    }

    let Some(output) = app
        .selected_output
        .as_deref()
        .and_then(|name| app.outputs.iter().find(|o| o.name == name))
        .or_else(|| app.outputs.first())
    else {
        return section_card("Saida invalida", text("Selecione uma saida."));
    };

    let ordered_modes = sort_display_modes(&output.modes);
    let selected_id = if !app.staged.display.selected_mode_id.is_empty() {
        app.staged.display.selected_mode_id.as_str()
    } else {
        output.current_mode_id.as_str()
    };

    // 2/3 Lista de resolucoes + form inline
    let mut mode_list = column![].spacing(4).width(Length::Fill);
    for mode in &ordered_modes {
        let is_selected = mode.id == selected_id;
        let mut flags = Vec::new();
        if mode.is_current {
            flags.push("atual");
        }
        if mode.is_preferred {
            flags.push("nativo");
        }
        if mode.is_custom {
            flags.push("custom");
        }
        let flag_str = if flags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", flags.join(", "))
        };
        let label = format!(
            "{}x{} @ {:.3} Hz{flag_str}",
            mode.width,
            mode.height,
            f64::from(mode.refresh_mhz) / 1000.0
        );
        mode_list = mode_list.push(
            button(
                row![
                    text(label)
                        .font(theme::font_mono())
                        .size(theme::TEXT_BODY),
                    Space::with_width(Length::Fill),
                    text(format!("#{}", mode.id))
                        .font(theme::font_mono())
                        .size(theme::TEXT_MICRO)
                        .color(theme::TEXT_MUTED),
                ]
                .align_y(Alignment::Center)
                .width(Length::Fill),
            )
            .padding([6.0, 10.0])
            .width(Length::Fill)
            .style(theme::selectable_row_style(is_selected))
            .on_press(Message::SelectMode(mode.id.clone())),
        );
    }

    let mut left_col = column![
        row![
            button(
                text(if app.custom_mode_form.expanded {
                    "- Fechar Resolucao Personalizada"
                } else {
                    "+ Criar Resolucao Personalizada"
                })
                .font(theme::font_ui_medium())
                .size(theme::TEXT_BODY),
            )
            .padding([5.0, 12.0])
            .style(theme::secondary_button_style)
            .on_press(Message::ToggleCustomModeForm),
            Space::with_width(Length::Fill),
            text(format!("{} modos disponiveis", ordered_modes.len()))
                .font(theme::font_mono())
                .size(theme::TEXT_MICRO)
                .color(theme::TEXT_MUTED),
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(10)
    .width(Length::Fill);

    if app.custom_mode_form.expanded {
        let preview_box = build_cvt_edid_preview(app, &output.name);
        left_col = left_col.push(
            container(
                column![
                    row![
                        column![
                            text("Largura").size(theme::TEXT_MICRO).color(theme::TEXT_MUTED),
                            text_input("1280", &app.custom_mode_form.width)
                                .on_input(Message::CustomWidthChanged)
                                .font(theme::font_mono())
                                .size(theme::TEXT_BODY)
                                .padding(6)
                                .style(theme::text_input_style),
                        ]
                        .spacing(3)
                        .width(Length::FillPortion(1)),
                        column![
                            text("Altura").size(theme::TEXT_MICRO).color(theme::TEXT_MUTED),
                            text_input("1024", &app.custom_mode_form.height)
                                .on_input(Message::CustomHeightChanged)
                                .font(theme::font_mono())
                                .size(theme::TEXT_BODY)
                                .padding(6)
                                .style(theme::text_input_style),
                        ]
                        .spacing(3)
                        .width(Length::FillPortion(1)),
                        column![
                            text("Taxa (Hz)").size(theme::TEXT_MICRO).color(theme::TEXT_MUTED),
                            text_input("144", &app.custom_mode_form.refresh_hz)
                                .on_input(Message::CustomRefreshChanged)
                                .font(theme::font_mono())
                                .size(theme::TEXT_BODY)
                                .padding(6)
                                .style(theme::text_input_style),
                        ]
                        .spacing(3)
                        .width(Length::FillPortion(1)),
                        column![
                            text("Timing CVT").size(theme::TEXT_MICRO).color(theme::TEXT_MUTED),
                            pick_list(
                                &TimingChoice::ALL[..],
                                Some(app.custom_mode_form.timing),
                                Message::CustomTimingSelected,
                            )
                            .text_size(theme::TEXT_LABEL)
                            .padding(6)
                            .width(Length::Fill)
                            .style(theme::pick_list_style)
                            .menu_style(theme::pick_list_menu_style),
                        ]
                        .spacing(3)
                        .width(Length::FillPortion(2)),
                    ]
                    .spacing(8)
                    .width(Length::Fill),
                    preview_box,
                    row![
                        Space::with_width(Length::Fill),
                        button(
                            text("Adicionar no KWin")
                                .font(theme::font_ui_semibold())
                                .size(theme::TEXT_BODY),
                        )
                        .padding([6.0, 14.0])
                        .style(theme::primary_button_style)
                        .on_press_maybe((!app.busy_action).then_some(Message::AddCustomMode)),
                    ],
                ]
                .spacing(10)
                .width(Length::Fill),
            )
            .padding(12)
            .width(Length::Fill)
            .style(theme::inset_surface_style),
        );
    }

    left_col = left_col.push(
        iced::widget::scrollable(mode_list)
            .height(Length::Fixed(280.0))
            .width(Length::Fill)
            .style(theme::scrollable_style),
    );

    // 1/3 Refresh Rate + Escala honesta no Wayland
    let sel_mode = ordered_modes.iter().find(|m| m.id == selected_id);
    let mut refresh_options = Vec::new();
    let mut seen_hz = BTreeSet::new();
    let mut current_refresh_label = None;
    if let Some(sel) = sel_mode {
        for m in &ordered_modes {
            if m.width == sel.width && m.height == sel.height {
                let lbl = format!("{:.3} Hz", f64::from(m.refresh_mhz) / 1000.0);
                if seen_hz.insert(lbl.clone()) {
                    refresh_options.push(lbl.clone());
                }
                if m.id == sel.id {
                    current_refresh_label = Some(lbl);
                }
            }
        }
    }

    let gs_cmd = GamescopeConfig {
        enabled: true,
        width: sel_mode.map(|m| m.width).unwrap_or(1280),
        height: sel_mode.map(|m| m.height).unwrap_or(1024),
        output_width: 1920,
        output_height: 1080,
        refresh_hz: sel_mode
            .map(|m| (f64::from(m.refresh_mhz) / 1000.0).round() as u32)
            .unwrap_or(180),
        stretch: true,
    }
    .format_command("%command%")
    .unwrap_or_else(|_| String::from("gamescope -w 1280 -h 1024 -W 1920 -H 1080 -S stretch -r 180 -- %command%"));

    let right_col = column![
        column![
            text("Taxa de Atualizacao")
                .font(theme::font_ui_medium())
                .size(theme::TEXT_BODY)
                .color(theme::TEXT_PRIMARY),
            pick_list(
                refresh_options,
                current_refresh_label,
                Message::SelectRefreshForCurrentRes,
            )
            .text_size(theme::TEXT_BODY)
            .padding(6)
            .width(Length::Fill)
            .style(theme::pick_list_style)
            .menu_style(theme::pick_list_menu_style),
        ]
        .spacing(6),
        container(
            column![
                row![
                    status_badge("Wayland", BadgeTone::Warning),
                    text("Escala no Wayland")
                        .font(theme::font_ui_semibold())
                        .size(theme::TEXT_BODY)
                        .color(theme::TEXT_PRIMARY),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                text("O driver nvidia-drm 580xx com KWin 6 nao expoe 'scaling mode' (Full/Stretch) nativo para saidas DRM. Para resolucoes esticadas em jogos, use Gamescope:")
                    .font(theme::font_ui())
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_SECONDARY),
                container(
                    text(gs_cmd.clone())
                        .font(theme::font_mono())
                        .size(theme::TEXT_MICRO)
                        .color(theme::TEXT_PRIMARY),
                )
                .padding(8)
                .width(Length::Fill)
                .style(theme::app_bg_style),
                button(
                    text("Copiar comando Gamescope")
                        .font(theme::font_ui_medium())
                        .size(theme::TEXT_LABEL),
                )
                .padding([5.0, 10.0])
                .width(Length::Fill)
                .style(theme::secondary_button_style)
                .on_press(Message::CopyGamescopeCommand(gs_cmd)),
            ]
            .spacing(8)
            .width(Length::Fill),
        )
        .padding(12)
        .width(Length::Fill)
        .style(theme::inset_surface_style),
        text(format!("Escala atual do desktop: {}%", output.scale_percent))
            .font(theme::font_mono())
            .size(theme::TEXT_MICRO)
            .color(theme::TEXT_MUTED),
    ]
    .spacing(12)
    .width(Length::Fill);

    let main_grid = row![
        container(section_card("Resolucoes e Modos Customizados", left_col))
            .width(Length::FillPortion(2)),
        container(section_card("Taxa e Escala", right_col)).width(Length::FillPortion(1)),
    ]
    .spacing(12)
    .width(Length::Fill);

    column![
        section_card("Monitores Conectados", monitors_row),
        main_grid,
    ]
    .spacing(14)
    .width(Length::Fill)
    .into()
}

fn build_cvt_edid_preview<'a>(app: &'a NvPanelApp, output_name: &str) -> Element<'a, Message> {
    match app.custom_mode_form.build_request(output_name) {
        Ok(req) => match compute_cvt_timing(req.width, req.height, req.refresh_mhz, req.timing) {
            Ok(preview) => {
                let mut lines = column![
                    text(format!(
                        "CVT: {}x{} total | pclk {:.2} MHz | H {:.1} kHz | V {:.3} Hz",
                        preview.h_total,
                        preview.v_total,
                        preview.pixel_clock_khz as f64 / 1000.0,
                        f64::from(preview.horizontal_freq_hz) / 1000.0,
                        f64::from(preview.actual_refresh_mhz) / 1000.0,
                    ))
                    .font(theme::font_mono())
                    .size(theme::TEXT_MICRO)
                    .color(theme::TEXT_SECONDARY),
                ]
                .spacing(4);

                if let Some(ref limits) = app.selected_edid_limits {
                    let h_khz = preview.horizontal_freq_hz.div_ceil(1000);
                    let pclk_mhz = preview.pixel_clock_khz.div_ceil(1000);
                    if h_khz > limits.max_h_khz || pclk_mhz > u64::from(limits.max_pclk_mhz) {
                        let max_hz = max_cvt_refresh_mhz_for_limits(
                            req.width,
                            req.height,
                            req.timing,
                            limits.max_h_khz.saturating_mul(1000),
                            limits.max_v_hz,
                            u64::from(limits.max_pclk_mhz).saturating_mul(1000),
                        )
                        .map(|m| format!("{:.1} Hz", f64::from(m) / 1000.0))
                        .unwrap_or_else(|| String::from("N/D"));
                        lines = lines.push(
                            text(format!(
                                "AVISO EDID: excede limite do monitor (H max {} kHz / PClk max {} MHz). Maior taxa compativel: {max_hz}.",
                                limits.max_h_khz, limits.max_pclk_mhz
                            ))
                            .font(theme::font_mono())
                            .size(theme::TEXT_MICRO)
                            .color(theme::SEMANTIC_WARN),
                        );
                    } else {
                        lines = lines.push(
                            text(format!(
                                "EDID OK: dentro dos limites (H max {} kHz, PClk max {} MHz).",
                                limits.max_h_khz, limits.max_pclk_mhz
                            ))
                            .font(theme::font_mono())
                            .size(theme::TEXT_MICRO)
                            .color(theme::SEMANTIC_OK),
                        );
                    }
                }
                lines.into()
            }
            Err(err) => text(format!("Erro CVT: {err}"))
                .font(theme::font_mono())
                .size(theme::TEXT_MICRO)
                .color(theme::SEMANTIC_ERR)
                .into(),
        },
        Err(err) => text(err)
            .font(theme::font_mono())
            .size(theme::TEXT_MICRO)
            .color(theme::SEMANTIC_ERR)
            .into(),
    }
}
