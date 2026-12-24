//! Estilos flat de controles interativos (`button`, `input`, `slider`, `toggler`, `pick_list`, `scrollable`).

use crate::theme::tokens::*;
use iced::border::Radius;
use iced::overlay::menu;
use iced::widget::{
    button, checkbox, container, pick_list, rule, scrollable, slider, text_input, toggler,
};
use iced::{Background, Color, Shadow, Theme};

pub fn nav_item_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (bg, text_color) = if active {
            match status {
                button::Status::Pressed | button::Status::Hovered | button::Status::Active => {
                    (ACCENT_NV_TINT, TEXT_PRIMARY)
                }
                button::Status::Disabled => (BG_SURFACE, TEXT_MUTED),
            }
        } else {
            match status {
                button::Status::Hovered => (BG_HOVER, TEXT_PRIMARY),
                button::Status::Pressed => (BG_PRESSED, TEXT_PRIMARY),
                button::Status::Active => (BG_SURFACE, TEXT_SECONDARY),
                button::Status::Disabled => (BG_SURFACE, TEXT_MUTED),
            }
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color,
            border: flat_border(Color::TRANSPARENT, 0.0, RADIUS_COMPACT),
            shadow: Shadow::default(),
        }
    }
}

pub fn category_header_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let (bg, text_color) = match status {
        button::Status::Hovered => (BG_HOVER, TEXT_PRIMARY),
        button::Status::Pressed => (BG_PRESSED, TEXT_PRIMARY),
        button::Status::Active => (BG_SURFACE, TEXT_SECONDARY),
        button::Status::Disabled => (BG_SURFACE, TEXT_MUTED),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: flat_border(Color::TRANSPARENT, 0.0, RADIUS_COMPACT),
        shadow: Shadow::default(),
    }
}

pub fn status_pill_button_style(
    tone: BadgeTone,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (base_bg, border, text) = match tone {
            BadgeTone::Success => (BG_OK_TINT, SEMANTIC_OK, SEMANTIC_OK),
            BadgeTone::Warning => (BG_WARN_TINT, SEMANTIC_WARN, SEMANTIC_WARN),
            BadgeTone::Danger => (BG_ERR_TINT, SEMANTIC_ERR, SEMANTIC_ERR),
            BadgeTone::Accent => (ACCENT_NV_TINT, ACCENT_NV, ACCENT_NV),
            BadgeTone::Neutral => (BG_PANEL, BORDER, TEXT_SECONDARY),
        };
        let bg = match status {
            button::Status::Hovered => BG_HOVER,
            button::Status::Pressed => BG_PRESSED,
            _ => base_bg,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: text,
            border: flat_border(border, 1.0, RADIUS_COMPACT),
            shadow: Shadow::default(),
        }
    }
}

pub fn ghost_button_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (bg, text_color) = if active {
            (BG_HOVER, TEXT_PRIMARY)
        } else {
            match status {
                button::Status::Hovered => (BG_HOVER, TEXT_PRIMARY),
                button::Status::Pressed => (BG_PRESSED, TEXT_PRIMARY),
                button::Status::Active => (Color::TRANSPARENT, TEXT_SECONDARY),
                button::Status::Disabled => (Color::TRANSPARENT, TEXT_MUTED),
            }
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color,
            border: flat_border(Color::TRANSPARENT, 0.0, RADIUS_COMPACT),
            shadow: Shadow::default(),
        }
    }
}

pub fn segmented_button_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (bg, border, text) = if active {
            (ACCENT_NV_TINT, ACCENT_NV, TEXT_PRIMARY)
        } else {
            match status {
                button::Status::Hovered => (BG_HOVER, BORDER_STRONG, TEXT_PRIMARY),
                button::Status::Pressed => (BG_PRESSED, BORDER_STRONG, TEXT_PRIMARY),
                button::Status::Active => (BG_SURFACE, BORDER, TEXT_SECONDARY),
                button::Status::Disabled => (BG_SURFACE, BORDER, TEXT_MUTED),
            }
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: text,
            border: flat_border(border, 1.0, RADIUS_CONTROL),
            shadow: Shadow::default(),
        }
    }
}

pub fn primary_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let (bg, border, text) = match status {
        button::Status::Active => (ACCENT_NV, ACCENT_NV, BG_BACKDROP),
        button::Status::Hovered => (ACCENT_NV_HOVER, ACCENT_NV_HOVER, BG_BACKDROP),
        button::Status::Pressed => (ACCENT_NV_PRESSED, ACCENT_NV_PRESSED, BG_BACKDROP),
        button::Status::Disabled => (BG_PANEL, BORDER, TEXT_MUTED),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color: text,
        border: flat_border(border, 1.0, RADIUS_CONTROL),
        shadow: Shadow::default(),
    }
}

