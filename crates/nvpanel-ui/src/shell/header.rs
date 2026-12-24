//! Top Header (38px), Barra Utilitaria (34px) e Rodape Persistente (48px).

use crate::app::NvPanelApp;
use crate::state::{Message, Screen, ServiceStatus, TopMenuKind};
use crate::theme::{self, BadgeTone};
use crate::widgets::LogoCanvas;
use iced::widget::{button, container, pick_list, row, text, Space};
use iced::{Alignment, Element, Length};

pub(crate) fn zone_top_header(app: &NvPanelApp) -> Element<'_, Message> {
    let gpu_name = app
        .telemetry
        .as_ref()
        .map(|t| t.name.as_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("Detectando GPU NVIDIA");

    let (daemon_label, daemon_tone) = match &app.daemon_status {
        ServiceStatus::Connected => ("nvpaneld · zbus ativo", BadgeTone::Success),
        ServiceStatus::Connecting => ("nvpaneld · conectando", BadgeTone::Warning),
        ServiceStatus::Offline(_) => ("nvpaneld · offline", BadgeTone::Danger),
    };
    let dot_color = match daemon_tone {
        BadgeTone::Success => theme::SEMANTIC_OK,
        BadgeTone::Warning => theme::SEMANTIC_WARN,
        BadgeTone::Danger => theme::SEMANTIC_ERR,
        _ => theme::TEXT_SECONDARY,
    };

    let status_pill = button(
        row![
            container(Space::new(6.0, 6.0)).style(theme::dot_style(dot_color)),
            text(daemon_label)
                .font(theme::font_mono_medium())
                .size(theme::TEXT_LABEL),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([4.0, 10.0])
    .style(theme::status_pill_button_style(daemon_tone))
    .on_press(Message::SelectScreen(Screen::DaemonLogs));

    let gpu_pill = container(
        text(gpu_name)
            .font(theme::font_mono())
            .size(theme::TEXT_LABEL)
            .color(theme::TEXT_SECONDARY),
    )
    .padding([3.0, 8.0])
    .style(theme::inset_surface_style);

    container(
        row![
            LogoCanvas::element(22.0),
            text("nvpanel-rs")
                .font(theme::font_ui_semibold())
                .size(theme::TEXT_APP_TITLE)
                .color(theme::TEXT_PRIMARY),
            gpu_pill,
            Space::with_width(Length::Fill),
            status_pill,
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .padding([0.0, 12.0])
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(theme::HEADER_HEIGHT))
    .style(theme::surface_bar_style)
    .into()
}

pub(crate) fn zone_utility_bar(app: &NvPanelApp) -> Element<'_, Message> {
    let menu_btn = |kind: TopMenuKind, label: &'static str| {
        let active = app.open_menu == Some(kind);
        button(
            text(label)
                .font(theme::font_ui_medium())
                .size(theme::TEXT_BODY),
        )
        .padding([4.0, 10.0])
        .style(theme::ghost_button_style(active))
        .on_press(Message::ToggleTopMenu(kind))
    };

    let mut profile_options = vec![String::from("stock")];
    for p in &app.saved_profiles {
        if !profile_options.contains(p) {
            profile_options.push(p.clone());
        }
    }
    let selected_quick = if app.staged.tuning.profile_name.is_empty() {
        String::from("stock")
    } else {
        app.staged.tuning.profile_name.clone()
    };

    container(
        row![
            menu_btn(TopMenuKind::File, "Arquivo"),
            menu_btn(TopMenuKind::View, "Visualizar"),
            menu_btn(TopMenuKind::Profiles, "Perfis"),
            Space::with_width(Length::Fill),
            text("Perfil Ativo")
                .font(theme::font_ui())
                .size(theme::TEXT_LABEL)
                .color(theme::TEXT_MUTED),
            pick_list(
                profile_options,
                Some(selected_quick),
                Message::QuickProfileSelected
            )
            .text_size(theme::TEXT_LABEL)
            .padding([3.0, 8.0])
            .style(theme::pick_list_style)
            .menu_style(theme::pick_list_menu_style),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .padding([0.0, 12.0])
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(theme::UTILITY_BAR_HEIGHT))
    .style(theme::surface_bar_style)
    .into()
}

pub(crate) fn zone_footer(app: &NvPanelApp, pending_count: usize) -> Element<'_, Message> {
    let (dot_color, status_text, text_color) = if app.apply_in_flight {
        (
            theme::SEMANTIC_WARN,
            String::from("Enviando alteracoes via zbus..."),
            theme::SEMANTIC_WARN,
        )
    } else if pending_count == 0 {
        (
            theme::SEMANTIC_OK,
            String::from("Sincronizado com nvpaneld"),
            theme::SEMANTIC_OK,
        )
    } else {
        (
            theme::SEMANTIC_WARN,
            format!("{pending_count} alteracao(oes) pendente(s) - pronto para envio via zbus"),
            theme::SEMANTIC_WARN,
        )
    };

    let can_discard = pending_count > 0 && !app.apply_in_flight;
    let can_apply = pending_count > 0 && !app.apply_in_flight;

    container(
        row![
            container(Space::new(7.0, 7.0)).style(theme::dot_style(dot_color)),
            text(status_text)
                .font(theme::font_mono())
                .size(theme::TEXT_LABEL)
                .color(text_color),
            Space::with_width(Length::Fill),
            button(
                text("Restaurar Padroes")
                    .font(theme::font_ui_medium())
                    .size(theme::TEXT_BODY),
            )
            .padding([6.0, 12.0])
            .style(theme::secondary_button_style)
            .on_press_maybe((!app.apply_in_flight).then_some(Message::RestoreDefaultsStaged)),
            button(
                text("Descartar")
                    .font(theme::font_ui_medium())
                    .size(theme::TEXT_BODY),
            )
            .padding([6.0, 12.0])
            .style(theme::secondary_button_style)
            .on_press_maybe(can_discard.then_some(Message::DiscardStagedChanges)),
            button(
                text("Aplicar")
                    .font(theme::font_ui_semibold())
                    .size(theme::TEXT_BODY),
            )
            .padding([6.0, 16.0])
            .style(theme::primary_button_style)
            .on_press_maybe(can_apply.then_some(Message::ApplyStagedChanges)),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .padding([0.0, 16.0])
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(theme::FOOTER_HEIGHT))
    .style(theme::surface_bar_style)
    .into()
}
