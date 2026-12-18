//! Aba Display e Cor: resolucoes/modos KScreen, modo customizado, banner de
//! rollback de 15s, Digital Vibrance via NVKMS e calibracao ICC (SDR/HDR).

use crate::app::{
    format_vibrance_percent, remaining_rollback_secs, sort_display_modes, Message, NvPanelApp,
    ServiceStatus, TimingChoice,
};
use crate::theme;
use crate::views::section_card;
use iced::widget::{
    button, checkbox, column, container, pick_list, row, scrollable, slider, text, text_input,
    Space,
};
use iced::{Alignment, Element, Length};
use nvpanel_core::{ColorProfileTarget, DisplayOutputInfo, VIBRANCE_MAX, VIBRANCE_MIN};

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    match &app.kde_status {
        ServiceStatus::Offline(err) => {
            let offline = container(
                column![
                    text("Agente KDE (org.nvpanel.Kde) indisponivel")
                        .size(16)
                        .color(theme::ACCENT_DANGER),
                    text(err).size(13).color(theme::TEXT_SECONDARY),
                    text("Certifique-se de que o servico de sessao nvpanel-kde esta em execucao.")
                        .size(12)
                        .color(theme::TEXT_SECONDARY),
                    button(text("Tentar reconectar").size(13))
                        .padding([8, 14])
                        .style(theme::primary_button_style)
                        .on_press(Message::ReconnectKde),
                ]
                .spacing(10),
            )
            .padding(16)
            .width(Length::Fill)
            .style(theme::error_banner_style);

            return offline.into();
        }
        ServiceStatus::Connecting => {
            return section_card(
                "Agente KDE",
                text("Conectando ao servico Session D-Bus org.nvpanel.Kde...")
                    .size(13)
                    .color(theme::TEXT_SECONDARY),
            );
        }
        ServiceStatus::Connected => {}
    }

    let mut page = column![].spacing(14).width(Length::Fill);

    // 1. Banner de Rollback de 15s
    if app.pending_change.active {
        let remaining = remaining_rollback_secs(
            app.pending_change.expires_unix_secs,
            app.now_unix_secs,
        );
        let rollback_banner = container(
            row![
                column![
                    text(format!(
                        "Confirmacao de Display pendente ({remaining}s restantes)"
                    ))
                    .size(15)
                    .color(theme::ACCENT_WARNING),
                    text(format!(
                        "Saida {}: {}",
                        app.pending_change.output_name, app.pending_change.summary
                    ))
                    .size(13)
                    .color(theme::TEXT_PRIMARY),
                ]
                .spacing(4),
                Space::with_width(Length::Fill),
                button(text("Confirmar").size(13))
                    .padding([8, 14])
                    .style(theme::primary_button_style)
                    .on_press_maybe((!app.busy_action).then_some(Message::ConfirmPendingChange)),
                button(text("Reverter agora").size(13))
                    .padding([8, 14])
                    .style(theme::danger_button_style)
                    .on_press_maybe((!app.busy_action).then_some(Message::RevertPendingChange)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding(14)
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
                .size(13)
                .color(theme::TEXT_SECONDARY),
        ));
    }

    page.into()
}

fn view_output_selector(app: &NvPanelApp) -> Element<'_, Message> {
    let mut output_buttons = row![].spacing(8).align_y(Alignment::Center);

    for out in &app.outputs {
        let selected = app.selected_output.as_deref() == Some(out.name.as_str());
        let state_tag = if out.connected {
            "conectada"
        } else {
            "desconectada"
        };
        let label = format!("{} ({state_tag})", out.name);
        output_buttons = output_buttons.push(
            button(text(label).size(13))
                .padding([7, 12])
                .style(theme::selectable_row_style(selected))
                .on_press(Message::SelectOutput(out.name.clone())),
        );
    }

    output_buttons = output_buttons.push(Space::with_width(Length::Fill)).push(
        button(text("Recarregar saidas").size(13))
            .padding([7, 12])
            .style(theme::secondary_button_style)
            .on_press(Message::ReloadOutputs),
    );

    let mut content = column![output_buttons].spacing(10).width(Length::Fill);

    if let Some(out) = app.selected_output_info() {
        let sdr_icc = if out.sdr_icc_path.is_empty() {
            "sRGB (sem ICC)"
        } else {
            out.sdr_icc_path.as_str()
        };
        let hdr_icc = if out.hdr_icc_path.is_empty() {
            "Padrao (sem ICC)"
        } else {
            out.hdr_icc_path.as_str()
        };
        let summary = container(
            column![
                row![
                    text(format!("Modo atual: {}", empty_or(&out.current_mode_id, "N/D")))
                        .size(13)
                        .color(theme::TEXT_PRIMARY),
                    Space::with_width(Length::Fixed(18.0)),
                    text(format!("Escala: {}%", out.scale_percent))
                        .size(13)
                        .color(theme::TEXT_PRIMARY),
                    Space::with_width(Length::Fixed(18.0)),
                    text(format!("HDR: {}", if out.hdr_enabled { "ativo" } else { "inativo" }))
                        .size(13)
                        .color(theme::TEXT_PRIMARY),
                    Space::with_width(Length::Fixed(18.0)),
                    text(format!(
                        "Vibrance: {} ({})",
                        out.vibrance,
                        format_vibrance_percent(out.vibrance)
                    ))
                    .size(13)
                    .color(theme::TEXT_PRIMARY),
                ]
                .align_y(Alignment::Center),
                text(format!("ICC SDR: {sdr_icc}"))
                    .size(12)
                    .color(theme::TEXT_SECONDARY),
                text(format!("ICC HDR: {hdr_icc}"))
                    .size(12)
                    .color(theme::TEXT_SECONDARY),
            ]
            .spacing(4),
        )
        .padding(10)
        .width(Length::Fill)
        .style(theme::elevated_card_style);

        content = content.push(summary);
    }

    section_card("Saidas de Video", content)
}

