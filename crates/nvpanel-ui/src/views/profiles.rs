//! Aba Perfis e Jogos: gestao de perfis salvos no daemon, perfil de boot,
//! pilha de leases temporarios e integracao com `nvpanel-run`.

use crate::app::{Message, NvPanelApp, ServiceStatus};
use crate::theme::{self, BadgeTone};
use crate::views::{offline_service_banner, section_card, status_badge};
use iced::widget::{button, column, container, row, text, text_input, Space};
use iced::{Alignment, Element, Length};
use nvpanel_core::{validate_profile_name, FanMode};

pub fn nvpanel_run_steam_command(profile_name: Option<&str>) -> String {
    let target = profile_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("<perfil>");
    format!("nvpanel-run --profile {target} -- %command%")
}

pub fn nvpanel_run_terminal_command(profile_name: Option<&str>) -> String {
    let target = profile_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("<perfil>");
    format!("nvpanel-run --profile {target} -- <comando>")
}

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    match &app.daemon_status {
        ServiceStatus::Offline(err) => {
            return offline_service_banner(
                "Daemon GPU (org.nvpanel.Daemon) indisponivel",
                err,
                "A gestao de perfis e leases exige org.nvpanel.Daemon ativo (systemctl status nvpanel-daemon.service).",
                Message::ReconnectDaemon,
            );
        }
        ServiceStatus::Connecting => {
            return section_card(
                "Perfis e Jogos",
                text("Conectando ao servico System D-Bus org.nvpanel.Daemon...")
                    .size(theme::TEXT_SM)
                    .color(theme::TEXT_SECONDARY),
            );
        }
        ServiceStatus::Connected => {}
    }

    column![
        view_save_profile_section(app),
        view_saved_profiles_section(app),
        view_leases_section(app),
        view_game_integration_section(app),
        Space::with_height(Length::Fixed(theme::SPACE_XS)),
    ]
    .spacing(theme::SPACE_LG)
    .width(Length::Fill)
    .into()
}

fn view_save_profile_section(app: &NvPanelApp) -> Element<'_, Message> {
    let name_trimmed = app.save_profile_name.trim();
    let name_err = validate_profile_name(name_trimmed).err().map(|e| e.to_string());
    let vbios = app.telemetry.as_ref().and_then(|t| {
        if t.power_min_mw > 0 && t.power_max_mw > t.power_min_mw {
            Some((t.power_min_mw, t.power_default_mw, t.power_max_mw))
        } else {
            None
        }
    });
    let form_err = if name_err.is_none() {
        app.performance_form.build_profile(name_trimmed, vbios).err()
    } else {
        None
    };

    let can_save = name_err.is_none() && form_err.is_none() && !app.daemon_mutation_in_flight;

    let input_row = row![
        text_input("Nome do perfil (ex.: cs2_perf)", &app.save_profile_name)
            .on_input(Message::SaveProfileNameChanged)
            .padding(theme::SPACE_XS + 3.0)
            .width(Length::Fill)
            .style(theme::text_input_style),
        button(text("Salvar perfil atual").size(theme::TEXT_SM))
            .padding([theme::SPACE_SM, theme::SPACE_LG])
            .style(theme::primary_button_style)
            .on_press_maybe(can_save.then_some(Message::SaveCurrentProfile)),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut content = column![
        text("Salva os parametros atualmente montados na aba Performance em /etc/nvpanel/profiles/ (exige Polkit).")
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fill),
        input_row,
    ]
    .spacing(theme::SPACE_SM)
    .width(Length::Fill);

    if let Some(err) = name_err.filter(|_| !name_trimmed.is_empty()).or(form_err) {
        content = content.push(
            text(err)
                .size(theme::TEXT_XS)
                .color(theme::ACCENT_DANGER)
                .width(Length::Fill),
        );
    }

    section_card("Salvar Configuracao Atual como Perfil", content)
}

