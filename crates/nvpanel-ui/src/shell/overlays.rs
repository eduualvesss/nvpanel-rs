//! Overlays em `stack!`: menus dropdown, modal `+ Novo Perfil` e Toast flat.

use crate::app::NvPanelApp;
use crate::shell::hairline_h;
use crate::state::{Message, Screen, ToastLevel, ToastState, TopMenuKind};
use crate::theme;
use iced::widget::{
    button, column, container, mouse_area, pick_list, row, text, text_input, toggler, Space,
};
use iced::{Alignment, Element, Length};

pub(crate) fn render_top_menu_overlay(app: &NvPanelApp, kind: TopMenuKind) -> Element<'_, Message> {
    let menu_item = |label: &'static str, msg: Message| {
        button(text(label).font(theme::font_ui()).size(theme::TEXT_BODY))
            .padding([6.0, 12.0])
            .width(Length::Fill)
            .style(theme::ghost_button_style(false))
            .on_press(msg)
    };

    let (left_offset, items) = match kind {
        TopMenuKind::File => (
            12.0,
            column![
                menu_item("Reconectar IPC", Message::ReconnectAll),
                menu_item("Exportar Diagnostico", Message::ExportDiagnostics),
                hairline_h(),
                menu_item("Sair", Message::QuitApp),
            ]
            .spacing(2),
        ),
        TopMenuKind::View => (
            84.0,
            column![
                menu_item("Visao Geral", Message::SelectScreen(Screen::Overview)),
                menu_item(
                    "Monitoramento Live",
                    Message::SelectScreen(Screen::Realtime)
                ),
                menu_item("Servico e Logs", Message::SelectScreen(Screen::DaemonLogs)),
            ]
            .spacing(2),
        ),
        TopMenuKind::Profiles => {
            let mut c = column![
                menu_item("Novo Perfil...", Message::OpenNewProfileModal),
                menu_item(
                    "Gerenciar Perfis",
                    Message::SelectScreen(Screen::AppProfiles)
                ),
                hairline_h(),
                menu_item(
                    "Aplicar Stock",
                    Message::QuickProfileSelected(String::from("stock")),
                ),
            ]
            .spacing(2);
            for p in app.saved_profiles.iter().take(6) {
                c = c.push(
                    button(
                        text(p.as_str())
                            .font(theme::font_mono())
                            .size(theme::TEXT_LABEL),
                    )
                    .padding([5.0, 12.0])
                    .width(Length::Fill)
                    .style(theme::ghost_button_style(false))
                    .on_press(Message::QuickProfileSelected(p.clone())),
                );
            }
            (172.0, c)
        }
    };

    let dropdown = container(items.width(Length::Fixed(210.0)))
        .padding(4)
        .style(theme::dropdown_panel_style);

    let positioned = column![
        Space::with_height(Length::Fixed(
            theme::HEADER_HEIGHT + theme::UTILITY_BAR_HEIGHT + 2.0
        )),
        row![Space::with_width(Length::Fixed(left_offset)), dropdown],
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    mouse_area(
        container(positioned)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(Message::CloseOverlays)
    .into()
}

pub(crate) fn render_new_profile_modal(app: &NvPanelApp) -> Element<'_, Message> {
    let modal = &app.new_profile_modal;
    let mut presets = vec![String::from("stock"), String::from("atual (staging)")];
    for p in &app.saved_profiles {
        if !presets.contains(p) {
            presets.push(p.clone());
        }
    }

    let mut form = column![
        row![
            text("Novo Perfil por Aplicativo")
                .font(theme::font_ui_semibold())
                .size(theme::TEXT_APP_TITLE)
                .color(theme::TEXT_PRIMARY),
            Space::with_width(Length::Fill),
            button(text("X").font(theme::font_mono()).size(theme::TEXT_LABEL))
                .padding([2.0, 8.0])
                .style(theme::ghost_button_style(false))
                .on_press(Message::CloseNewProfileModal),
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill),
        hairline_h(),
        text("Nome do perfil ([a-zA-Z0-9_-])")
            .size(theme::TEXT_LABEL)
            .color(theme::TEXT_SECONDARY),
        text_input("ex.: cs2_competitivo", &modal.name)
            .on_input(Message::ModalProfileNameChanged)
            .font(theme::font_mono())
            .size(theme::TEXT_BODY)
            .padding(8)
            .style(theme::text_input_style),
        text("Executavel alvo (opcional, ex.: cs2.exe)")
            .size(theme::TEXT_LABEL)
            .color(theme::TEXT_SECONDARY),
        text_input("ex.: cs2", &modal.executable)
            .on_input(Message::ModalProfileExecChanged)
            .font(theme::font_mono())
            .size(theme::TEXT_BODY)
            .padding(8)
            .style(theme::text_input_style),
        row![
            column![
                text("Preset base")
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_SECONDARY),
                pick_list(
                    presets,
                    Some(modal.preset.clone()),
                    Message::ModalProfilePresetChanged
                )
                .text_size(theme::TEXT_BODY)
                .padding(6)
                .width(Length::Fill)
                .style(theme::pick_list_style)
                .menu_style(theme::pick_list_menu_style),
            ]
            .spacing(4)
            .width(Length::Fill),
            column![
                text("Override Vibrance (-1024..1023)")
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_SECONDARY),
                text_input("vazio = nao alterar", &modal.vibrance_override)
                    .on_input(Message::ModalProfileVibranceChanged)
                    .font(theme::font_mono())
                    .size(theme::TEXT_BODY)
                    .padding(6)
                    .style(theme::text_input_style),
            ]
            .spacing(4)
            .width(Length::Fill),
        ]
        .spacing(12)
        .width(Length::Fill),
        toggler(modal.auto_switch)
            .label("Troca automatica ao detectar processo")
            .on_toggle(Message::ModalProfileAutoSwitchToggled)
            .text_size(theme::TEXT_BODY)
            .style(theme::toggler_style),
        toggler(modal.gamescope_enabled)
            .label("Habilitar Gamescope stretch (1280x1024 -> 1920x1080)")
            .on_toggle(Message::ModalProfileGamescopeToggled)
            .text_size(theme::TEXT_BODY)
            .style(theme::toggler_style),
    ]
    .spacing(10)
    .width(Length::Fill);

    if let Some(ref err) = modal.error {
        form = form.push(text(err).size(theme::TEXT_LABEL).color(theme::SEMANTIC_ERR));
    }

    form = form.push(hairline_h());
    form = form.push(
        row![
            Space::with_width(Length::Fill),
            button(text("Cancelar").size(theme::TEXT_BODY))
                .padding([6.0, 14.0])
                .style(theme::secondary_button_style)
                .on_press(Message::CloseNewProfileModal),
            button(
                text("Criar Perfil")
                    .font(theme::font_ui_semibold())
                    .size(theme::TEXT_BODY),
            )
            .padding([6.0, 16.0])
            .style(theme::primary_button_style)
            .on_press(Message::ConfirmCreateProfile),
        ]
        .spacing(8),
    );

    let card = container(form)
        .padding(16)
        .width(Length::Fixed(460.0))
        .style(theme::modal_card_style);

    container(card)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(theme::scrim_style)
        .into()
}

