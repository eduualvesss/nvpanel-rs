//! Design system flat dark-mode de alto contraste do `nvpanel-ui`.
//! Diretrizes obrigatorias: cantos retos (`border.radius = 0.0`), zero gradientes,
//! zero sombras, zero fundos branco puro (`#FFFFFF`) e contraste WCAG AA (>= 4.5:1).

use iced::overlay::menu;
use iced::theme::Palette;
use iced::widget::{button, checkbox, container, pick_list, rule, scrollable, slider, text_input};
use iced::{Background, Border, Color, Shadow, Theme};

// --- Tokens de espacamento (ritmo base 4px) ---
pub const SPACE_XS: f32 = 4.0;
pub const SPACE_SM: f32 = 8.0;
pub const SPACE_MD: f32 = 12.0;
pub const SPACE_LG: f32 = 16.0;
pub const SPACE_XL: f32 = 20.0;

// --- Tokens tipograficos ---
pub const TEXT_XS: f32 = 12.0;
pub const TEXT_SM: f32 = 13.0;
pub const TEXT_MD: f32 = 14.0;
pub const TEXT_SECTION: f32 = 15.0;
pub const TEXT_TITLE: f32 = 20.0;
pub const TEXT_PAGE: f32 = 22.0;

// --- Paleta flat dark-mode ---
pub const BG_MAIN: Color =
    Color::from_rgb(0x12 as f32 / 255.0, 0x14 as f32 / 255.0, 0x17 as f32 / 255.0);
pub const BG_SURFACE: Color =
    Color::from_rgb(0x18 as f32 / 255.0, 0x1B as f32 / 255.0, 0x20 as f32 / 255.0);
pub const BG_ELEVATED: Color =
    Color::from_rgb(0x20 as f32 / 255.0, 0x24 as f32 / 255.0, 0x2B as f32 / 255.0);
pub const BG_HOVER: Color =
    Color::from_rgb(0x28 as f32 / 255.0, 0x2E as f32 / 255.0, 0x38 as f32 / 255.0);
pub const BG_PRESSED: Color =
    Color::from_rgb(0x1B as f32 / 255.0, 0x1F as f32 / 255.0, 0x26 as f32 / 255.0);

pub const BORDER_SUBTLE: Color =
    Color::from_rgb(0x2E as f32 / 255.0, 0x35 as f32 / 255.0, 0x40 as f32 / 255.0);
pub const BORDER_STRONG: Color =
    Color::from_rgb(0x4A as f32 / 255.0, 0x55 as f32 / 255.0, 0x66 as f32 / 255.0);

pub const TEXT_PRIMARY: Color =
    Color::from_rgb(0xE6 as f32 / 255.0, 0xE9 as f32 / 255.0, 0xEF as f32 / 255.0);
pub const TEXT_SECONDARY: Color =
    Color::from_rgb(0x9D as f32 / 255.0, 0xA7 as f32 / 255.0, 0xB6 as f32 / 255.0);
pub const TEXT_MUTED: Color =
    Color::from_rgb(0x7D as f32 / 255.0, 0x87 as f32 / 255.0, 0x96 as f32 / 255.0);

pub const ACCENT_PRIMARY: Color =
    Color::from_rgb(0x5C as f32 / 255.0, 0xB8 as f32 / 255.0, 0x5C as f32 / 255.0);
pub const ACCENT_PRIMARY_HOVER: Color =
    Color::from_rgb(0x6B as f32 / 255.0, 0xC6 as f32 / 255.0, 0x6B as f32 / 255.0);
pub const ACCENT_PRIMARY_PRESSED: Color =
    Color::from_rgb(0x4D as f32 / 255.0, 0xA4 as f32 / 255.0, 0x4D as f32 / 255.0);

pub const ACCENT_WARNING: Color =
    Color::from_rgb(0xE0 as f32 / 255.0, 0xAC as f32 / 255.0, 0x48 as f32 / 255.0);