fn view_saved_profiles_section(app: &NvPanelApp) -> Element<'_, Message> {
    let header_bar = row![
        text(format!("{} perfil(is) salvo(s)", app.saved_profiles.len()))
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fill),
        button(text("Atualizar lista").size(theme::TEXT_XS))
            .padding([theme::SPACE_XS + 2.0, theme::SPACE_MD])
            .style(theme::secondary_button_style)
            .on_press(Message::RefreshDaemonSnapshot),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let boot_name = app.boot_profile.as_ref().map(|p| p.name.as_str());
    let active_name = app.telemetry.as_ref().map(|t| t.active_profile.as_str());

    let mut list_col = column![].spacing(theme::SPACE_XS).width(Length::Fill);
    if app.saved_profiles.is_empty() {
        list_col = list_col.push(
            text("Nenhum perfil salvo encontrado no ProfileStore do daemon.")
                .size(theme::TEXT_SM)
                .color(theme::TEXT_SECONDARY),
        );
    } else {
        for name in &app.saved_profiles {
            let selected = app.selected_profile.as_deref() == Some(name.as_str());
            let mut label_row = row![
                text(name.clone())
                    .size(theme::TEXT_SM)
                    .color(theme::TEXT_PRIMARY)
                    .width(Length::Fill),
            ]
            .spacing(theme::SPACE_SM)
            .align_y(Alignment::Center)
            .width(Length::Fill);

            if boot_name == Some(name.as_str()) {
                label_row = label_row.push(status_badge("Boot", BadgeTone::Warning));
            }
            if active_name == Some(name.as_str()) {
                label_row = label_row.push(status_badge("Ativo", BadgeTone::Success));
            }

            list_col = list_col.push(
                button(label_row)
                    .width(Length::Fill)
                    .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
                    .style(theme::selectable_row_style(selected))
                    .on_press(Message::SelectSavedProfile(name.clone())),
            );
        }
    }

    let mut content = column![header_bar, list_col]
        .spacing(theme::SPACE_MD)
        .width(Length::Fill);

    if let Some(selected_name) = &app.selected_profile {
        let mut detail_col = column![
            text(format!("Detalhes do perfil '{selected_name}'"))
                .size(theme::TEXT_SM)
                .color(theme::TEXT_PRIMARY),
        ]
        .spacing(theme::SPACE_SM)
        .width(Length::Fill);

        if app.profile_detail_in_flight {
            detail_col = detail_col.push(
                text("Carregando detalhes do daemon...")
                    .size(theme::TEXT_XS)
                    .color(theme::TEXT_SECONDARY),
            );
        } else if let Some(detail) = app
            .selected_profile_detail
            .as_ref()
            .filter(|p| &p.name == selected_name)
        {
            let power_label = if detail.power_limit_mw == 0 {
                String::from("Padrao VBIOS")
            } else {
                format!("{:.1} W", f64::from(detail.power_limit_mw) / 1000.0)
            };
            let fan_label = match detail.fan.mode {
                FanMode::Auto => String::from("Auto (VBIOS)"),
                FanMode::Manual => format!("Manual ({}%)", detail.fan.speed_percent),
                FanMode::Curve => format!(
                    "Curva ({} pontos, hist {}C, crit {}C)",
                    detail.fan_curve.points.len(),
                    detail.fan_curve.hysteresis_c,
                    detail.fan_curve.critical_temp_c
                ),
            };
            detail_col = detail_col.push(
                text(format!(
                    "Power Limit: {power_label} | Core Offset: {:+} MHz | Mem Offset: {:+} MHz | Ventoinha: {fan_label}",
                    detail.core.offset_mhz, detail.mem_offset_mhz
                ))
                .size(theme::TEXT_XS)
                .color(theme::TEXT_SECONDARY)
                .width(Length::Fill),
            );
        }

        let has_detail = app
            .selected_profile_detail
            .as_ref()
            .is_some_and(|p| &p.name == selected_name);
        let can_mutate = !app.daemon_mutation_in_flight;

        let actions_row_1 = row![
            button(text("Aplicar agora").size(theme::TEXT_SM))
                .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
                .style(theme::primary_button_style)
                .on_press_maybe(can_mutate.then_some(Message::ApplySelectedSavedProfile)),
            button(text("Editar em Performance").size(theme::TEXT_SM))
                .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
                .style(theme::secondary_button_style)
                .on_press_maybe(has_detail.then_some(Message::LoadSelectedProfileIntoPerformance)),
        ]
        .spacing(theme::SPACE_SM)
        .align_y(Alignment::Center)
        .width(Length::Fill);

        let actions_row_2 = row![
            button(text("Definir como Boot").size(theme::TEXT_SM))
                .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
                .style(theme::secondary_button_style)
                .on_press_maybe((has_detail && can_mutate).then_some(Message::SetSelectedAsBootProfile)),
            Space::with_width(Length::Fill),
            button(text("Excluir").size(theme::TEXT_SM))
                .padding([theme::SPACE_XS + 3.0, theme::SPACE_MD])
                .style(theme::danger_button_style)
                .on_press_maybe(
                    can_mutate.then_some(Message::RequestDeleteProfile(selected_name.clone())),
                ),
        ]
        .spacing(theme::SPACE_SM)
        .align_y(Alignment::Center)
        .width(Length::Fill);

        detail_col = detail_col.push(actions_row_1).push(actions_row_2);

        if app.delete_confirm_profile.as_deref() == Some(selected_name.as_str()) {
            detail_col = detail_col.push(
                container(
                    row![
                        text(format!("Confirmar exclusao definitiva de '{selected_name}'?"))
                            .size(theme::TEXT_SM)
                            .color(theme::TEXT_PRIMARY)
                            .width(Length::Fill),
                        button(text("Confirmar exclusao").size(theme::TEXT_XS))
                            .padding([theme::SPACE_XS + 2.0, theme::SPACE_MD])
                            .style(theme::danger_button_style)
                            .on_press_maybe(can_mutate.then_some(Message::ConfirmDeleteProfile)),
                        button(text("Cancelar").size(theme::TEXT_XS))
                            .padding([theme::SPACE_XS + 2.0, theme::SPACE_MD])
                            .style(theme::secondary_button_style)
                            .on_press(Message::CancelDeleteProfile),
                    ]
                    .spacing(theme::SPACE_SM)
                    .align_y(Alignment::Center)
                    .width(Length::Fill),
                )
                .padding(theme::SPACE_SM)
                .width(Length::Fill)
                .style(theme::warning_banner_style),
            );
        }

        content = content.push(
            container(detail_col)
                .padding(theme::SPACE_MD)
                .width(Length::Fill)
                .style(theme::elevated_card_style),
        );
    }

    section_card("Perfis Salvos", content)
}