pub(crate) fn render_toast_overlay(toast: &ToastState) -> Element<'_, Message> {
    let (dot, border) = match toast.level {
        ToastLevel::Success => (theme::ACCENT_NV, theme::BORDER_STRONG),
        ToastLevel::Info => (theme::SEMANTIC_OK, theme::BORDER_STRONG),
        ToastLevel::Warning => (theme::SEMANTIC_WARN, theme::SEMANTIC_WARN),
        ToastLevel::Error => (theme::SEMANTIC_ERR, theme::SEMANTIC_ERR),
    };

    let pill = container(
        row![
            container(Space::new(7.0, 7.0)).style(theme::dot_style(dot)),
            text(&toast.message)
                .font(theme::font_ui())
                .size(theme::TEXT_BODY)
                .color(theme::TEXT_PRIMARY),
            button(text("x").font(theme::font_mono()).size(theme::TEXT_LABEL))
                .padding([0.0, 4.0])
                .style(theme::ghost_button_style(false))
                .on_press(Message::DismissToast),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([10.0, 14.0])
    .max_width(420.0)
    .style(theme::toast_style(border));

    container(
        column![
            Space::with_height(Length::Fill),
            row![Space::with_width(Length::Fill), pill],
            Space::with_height(Length::Fixed(theme::FOOTER_HEIGHT + 12.0)),
        ]
        .padding([0.0, 16.0])
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