pub const ACCENT_WARNING_HOVER: Color =
    Color::from_rgb(0xE9 as f32 / 255.0, 0xBA as f32 / 255.0, 0x5E as f32 / 255.0);
pub const ACCENT_WARNING_PRESSED: Color =
    Color::from_rgb(0xC9 as f32 / 255.0, 0x96 as f32 / 255.0, 0x36 as f32 / 255.0);

pub const ACCENT_DANGER: Color =
    Color::from_rgb(0xE8 as f32 / 255.0, 0x64 as f32 / 255.0, 0x60 as f32 / 255.0);
pub const ACCENT_DANGER_HOVER: Color =
    Color::from_rgb(0xF0 as f32 / 255.0, 0x7A as f32 / 255.0, 0x76 as f32 / 255.0);
pub const ACCENT_DANGER_PRESSED: Color =
    Color::from_rgb(0xD6 as f32 / 255.0, 0x55 as f32 / 255.0, 0x51 as f32 / 255.0);

pub const BG_SUCCESS_TINT: Color =
    Color::from_rgb(0x16 as f32 / 255.0, 0x24 as f32 / 255.0, 0x19 as f32 / 255.0);
pub const BG_WARNING_TINT: Color =
    Color::from_rgb(0x26 as f32 / 255.0, 0x20 as f32 / 255.0, 0x14 as f32 / 255.0);
pub const BG_DANGER_TINT: Color =
    Color::from_rgb(0x27 as f32 / 255.0, 0x18 as f32 / 255.0, 0x19 as f32 / 255.0);

pub const PALETTE_BACKGROUNDS: [Color; 8] = [
    BG_MAIN,
    BG_SURFACE,
    BG_ELEVATED,
    BG_HOVER,
    BG_PRESSED,
    BG_SUCCESS_TINT,
    BG_WARNING_TINT,
    BG_DANGER_TINT,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    Success,
    Warning,
    Danger,
    Neutral,
}

pub fn flat_border(color: Color, width: f32) -> Border {
    Border {
        color,
        width,
        radius: 0.0.into(),
    }
}

pub fn app_theme() -> Theme {
    Theme::custom(
        String::from("nvpanel-dark"),
        Palette {
            background: BG_MAIN,
            text: TEXT_PRIMARY,
            primary: ACCENT_PRIMARY,
            success: ACCENT_PRIMARY,
            danger: ACCENT_DANGER,
        },
    )
}

pub fn main_canvas_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_MAIN)),
        border: flat_border(Color::TRANSPARENT, 0.0),
        shadow: Shadow::default(),
    }
}

pub fn sidebar_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_SURFACE)),
        border: flat_border(BORDER_SUBTLE, 1.0),
        shadow: Shadow::default(),
    }
}

pub fn panel_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_SURFACE)),
        border: flat_border(BORDER_SUBTLE, 1.0),
        shadow: Shadow::default(),
    }
}

pub fn elevated_card_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_ELEVATED)),
        border: flat_border(BORDER_SUBTLE, 1.0),
        shadow: Shadow::default(),
    }
}

pub fn inset_box_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_MAIN)),
        border: flat_border(BORDER_SUBTLE, 1.0),
        shadow: Shadow::default(),
    }
}

pub fn success_banner_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_SUCCESS_TINT)),
        border: flat_border(ACCENT_PRIMARY, 1.0),
        shadow: Shadow::default(),
    }
}

pub fn warning_banner_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_WARNING_TINT)),
        border: flat_border(ACCENT_WARNING, 1.0),
        shadow: Shadow::default(),
    }
}

pub fn error_banner_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_DANGER_TINT)),
        border: flat_border(ACCENT_DANGER, 1.0),
        shadow: Shadow::default(),
    }
}

pub fn info_banner_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_ELEVATED)),
        border: flat_border(BORDER_STRONG, 1.0),
        shadow: Shadow::default(),
    }
}

