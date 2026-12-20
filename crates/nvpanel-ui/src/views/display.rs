//! Aba Display e Cor: resolucoes/modos KScreen, modo customizado, banner de
//! rollback de 15s, Digital Vibrance via NVKMS e calibracao ICC (SDR/HDR).

use crate::app::{
    format_vibrance_percent, parse_hz_to_mhz, remaining_rollback_secs, sort_display_modes,
    CustomModeForm, Message, NvPanelApp, ServiceStatus, TimingChoice,
};
use crate::theme::{self, BadgeTone};
use crate::views::{offline_service_banner, section_card, status_badge};
use iced::widget::{
    button, checkbox, column, container, pick_list, row, scrollable, slider, text, text_input,
    Space,
};
use iced::{Alignment, Element, Length};
use nvpanel_core::{
    compute_cvt_timing, ColorProfileTarget, CvtTimingPreview, DisplayOutputInfo, TimingStandard,
    VIBRANCE_MAX, VIBRANCE_MIN,
};

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    match &app.kde_status {
        ServiceStatus::Offline(err) => {
            return offline_service_banner(
                "Agente KDE (org.nvpanel.Kde) indisponivel",
                err,
                "Certifique-se de que o servico de sessao nvpanel-kde esta em execucao (systemctl --user status nvpanel-kde.service).",
                Message::ReconnectKde,
            );
        }
        ServiceStatus::Connecting => {
            return section_card(
                "Agente KDE",
                text("Conectando ao servico Session D-Bus org.nvpanel.Kde...")
                    .size(theme::TEXT_SM)
                    .color(theme::TEXT_SECONDARY),
            );
        }
        ServiceStatus::Connected => {}
    }

    let mut page = column![].spacing(theme::SPACE_LG).width(Length::Fill);

    // 1. Banner de Rollback de 15s
    if app.pending_change.active {
        let remaining = remaining_rollback_secs(
            app.pending_change.expires_unix_secs,
            app.now_unix_secs,
        );
        let rollback_banner = container(
            row![
                status_badge(format!("{remaining}s"), BadgeTone::Warning),
                column![
                    text("Confirmacao de Display pendente")
                        .size(theme::TEXT_SECTION)
                        .color(theme::ACCENT_WARNING),
                    text(format!(
                        "Saida {}: {}",
                        app.pending_change.output_name, app.pending_change.summary
                    ))
                    .size(theme::TEXT_SM)
                    .color(theme::TEXT_PRIMARY)
                    .width(Length::Fill),
                ]
                .spacing(theme::SPACE_XS)
                .width(Length::Fill),
                button(text("Confirmar").size(theme::TEXT_SM))
                    .padding([theme::SPACE_SM, theme::SPACE_LG])
                    .style(theme::primary_button_style)
                    .on_press_maybe((!app.busy_action).then_some(Message::ConfirmPendingChange)),
                button(text("Reverter agora").size(theme::TEXT_SM))
                    .padding([theme::SPACE_SM, theme::SPACE_LG])
                    .style(theme::danger_button_style)
                    .on_press_maybe((!app.busy_action).then_some(Message::RevertPendingChange)),
            ]
            .spacing(theme::SPACE_MD)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .padding(theme::SPACE_LG)
        .width(Length::Fill)
        .style(theme::warning_banner_style);

        page = page.push(rollback_banner);
    }

    // 2. Seletor de saida e resumo
    page = page.push(view_output_selector(app));

    if let Some(output) = app.selected_output_info() {
        // 3. Resolucao e Taxa de Atualizacao + Modo customizado
        page = page.push(view_modes_section(app, output));

        // 4. Digital Vibrance (NVKMS)
        page = page.push(view_vibrance_section(app));

        // 5. Calibracao de Cor ICC (SDR / HDR)
        page = page.push(view_calibration_section(app));
    } else {
        page = page.push(section_card(
            "Saidas de Video",
            text("Nenhuma saida de video reportada pelo kscreen-doctor.")
                .size(theme::TEXT_SM)
                .color(theme::TEXT_SECONDARY),
        ));
    }

    page.into()
}

