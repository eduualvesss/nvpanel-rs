//! Views por categoria do `nvpanel-ui` e helpers compartilhados de layout flat.

pub mod charts;
pub mod diagnostics;
pub mod display;
pub mod overview;
pub mod performance;
pub mod profiles;

use crate::app::Message;
use crate::theme::{self, BadgeTone};
use iced::widget::{button, column, container, row, rule, text};
use iced::{Alignment, Element, Length};

pub fn yes_no(flag: bool) -> &'static str {
    if flag {
        "sim"
    } else {
        "nao"
    }
}

pub fn safe_mode_banner<'a>(reason: &'a str) -> Element<'a, Message> {
    container(
        row![
            status_badge("Modo Seguro", BadgeTone::Warning),
            column![
                text("O daemon iniciou em modo seguro e ignorou o perfil de boot.")
                    .size(theme::TEXT_SM)
                    .color(theme::ACCENT_WARNING),
                text(format!("Motivo: {reason}"))
                    .size(theme::TEXT_XS)
                    .color(theme::TEXT_PRIMARY)
                    .width(Length::Fill),
            ]
            .spacing(theme::SPACE_XS)
            .width(Length::Fill),
        ]
        .spacing(theme::SPACE_MD)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding(theme::SPACE_MD)
    .width(Length::Fill)
    .style(theme::warning_banner_style)
    .into()
}

pub fn section_card<'a>(
    title: &'a str,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(
        column![
            text(title).size(theme::TEXT_SECTION).color(theme::TEXT_PRIMARY),
            rule::Rule::horizontal(1).style(theme::rule_style),
            content.into(),
        ]
        .spacing(theme::SPACE_MD)
        .width(Length::Fill),
    )
    .padding(theme::SPACE_LG)
    .width(Length::Fill)
    .style(theme::panel_style)
    .into()
}

pub fn metric_tile<'a>(
    label: &'a str,
    value: String,
    detail: String,
) -> Element<'a, Message> {
    let mut col = column![
        text(label).size(theme::TEXT_XS).color(theme::TEXT_SECONDARY),
        text(value).size(18).color(theme::TEXT_PRIMARY),
    ]
    .spacing(theme::SPACE_XS)
    .width(Length::Fill);

    if !detail.is_empty() {
        col = col.push(
            text(detail)
                .size(theme::TEXT_XS)
                .color(theme::TEXT_SECONDARY),
        );
    }

    container(col)
        .padding(theme::SPACE_MD)
        .width(Length::Fill)
        .style(theme::elevated_card_style)
        .into()
}

pub fn status_badge<'a>(label: impl Into<String>, tone: BadgeTone) -> Element<'a, Message> {
    container(text(label.into()).size(theme::TEXT_XS))
        .padding([2.0, theme::SPACE_SM])
        .style(theme::status_badge_style(tone))
        .into()
}

pub fn offline_service_banner<'a>(
    title: &'a str,
    err: &'a str,
    hint: &'a str,
    reconnect_msg: Message,
) -> Element<'a, Message> {
    container(
        column![
            text(title)
                .size(theme::TEXT_SECTION)
                .color(theme::ACCENT_DANGER),
            text(err)
                .size(theme::TEXT_SM)
                .color(theme::TEXT_PRIMARY)
                .width(Length::Fill),
            text(hint)
                .size(theme::TEXT_XS)
                .color(theme::TEXT_SECONDARY)
                .width(Length::Fill),
            button(text("Tentar reconectar").size(theme::TEXT_SM))
                .padding([theme::SPACE_SM, theme::SPACE_LG])
                .style(theme::primary_button_style)
                .on_press(reconnect_msg),
        ]
        .spacing(theme::SPACE_MD)
        .width(Length::Fill),
    )
    .padding(theme::SPACE_LG)
    .width(Length::Fill)
    .style(theme::error_banner_style)
    .into()
}
