//! Tela 7: Ajustar Cor da Area de Trabalho (preview RGBA em tempo real + sliders + saida de cor).

use crate::app::NvPanelApp;
use crate::state::{format_vibrance_percent, ColorChannelSelection, Message, ServiceStatus};
use crate::theme::{self, BadgeTone};
use crate::views::{offline_service_banner, section_card, section_card_with_right, status_badge};
use crate::widgets::ColorPreviewCanvas;
use iced::widget::{
    button, canvas::Canvas, column, container, pick_list, row, slider, text, Space,
};
use iced::{Alignment, Element, Length};
use nvpanel_core::{ColorProfileTarget, ColorRangeKind, ColorSpaceKind};

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    if let ServiceStatus::Offline(err) = &app.kde_status {
        return offline_service_banner(
            "Agente KDE (org.nvpanel.Kde) indisponivel",
            err,
            "Verifique `systemctl --user status nvpanel-kde.service` para ajustar cor e ICC.",
            Message::ReconnectKde,
        );
    }

    let active_out = app
        .selected_output
        .as_deref()
        .and_then(|name| app.outputs.iter().find(|o| o.name == name))
        .or_else(|| app.outputs.first());

    let hdr_enabled = active_out.is_some_and(|o| o.hdr_enabled);
    let out_name = active_out.map(|o| o.name.as_str()).unwrap_or("DP-1");
    let color_source_label = active_out
        .map(|o| match app.staged.color.target {
            ColorProfileTarget::Sdr => {
                if o.color_profile_source.is_empty() {
                    "sRGB"
                } else {
                    o.color_profile_source.as_str()
                }
            }
            ColorProfileTarget::Hdr => {
                if o.hdr_color_profile_source.is_empty() {
                    "EDID"
                } else {
                    o.hdr_color_profile_source.as_str()
                }
            }
        })
        .unwrap_or("sRGB");

    // Preview em tempo real (paisagem geometrica + 12 swatches RGBCMY/cinzas)
    let preview_canvas = Canvas::new(ColorPreviewCanvas {
        vibrance: app.staged.color.vibrance,
        calibration: app.staged.color.calibration,
        cache: &app.chart_caches.color_preview,
    })
    .width(Length::Fill)
    .height(Length::Fixed(165.0));

    let preview_card = section_card_with_right(
        "Pre-visualizacao de Calibracao em Tempo Real",
        Some(status_badge(
            format!("{out_name} · Fonte: {color_source_label}"),
            if color_source_label.eq_ignore_ascii_case("ICC") {
                BadgeTone::Success
            } else {
                BadgeTone::Neutral
            },
        )),
        preview_canvas,
    );

    let cal = &app.staged.color.calibration;
    let active_gamma_f = match app.selected_color_channel {
        ColorChannelSelection::Red => f64::from(cal.gamma_r_milli) as f32 / 1000.0,
        ColorChannelSelection::Green => f64::from(cal.gamma_g_milli) as f32 / 1000.0,
        ColorChannelSelection::Blue => f64::from(cal.gamma_b_milli) as f32 / 1000.0,
        ColorChannelSelection::All => f64::from(cal.gamma_g_milli) as f32 / 1000.0,
    };
    let brightness_f = f64::from(cal.brightness_milli) as f32 / 1000.0;
    let contrast_f = f64::from(cal.contrast_milli) as f32 / 1000.0;

    let target_btn = |target: ColorProfileTarget, label: &'static str| {
        let active = app.staged.color.target == target;
        button(
            text(label)
                .font(theme::font_mono_medium())
                .size(theme::TEXT_LABEL),
        )
        .padding([4.0, 10.0])
        .style(theme::segmented_button_style(active))
        .on_press(Message::SelectColorTarget(target))
    };

    let mut sliders_col = column![row![
        target_btn(ColorProfileTarget::Sdr, "SDR"),
        target_btn(ColorProfileTarget::Hdr, "HDR"),
        Space::with_width(Length::Fill),
        button(text("Reaplicar cor salva").size(theme::TEXT_LABEL))
            .padding([4.0, 10.0])
            .style(theme::secondary_button_style)
            .on_press(Message::ReapplySavedColor),
        button(text("Zerar Cor").size(theme::TEXT_LABEL))
            .padding([4.0, 10.0])
            .style(theme::secondary_button_style)
            .on_press(Message::ResetDesktopColorStaged),
    ]
    .spacing(6)
    .align_y(Alignment::Center),]
    .spacing(14)
    .width(Length::Fill);

    if app.staged.color.target == ColorProfileTarget::Hdr && !hdr_enabled {
        sliders_col = sliders_col.push(
            container(
                text("Aviso: HDR esta desativado nesta saida. Ative o HDR nas configuracoes do KDE antes de aplicar calibracao ICC HDR.")
                    .font(theme::font_ui())
                    .size(theme::TEXT_LABEL)
                    .color(theme::SEMANTIC_WARN),
            )
            .padding(8)
            .width(Length::Fill)
            .style(theme::warning_banner_style),
        );
    }

    sliders_col = sliders_col
        .push(
            column![
                row![
                    text("Digital Vibrance (NVKMS)")
                        .font(theme::font_ui_medium())
                        .size(theme::TEXT_BODY)
                        .color(theme::TEXT_PRIMARY),
                    Space::with_width(Length::Fill),
                    text(format!(
                        "{} ({})",
                        app.staged.color.vibrance,
                        format_vibrance_percent(app.staged.color.vibrance)
                    ))
                    .font(theme::font_mono_semibold())
                    .size(theme::TEXT_BODY)
                    .color(theme::ACCENT_NV),
                ],
                slider(-1024.0..=1023.0, app.staged.color.vibrance as f32, |v| {
                    Message::VibranceChanged(v.round() as i32)
                },)
                .step(1.0_f32)
                .width(Length::Fill)
                .style(theme::slider_style),
            ]
            .spacing(5),
        )
        .push(
            column![
                row![
                    text(format!("Gama ({})", app.selected_color_channel.label()))
                        .font(theme::font_ui_medium())
                        .size(theme::TEXT_BODY)
                        .color(theme::TEXT_PRIMARY),
                    Space::with_width(Length::Fill),
                    text(format!("{active_gamma_f:.2}"))
                        .font(theme::font_mono_semibold())
                        .size(theme::TEXT_BODY)
                        .color(theme::TEXT_PRIMARY),
                ],
                slider(
                    0.50..=2.50,
                    active_gamma_f,
                    Message::CalibrationGammaChanged
                )
                .step(0.01_f32)
                .width(Length::Fill)
                .style(theme::slider_style),
            ]
            .spacing(5),
        )
        .push(
            column![
                row![
                    text("Brilho (ICC vcgt)")
                        .font(theme::font_ui_medium())
                        .size(theme::TEXT_BODY)
                        .color(theme::TEXT_PRIMARY),
                    Space::with_width(Length::Fill),
                    text(format!("{brightness_f:+.2}"))
                        .font(theme::font_mono_semibold())
                        .size(theme::TEXT_BODY)
                        .color(theme::TEXT_PRIMARY),
                ],
                slider(
                    -0.50..=0.50,
                    brightness_f,
                    Message::CalibrationBrightnessChanged
                )
                .step(0.01_f32)
                .width(Length::Fill)
                .style(theme::slider_style),
            ]
            .spacing(5),
        )
        .push(
            column![
                row![
                    text("Contraste (ICC vcgt)")
                        .font(theme::font_ui_medium())
                        .size(theme::TEXT_BODY)
                        .color(theme::TEXT_PRIMARY),
                    Space::with_width(Length::Fill),
                    text(format!("{contrast_f:.2}"))
                        .font(theme::font_mono_semibold())
                        .size(theme::TEXT_BODY)
                        .color(theme::TEXT_PRIMARY),
                ],
                slider(0.50..=2.00, contrast_f, Message::CalibrationContrastChanged)
                    .step(0.01_f32)
                    .width(Length::Fill)
                    .style(theme::slider_style),
            ]
            .spacing(5),
        );

    let space_opts = vec!["RGB", "YCbCr444", "YCbCr422"];
    let cur_space = match app.staged.color.color_space {
        ColorSpaceKind::YCbCr444 => "YCbCr444",
        ColorSpaceKind::YCbCr422 => "YCbCr422",
        _ => "RGB",
    };
    let range_opts = vec!["Completo (Full)", "Limitado (Limited)"];
    let cur_range = match app.staged.color.color_range {
        ColorRangeKind::Limited => "Limitado (Limited)",
        _ => "Completo (Full)",
    };
    let channel_opts: Vec<&'static str> = ColorChannelSelection::ALL
        .iter()
        .map(|c| c.label())
        .collect();

    let output_panel = column![
        column![
            text("Formato de Cor (NVKMS)")
                .font(theme::font_ui_medium())
                .size(theme::TEXT_BODY)
                .color(theme::TEXT_PRIMARY),
            pick_list(space_opts, Some(cur_space), |s| {
                let kind = ColorSpaceKind::parse_str(s).unwrap_or(ColorSpaceKind::Rgb);
                Message::ColorSpaceSelected(kind)
            })
            .text_size(theme::TEXT_BODY)
            .padding(6)
            .width(Length::Fill)
            .style(theme::pick_list_style)
            .menu_style(theme::pick_list_menu_style),
        ]
        .spacing(4),
        column![
            text("Intervalo Dinamico")
                .font(theme::font_ui_medium())
                .size(theme::TEXT_BODY)
                .color(theme::TEXT_PRIMARY),
            pick_list(range_opts, Some(cur_range), |s| {
                let kind = if s.contains("Limitado") {
                    ColorRangeKind::Limited
                } else {
                    ColorRangeKind::Full
                };
                Message::ColorRangeSelected(kind)
            })
            .text_size(theme::TEXT_BODY)
            .padding(6)
            .width(Length::Fill)
            .style(theme::pick_list_style)
            .menu_style(theme::pick_list_menu_style),
        ]
        .spacing(4),
        column![
            text("Canal de Cor (Gama)")
                .font(theme::font_ui_medium())
                .size(theme::TEXT_BODY)
                .color(theme::TEXT_PRIMARY),
            pick_list(
                channel_opts,
                Some(app.selected_color_channel.label()),
                |label| {
                    let ch = ColorChannelSelection::ALL
                        .into_iter()
                        .find(|c| c.label() == label)
                        .unwrap_or(ColorChannelSelection::All);
                    Message::SelectColorChannel(ch)
                },
            )
            .text_size(theme::TEXT_BODY)
            .padding(6)
            .width(Length::Fill)
            .style(theme::pick_list_style)
            .menu_style(theme::pick_list_menu_style),
        ]
        .spacing(4),
        text("O perfil ICC v2.4 gerado inclui tag chad (Bradford D65->D50) e hash versionado para recarregamento imediato no KWin 6.")
            .font(theme::font_ui())
            .size(theme::TEXT_MICRO)
            .color(theme::TEXT_MUTED),
    ]
    .spacing(12)
    .width(Length::Fill);

    let main_grid = row![
        container(section_card("Ajustes de Cor e Calibracao ICC", sliders_col))
            .width(Length::FillPortion(2)),
        container(section_card("Saida de Cor", output_panel)).width(Length::FillPortion(1)),
    ]
    .spacing(12)
    .width(Length::Fill);

    column![preview_card, main_grid]
        .spacing(14)
        .width(Length::Fill)
        .into()
}
