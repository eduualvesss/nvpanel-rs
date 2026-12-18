//! Placeholders limpos para as abas planejadas da Fase 3B.

use crate::app::Message;
use crate::theme;
use crate::views::section_card;
use iced::widget::{column, text};
use iced::{Element, Length};

pub fn view<'a>(title: &'a str, description: &'a str) -> Element<'a, Message> {
    section_card(
        title,
        column![
            text(description).size(13).color(theme::TEXT_SECONDARY),
            text("Escopo reservado para a Fase 3B do nvpanel-ui.")
                .size(12)
                .color(theme::ACCENT_PRIMARY),
        ]
        .spacing(8)
        .width(Length::Fill),
    )
}