fn view_output_selector(app: &NvPanelApp) -> Element<'_, Message> {
    let mut output_buttons = row![].spacing(theme::SPACE_SM).align_y(Alignment::Center);

    for out in &app.outputs {
        let selected = app.selected_output.as_deref() == Some(out.name.as_str());
        let state_tag = if out.connected {
            "conectada"
        } else {
            "desconectada"
        };
        let label = format!("{} ({state_tag})", out.name);
        output_buttons = output_buttons.push(
            button(text(label).size(theme::TEXT_SM))
                .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
                .style(theme::selectable_row_style(selected))
                .on_press(Message::SelectOutput(out.name.clone())),
        );
    }

    let output_strip = scrollable(output_buttons)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::default(),
        ))
        .width(Length::Fill)
        .style(theme::scrollable_style);

    let selector_bar = row![
        output_strip,
        button(text("Recarregar saidas").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
            .style(theme::secondary_button_style)
            .on_press(Message::ReloadOutputs),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut content = column![selector_bar]
        .spacing(theme::SPACE_MD)
        .width(Length::Fill);

    if let Some(out) = app.selected_output_info() {
        let sdr_icc = if out.sdr_icc_path.is_empty() {
            "sRGB (sem ICC)"
        } else {
            out.sdr_icc_path.as_str()
        };
        let hdr_icc = if out.hdr_icc_path.is_empty() {
            "EDID (sem ICC)"
        } else {
            out.hdr_icc_path.as_str()
        };
        let summary = container(
            column![
                row![
                    summary_pair("Modo atual", empty_or(&out.current_mode_id, "N/D").to_owned()),
                    summary_pair("Escala", format!("{}%", out.scale_percent)),
                ]
                .spacing(theme::SPACE_MD)
                .width(Length::Fill),
                row![
                    summary_pair(
                        "HDR",
                        String::from(if out.hdr_enabled { "ativo" } else { "inativo" }),
                    ),
                    summary_pair(
                        "Vibrance",
                        format!(
                            "{} ({})",
                            out.vibrance,
                            format_vibrance_percent(out.vibrance)
                        ),
                    ),
                ]
                .spacing(theme::SPACE_MD)
                .width(Length::Fill),
                text(format!("ICC SDR: {sdr_icc}"))
                    .size(theme::TEXT_XS)
                    .color(theme::TEXT_SECONDARY)
                    .width(Length::Fill),
                text(format!("ICC HDR: {hdr_icc}"))
                    .size(theme::TEXT_XS)
                    .color(theme::TEXT_SECONDARY)
                    .width(Length::Fill),
            ]
            .spacing(theme::SPACE_XS + 2.0)
            .width(Length::Fill),
        )
        .padding(theme::SPACE_MD)
        .width(Length::Fill)
        .style(theme::elevated_card_style);

        content = content.push(summary);
    }

    section_card("Saidas de Video", content)
}

fn summary_pair<'a>(label: &'a str, value: String) -> Element<'a, Message> {
    row![
        text(format!("{label}:"))
            .size(theme::TEXT_SM)
            .color(theme::TEXT_SECONDARY),
        text(value)
            .size(theme::TEXT_SM)
            .color(theme::TEXT_PRIMARY),
    ]
    .spacing(theme::SPACE_XS + 2.0)
    .align_y(Alignment::Center)
    .width(Length::FillPortion(1))
    .into()
}