fn view_modes_section<'a>(
    app: &'a NvPanelApp,
    output: &'a DisplayOutputInfo,
) -> Element<'a, Message> {
    let sorted = sort_display_modes(&output.modes);
    let mut mode_rows = column![].spacing(4).width(Length::Fill);

    if sorted.is_empty() {
        mode_rows = mode_rows.push(
            text("Nenhum modo disponivel para esta saida.")
                .size(13)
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
                button(text(label).size(13))
                    .width(Length::Fill)
                    .padding([6, 10])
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
    .padding(6)
    .width(Length::Fill)
    .style(theme::main_canvas_style);

    let can_apply_mode =
        !app.busy_action && !app.pending_change.active && app.selected_mode_id.is_some();

    let apply_bar = row![
        text("A troca de modo arma rollback automatico de 15s.")
            .size(12)
            .color(theme::TEXT_SECONDARY),
        Space::with_width(Length::Fill),
        button(text("Aplicar modo selecionado").size(13))
            .padding([8, 14])
            .style(theme::primary_button_style)
            .on_press_maybe(can_apply_mode.then_some(Message::ApplySelectedMode)),
    ]
    .align_y(Alignment::Center)
    .spacing(10);

    // Secao compacta de modo customizado
    let custom_add_row = row![
        text_input("Largura", &app.custom_mode_form.width)
            .on_input(Message::CustomWidthChanged)
            .padding(7)
            .width(Length::Fixed(95.0))
            .style(theme::text_input_style),
        text("x").size(13).color(theme::TEXT_SECONDARY),
        text_input("Altura", &app.custom_mode_form.height)
            .on_input(Message::CustomHeightChanged)
            .padding(7)
            .width(Length::Fixed(95.0))
            .style(theme::text_input_style),
        text("@").size(13).color(theme::TEXT_SECONDARY),
        text_input("Hz", &app.custom_mode_form.refresh_hz)
            .on_input(Message::CustomRefreshChanged)
            .padding(7)
            .width(Length::Fixed(90.0))
            .style(theme::text_input_style),
        text("Hz").size(12).color(theme::TEXT_SECONDARY),
        pick_list(
            &TimingChoice::ALL[..],
            Some(app.custom_mode_form.timing),
            Message::CustomTimingSelected
        )
        .padding(7)
        .width(Length::Fixed(110.0))
        .style(theme::pick_list_style)
        .menu_style(theme::pick_list_menu_style),
        Space::with_width(Length::Fill),
        button(text("Adicionar modo").size(13))
            .padding([7, 12])
            .style(theme::secondary_button_style)
            .on_press_maybe((!app.busy_action).then_some(Message::AddCustomMode)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let custom_remove_row = row![
        text("Remover modo customizado (indice):")
            .size(12)
            .color(theme::TEXT_SECONDARY),
        text_input("0", &app.custom_mode_form.remove_index)
            .on_input(Message::RemoveCustomIndexChanged)
            .padding(7)
            .width(Length::Fixed(70.0))
            .style(theme::text_input_style),
        button(text("Remover modo").size(13))
            .padding([7, 12])
            .style(theme::danger_button_style)
            .on_press_maybe((!app.busy_action).then_some(Message::RemoveCustomMode)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let custom_box = container(
        column![
            text("Modo customizado (KScreen / KWin 6)")
                .size(13)
                .color(theme::TEXT_PRIMARY),
            custom_add_row,
            custom_remove_row,
        ]
        .spacing(8)
        .width(Length::Fill),
    )
    .padding(10)
    .width(Length::Fill)
    .style(theme::elevated_card_style);

    section_card(
        "Resolucao e Taxa de Atualizacao",
        column![modes_scroll, apply_bar, custom_box]
            .spacing(10)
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

    let status_line = row![
        text(format!("NVKMS ABI: {abi_status}"))
            .size(12)
            .color(if nvkms_ok {
                theme::ACCENT_PRIMARY
            } else {
                theme::ACCENT_WARNING
            }),
        Space::with_width(Length::Fixed(18.0)),
        text(format!("Driver: {driver_ver}"))
            .size(12)
            .color(theme::TEXT_SECONDARY),
    ]
    .align_y(Alignment::Center);

    let slider_row = row![
        text(format!("{VIBRANCE_MIN}"))
            .size(12)
            .color(theme::TEXT_SECONDARY),
        slider(
            VIBRANCE_MIN..=VIBRANCE_MAX,
            app.vibrance_slider,
            Message::VibranceChanged
        )
        .width(Length::Fill)
        .style(theme::slider_style),
        text(format!("{VIBRANCE_MAX}"))
            .size(12)
            .color(theme::TEXT_SECONDARY),
        Space::with_width(Length::Fixed(10.0)),
        text(format!(
            "{} ({})",
            app.vibrance_slider,
            format_vibrance_percent(app.vibrance_slider)
        ))
        .size(14)
        .color(theme::TEXT_PRIMARY)
        .width(Length::Fixed(110.0)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let can_write_vibrance = nvkms_ok && !app.busy_action;

    let actions = row![
        button(text("Aplicar Vibrance").size(13))
            .padding([8, 14])
            .style(theme::primary_button_style)
            .on_press_maybe(can_write_vibrance.then_some(Message::ApplyVibrance)),
        button(text("Resetar (0)").size(13))
            .padding([8, 14])
            .style(theme::secondary_button_style)
            .on_press_maybe(can_write_vibrance.then_some(Message::ResetVibrance)),
        button(text("Reaplicar cor salva").size(13))
            .padding([8, 14])
            .style(theme::secondary_button_style)
            .on_press_maybe((!app.busy_action).then_some(Message::ReapplySavedColor)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let mut content = column![status_line, slider_row, actions]
        .spacing(10)
        .width(Length::Fill);

    if !nvkms_ok {
        content = content.push(
            text(format!(
                "Controle de Digital Vibrance desabilitado porque o backend NVKMS nao esta disponivel ({abi_status})."
            ))
            .size(12)
            .color(theme::ACCENT_WARNING),
        );
    }

    section_card("Digital Vibrance (NVKMS)", content)
}

fn view_calibration_section(app: &NvPanelApp) -> Element<'_, Message> {
    let form = &app.calibration_form;

    let target_row = row![
        text("Alvo do perfil ICC:").size(13).color(theme::TEXT_SECONDARY),
        button(text("SDR").size(13))
            .padding([6, 14])
            .style(theme::selectable_row_style(
                form.target == ColorProfileTarget::Sdr
            ))
            .on_press(Message::CalibrationTargetSelected(ColorProfileTarget::Sdr)),
        button(text("HDR").size(13))
            .padding([6, 14])
            .style(theme::selectable_row_style(
                form.target == ColorProfileTarget::Hdr
            ))
            .on_press(Message::CalibrationTargetSelected(ColorProfileTarget::Hdr)),
        Space::with_width(Length::Fill),
        checkbox("Gama unificada", form.unified_gamma)
            .on_toggle(Message::UnifiedGammaToggled)
            .size(16)
            .text_size(13)
            .style(theme::checkbox_style),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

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
        .spacing(8)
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
        button(text("Aplicar calibracao ICC").size(13))
            .padding([8, 14])
            .style(theme::primary_button_style)
            .on_press_maybe((!app.busy_action).then_some(Message::ApplyCalibrationIcc)),
        button(text(reset_label).size(13))
            .padding([8, 14])
            .style(theme::secondary_button_style)
            .on_press_maybe((!app.busy_action).then_some(Message::RestoreCalibrationSrgb)),
    ]
    .spacing(8)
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
            .size(13)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fixed(96.0)),
        slider(range, value, on_change)
            .step(0.01_f32)
            .width(Length::Fill)
            .style(theme::slider_style),
        text(formatted_value)
            .size(13)
            .color(theme::TEXT_PRIMARY)
            .width(Length::Fixed(58.0)),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

fn empty_or<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.is_empty() {
        fallback
    } else {
        value
    }
}
