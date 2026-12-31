//! Tela 8: Gerenciar Configuracoes 3D (Referencia Global somente leitura / Programa, tabela densa 2 colunas + descricao).

use crate::app::NvPanelApp;
use crate::state::{find_three_d_option, Message, ThreeDScope, THREE_D_OPTIONS};
use crate::theme::{self, BadgeTone};
use crate::views::{section_card, status_badge};
use iced::widget::{button, column, container, pick_list, row, text, Space};
use iced::{Alignment, Element, Length};

pub(crate) const THREE_D_GLOBAL_SCOPE_NOTICE: &str =
    "Visualizacao somente leitura dos padroes de referencia. O nvpanel-rs nao altera /etc/environment, ~/.profile nem variaveis globais da sessao Wayland/X11. Variaveis 3D (env_3d) sao aplicadas exclusivamente por perfil ao iniciar jogos via nvpanel-run --profile <nome> -- <comando>.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ThreeDScopeBanner {
    pub(crate) badge: &'static str,
    pub(crate) tone: BadgeTone,
    pub(crate) text: String,
    pub(crate) show_switch_to_program: bool,
}

pub(crate) fn is_three_d_table_editable(scope: ThreeDScope, program_ready: bool) -> bool {
    scope == ThreeDScope::Program && program_ready
}