fn view_modes_section<'a>(
    app: &'a NvPanelApp,
    output: &'a DisplayOutputInfo,
) -> Element<'a, Message> {
    let sorted = sort_display_modes(&output.modes);
    let mut mode_rows = column![].spacing(theme::SPACE_XS).width(Length::Fill);

    if sorted.is_empty() {
        mode_rows = mode_rows.push(
            text("Nenhum modo disponivel para esta saida.")
                .size(theme::TEXT_SM)
                .color(theme::TEXT_SECONDARY),
        );
    } else {
        for mode in sorted {
            let is_selected = app.selected_mode_id.as_deref() == Some(mode.id.as_str());
            let mut tags = Vec::new();
            if mode.is_current {
                tags.push("atual");
            }
            if mode.is_preferred {
                tags.push("preferido");
            }
            if mode.is_custom {
                tags.push("custom");
            }
            let tag_str = if tags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", tags.join(", "))
            };

            let label = format!(
                "ID {:>3} : {}x{} @ {:.3} Hz{tag_str}",
                mode.id,
                mode.width,
                mode.height,
                f64::from(mode.refresh_mhz) / 1000.0
            );
            mode_rows = mode_rows.push(
                button(text(label).size(theme::TEXT_SM))
                    .width(Length::Fill)
                    .padding([theme::SPACE_XS + 2.0, theme::SPACE_MD])
                    .style(theme::selectable_row_style(is_selected))
                    .on_press(Message::SelectMode(mode.id.clone())),
            );
        }
    }

    let modes_scroll = container(
        scrollable(mode_rows)
            .height(Length::Fixed(210.0))
            .style(theme::scrollable_style),
    )
    .padding(theme::SPACE_XS + 2.0)
    .width(Length::Fill)
    .style(theme::inset_box_style);

    let can_apply_mode =
        !app.busy_action && !app.pending_change.active && app.selected_mode_id.is_some();

    let apply_bar = row![
        text("A troca de modo arma rollback automatico de 15s.")
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fill),
        button(text("Aplicar modo selecionado").size(theme::TEXT_SM))
            .padding([theme::SPACE_SM, theme::SPACE_LG])
            .style(theme::primary_button_style)
            .on_press_maybe(can_apply_mode.then_some(Message::ApplySelectedMode)),
    ]
    .align_y(Alignment::Center)
    .spacing(theme::SPACE_MD)
    .width(Length::Fill);

    // Secao compacta de modo customizado em duas linhas para evitar overflow em janelas estreitas
    let custom_fields_row = row![
        text_input("Largura", &app.custom_mode_form.width)
            .on_input(Message::CustomWidthChanged)
            .padding(theme::SPACE_XS + 3.0)
            .width(Length::Fixed(92.0))
            .style(theme::text_input_style),
        text("x").size(theme::TEXT_SM).color(theme::TEXT_SECONDARY),
        text_input("Altura", &app.custom_mode_form.height)
            .on_input(Message::CustomHeightChanged)
            .padding(theme::SPACE_XS + 3.0)
            .width(Length::Fixed(92.0))
            .style(theme::text_input_style),
        text("@").size(theme::TEXT_SM).color(theme::TEXT_SECONDARY),
        text_input("Hz", &app.custom_mode_form.refresh_hz)
            .on_input(Message::CustomRefreshChanged)
            .padding(theme::SPACE_XS + 3.0)
            .width(Length::Fixed(88.0))
            .style(theme::text_input_style),
        text("Hz").size(theme::TEXT_XS).color(theme::TEXT_SECONDARY),
        pick_list(
            &TimingChoice::ALL[..],
            Some(app.custom_mode_form.timing),
            Message::CustomTimingSelected
        )
        .padding(theme::SPACE_XS + 3.0)
        .width(Length::Fixed(110.0))
        .style(theme::pick_list_style)
        .menu_style(theme::pick_list_menu_style),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center);

    let custom_add_action_row = row![
        text("Aceita decimal com ponto ou virgula (ex.: 143.998).")
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fill),
        button(text("Adicionar modo").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
            .style(theme::secondary_button_style)
            .on_press_maybe((!app.busy_action).then_some(Message::AddCustomMode)),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let custom_remove_row = row![
        text("Remover modo customizado (indice):")
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY),
        text_input("0", &app.custom_mode_form.remove_index)
            .on_input(Message::RemoveCustomIndexChanged)
            .padding(theme::SPACE_XS + 3.0)
            .width(Length::Fixed(70.0))
            .style(theme::text_input_style),
        Space::with_width(Length::Fill),
        button(text("Remover modo").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
            .style(theme::danger_button_style)
            .on_press_maybe((!app.busy_action).then_some(Message::RemoveCustomMode)),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let custom_box = container(
        column![
            text("Modo customizado (KScreen / KWin 6)")
                .size(theme::TEXT_SM)
                .color(theme::TEXT_PRIMARY),
            custom_fields_row,
            custom_add_action_row,
            view_cvt_preview_box(&app.custom_mode_form),
            custom_remove_row,
        ]
        .spacing(theme::SPACE_SM)
        .width(Length::Fill),
    )
    .padding(theme::SPACE_MD)
    .width(Length::Fill)
    .style(theme::elevated_card_style);

    section_card(
        "Resolucao e Taxa de Atualizacao",
        column![modes_scroll, apply_bar, custom_box]
            .spacing(theme::SPACE_MD)
            .width(Length::Fill),
    )
}

fn view_vibrance_section(app: &NvPanelApp) -> Element<'_, Message> {
    let (nvkms_ok, abi_status, driver_ver) = match &app.kde_diagnostics {
        Some(diag) => (
            diag.nvkms_available,
            diag.nvkms_abi_status.as_str(),
            empty_or(&diag.nvkms_driver_version, "desconhecida"),
        ),
        None => (false, "desconhecido", "desconhecida"),
    };

    let mut status_line = row![
        status_badge(
            if nvkms_ok {
                "NVKMS Ativo"
            } else {
                "NVKMS Indisponivel"
            },
            if nvkms_ok {
                BadgeTone::Success
            } else {
                BadgeTone::Warning
            },
        ),
        text(format!("ABI: {abi_status} | Driver: {driver_ver}"))
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fill),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    if app.vibrance_dirty {
        status_line = status_line.push(status_badge("Pendente", BadgeTone::Warning));
    }

    let slider_row = row![
        text(format!("{VIBRANCE_MIN}"))
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY),
        slider(
            VIBRANCE_MIN..=VIBRANCE_MAX,
            app.vibrance_slider,
            Message::VibranceChanged
        )
        .step(1)
        .width(Length::Fill)
        .style(theme::slider_style),
        text(format!("{VIBRANCE_MAX}"))
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY),
        text(format!(
            "{} ({})",
            app.vibrance_slider,
            format_vibrance_percent(app.vibrance_slider)
        ))
        .size(theme::TEXT_MD)
        .color(theme::TEXT_PRIMARY)
        .width(Length::Fixed(116.0)),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let can_write_vibrance = nvkms_ok && !app.busy_action;

    let actions = row![
        button(text("Aplicar Vibrance").size(theme::TEXT_SM))
            .padding([theme::SPACE_SM, theme::SPACE_LG])
            .style(theme::primary_button_style)
            .on_press_maybe(can_write_vibrance.then_some(Message::ApplyVibrance)),
        button(text("Resetar (0)").size(theme::TEXT_SM))
            .padding([theme::SPACE_SM, theme::SPACE_LG])
            .style(theme::secondary_button_style)
            .on_press_maybe(can_write_vibrance.then_some(Message::ResetVibrance)),
        button(text("Reaplicar cor salva").size(theme::TEXT_SM))
            .padding([theme::SPACE_SM, theme::SPACE_LG])
            .style(theme::secondary_button_style)
            .on_press_maybe((!app.busy_action).then_some(Message::ReapplySavedColor)),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center);

    let mut content = column![status_line, slider_row, actions]
        .spacing(theme::SPACE_MD)
        .width(Length::Fill);

    if !nvkms_ok {
        content = content.push(
            text(format!(
                "Controle de Digital Vibrance desabilitado porque o backend NVKMS nao esta disponivel ({abi_status})."
            ))
            .size(theme::TEXT_XS)
            .color(theme::ACCENT_WARNING)
            .width(Length::Fill),
        );
    }

    section_card("Digital Vibrance (NVKMS)", content)
}