pub fn status_badge_style(tone: BadgeTone) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        let (bg, border, text) = match tone {
            BadgeTone::Success => (BG_SUCCESS_TINT, ACCENT_PRIMARY, ACCENT_PRIMARY),
            BadgeTone::Warning => (BG_WARNING_TINT, ACCENT_WARNING, ACCENT_WARNING),
            BadgeTone::Danger => (BG_DANGER_TINT, ACCENT_DANGER, ACCENT_DANGER),
            BadgeTone::Neutral => (BG_ELEVATED, BORDER_STRONG, TEXT_SECONDARY),
        };
        container::Style {
            text_color: Some(text),
            background: Some(Background::Color(bg)),
            border: flat_border(border, 1.0),
            shadow: Shadow::default(),
        }
    }
}

pub fn nav_button_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (bg, border_color, text_color) = if active {
            match status {
                button::Status::Pressed => (BG_PRESSED, ACCENT_PRIMARY_PRESSED, TEXT_PRIMARY),
                button::Status::Hovered => (BG_HOVER, ACCENT_PRIMARY_HOVER, TEXT_PRIMARY),
                button::Status::Active => (BG_ELEVATED, ACCENT_PRIMARY, TEXT_PRIMARY),
                button::Status::Disabled => (BG_SURFACE, BORDER_SUBTLE, TEXT_MUTED),
            }
        } else {
            match status {
                button::Status::Hovered => (BG_HOVER, BORDER_STRONG, TEXT_PRIMARY),
                button::Status::Pressed => (BG_PRESSED, BORDER_STRONG, TEXT_PRIMARY),
                button::Status::Active => (BG_SURFACE, Color::TRANSPARENT, TEXT_SECONDARY),
                button::Status::Disabled => (BG_SURFACE, Color::TRANSPARENT, TEXT_MUTED),
            }
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color,
            border: flat_border(border_color, 1.0),
            shadow: Shadow::default(),
        }
    }
}

pub fn primary_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let (bg, border, text) = match status {
        button::Status::Active => (ACCENT_PRIMARY, ACCENT_PRIMARY, BG_MAIN),
        button::Status::Hovered => (ACCENT_PRIMARY_HOVER, ACCENT_PRIMARY_HOVER, BG_MAIN),
        button::Status::Pressed => (ACCENT_PRIMARY_PRESSED, ACCENT_PRIMARY_PRESSED, BG_MAIN),
        button::Status::Disabled => (BG_ELEVATED, BORDER_SUBTLE, TEXT_MUTED),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color: text,
        border: flat_border(border, 1.0),
        shadow: Shadow::default(),
    }
}

pub fn secondary_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let (bg, border, text) = match status {
        button::Status::Active => (BG_ELEVATED, BORDER_SUBTLE, TEXT_PRIMARY),
        button::Status::Hovered => (BG_HOVER, BORDER_STRONG, TEXT_PRIMARY),
        button::Status::Pressed => (BG_PRESSED, BORDER_STRONG, TEXT_PRIMARY),
        button::Status::Disabled => (BG_SURFACE, BORDER_SUBTLE, TEXT_MUTED),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color: text,
        border: flat_border(border, 1.0),
        shadow: Shadow::default(),
    }
}

pub fn danger_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let (bg, border, text) = match status {
        button::Status::Active => (ACCENT_DANGER, ACCENT_DANGER, BG_MAIN),
        button::Status::Hovered => (ACCENT_DANGER_HOVER, ACCENT_DANGER_HOVER, BG_MAIN),
        button::Status::Pressed => (ACCENT_DANGER_PRESSED, ACCENT_DANGER_PRESSED, BG_MAIN),
        button::Status::Disabled => (BG_ELEVATED, BORDER_SUBTLE, TEXT_MUTED),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color: text,
        border: flat_border(border, 1.0),
        shadow: Shadow::default(),
    }
}