pub(crate) fn three_d_scope_banner(
    scope: ThreeDScope,
    selected_program: Option<&str>,
    program_ready: bool,
) -> ThreeDScopeBanner {
    match scope {
        ThreeDScope::Global => ThreeDScopeBanner {
            badge: "Somente Leitura",
            tone: BadgeTone::Warning,
            text: String::from(THREE_D_GLOBAL_SCOPE_NOTICE),
            show_switch_to_program: true,
        },
        ThreeDScope::Program => match selected_program.filter(|name| !name.is_empty()) {
            Some(profile_name) if program_ready => ThreeDScopeBanner {
                badge: "Escopo nvpanel-run",
                tone: BadgeTone::Accent,
                text: format!(
                    "Alteracoes abaixo sao salvas no perfil '{profile_name}' e aplicadas apenas ao executar: nvpanel-run --profile {profile_name} -- <comando>."
                ),
                show_switch_to_program: false,
            },
            Some(profile_name) => ThreeDScopeBanner {
                badge: "Carregando Perfil",
                tone: BadgeTone::Warning,
                text: format!(
                    "Carregando variaveis 3D do perfil '{profile_name}'. A edicao e liberada assim que o perfil terminar de carregar."
                ),
                show_switch_to_program: false,
            },
            None => ThreeDScopeBanner {
                badge: "Sem Perfil Selecionado",
                tone: BadgeTone::Warning,
                text: String::from(
                    "Crie ou selecione um perfil salvo para editar variaveis 3D (env_3d) usadas pelo nvpanel-run.",
                ),
                show_switch_to_program: false,
            },
        },
    }
}

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    let tab_btn = |scope: ThreeDScope, label: &'static str| {
        let active = app.three_d_scope == scope;
        button(
            text(label)
                .font(if active {
                    theme::font_ui_semibold()
                } else {
                    theme::font_ui()
                })
                .size(theme::TEXT_BODY),
        )
        .padding([6.0, 14.0])
        .style(theme::segmented_button_style(active))
        .on_press(Message::SelectThreeDScope(scope))
    };

    let mut top_bar = row![
        tab_btn(ThreeDScope::Global, "Padroes Globais (Somente Leitura)"),
        tab_btn(ThreeDScope::Program, "Configuracoes do Programa"),
        Space::with_width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    if app.three_d_scope == ThreeDScope::Program {
        let prog_list = if app.saved_profiles.is_empty() {
            vec![String::from("(nenhum perfil salvo)")]
        } else {
            app.saved_profiles.clone()
        };
        let selected = app
            .selected_three_d_program
            .clone()
            .or_else(|| app.saved_profiles.first().cloned());
        top_bar = top_bar.push(
            pick_list(prog_list, selected, Message::SelectThreeDProgram)
                .text_size(theme::TEXT_BODY)
                .padding([5.0, 10.0])
                .style(theme::pick_list_style)
                .menu_style(theme::pick_list_menu_style),
        );
    }

    let program_ready = app.selected_three_d_program_ready();
    let editable = is_three_d_table_editable(app.three_d_scope, program_ready);
    let banner = three_d_scope_banner(
        app.three_d_scope,
        app.selected_three_d_program.as_deref(),
        program_ready,
    );

    let mut banner_row = row![
        status_badge(banner.badge, banner.tone),
        text(banner.text)
            .font(theme::font_ui())
            .size(theme::TEXT_LABEL)
            .color(theme::TEXT_PRIMARY)
            .width(Length::Fill),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    if banner.show_switch_to_program {
        banner_row = banner_row.push(
            button(
                text("Editar por Programa")
                    .font(theme::font_ui_semibold())
                    .size(theme::TEXT_LABEL),
            )
            .padding([5.0, 12.0])
            .style(theme::secondary_button_style)
            .on_press(Message::SelectThreeDScope(ThreeDScope::Program)),
        );
    }

    let banner_box = container(banner_row).padding(10).width(Length::Fill).style(
        if banner.tone == BadgeTone::Warning {
            theme::warning_banner_style
        } else {
            theme::inset_surface_style
        },
    );

    let value_header = if editable {
        "Configuracao (nvpanel-run env)"
    } else {
        "Padrao do Driver (Somente Leitura)"
    };

    let mut rows = column![container(
        row![
            text("Recurso")
                .font(theme::font_ui_semibold())
                .size(theme::TEXT_LABEL)
                .color(theme::TEXT_MUTED)
                .width(Length::FillPortion(6)),
            text(value_header)
                .font(theme::font_ui_semibold())
                .size(theme::TEXT_LABEL)
                .color(theme::TEXT_MUTED)
                .width(Length::FillPortion(5)),
        ]
        .padding([6.0, 10.0])
        .width(Length::Fill),
    )
    .style(theme::inset_surface_style),]
    .spacing(4)
    .width(Length::Fill);

    for opt in THREE_D_OPTIONS {
        let selected_row = app.selected_three_d_key == opt.key;
        let current_val = app
            .staged
            .three_d
            .env_3d
            .get(opt.key)
            .map(String::as_str)
            .unwrap_or("");
        let current_label = opt
            .choices
            .iter()
            .find(|&&(_, v)| v == current_val)
            .map(|&(lbl, _)| lbl)
            .unwrap_or("Padrao");
        let key_owned = opt.key.to_owned();
        let key_click = key_owned.clone();

        let value_control: Element<'_, Message> = if editable {
            let labels: Vec<&'static str> = opt.choices.iter().map(|&(l, _)| l).collect();
            container(
                pick_list(labels, Some(current_label), move |chosen_label| {
                    let val = opt
                        .choices
                        .iter()
                        .find(|&&(lbl, _)| lbl == chosen_label)
                        .map(|&(_, v)| v)
                        .unwrap_or("");
                    Message::SetThreeDOption(key_owned.clone(), val.to_owned())
                })
                .text_size(theme::TEXT_BODY)
                .padding([5.0, 10.0])
                .width(Length::Fill)
                .style(theme::pick_list_style)
                .menu_style(theme::pick_list_menu_style),
            )
            .width(Length::FillPortion(5))
            .into()
        } else {
            container(
                text(current_label)
                    .font(theme::font_mono())
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_SECONDARY),
            )
            .padding([6.0, 10.0])
            .width(Length::FillPortion(5))
            .style(theme::inset_surface_style)
            .into()
        };

        let row_line = row![
            button(
                column![
                    text(opt.label)
                        .font(if selected_row {
                            theme::font_ui_semibold()
                        } else {
                            theme::font_ui()
                        })
                        .size(theme::TEXT_BODY),
                    text(opt.key)
                        .font(theme::font_mono())
                        .size(theme::TEXT_MICRO)
                        .color(theme::TEXT_MUTED),
                ]
                .spacing(1),
            )
            .padding([6.0, 10.0])
            .width(Length::FillPortion(6))
            .style(theme::ghost_button_style(selected_row))
            .on_press(Message::SelectThreeDRow(key_click)),
            value_control,
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill);

        rows = rows.push(row_line);
    }

    let desc_box = if let Some(meta) = find_three_d_option(&app.selected_three_d_key) {
        let active_val = app
            .staged
            .three_d
            .env_3d
            .get(meta.key)
            .filter(|v| !v.is_empty())
            .map(String::as_str)
            .unwrap_or("(nao definido)");
        container(
            column![
                row![
                    text(meta.label)
                        .font(theme::font_ui_semibold())
                        .size(theme::TEXT_BODY)
                        .color(theme::TEXT_PRIMARY),
                    Space::with_width(Length::Fill),
                    status_badge(format!("{}={active_val}", meta.key), BadgeTone::Accent),
                ]
                .align_y(Alignment::Center),
                text(meta.description)
                    .font(theme::font_ui())
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_SECONDARY),
            ]
            .spacing(6),
        )
        .padding(12)
        .width(Length::Fill)
        .style(theme::inset_surface_style)
    } else {
        container(text("Selecione uma linha acima para ver detalhes.")).padding(12)
    };

    column![
        container(top_bar)
            .padding(10)
            .width(Length::Fill)
            .style(theme::card_style),
        banner_box,
        section_card(
            "Parametros 3D (Variaveis de Ambiente OpenGL/Vulkan/DXVK/VKD3D)",
            column![rows, desc_box].spacing(12).width(Length::Fill),
        ),
    ]
    .spacing(14)
    .width(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_scope_is_readonly_and_disclaims_system_env_mutation() {
        assert!(!is_three_d_table_editable(ThreeDScope::Global, false));
        assert!(!is_three_d_table_editable(ThreeDScope::Global, true));

        let banner = three_d_scope_banner(ThreeDScope::Global, Some("cs2"), true);
        assert_eq!(banner.tone, BadgeTone::Warning);
        assert!(banner.show_switch_to_program);
        assert!(banner.text.contains("/etc/environment"));
        assert!(banner.text.contains("nvpanel-run"));
    }

    #[test]
    fn program_scope_requires_loaded_profile_and_surfaces_nvpanel_run_hint() {
        assert!(!is_three_d_table_editable(ThreeDScope::Program, false));
        assert!(is_three_d_table_editable(ThreeDScope::Program, true));

        let missing = three_d_scope_banner(ThreeDScope::Program, None, false);
        assert_eq!(missing.tone, BadgeTone::Warning);
        assert!(!missing.show_switch_to_program);

        let loading = three_d_scope_banner(ThreeDScope::Program, Some("cs2"), false);
        assert_eq!(loading.tone, BadgeTone::Warning);
        assert!(loading.text.contains("cs2"));

        let ready = three_d_scope_banner(ThreeDScope::Program, Some("cs2"), true);
        assert_eq!(ready.tone, BadgeTone::Accent);
        assert!(ready.text.contains("nvpanel-run --profile cs2"));
    }
}