fn view_calibration_section(app: &NvPanelApp) -> Element<'_, Message> {
    let form = &app.calibration_form;

    let target_row = row![
        text("Alvo do perfil ICC:")
            .size(theme::TEXT_SM)
            .color(theme::TEXT_SECONDARY),
        button(text("SDR").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 2.0, theme::SPACE_LG])
            .style(theme::selectable_row_style(
                form.target == ColorProfileTarget::Sdr
            ))
            .on_press(Message::CalibrationTargetSelected(ColorProfileTarget::Sdr)),
        button(text("HDR").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 2.0, theme::SPACE_LG])
            .style(theme::selectable_row_style(
                form.target == ColorProfileTarget::Hdr
            ))
            .on_press(Message::CalibrationTargetSelected(ColorProfileTarget::Hdr)),
        Space::with_width(Length::Fill),
        checkbox("Gama unificada", form.unified_gamma)
            .on_toggle(Message::UnifiedGammaToggled)
            .size(16)
            .text_size(theme::TEXT_SM)
            .style(theme::checkbox_style),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let brightness_row = calibration_slider_row(
        "Brilho",
        -0.50..=0.50,
        form.brightness,
        format!("{:+.2}", form.brightness),
        Message::BrightnessChanged,
    );
    let contrast_row = calibration_slider_row(
        "Contraste",
        0.50..=2.00,
        form.contrast,
        format!("{:.2}", form.contrast),
        Message::ContrastChanged,
    );

    let mut sliders_col = column![target_row, brightness_row, contrast_row]
        .spacing(theme::SPACE_SM)
        .width(Length::Fill);

    if form.unified_gamma {
        sliders_col = sliders_col.push(calibration_slider_row(
            "Gama (RGB)",
            0.50..=3.00,
            form.gamma_all,
            format!("{:.2}", form.gamma_all),
            Message::GammaAllChanged,
        ));
    } else {
        sliders_col = sliders_col
            .push(calibration_slider_row(
                "Gama R",
                0.50..=3.00,
                form.gamma_r,
                format!("{:.2}", form.gamma_r),
                Message::GammaRChanged,
            ))
            .push(calibration_slider_row(
                "Gama G",
                0.50..=3.00,
                form.gamma_g,
                format!("{:.2}", form.gamma_g),
                Message::GammaGChanged,
            ))
            .push(calibration_slider_row(
                "Gama B",
                0.50..=3.00,
                form.gamma_b,
                format!("{:.2}", form.gamma_b),
                Message::GammaBChanged,
            ));
    }

    let reset_label = match form.target {
        ColorProfileTarget::Sdr => "Restaurar sRGB",
        ColorProfileTarget::Hdr => "Restaurar EDID",
    };

    let action_row = row![
        button(text("Aplicar calibracao ICC").size(theme::TEXT_SM))
            .padding([theme::SPACE_SM, theme::SPACE_LG])
            .style(theme::primary_button_style)
            .on_press_maybe((!app.busy_action).then_some(Message::ApplyCalibrationIcc)),
        button(text(reset_label).size(theme::TEXT_SM))
            .padding([theme::SPACE_SM, theme::SPACE_LG])
            .style(theme::secondary_button_style)
            .on_press_maybe((!app.busy_action).then_some(Message::RestoreCalibrationSrgb)),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center);

    sliders_col = sliders_col.push(action_row);

    section_card("Calibracao de Cor ICC (SDR / HDR)", sliders_col)
}