fn view_leases_section(app: &NvPanelApp) -> Element<'_, Message> {
    let mut col = column![].spacing(theme::SPACE_SM).width(Length::Fill);

    if app.active_leases.is_empty() {
        col = col.push(
            text("Nenhum lease temporario ativo no momento.")
                .size(theme::TEXT_SM)
                .color(theme::TEXT_SECONDARY),
        );
    } else {
        for (idx, lease) in app.active_leases.iter().rev().enumerate() {
            let mut row_content = row![
                column![
                    text(format!("Perfil: {} | ID: {}", lease.profile_name, lease.lease_id))
                        .size(theme::TEXT_SM)
                        .color(theme::TEXT_PRIMARY),
                    text(format!(
                        "PID: {} | Dono D-Bus: {}",
                        lease.pid, lease.owner_bus_name
                    ))
                    .size(theme::TEXT_XS)
                    .color(theme::TEXT_SECONDARY),
                ]
                .spacing(theme::SPACE_XS)
                .width(Length::Fill),
            ]
            .spacing(theme::SPACE_SM)
            .align_y(Alignment::Center)
            .width(Length::Fill);

            if idx == 0 {
                row_content = row_content.push(status_badge("Topo / Efetivo", BadgeTone::Success));
            }

            row_content = row_content.push(
                button(text("Liberar Lease").size(theme::TEXT_XS))
                    .padding([theme::SPACE_XS + 2.0, theme::SPACE_MD])
                    .style(theme::danger_button_style)
                    .on_press_maybe(
                        (!app.daemon_mutation_in_flight)
                            .then_some(Message::ReleaseActiveLease(lease.lease_id.clone())),
                    ),
            );

            col = col.push(
                container(row_content)
                    .padding(theme::SPACE_MD)
                    .width(Length::Fill)
                    .style(theme::elevated_card_style),
            );
        }
    }

    section_card("Leases Temporarios Ativos", col)
}

fn view_game_integration_section(app: &NvPanelApp) -> Element<'_, Message> {
    let target = app.selected_profile.as_deref();
    let steam_cmd = nvpanel_run_steam_command(target);
    let term_cmd = nvpanel_run_terminal_command(target);

    let content = column![
        text("Steam Launch Options:")
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY),
        container(
            row![
                text(steam_cmd)
                    .size(theme::TEXT_SM)
                    .color(theme::TEXT_PRIMARY)
                    .width(Length::Fill),
                button(text("Copiar comando Steam").size(theme::TEXT_XS))
                    .padding([theme::SPACE_XS + 2.0, theme::SPACE_MD])
                    .style(theme::primary_button_style)
                    .on_press(Message::CopySteamCommand),
            ]
            .spacing(theme::SPACE_SM)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .padding(theme::SPACE_SM)
        .width(Length::Fill)
        .style(theme::inset_box_style),
        text("Terminal / Lutris / Heroic:")
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY),
        container(
            text(term_cmd)
                .size(theme::TEXT_SM)
                .color(theme::TEXT_PRIMARY)
                .width(Length::Fill),
        )
        .padding(theme::SPACE_SM)
        .width(Length::Fill)
        .style(theme::inset_box_style),
    ]
    .spacing(theme::SPACE_SM)
    .width(Length::Fill);

    section_card("Integracao com Jogos (nvpanel-run)", content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvpanel_run_commands_format_selected_and_placeholder_profiles() {
        assert_eq!(
            nvpanel_run_steam_command(Some("cs2_perf")),
            "nvpanel-run --profile cs2_perf -- %command%"
        );
        assert_eq!(
            nvpanel_run_terminal_command(Some("cs2_perf")),
            "nvpanel-run --profile cs2_perf -- <comando>"
        );
        assert_eq!(
            nvpanel_run_steam_command(None),
            "nvpanel-run --profile <perfil> -- %command%"
        );
        assert_eq!(
            nvpanel_run_steam_command(Some("   ")),
            "nvpanel-run --profile <perfil> -- %command%"
        );
    }
}