pub fn warning_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let (bg, border, text) = match status {
        button::Status::Active => (ACCENT_WARNING, ACCENT_WARNING, BG_MAIN),
        button::Status::Hovered => (ACCENT_WARNING_HOVER, ACCENT_WARNING_HOVER, BG_MAIN),
        button::Status::Pressed => (ACCENT_WARNING_PRESSED, ACCENT_WARNING_PRESSED, BG_MAIN),
        button::Status::Disabled => (BG_ELEVATED, BORDER_SUBTLE, TEXT_MUTED),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color: text,
        border: flat_border(border, 1.0),
        shadow: Shadow::default(),
    }
}

pub fn selectable_row_style(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (bg, border, text) = if selected {
            match status {
                button::Status::Pressed => (BG_PRESSED, ACCENT_PRIMARY_PRESSED, TEXT_PRIMARY),
                button::Status::Hovered => (BG_SUCCESS_TINT, ACCENT_PRIMARY_HOVER, TEXT_PRIMARY),
                button::Status::Active => (BG_SUCCESS_TINT, ACCENT_PRIMARY, TEXT_PRIMARY),
                button::Status::Disabled => (BG_SURFACE, BORDER_SUBTLE, TEXT_MUTED),
            }
        } else {
            match status {
                button::Status::Hovered => (BG_HOVER, BORDER_STRONG, TEXT_PRIMARY),
                button::Status::Pressed => (BG_PRESSED, BORDER_STRONG, TEXT_PRIMARY),
                button::Status::Active => (BG_ELEVATED, BORDER_SUBTLE, TEXT_PRIMARY),
                button::Status::Disabled => (BG_SURFACE, BORDER_SUBTLE, TEXT_MUTED),
            }
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color: text,
            border: flat_border(border, 1.0),
            shadow: Shadow::default(),
        }
    }
}

pub fn text_input_style(_theme: &Theme, status: text_input::Status) -> text_input::Style {
    let (bg, border_color, value_color) = match status {
        text_input::Status::Focused => (BG_ELEVATED, ACCENT_PRIMARY, TEXT_PRIMARY),
        text_input::Status::Hovered => (BG_ELEVATED, BORDER_STRONG, TEXT_PRIMARY),
        text_input::Status::Active => (BG_ELEVATED, BORDER_SUBTLE, TEXT_PRIMARY),
        text_input::Status::Disabled => (BG_SURFACE, BORDER_SUBTLE, TEXT_MUTED),
    };

    text_input::Style {
        background: Background::Color(bg),
        border: flat_border(border_color, 1.0),
        icon: TEXT_SECONDARY,
        placeholder: TEXT_MUTED,
        value: value_color,
        selection: ACCENT_PRIMARY,
    }
}

pub fn slider_style(_theme: &Theme, status: slider::Status) -> slider::Style {
    let handle_bg = match status {
        slider::Status::Active => ACCENT_PRIMARY,
        slider::Status::Hovered => ACCENT_PRIMARY_HOVER,
        slider::Status::Dragged => ACCENT_PRIMARY_PRESSED,
    };

    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(ACCENT_PRIMARY),
                Background::Color(BORDER_SUBTLE),
            ),
            width: 4.0,
            border: flat_border(Color::TRANSPARENT, 0.0),
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Rectangle {
                width: 12,
                border_radius: 0.0.into(),
            },
            background: Background::Color(handle_bg),
            border_width: 1.0,
            border_color: BG_MAIN,
        },
    }
}

pub fn pick_list_style(_theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let border_color = match status {
        pick_list::Status::Opened => ACCENT_PRIMARY,
        pick_list::Status::Hovered => BORDER_STRONG,
        pick_list::Status::Active => BORDER_SUBTLE,
    };

    pick_list::Style {
        text_color: TEXT_PRIMARY,
        placeholder_color: TEXT_MUTED,
        handle_color: TEXT_SECONDARY,
        background: Background::Color(BG_ELEVATED),
        border: flat_border(border_color, 1.0),
    }
}