fn calibration_slider_row<'a>(
    label: &'a str,
    range: std::ops::RangeInclusive<f32>,
    value: f32,
    formatted_value: String,
    on_change: impl Fn(f32) -> Message + 'a,
) -> Element<'a, Message> {
    row![
        text(label)
            .size(theme::TEXT_SM)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fixed(96.0)),
        slider(range, value, on_change)
            .step(0.01_f32)
            .width(Length::Fill)
            .style(theme::slider_style),
        text(formatted_value)
            .size(theme::TEXT_SM)
            .color(theme::TEXT_PRIMARY)
            .width(Length::Fixed(58.0)),
    ]
    .spacing(theme::SPACE_MD)
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .into()
}

pub fn compute_custom_mode_cvt_preview(form: &CustomModeForm) -> Result<CvtTimingPreview, String> {
    let width_str = form.width.trim();
    let height_str = form.height.trim();
    let refresh_str = form.refresh_hz.trim();
    if width_str.is_empty() || height_str.is_empty() || refresh_str.is_empty() {
        return Err(String::from(
            "Preencha largura, altura e taxa (Hz) para visualizar o preview CVT.",
        ));
    }

    let width: u32 = width_str
        .parse()
        .map_err(|_| format!("largura invalida: '{width_str}'"))?;
    let height: u32 = height_str
        .parse()
        .map_err(|_| format!("altura invalida: '{height_str}'"))?;
    let refresh_mhz = parse_hz_to_mhz(refresh_str)?;

    compute_cvt_timing(width, height, refresh_mhz, form.timing.into_core())
        .map_err(|err| err.to_string())
}