pub fn secondary_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let (bg, border, text) = match status {
        button::Status::Active => (BG_PANEL, BORDER, TEXT_PRIMARY),
        button::Status::Hovered => (BG_HOVER, BORDER_STRONG, TEXT_PRIMARY),
        button::Status::Pressed => (BG_PRESSED, BORDER_STRONG, TEXT_PRIMARY),
        button::Status::Disabled => (BG_SURFACE, BORDER, TEXT_MUTED),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color: text,
        border: flat_border(border, 1.0, RADIUS_CONTROL),
        shadow: Shadow::default(),
    }
}

pub fn danger_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let (bg, border, text) = match status {
        button::Status::Active => (SEMANTIC_ERR, SEMANTIC_ERR, BG_BACKDROP),
        button::Status::Hovered => (SEMANTIC_ERR_HOVER, SEMANTIC_ERR_HOVER, BG_BACKDROP),
        button::Status::Pressed => (BG_ERR_TINT, SEMANTIC_ERR, SEMANTIC_ERR),
        button::Status::Disabled => (BG_PANEL, BORDER, TEXT_MUTED),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color: text,
        border: flat_border(border, 1.0, RADIUS_CONTROL),
        shadow: Shadow::default(),
    }
}

pub fn warning_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let (bg, border, text) = match status {
        button::Status::Active | button::Status::Hovered => {
            (SEMANTIC_WARN, SEMANTIC_WARN, BG_BACKDROP)
        }
        button::Status::Pressed => (BG_WARN_TINT, SEMANTIC_WARN, SEMANTIC_WARN),
        button::Status::Disabled => (BG_PANEL, BORDER, TEXT_MUTED),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color: text,
        border: flat_border(border, 1.0, RADIUS_CONTROL),
        shadow: Shadow::default(),
    }
}

pub fn selectable_row_style(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (bg, border, text) = if selected {
            match status {
                button::Status::Pressed => (BG_PRESSED, ACCENT_NV_PRESSED, TEXT_PRIMARY),
                button::Status::Hovered => (ACCENT_NV_TINT, ACCENT_NV_HOVER, TEXT_PRIMARY),
                button::Status::Active => (ACCENT_NV_TINT, ACCENT_NV, TEXT_PRIMARY),
                button::Status::Disabled => (BG_SURFACE, BORDER, TEXT_MUTED),
            }
        } else {
            match status {
                button::Status::Hovered => (BG_HOVER, BORDER_STRONG, TEXT_PRIMARY),
                button::Status::Pressed => (BG_PRESSED, BORDER_STRONG, TEXT_PRIMARY),
                button::Status::Active => (BG_SURFACE, BORDER, TEXT_PRIMARY),
                button::Status::Disabled => (BG_SURFACE, BORDER, TEXT_MUTED),
            }
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color: text,
            border: flat_border(border, 1.0, RADIUS_COMPACT),
            shadow: Shadow::default(),
        }
    }
}

pub fn text_input_style(_theme: &Theme, status: text_input::Status) -> text_input::Style {
    let (bg, border_color, value_color) = match status {
        text_input::Status::Focused => (BG_SURFACE, ACCENT_NV, TEXT_PRIMARY),
        text_input::Status::Hovered => (BG_SURFACE, BORDER_STRONG, TEXT_PRIMARY),
        text_input::Status::Active => (BG_SURFACE, BORDER, TEXT_PRIMARY),
        text_input::Status::Disabled => (BG_APP, BORDER, TEXT_MUTED),
    };

    text_input::Style {
        background: Background::Color(bg),
        border: flat_border(border_color, 1.0, RADIUS_CONTROL),
        icon: TEXT_SECONDARY,
        placeholder: TEXT_MUTED,
        value: value_color,
        selection: ACCENT_NV_TINT,
    }
}

pub fn slider_style(_theme: &Theme, status: slider::Status) -> slider::Style {
    let handle_bg = match status {
        slider::Status::Active => ACCENT_NV,
        slider::Status::Hovered => ACCENT_NV_HOVER,
        slider::Status::Dragged => ACCENT_NV_PRESSED,
    };

    slider::Style {
        rail: slider::Rail {
            backgrounds: (Background::Color(ACCENT_NV), Background::Color(BORDER)),
            width: 4.0,
            border: flat_border(Color::TRANSPARENT, 0.0, 2.0),
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Rectangle {
                width: 13,
                border_radius: Radius::from(RADIUS_SLIDER_THUMB),
            },
            background: Background::Color(handle_bg),
            border_width: 1.0,
            border_color: BG_APP,
        },
    }
}

