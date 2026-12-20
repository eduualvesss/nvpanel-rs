//! Sidebar em arvore expansivel (255px) com borda esquerda de 2px `#76b900`.

use crate::app::NvPanelApp;
use crate::state::{Category, Message};
use crate::theme;
use iced::widget::{button, column, container, row, scrollable, text, Space};
use iced::{Alignment, Element, Length};

pub(crate) fn zone_sidebar(app: &NvPanelApp) -> Element<'_, Message> {
    let mut tree = column![].spacing(4).width(Length::Fill);

    for category in Category::ALL {
        let expanded = app.expanded_categories.contains(&category);
        let chevron = if expanded { "v" } else { ">" };
        let header = button(
            row![
                text(chevron)
                    .font(theme::font_mono())
                    .size(theme::TEXT_MICRO)
                    .color(theme::TEXT_MUTED),
                text(category.label())
                    .font(theme::font_ui_semibold())
                    .size(theme::TEXT_LABEL),
                Space::with_width(Length::Fill),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .padding([6.0, 10.0])
        .width(Length::Fill)
        .style(theme::category_header_button_style)
        .on_press(Message::ToggleCategory(category));

        tree = tree.push(header);

        if expanded {
            for &screen in category.screens() {
                let active = app.active_screen == screen;
                let bar = container(Space::new(2.0, 24.0)).style(if active {
                    theme::nv_accent_bar_style
                } else {
                    theme::surface_bar_style
                });
                let nav_btn = button(
                    text(screen.label())
                        .font(if active {
                            theme::font_ui_medium()
                        } else {
                            theme::font_ui()
                        })
                        .size(theme::TEXT_BODY),
                )
                .padding([6.0, 10.0])
                .width(Length::Fill)
                .style(theme::nav_item_style(active))
                .on_press(Message::SelectScreen(screen));

                let item_row = row![bar, nav_btn]
                    .align_y(Alignment::Center)
                    .width(Length::Fill);
                tree = tree.push(item_row);
            }
            tree = tree.push(Space::with_height(6.0));
        }
    }

    container(
        scrollable(container(tree).padding([10.0, 8.0]).width(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::scrollable_style),
    )
    .width(Length::Fixed(theme::SIDEBAR_WIDTH))
    .height(Length::Fill)
    .style(theme::sidebar_style)
    .into()
}
