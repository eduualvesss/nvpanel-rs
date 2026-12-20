//! Estilos flat de containers, banners, badges, modais e superficies.

use crate::theme::tokens::*;
use iced::border::Radius;
use iced::widget::container;
use iced::{Background, Border, Color, Shadow, Theme};

pub fn app_bg_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_APP)),
        border: flat_border(Color::TRANSPARENT, 0.0, 0.0),
        shadow: Shadow::default(),
    }
}

pub fn surface_bar_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_SURFACE)),
        border: flat_border(Color::TRANSPARENT, 0.0, 0.0),
        shadow: Shadow::default(),
    }
}

pub fn sidebar_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_SURFACE)),
        border: flat_border(Color::TRANSPARENT, 0.0, 0.0),
        shadow: Shadow::default(),
    }
}

pub fn hairline_v_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: None,
        background: Some(Background::Color(BORDER)),
        border: flat_border(Color::TRANSPARENT, 0.0, 0.0),
        shadow: Shadow::default(),
    }
}

pub fn hairline_h_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: None,
        background: Some(Background::Color(BORDER)),
        border: flat_border(Color::TRANSPARENT, 0.0, 0.0),
        shadow: Shadow::default(),
    }
}

pub fn card_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_PANEL)),
        border: flat_border(BORDER, 1.0, RADIUS_CARD),
        shadow: Shadow::default(),
    }
}

pub fn card_header_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_SURFACE)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius {
                top_left: RADIUS_CARD,
                top_right: RADIUS_CARD,
                bottom_right: 0.0,
                bottom_left: 0.0,
            },
        },
        shadow: Shadow::default(),
    }
}

pub fn inset_surface_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_SURFACE)),
        border: flat_border(BORDER, 1.0, RADIUS_COMPACT),
        shadow: Shadow::default(),
    }
}

pub fn canvas_frame_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_APP)),
        border: flat_border(BORDER, 1.0, RADIUS_COMPACT),
        shadow: Shadow::default(),
    }
}

pub fn nv_accent_bar_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: None,
        background: Some(Background::Color(ACCENT_NV)),
        border: flat_border(Color::TRANSPARENT, 0.0, 0.0),
        shadow: Shadow::default(),
    }
}

pub fn monitor_card_style(active: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(if active {
            BG_PANEL
        } else {
            BG_SURFACE
        })),
        border: flat_border(
            if active { ACCENT_NV } else { BORDER },
            if active { 2.0 } else { 1.0 },
            RADIUS_CARD,
        ),
        shadow: Shadow::default(),
    }
}

pub fn warning_banner_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_WARN_TINT)),
        border: flat_border(SEMANTIC_WARN, 1.0, RADIUS_CARD),
        shadow: Shadow::default(),
    }
}

pub fn error_banner_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_ERR_TINT)),
        border: flat_border(SEMANTIC_ERR, 1.0, RADIUS_CARD),
        shadow: Shadow::default(),
    }
}

pub fn info_banner_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_SURFACE)),
        border: flat_border(BORDER_STRONG, 1.0, RADIUS_CARD),
        shadow: Shadow::default(),
    }
}

pub fn ok_banner_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_OK_TINT)),
        border: flat_border(SEMANTIC_OK, 1.0, RADIUS_CARD),
        shadow: Shadow::default(),
    }
}

pub fn toast_style(border_color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_PANEL)),
        border: flat_border(border_color, 1.0, RADIUS_CARD),
        shadow: Shadow::default(),
    }
}

pub fn modal_card_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_PANEL)),
        border: flat_border(BORDER_STRONG, 1.0, RADIUS_CARD),
        shadow: Shadow::default(),
    }
}

pub fn dropdown_panel_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT_PRIMARY),
        background: Some(Background::Color(BG_PANEL)),
        border: flat_border(BORDER_STRONG, 1.0, RADIUS_CONTROL),
        shadow: Shadow::default(),
    }
}

pub fn scrim_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: None,
        background: Some(Background::Color(MODAL_SCRIM)),
        border: flat_border(Color::TRANSPARENT, 0.0, 0.0),
        shadow: Shadow::default(),
    }
}

pub fn status_badge_style(tone: BadgeTone) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        let (bg, border, text) = match tone {
            BadgeTone::Success => (BG_OK_TINT, SEMANTIC_OK, SEMANTIC_OK),
            BadgeTone::Warning => (BG_WARN_TINT, SEMANTIC_WARN, SEMANTIC_WARN),
            BadgeTone::Danger => (BG_ERR_TINT, SEMANTIC_ERR, SEMANTIC_ERR),
            BadgeTone::Accent => (ACCENT_NV_TINT, ACCENT_NV, ACCENT_NV),
            BadgeTone::Neutral => (BG_SURFACE, BORDER, TEXT_SECONDARY),
        };
        container::Style {
            text_color: Some(text),
            background: Some(Background::Color(bg)),
            border: flat_border(border, 1.0, RADIUS_COMPACT),
            shadow: Shadow::default(),
        }
    }
}

pub fn dot_style(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        text_color: None,
        background: Some(Background::Color(color)),
        border: flat_border(Color::TRANSPARENT, 0.0, RADIUS_COMPACT),
        shadow: Shadow::default(),
    }
}