pub fn toggler_style(_theme: &Theme, status: toggler::Status) -> toggler::Style {
    let (bg, border, fg) = match status {
        toggler::Status::Active { is_toggled: true } => (ACCENT_NV, ACCENT_NV, BG_BACKDROP),
        toggler::Status::Active { is_toggled: false } => {
            (BG_SURFACE, BORDER_STRONG, TEXT_SECONDARY)
        }
        toggler::Status::Hovered { is_toggled: true } => {
            (ACCENT_NV_HOVER, ACCENT_NV_HOVER, BG_BACKDROP)
        }
        toggler::Status::Hovered { is_toggled: false } => (BG_HOVER, BORDER_STRONG, TEXT_PRIMARY),
        toggler::Status::Disabled => (BG_APP, BORDER, TEXT_MUTED),
    };
    toggler::Style {
        background: bg,
        background_border_width: 1.0,
        background_border_color: border,
        foreground: fg,
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
    }
}

pub fn pick_list_style(_theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let border_color = match status {
        pick_list::Status::Opened => ACCENT_NV,
        pick_list::Status::Hovered => BORDER_STRONG,
        pick_list::Status::Active => BORDER,
    };

    pick_list::Style {
        text_color: TEXT_PRIMARY,
        placeholder_color: TEXT_MUTED,
        handle_color: TEXT_SECONDARY,
        background: Background::Color(BG_SURFACE),
        border: flat_border(border_color, 1.0, RADIUS_CONTROL),
    }
}

pub fn pick_list_menu_style(_theme: &Theme) -> menu::Style {
    menu::Style {
        background: Background::Color(BG_PANEL),
        border: flat_border(BORDER_STRONG, 1.0, RADIUS_CONTROL),
        text_color: TEXT_PRIMARY,
        selected_text_color: BG_BACKDROP,
        selected_background: Background::Color(ACCENT_NV),
    }
}

pub fn checkbox_style(_theme: &Theme, status: checkbox::Status) -> checkbox::Style {
    let (bg, border, icon, text) = match status {
        checkbox::Status::Active { is_checked: true } => {
            (ACCENT_NV, ACCENT_NV, BG_BACKDROP, TEXT_PRIMARY)
        }
        checkbox::Status::Active { is_checked: false } => {
            (BG_SURFACE, BORDER_STRONG, BG_BACKDROP, TEXT_PRIMARY)
        }
        checkbox::Status::Hovered { is_checked: true } => {
            (ACCENT_NV_HOVER, ACCENT_NV_HOVER, BG_BACKDROP, TEXT_PRIMARY)
        }
        checkbox::Status::Hovered { is_checked: false } => {
            (BG_HOVER, ACCENT_NV, BG_BACKDROP, TEXT_PRIMARY)
        }
        checkbox::Status::Disabled { is_checked: true } => {
            (BORDER_STRONG, BORDER_STRONG, BG_SURFACE, TEXT_MUTED)
        }
        checkbox::Status::Disabled { is_checked: false } => {
            (BG_SURFACE, BORDER, BG_SURFACE, TEXT_MUTED)
        }
    };

    checkbox::Style {
        background: Background::Color(bg),
        icon_color: icon,
        border: flat_border(border, 1.0, RADIUS_COMPACT),
        text_color: Some(text),
    }
}

pub fn rule_style(_theme: &Theme) -> rule::Style {
    rule::Style {
        color: BORDER,
        width: 1,
        radius: Radius::from(0.0),
        fill_mode: rule::FillMode::Full,
    }
}

pub fn scrollable_style(_theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let (v_scroller_color, h_scroller_color) = match status {
        scrollable::Status::Active => (BORDER_STRONG, BORDER_STRONG),
        scrollable::Status::Hovered {
            is_horizontal_scrollbar_hovered,
            is_vertical_scrollbar_hovered,
        } => (
            if is_vertical_scrollbar_hovered {
                TEXT_SECONDARY
            } else {
                BORDER_STRONG
            },
            if is_horizontal_scrollbar_hovered {
                TEXT_SECONDARY
            } else {
                BORDER_STRONG
            },
        ),
        scrollable::Status::Dragged {
            is_horizontal_scrollbar_dragged,
            is_vertical_scrollbar_dragged,
        } => (
            if is_vertical_scrollbar_dragged {
                ACCENT_NV
            } else {
                BORDER_STRONG
            },
            if is_horizontal_scrollbar_dragged {
                ACCENT_NV
            } else {
                BORDER_STRONG
            },
        ),
    };

    let make_rail = |scroller_color: Color| scrollable::Rail {
        background: Some(Background::Color(BG_APP)),
        border: flat_border(Color::TRANSPARENT, 0.0, 0.0),
        scroller: scrollable::Scroller {
            color: scroller_color,
            border: flat_border(Color::TRANSPARENT, 0.0, RADIUS_COMPACT),
        },
    };

    scrollable::Style {
        container: container::Style {
            text_color: None,
            background: None,
            border: flat_border(Color::TRANSPARENT, 0.0, 0.0),
            shadow: Shadow::default(),
        },
        vertical_rail: make_rail(v_scroller_color),
        horizontal_rail: make_rail(h_scroller_color),
        gap: Some(Background::Color(BG_APP)),
    }
}
