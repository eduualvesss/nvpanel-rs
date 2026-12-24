//! Tela 9: Perfis por Aplicativo (5/12 lista + modal + leases | 7/12 inspetor completo).

use crate::app::NvPanelApp;
use crate::state::{Message, ServiceStatus};
use crate::theme::{self, BadgeTone};
use crate::views::{offline_service_banner, section_card, status_badge};
use iced::widget::{
    button, column, container, pick_list, row, slider, text, text_input, toggler, Space,
};
use iced::{Alignment, Element, Length};
use nvpanel_core::{
    CoreMode, FanMode, CORE_OFFSET_MAX_MHZ, CORE_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ,
    MEM_OFFSET_MIN_MHZ,
};

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    if let ServiceStatus::Offline(err) = &app.daemon_status {
        return offline_service_banner(
            "Daemon GPU (org.nvpanel.Daemon) indisponivel",
            err,
            "Os perfis por aplicativo exigem org.nvpanel.Daemon ativo.",
            Message::ReconnectDaemon,
        );
    }

    // 5/12 Lista de perfis + leases ativos
    let mut profile_items = column![row![
        text(format!("{} perfil(is)", app.saved_profiles.len()))
            .font(theme::font_mono())
            .size(theme::TEXT_LABEL)
            .color(theme::TEXT_MUTED),
        Space::with_width(Length::Fill),
        button(
            text("+ Novo Perfil")
                .font(theme::font_ui_semibold())
                .size(theme::TEXT_LABEL),
        )
        .padding([4.0, 10.0])
        .style(theme::primary_button_style)
        .on_press(Message::OpenNewProfileModal),
    ]
    .align_y(Alignment::Center)
    .width(Length::Fill),]
    .spacing(6)
    .width(Length::Fill);

    if app.saved_profiles.is_empty() {
        profile_items = profile_items.push(
            container(
                text("Nenhum perfil salvo em /etc/nvpanel/profiles/. Clique em '+ Novo Perfil' para cadastrar.")
                    .font(theme::font_ui())
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_SECONDARY),
            )
            .padding(12)
            .width(Length::Fill)
            .style(theme::inset_surface_style),
        );
    } else {
        for name in &app.saved_profiles {
            let selected = app.selected_profile_name.as_deref() == Some(name.as_str());
            let is_boot = app.boot_profile.as_ref().is_some_and(|b| b.name == *name);
            let mut r = row![
                text(name.as_str())
                    .font(theme::font_mono_medium())
                    .size(theme::TEXT_BODY),
                Space::with_width(Length::Fill),
            ]
            .align_y(Alignment::Center)
            .width(Length::Fill);
            if is_boot {
                r = r.push(status_badge("BOOT", BadgeTone::Accent));
            }
            profile_items = profile_items.push(
                button(r)
                    .padding([8.0, 10.0])
                    .width(Length::Fill)
                    .style(theme::selectable_row_style(selected))
                    .on_press(Message::SelectProfile(name.clone())),
            );
        }
    }

    // Leases ativos dentro da coluna esquerda
    let mut leases_col = column![].spacing(6).width(Length::Fill);
    if app.active_leases.is_empty() {
        leases_col = leases_col.push(
            text("Nenhum lease ativo no momento.")
                .font(theme::font_ui())
                .size(theme::TEXT_LABEL)
                .color(theme::TEXT_MUTED),
        );
    } else {
        for lease in &app.active_leases {
            leases_col = leases_col.push(
                container(
                    row![
                        column![
                            text(&lease.profile_name)
                                .font(theme::font_mono_semibold())
                                .size(theme::TEXT_LABEL)
                                .color(theme::TEXT_PRIMARY),
                            text(format!("PID {} | {}", lease.pid, lease.owner_bus_name))
                                .font(theme::font_mono())
                                .size(theme::TEXT_MICRO)
                                .color(theme::TEXT_MUTED),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        button(text("Liberar").size(theme::TEXT_MICRO))
                            .padding([3.0, 8.0])
                            .style(theme::secondary_button_style)
                            .on_press(Message::ReleaseLease(lease.lease_id.clone())),
                    ]
                    .align_y(Alignment::Center)
                    .width(Length::Fill),
                )
                .padding(8)
                .width(Length::Fill)
                .style(theme::inset_surface_style),
            );
        }
    }

    let left_col = column![
        section_card("Perfis Cadastrados", profile_items),
        section_card("Leases Ativos", leases_col),
    ]
    .spacing(12)
    .width(Length::FillPortion(5));

    // 7/12 Inspetor do perfil selecionado
    let inspector_body: Element<'_, Message> = if let Some(ref prof) = app.selected_profile_detail {
        let launch_cmd = format!("nvpanel-run --profile {} -- %command%", prof.name);
        let fan_opts = [FanMode::Auto, FanMode::Manual, FanMode::Curve];
        let fan_labels: Vec<&'static str> = fan_opts
            .iter()
            .map(|m| match m {
                FanMode::Auto => "Automatico",
                FanMode::Manual => "Manual",
                FanMode::Curve => "Curva",
            })
            .collect();
        let cur_fan_lbl = match prof.fan.mode {
            FanMode::Auto => "Automatico",
            FanMode::Manual => "Manual",
            FanMode::Curve => "Curva",
        };
        let deleting_this = app.pending_delete_profile.as_deref() == Some(prof.name.as_str());

        let eff_power_mw = if prof.power_limit_mw > 0 {
            prof.power_limit_mw
        } else {
            app.telemetry
                .as_ref()
                .map(|t| t.power_default_mw)
                .filter(|&v| v > 0)
                .unwrap_or(120_000)
        };
        let def_temp_c = app
            .telemetry
            .as_ref()
            .map(|t| t.default_temp_limit_c)
            .filter(|&v| v > 0)
            .unwrap_or(83);
        let eff_temp_c = if prof.temp_limit_c > 0 {
            prof.temp_limit_c
        } else {
            def_temp_c
        };
        let p_min_w = f64::from(app.power_min_mw()) as f32 / 1000.0;
        let p_max_w = f64::from(app.power_max_mw().max(app.power_min_mw() + 1_000)) as f32 / 1000.0;
        let eff_power_w = (f64::from(eff_power_mw) as f32 / 1000.0).clamp(p_min_w, p_max_w);

        let uses_vf_curve =
            prof.core.mode == CoreMode::NvApiVfCurve && !prof.core.point_offsets_khz.is_empty();
        let core_badge = if uses_vf_curve {
            format!("V/F ({} pts)", prof.core.point_offsets_khz.len())
        } else {
            format!("{:+} MHz", prof.core.offset_mhz)
        };
        let core_label = if uses_vf_curve {
            "Core Offset (substitui curva V/F)"
        } else {
            "Core Offset"
        };
        let core_value = if uses_vf_curve {
            format!("V/F ({} pts)", prof.core.point_offsets_khz.len())
        } else {
            format!("{:+} MHz", prof.core.offset_mhz)
        };

        let mut col = column![
            row![
                text(&prof.name)
                    .font(theme::font_mono_semibold())
                    .size(theme::TEXT_APP_TITLE)
                    .color(theme::ACCENT_NV),
                Space::with_width(Length::Fill),
                status_badge(
                    format!(
                        "{core_badge} / {:+} MHz / {:.0} W / {} C",
                        prof.mem_offset_mhz, eff_power_w, eff_temp_c
                    ),
                    BadgeTone::Neutral,
                ),
            ]
            .align_y(Alignment::Center),
            column![
                row![
                    text(core_label)
                        .font(theme::font_ui())
                        .size(theme::TEXT_LABEL)
                        .color(theme::TEXT_SECONDARY),
                    Space::with_width(Length::Fill),
                    text(core_value)
                        .font(theme::font_mono_semibold())
                        .size(theme::TEXT_LABEL)
                        .color(theme::TEXT_PRIMARY),
                ]
                .align_y(Alignment::Center),
                slider(
                    CORE_OFFSET_MIN_MHZ as f32..=CORE_OFFSET_MAX_MHZ as f32,
                    prof.core.offset_mhz as f32,
                    |v| Message::InspectorCoreOffsetChanged(v.round() as i32),
                )
                .width(Length::Fill)
                .style(theme::slider_style),
                row![
                    text("Memory Offset")
                        .font(theme::font_ui())
                        .size(theme::TEXT_LABEL)
                        .color(theme::TEXT_SECONDARY),
                    Space::with_width(Length::Fill),
                    text(format!("{:+} MHz", prof.mem_offset_mhz))
                        .font(theme::font_mono_semibold())
                        .size(theme::TEXT_LABEL)
                        .color(theme::TEXT_PRIMARY),
                ]
                .align_y(Alignment::Center),
                slider(
                    MEM_OFFSET_MIN_MHZ as f32..=MEM_OFFSET_MAX_MHZ as f32,
                    prof.mem_offset_mhz as f32,
                    |v| Message::InspectorMemOffsetChanged(v.round() as i32),
                )
                .width(Length::Fill)
                .style(theme::slider_style),
                row![
                    text("Power Limit")
                        .font(theme::font_ui())
                        .size(theme::TEXT_LABEL)
                        .color(theme::TEXT_SECONDARY),
                    Space::with_width(Length::Fill),
                    text(format!("{eff_power_w:.0} W"))
                        .font(theme::font_mono_semibold())
                        .size(theme::TEXT_LABEL)
                        .color(theme::TEXT_PRIMARY),
                ]
                .align_y(Alignment::Center),
                slider(p_min_w..=p_max_w, eff_power_w, |v| {
                    Message::InspectorPowerLimitWattsChanged(v.round())
                })
                .step(1.0_f32)
                .width(Length::Fill)
                .style(theme::slider_style),
            ]
            .spacing(4),
            toggler(prof.auto_switch)
                .label("Troca automatica quando o executavel estiver rodando")
                .on_toggle(Message::InspectorAutoSwitchToggled)
                .text_size(theme::TEXT_BODY)
                .style(theme::toggler_style),
            column![
                text("Executavel monitorado")
                    .font(theme::font_ui())
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_SECONDARY),
                text_input("ex.: cs2", &prof.process_name)
                    .on_input(Message::InspectorExecChanged)
                    .font(theme::font_mono())
                    .size(theme::TEXT_BODY)
                    .padding(6)
                    .style(theme::text_input_style),
            ]
            .spacing(4),
            column![
                text("Perfil de Ventoinha")
                    .font(theme::font_ui())
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_SECONDARY),
                pick_list(fan_labels, Some(cur_fan_lbl), |lbl| {
                    let mode = match lbl {
                        "Manual" => FanMode::Manual,
                        "Curva" => FanMode::Curve,
                        _ => FanMode::Auto,
                    };
                    Message::InspectorFanModeChanged(mode)
                })
                .text_size(theme::TEXT_BODY)
                .padding(6)
                .width(Length::Fill)
                .style(theme::pick_list_style)
                .menu_style(theme::pick_list_menu_style),
            ]
            .spacing(4),
            toggler(prof.has_vibrance_override)
                .label("Override de Digital Vibrance durante o jogo")
                .on_toggle(Message::InspectorHasVibranceToggled)
                .text_size(theme::TEXT_BODY)
                .style(theme::toggler_style),
        ]
        .spacing(12)
        .width(Length::Fill);

        if prof.has_vibrance_override {
            col = col.push(
                row![
                    slider(-1024.0..=1023.0, prof.vibrance_override as f32, |v| {
                        Message::InspectorVibranceChanged(v.round() as i32)
                    },)
                    .width(Length::Fill)
                    .style(theme::slider_style),
                    text(format!("{}", prof.vibrance_override))
                        .font(theme::font_mono_semibold())
                        .size(theme::TEXT_BODY)
                        .color(theme::ACCENT_NV),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }

        if let Some((t_min, t_max)) = app.temp_limit_range_c() {
            col = col.push(
                column![
                    row![
                        text("Temp Limit")
                            .font(theme::font_ui())
                            .size(theme::TEXT_LABEL)
                            .color(theme::TEXT_SECONDARY),
                        Space::with_width(Length::Fill),
                        text(format!("{eff_temp_c} C"))
                            .font(theme::font_mono_semibold())
                            .size(theme::TEXT_LABEL)
                            .color(theme::TEXT_PRIMARY),
                    ]
                    .align_y(Alignment::Center),
                    slider(
                        t_min as f32..=t_max as f32,
                        eff_temp_c.clamp(t_min, t_max) as f32,
                        |v| Message::InspectorTempLimitChanged(v.round() as u32),
                    )
                    .step(1.0_f32)
                    .width(Length::Fill)
                    .style(theme::slider_style),
                ]
                .spacing(4),
            );
        }

        col = col.push(
            toggler(prof.gamescope.enabled)
                .label("Encapsular com Gamescope (resolucao esticada no Wayland)")
                .on_toggle(Message::InspectorGamescopeToggled)
                .text_size(theme::TEXT_BODY)
                .style(theme::toggler_style),
        );

        if prof.gamescope.enabled {
            col = col.push(
                row![
                    text_input("1280", &app.inspector_gs_width)
                        .on_input(Message::InspectorGamescopeWidthChanged)
                        .font(theme::font_mono())
                        .size(theme::TEXT_BODY)
                        .padding(6)
                        .width(Length::Fixed(80.0))
                        .style(theme::text_input_style),
                    text("x").color(theme::TEXT_MUTED),
                    text_input("1024", &app.inspector_gs_height)
                        .on_input(Message::InspectorGamescopeHeightChanged)
                        .font(theme::font_mono())
                        .size(theme::TEXT_BODY)
                        .padding(6)
                        .width(Length::Fixed(80.0))
                        .style(theme::text_input_style),
                    text_input("180", &app.inspector_gs_hz)
                        .on_input(Message::InspectorGamescopeHzChanged)
                        .font(theme::font_mono())
                        .size(theme::TEXT_BODY)
                        .padding(6)
                        .width(Length::Fixed(70.0))
                        .style(theme::text_input_style),
                    text("Hz").size(theme::TEXT_LABEL).color(theme::TEXT_MUTED),
                    toggler(prof.gamescope.stretch)
                        .label("Stretch")
                        .on_toggle(Message::InspectorGamescopeStretchToggled)
                        .text_size(theme::TEXT_LABEL)
                        .style(theme::toggler_style),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }

        col = col.push(
            container(
                row![
                    text(launch_cmd.clone())
                        .font(theme::font_mono())
                        .size(theme::TEXT_MICRO)
                        .color(theme::TEXT_PRIMARY)
                        .width(Length::Fill),
                    button(text("Copiar Steam").size(theme::TEXT_LABEL))
                        .padding([4.0, 10.0])
                        .style(theme::secondary_button_style)
                        .on_press(Message::CopyLaunchCommand(launch_cmd)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding(8)
            .width(Length::Fill)
            .style(theme::inset_surface_style),
        );

        let action_row = if deleting_this {
            row![
                text("Confirmar exclusao?")
                    .size(theme::TEXT_LABEL)
                    .color(theme::SEMANTIC_ERR),
                Space::with_width(Length::Fill),
                button(text("Cancelar").size(theme::TEXT_LABEL))
                    .padding([5.0, 12.0])
                    .style(theme::secondary_button_style)
                    .on_press(Message::CancelDeleteProfile),
                button(text("Excluir definitivamente").size(theme::TEXT_LABEL))
                    .padding([5.0, 12.0])
                    .style(theme::danger_button_style)
                    .on_press(Message::ConfirmDeleteProfile(prof.name.clone())),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
        } else {
            row![
                button(text("Excluir").size(theme::TEXT_LABEL))
                    .padding([5.0, 12.0])
                    .style(theme::secondary_button_style)
                    .on_press(Message::RequestDeleteProfile(prof.name.clone())),
                button(text("Definir Boot").size(theme::TEXT_LABEL))
                    .padding([5.0, 12.0])
                    .style(theme::secondary_button_style)
                    .on_press(Message::SetSelectedProfileAsBoot),
                Space::with_width(Length::Fill),
                button(text("Aplicar Agora").size(theme::TEXT_LABEL))
                    .padding([5.0, 12.0])
                    .style(theme::secondary_button_style)
                    .on_press(Message::ApplySelectedProfileNow),
                button(
                    text("Salvar Perfil")
                        .font(theme::font_ui_semibold())
                        .size(theme::TEXT_LABEL),
                )
                .padding([5.0, 14.0])
                .style(theme::primary_button_style)
                .on_press(Message::SaveSelectedProfileChanges),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
        };

        col.push(action_row).into()
    } else {
        text("Selecione um perfil na lista ao lado ou clique em '+ Novo Perfil' para configurar um jogo.")
            .font(theme::font_ui())
            .size(theme::TEXT_BODY)
            .color(theme::TEXT_SECONDARY)
            .into()
    };

    let right_col =
        container(section_card("Inspetor do Perfil", inspector_body)).width(Length::FillPortion(7));

    row![left_col, right_col]
        .spacing(12)
        .width(Length::Fill)
        .into()
}
