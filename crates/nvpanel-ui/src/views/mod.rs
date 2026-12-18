//! Views por categoria do `nvpanel-ui` e helpers compartilhados de layout flat.

pub mod display;
pub mod overview;
pub mod placeholders;

use crate::app::Message;
use crate::theme;
use iced::widget::{column, container, rule, text};
use iced::{Element, Length};

pub fn section_card<'a>(
    title: &'a str,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(
        column![
            text(title).size(15).color(theme::TEXT_PRIMARY),
            rule::Rule::horizontal(1).style(theme::rule_style),
            content.into(),
        ]
        .spacing(10)
        .width(Length::Fill),
    )
    .padding(14)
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
        text(label).size(12).color(theme::TEXT_SECONDARY),
        text(value).size(18).color(theme::TEXT_PRIMARY),
    ]
    .spacing(4)
    .width(Length::Fill);

    if !detail.is_empty() {
        col = col.push(text(detail).size(12).color(theme::TEXT_SECONDARY));
    }

    container(col)
        .padding(12)
        .width(Length::Fill)
        .style(theme::elevated_card_style)
        .into()
}