pub fn pick_list_menu_style(_theme: &Theme) -> menu::Style {
    menu::Style {
        background: Background::Color(BG_SURFACE),
        border: flat_border(BORDER_STRONG, 1.0),
        text_color: TEXT_PRIMARY,
        selected_text_color: BG_MAIN,
        selected_background: Background::Color(ACCENT_PRIMARY),
    }
}

pub fn checkbox_style(_theme: &Theme, status: checkbox::Status) -> checkbox::Style {
    let (bg, border, icon, text) = match status {
        checkbox::Status::Active { is_checked: true } => {
            (ACCENT_PRIMARY, ACCENT_PRIMARY, BG_MAIN, TEXT_PRIMARY)
        }
        checkbox::Status::Active { is_checked: false } => {
            (BG_ELEVATED, BORDER_SUBTLE, BG_MAIN, TEXT_PRIMARY)
        }
        checkbox::Status::Hovered { is_checked: true } => (
            ACCENT_PRIMARY_HOVER,
            ACCENT_PRIMARY_HOVER,
            BG_MAIN,
            TEXT_PRIMARY,
        ),
        checkbox::Status::Hovered { is_checked: false } => {
            (BG_HOVER, ACCENT_PRIMARY, BG_MAIN, TEXT_PRIMARY)
        }
        checkbox::Status::Disabled { is_checked: true } => {
            (BORDER_STRONG, BORDER_STRONG, BG_SURFACE, TEXT_MUTED)
        }
        checkbox::Status::Disabled { is_checked: false } => {
            (BG_SURFACE, BORDER_SUBTLE, BG_SURFACE, TEXT_MUTED)
        }
    };

    checkbox::Style {
        background: Background::Color(bg),
        icon_color: icon,
        border: flat_border(border, 1.0),
        text_color: Some(text),
    }
}