fn format_gbps(mbps: u64) -> String {
    format!("{:.2} Gbps ({} Mbps)", mbps as f64 / 1000.0, mbps)
}

fn view_cvt_preview_box(form: &CustomModeForm) -> Element<'_, Message> {
    let standard_badge = match form.timing.into_core() {
        TimingStandard::Reduced => "CVT-RB",
        TimingStandard::Full => "CVT Full",
    };

    let header = row![
        text("Preview de Timings CVT (Informativo)")
            .size(theme::TEXT_XS)
            .color(theme::TEXT_PRIMARY)
            .width(Length::Fill),
        status_badge(standard_badge, BadgeTone::Neutral),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut content = column![header]
        .spacing(theme::SPACE_XS + 2.0)
        .width(Length::Fill);

    match compute_custom_mode_cvt_preview(form) {
        Ok(preview) => {
            let pclk_mhz = preview.pixel_clock_khz as f64 / 1000.0;
            let hfreq_khz = f64::from(preview.horizontal_freq_hz) / 1000.0;
            let actual_hz = f64::from(preview.actual_refresh_mhz) / 1000.0;

            content = content
                .push(
                    row![
                        summary_pair(
                            "Pixel Clock",
                            format!("{pclk_mhz:.2} MHz (H: {hfreq_khz:.2} kHz)"),
                        ),
                        summary_pair(
                            "H/V Total",
                            format!(
                                "{}x{} (blank {}x{})",
                                preview.h_total, preview.v_total, preview.h_blank, preview.v_blank
                            ),
                        ),
                    ]
                    .spacing(theme::SPACE_MD)
                    .width(Length::Fill),
                )
                .push(
                    row![
                        summary_pair(
                            "Bandwidth 8-bit",
                            format_gbps(preview.bandwidth_rgb8_mbps),
                        ),
                        summary_pair(
                            "Bandwidth 10-bit",
                            format_gbps(preview.bandwidth_rgb10_mbps),
                        ),
                    ]
                    .spacing(theme::SPACE_MD)
                    .width(Length::Fill),
                )
                .push(
                    text(format!(
                        "Refresh efetivo estimado: {actual_hz:.3} Hz. Nota: o KWin 6 calcula os timings finais no kscreen-doctor addCustomMode."
                    ))
                    .size(theme::TEXT_XS)
                    .color(theme::TEXT_SECONDARY)
                    .width(Length::Fill),
                );
        }
        Err(msg) => {
            content = content.push(
                text(format!("Preview indisponivel: {msg}"))
                    .size(theme::TEXT_XS)
                    .color(theme::TEXT_SECONDARY)
                    .width(Length::Fill),
            );
        }
    }

    container(content)
        .padding(theme::SPACE_MD)
        .width(Length::Fill)
        .style(theme::inset_box_style)
        .into()
}

fn empty_or<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.is_empty() {
        fallback
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_mode_cvt_preview_computes_reduced_full_and_rejects_incomplete_or_invalid() {
        let reduced_form = CustomModeForm {
            width: String::from("1920"),
            height: String::from("1080"),
            refresh_hz: String::from("60"),
            timing: TimingChoice::Reduced,
            remove_index: String::from("0"),
        };
        let full_form = CustomModeForm {
            timing: TimingChoice::Full,
            ..reduced_form.clone()
        };

        let rb = compute_custom_mode_cvt_preview(&reduced_form).unwrap();
        let full = compute_custom_mode_cvt_preview(&full_form).unwrap();
        assert_eq!(rb.pixel_clock_khz, 138_500);
        assert_eq!(full.pixel_clock_khz, 173_000);
        assert!(rb.bandwidth_rgb8_mbps < full.bandwidth_rgb8_mbps);

        let incomplete = CustomModeForm {
            width: String::new(),
            ..reduced_form.clone()
        };
        assert!(compute_custom_mode_cvt_preview(&incomplete).is_err());

        let invalid = CustomModeForm {
            refresh_hz: String::from("999"),
            ..reduced_form
        };
        assert!(compute_custom_mode_cvt_preview(&invalid).is_err());
    }
}