pub fn rule_style(_theme: &Theme) -> rule::Style {
    rule::Style {
        color: BORDER_SUBTLE,
        width: 1,
        radius: 0.0.into(),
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
                ACCENT_PRIMARY
            } else {
                BORDER_STRONG
            },
            if is_horizontal_scrollbar_dragged {
                ACCENT_PRIMARY
            } else {
                BORDER_STRONG
            },
        ),
    };

    let make_rail = |scroller_color: Color| scrollable::Rail {
        background: Some(Background::Color(BG_SURFACE)),
        border: flat_border(BORDER_SUBTLE, 1.0),
        scroller: scrollable::Scroller {
            color: scroller_color,
            border: flat_border(Color::TRANSPARENT, 0.0),
        },
    };

    scrollable::Style {
        container: container::Style {
            text_color: None,
            background: None,
            border: flat_border(Color::TRANSPARENT, 0.0),
            shadow: Shadow::default(),
        },
        vertical_rail: make_rail(v_scroller_color),
        horizontal_rail: make_rail(h_scroller_color),
        gap: Some(Background::Color(BG_SURFACE)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::border::Radius;

    fn assert_zero_radius(radius: Radius) {
        assert_eq!(radius.top_left, 0.0);
        assert_eq!(radius.top_right, 0.0);
        assert_eq!(radius.bottom_right, 0.0);
        assert_eq!(radius.bottom_left, 0.0);
    }

    fn assert_zero_shadow(shadow: Shadow, label: &str) {
        assert_eq!(shadow.blur_radius, 0.0, "sombra proibida em '{label}'");
        assert_eq!(shadow.offset.x, 0.0, "offset.x de sombra proibido em '{label}'");
        assert_eq!(shadow.offset.y, 0.0, "offset.y de sombra proibido em '{label}'");
        assert_eq!(shadow.color.a, 0.0, "alpha de sombra proibido em '{label}'");
    }

    fn assert_not_pure_white(color: Color, label: &str) {
        let is_pure_white = color.r >= 0.99 && color.g >= 0.99 && color.b >= 0.99;
        assert!(
            !is_pure_white,
            "cor '{label}' nao pode ser branco puro: {color:?}"
        );
    }

    fn assert_bg_flat_and_not_pure_white(bg: Option<Background>, label: &str) {
        match bg {
            Some(Background::Color(color)) => assert_not_pure_white(color, label),
            Some(Background::Gradient(_)) => {
                panic!("gradiente proibido em '{label}'");
            }
            None => {}
        }
    }

    fn assert_bg_not_pure_white(bg: Option<Background>, label: &str) {
        assert_bg_flat_and_not_pure_white(bg, label);
    }

    fn relative_luminance(color: Color) -> f64 {
        let channel = |c: f32| -> f64 {
            let v = f64::from(c);
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
    }

    fn contrast_ratio(fg: Color, bg: Color) -> f64 {
        let l1 = relative_luminance(fg);
        let l2 = relative_luminance(bg);
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn all_styles_enforce_square_corners_zero_shadow_and_non_white_colors_across_all_states() {
        let theme = app_theme();

        for (label, style) in [
            ("main_canvas", main_canvas_style(&theme)),
            ("sidebar", sidebar_style(&theme)),
            ("panel", panel_style(&theme)),
            ("elevated_card", elevated_card_style(&theme)),
            ("inset_box", inset_box_style(&theme)),
            ("success_banner", success_banner_style(&theme)),
            ("warning_banner", warning_banner_style(&theme)),
            ("error_banner", error_banner_style(&theme)),
            ("info_banner", info_banner_style(&theme)),
            ("badge_success", status_badge_style(BadgeTone::Success)(&theme)),
            ("badge_warning", status_badge_style(BadgeTone::Warning)(&theme)),
            ("badge_danger", status_badge_style(BadgeTone::Danger)(&theme)),
            ("badge_neutral", status_badge_style(BadgeTone::Neutral)(&theme)),
        ] {
            assert_zero_radius(style.border.radius);
            assert_zero_shadow(style.shadow, label);
            assert_bg_not_pure_white(style.background, label);
            assert_not_pure_white(style.border.color, label);
        }

        for status in [
            button::Status::Active,
            button::Status::Hovered,
            button::Status::Pressed,
            button::Status::Disabled,
        ] {
            for (label, style) in [
                ("nav_active", nav_button_style(true)(&theme, status)),
                ("nav_inactive", nav_button_style(false)(&theme, status)),
                ("primary", primary_button_style(&theme, status)),
                ("secondary", secondary_button_style(&theme, status)),
                ("danger", danger_button_style(&theme, status)),
                ("warning", warning_button_style(&theme, status)),
                ("row_selected", selectable_row_style(true)(&theme, status)),
                ("row_unselected", selectable_row_style(false)(&theme, status)),
            ] {
                assert_zero_radius(style.border.radius);
                assert_zero_shadow(style.shadow, label);
                assert_bg_not_pure_white(style.background, label);
                assert_not_pure_white(style.border.color, label);
            }
        }

        for status in [
            text_input::Status::Active,
            text_input::Status::Hovered,
            text_input::Status::Focused,
            text_input::Status::Disabled,
        ] {
            let s = text_input_style(&theme, status);
            assert_zero_radius(s.border.radius);
            assert_bg_not_pure_white(Some(s.background), "text_input.bg");
            assert_not_pure_white(s.border.color, "text_input.border");
            assert_not_pure_white(s.selection, "text_input.selection");
        }

        for status in [
            slider::Status::Active,
            slider::Status::Hovered,
            slider::Status::Dragged,
        ] {
            let s = slider_style(&theme, status);
            assert_zero_radius(s.rail.border.radius);
            assert_bg_not_pure_white(Some(s.rail.backgrounds.0), "slider.rail.0");
            assert_bg_not_pure_white(Some(s.rail.backgrounds.1), "slider.rail.1");
            assert_bg_not_pure_white(Some(s.handle.background), "slider.handle");
            assert_not_pure_white(s.handle.border_color, "slider.handle.border");
            match s.handle.shape {
                slider::HandleShape::Rectangle { border_radius, .. } => {
                    assert_zero_radius(border_radius);
                }
                slider::HandleShape::Circle { .. } => {
                    panic!("handle de slider deve ser retangular com cantos retos");
                }
            }
        }

        for status in [
            pick_list::Status::Active,
            pick_list::Status::Hovered,
            pick_list::Status::Opened,
        ] {
            let s = pick_list_style(&theme, status);
            assert_zero_radius(s.border.radius);
            assert_bg_not_pure_white(Some(s.background), "pick_list.bg");
            assert_not_pure_white(s.border.color, "pick_list.border");
        }

        let menu_s = pick_list_menu_style(&theme);
        assert_zero_radius(menu_s.border.radius);
        assert_bg_not_pure_white(Some(menu_s.background), "pick_list_menu.bg");
        assert_bg_not_pure_white(Some(menu_s.selected_background), "pick_list_menu.selected");
        assert_not_pure_white(menu_s.border.color, "pick_list_menu.border");

        for status in [
            checkbox::Status::Active { is_checked: false },
            checkbox::Status::Active { is_checked: true },
            checkbox::Status::Hovered { is_checked: false },
            checkbox::Status::Hovered { is_checked: true },
            checkbox::Status::Disabled { is_checked: false },
            checkbox::Status::Disabled { is_checked: true },
        ] {
            let s = checkbox_style(&theme, status);
            assert_zero_radius(s.border.radius);
            assert_bg_not_pure_white(Some(s.background), "checkbox.bg");
            assert_not_pure_white(s.border.color, "checkbox.border");
        }

        for status in [
            scrollable::Status::Active,
            scrollable::Status::Hovered {
                is_horizontal_scrollbar_hovered: false,
                is_vertical_scrollbar_hovered: true,
            },
            scrollable::Status::Hovered {
                is_horizontal_scrollbar_hovered: true,
                is_vertical_scrollbar_hovered: false,
            },
            scrollable::Status::Dragged {
                is_horizontal_scrollbar_dragged: false,
                is_vertical_scrollbar_dragged: true,
            },
            scrollable::Status::Dragged {
                is_horizontal_scrollbar_dragged: true,
                is_vertical_scrollbar_dragged: false,
            },
        ] {
            let s = scrollable_style(&theme, status);
            assert_zero_radius(s.container.border.radius);
            assert_zero_shadow(s.container.shadow, "scrollable.container");
            assert_zero_radius(s.vertical_rail.border.radius);
            assert_zero_radius(s.vertical_rail.scroller.border.radius);
            assert_zero_radius(s.horizontal_rail.border.radius);
            assert_zero_radius(s.horizontal_rail.scroller.border.radius);
            assert_bg_not_pure_white(s.vertical_rail.background, "scrollable.v_rail");
            assert_bg_not_pure_white(s.horizontal_rail.background, "scrollable.h_rail");
            assert_bg_not_pure_white(s.gap, "scrollable.gap");
            assert_not_pure_white(s.vertical_rail.scroller.color, "scrollable.v_scroller");
            assert_not_pure_white(s.horizontal_rail.scroller.color, "scrollable.h_scroller");
        }

        let r = rule_style(&theme);
        assert_zero_radius(r.radius);
        assert_not_pure_white(r.color, "rule.color");
    }

    #[test]
    fn palette_backgrounds_never_use_pure_white() {
        for color in PALETTE_BACKGROUNDS {
            assert_not_pure_white(color, "PALETTE_BACKGROUNDS");
        }
    }

    #[test]
    fn wcag_aa_contrast_ratios_pass_across_all_semantic_pairs() {
        let pairs = [
            ("TEXT_PRIMARY/BG_MAIN", TEXT_PRIMARY, BG_MAIN),
            ("TEXT_PRIMARY/BG_SURFACE", TEXT_PRIMARY, BG_SURFACE),
            ("TEXT_PRIMARY/BG_ELEVATED", TEXT_PRIMARY, BG_ELEVATED),
            ("TEXT_PRIMARY/BG_HOVER", TEXT_PRIMARY, BG_HOVER),
            ("TEXT_PRIMARY/BG_PRESSED", TEXT_PRIMARY, BG_PRESSED),
            ("TEXT_PRIMARY/BG_SUCCESS_TINT", TEXT_PRIMARY, BG_SUCCESS_TINT),
            ("TEXT_PRIMARY/BG_WARNING_TINT", TEXT_PRIMARY, BG_WARNING_TINT),
            ("TEXT_PRIMARY/BG_DANGER_TINT", TEXT_PRIMARY, BG_DANGER_TINT),
            ("TEXT_SECONDARY/BG_MAIN", TEXT_SECONDARY, BG_MAIN),
            ("TEXT_SECONDARY/BG_SURFACE", TEXT_SECONDARY, BG_SURFACE),
            ("TEXT_SECONDARY/BG_ELEVATED", TEXT_SECONDARY, BG_ELEVATED),
            ("TEXT_SECONDARY/BG_HOVER", TEXT_SECONDARY, BG_HOVER),
            ("TEXT_SECONDARY/BG_PRESSED", TEXT_SECONDARY, BG_PRESSED),
            ("TEXT_SECONDARY/BG_SUCCESS_TINT", TEXT_SECONDARY, BG_SUCCESS_TINT),
            ("TEXT_SECONDARY/BG_WARNING_TINT", TEXT_SECONDARY, BG_WARNING_TINT),
            ("TEXT_SECONDARY/BG_DANGER_TINT", TEXT_SECONDARY, BG_DANGER_TINT),
            ("BG_MAIN/ACCENT_PRIMARY", BG_MAIN, ACCENT_PRIMARY),
            ("BG_MAIN/ACCENT_PRIMARY_HOVER", BG_MAIN, ACCENT_PRIMARY_HOVER),
            ("BG_MAIN/ACCENT_PRIMARY_PRESSED", BG_MAIN, ACCENT_PRIMARY_PRESSED),
            ("BG_MAIN/ACCENT_WARNING", BG_MAIN, ACCENT_WARNING),
            ("BG_MAIN/ACCENT_WARNING_HOVER", BG_MAIN, ACCENT_WARNING_HOVER),
            ("BG_MAIN/ACCENT_WARNING_PRESSED", BG_MAIN, ACCENT_WARNING_PRESSED),
            ("BG_MAIN/ACCENT_DANGER", BG_MAIN, ACCENT_DANGER),
            ("BG_MAIN/ACCENT_DANGER_HOVER", BG_MAIN, ACCENT_DANGER_HOVER),
            ("BG_MAIN/ACCENT_DANGER_PRESSED", BG_MAIN, ACCENT_DANGER_PRESSED),
            ("ACCENT_PRIMARY/BG_MAIN", ACCENT_PRIMARY, BG_MAIN),
            ("ACCENT_PRIMARY/BG_SURFACE", ACCENT_PRIMARY, BG_SURFACE),
            ("ACCENT_PRIMARY/BG_SUCCESS_TINT", ACCENT_PRIMARY, BG_SUCCESS_TINT),
            ("ACCENT_WARNING/BG_MAIN", ACCENT_WARNING, BG_MAIN),
            ("ACCENT_WARNING/BG_SURFACE", ACCENT_WARNING, BG_SURFACE),
            ("ACCENT_WARNING/BG_WARNING_TINT", ACCENT_WARNING, BG_WARNING_TINT),
            ("ACCENT_DANGER/BG_MAIN", ACCENT_DANGER, BG_MAIN),
            ("ACCENT_DANGER/BG_SURFACE", ACCENT_DANGER, BG_SURFACE),
            ("ACCENT_DANGER/BG_DANGER_TINT", ACCENT_DANGER, BG_DANGER_TINT),
        ];

        for (label, fg, bg) in pairs {
            let ratio = contrast_ratio(fg, bg);
            assert!(
                ratio >= 4.5,
                "contraste WCAG AA insuficiente para '{label}': {ratio:.2}:1 (< 4.5:1)"
            );
        }
    }
}
