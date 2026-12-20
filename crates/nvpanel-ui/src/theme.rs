//! Design system flat dark-mode do `nvpanel-ui` alinhado ao Prototipo Oficial.
//! Regras: zero sombras projetadas, zero gradientes na interface, zero branco puro,
//! raios controlados oficiais (`4/5/6/9/10px`, thumb `3px`), tipografia `Inter` +
//! `JetBrains Mono` e contraste WCAG AA (>= 4.5:1) em todos os pares semanticos.

use iced::border::Radius;
use iced::font::{Family, Weight};
use iced::overlay::menu;
use iced::theme::Palette;
use iced::widget::{
    button, checkbox, container, pick_list, rule, scrollable, slider, text_input, toggler,
};
use iced::{Background, Border, Color, Font, Shadow, Theme};
use std::path::Path;
use std::sync::OnceLock;

// --- Espacamento (ritmo base 4px) ---
pub const SPACE_XS: f32 = 4.0;
pub const SPACE_SM: f32 = 8.0;
pub const SPACE_MD: f32 = 12.0;
pub const SPACE_LG: f32 = 16.0;
pub const SPACE_XL: f32 = 20.0;

// --- Dimensoes estruturais do Shell de 5 Zonas ---
pub const HEADER_HEIGHT: f32 = 38.0;
pub const UTILITY_BAR_HEIGHT: f32 = 34.0;
pub const SIDEBAR_WIDTH: f32 = 255.0;
pub const FOOTER_HEIGHT: f32 = 48.0;
pub const CONTENT_MAX_WIDTH: f32 = 960.0;

// --- Raios controlados oficiais do Prototipo ---
pub const RADIUS_WINDOW: f32 = 10.0;
pub const RADIUS_CARD: f32 = 6.0;
pub const RADIUS_CONTROL: f32 = 5.0;
pub const RADIUS_COMPACT: f32 = 4.0;
pub const RADIUS_PILL: f32 = 9.0;
pub const RADIUS_SLIDER_THUMB: f32 = 3.0;

// --- Escala tipografica oficial ---
pub const TEXT_KPI: f32 = 20.0;
pub const TEXT_PAGE: f32 = 16.0;
pub const TEXT_APP_TITLE: f32 = 13.0;
pub const TEXT_BODY: f32 = 12.0;
pub const TEXT_LABEL: f32 = 11.0;
pub const TEXT_MICRO: f32 = 10.0;

// --- Paleta oficial exata (Hex) ---
pub const BG_BACKDROP: Color = Color::from_rgb(0x0B as f32 / 255.0, 0x0D as f32 / 255.0, 0x10 as f32 / 255.0);
pub const BG_APP: Color = Color::from_rgb(0x12 as f32 / 255.0, 0x14 as f32 / 255.0, 0x17 as f32 / 255.0);
pub const BG_SURFACE: Color = Color::from_rgb(0x17 as f32 / 255.0, 0x1A as f32 / 255.0, 0x1F as f32 / 255.0);
pub const BG_PANEL: Color = Color::from_rgb(0x1D as f32 / 255.0, 0x21 as f32 / 255.0, 0x28 as f32 / 255.0);
pub const BG_HOVER: Color = Color::from_rgb(0x24 as f32 / 255.0, 0x29 as f32 / 255.0, 0x33 as f32 / 255.0);
pub const BG_PRESSED: Color = Color::from_rgb(0x19 as f32 / 255.0, 0x1D as f32 / 255.0, 0x24 as f32 / 255.0);

pub const BORDER: Color = Color::from_rgb(0x2A as f32 / 255.0, 0x30 as f32 / 255.0, 0x3A as f32 / 255.0);
pub const BORDER_STRONG: Color = Color::from_rgb(0x3B as f32 / 255.0, 0x44 as f32 / 255.0, 0x52 as f32 / 255.0);
pub const CHART_GRID: Color = Color::from_rgb(0x22 as f32 / 255.0, 0x27 as f32 / 255.0, 0x30 as f32 / 255.0);
pub const CHART_REF_LINE: Color = Color::from_rgb(0x3B as f32 / 255.0, 0x44 as f32 / 255.0, 0x52 as f32 / 255.0);

pub const ACCENT_NV: Color = Color::from_rgb(0x76 as f32 / 255.0, 0xB9 as f32 / 255.0, 0x00 as f32 / 255.0);
pub const ACCENT_NV_HOVER: Color = Color::from_rgb(0x84 as f32 / 255.0, 0xCC as f32 / 255.0, 0x08 as f32 / 255.0);
pub const ACCENT_NV_PRESSED: Color = Color::from_rgb(0x65 as f32 / 255.0, 0x9E as f32 / 255.0, 0x00 as f32 / 255.0);
pub const ACCENT_NV_TINT: Color = Color::from_rgba(0x76 as f32 / 255.0, 0xB9 as f32 / 255.0, 0.0, 0.14);
pub const ACCENT_NV_FILL: Color = Color::from_rgba(0x76 as f32 / 255.0, 0xB9 as f32 / 255.0, 0.0, 0.12);

pub const TEXT_PRIMARY: Color = Color::from_rgb(0xE8 as f32 / 255.0, 0xED as f32 / 255.0, 0xF2 as f32 / 255.0);
pub const TEXT_SECONDARY: Color = Color::from_rgb(0x98 as f32 / 255.0, 0xA2 as f32 / 255.0, 0xB3 as f32 / 255.0);
pub const TEXT_MUTED: Color = Color::from_rgb(0x66 as f32 / 255.0, 0x70 as f32 / 255.0, 0x85 as f32 / 255.0);

pub const SEMANTIC_OK: Color = Color::from_rgb(0x3E as f32 / 255.0, 0xCF as f32 / 255.0, 0x8E as f32 / 255.0);
pub const SEMANTIC_WARN: Color = Color::from_rgb(0xF5 as f32 / 255.0, 0x9E as f32 / 255.0, 0x0B as f32 / 255.0);
pub const SEMANTIC_ERR: Color = Color::from_rgb(0xEF as f32 / 255.0, 0x44 as f32 / 255.0, 0x44 as f32 / 255.0);
pub const SEMANTIC_ERR_HOVER: Color = Color::from_rgb(0xF8 as f32 / 255.0, 0x5B as f32 / 255.0, 0x5B as f32 / 255.0);

pub const BG_OK_TINT: Color = Color::from_rgb(0x14 as f32 / 255.0, 0x26 as f32 / 255.0, 0x1E as f32 / 255.0);
pub const BG_WARN_TINT: Color = Color::from_rgb(0x28 as f32 / 255.0, 0x20 as f32 / 255.0, 0x12 as f32 / 255.0);
pub const BG_ERR_TINT: Color = Color::from_rgb(0x29 as f32 / 255.0, 0x16 as f32 / 255.0, 0x18 as f32 / 255.0);
pub const MODAL_SCRIM: Color = Color::from_rgba(0x0B as f32 / 255.0, 0x0D as f32 / 255.0, 0x10 as f32 / 255.0, 0.72);

pub const CHART_TEMP: Color = Color::from_rgb(0xF5 as f32 / 255.0, 0x9E as f32 / 255.0, 0x0B as f32 / 255.0);
pub const CHART_VRAM: Color = Color::from_rgb(0x3E as f32 / 255.0, 0xCF as f32 / 255.0, 0x8E as f32 / 255.0);
pub const CHART_POWER: Color = Color::from_rgb(0x60 as f32 / 255.0, 0xA5 as f32 / 255.0, 0xFA as f32 / 255.0);

pub const PALETTE_BACKGROUNDS: [Color; 9] = [
    BG_BACKDROP,
    BG_APP,
    BG_SURFACE,
    BG_PANEL,
    BG_HOVER,
    BG_PRESSED,
    BG_OK_TINT,
    BG_WARN_TINT,
    BG_ERR_TINT,
];

// --- Carregamento deterministico de fontes (`Inter` + `JetBrains Mono`) ---
static UI_FONT_FAMILY: OnceLock<Option<&'static str>> = OnceLock::new();
static MONO_FONT_FAMILY: OnceLock<Option<&'static str>> = OnceLock::new();

/// Carrega bytes de `Inter` e `JetBrains Mono` a partir do sistema (sem inflar
/// o binario com fontes embutidas) e define os nomes de familia ativos.
pub fn load_system_fonts() -> Vec<Vec<u8>> {
    let mut buffers = Vec::new();

    if UI_FONT_FAMILY.get().is_none() {
        let ui_candidates: &[(&[&str], &'static str)] = &[
            (&["/usr/share/fonts/inter/InterVariable.ttf"], "Inter Variable"),
            (&["/usr/share/fonts/inter/Inter.ttc"], "Inter"),
        ];
        let mut chosen = None;
        for (paths, family) in ui_candidates {
            let mut loaded_any = false;
            for p in *paths {
                if Path::new(p).is_file() {
                    if let Ok(bytes) = std::fs::read(p) {
                        buffers.push(bytes);
                        loaded_any = true;
                    }
                }
            }
            if loaded_any {
                chosen = Some(*family);
                break;
            }
        }
        let _ = UI_FONT_FAMILY.set(chosen);
    }

    if MONO_FONT_FAMILY.get().is_none() {
        let mono_candidates: &[(&[&str], &'static str)] = &[
            (
                &[
                    "/usr/share/fonts/TTF/JetBrainsMono-Regular.ttf",
                    "/usr/share/fonts/TTF/JetBrainsMono-Medium.ttf",
                    "/usr/share/fonts/TTF/JetBrainsMono-SemiBold.ttf",
                ],
                "JetBrains Mono",
            ),
            (
                &[
                    "/usr/share/fonts/TTF/JetBrainsMonoNerdFontMono-Regular.ttf",
                    "/usr/share/fonts/TTF/JetBrainsMonoNerdFontMono-Medium.ttf",
                    "/usr/share/fonts/TTF/JetBrainsMonoNerdFontMono-SemiBold.ttf",
                ],
                "JetBrainsMono Nerd Font Mono",
            ),
        ];
        let mut chosen = None;
        for (paths, family) in mono_candidates {
            let mut loaded_any = false;
            for p in *paths {
                if Path::new(p).is_file() {
                    if let Ok(bytes) = std::fs::read(p) {
                        buffers.push(bytes);
                        loaded_any = true;
                    }
                }
            }
            if loaded_any {
                chosen = Some(*family);
                break;
            }
        }
        let _ = MONO_FONT_FAMILY.set(chosen);
    }

    buffers
}

pub fn font_ui() -> Font {
    match UI_FONT_FAMILY.get().copied().flatten() {
        Some(name) => Font {
            family: Family::Name(name),
            weight: Weight::Normal,
            ..Font::DEFAULT
        },
        None => Font::DEFAULT,
    }
}

pub fn font_ui_medium() -> Font {
    Font {
        weight: Weight::Medium,
        ..font_ui()
    }
}

pub fn font_ui_semibold() -> Font {
    Font {
        weight: Weight::Semibold,
        ..font_ui()
    }
}

pub fn font_mono() -> Font {
    match MONO_FONT_FAMILY.get().copied().flatten() {
        Some(name) => Font {
            family: Family::Name(name),
            weight: Weight::Normal,
            ..Font::MONOSPACE
        },
        None => Font::MONOSPACE,
    }
}

pub fn font_mono_medium() -> Font {
    Font {
        weight: Weight::Medium,
        ..font_mono()
    }
}

pub fn font_mono_semibold() -> Font {
    Font {
        weight: Weight::Semibold,
        ..font_mono()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    Success,
    Warning,
    Danger,
    Accent,
    Neutral,
}

pub fn flat_border(color: Color, width: f32, radius: f32) -> Border {
    Border {
        color,
        width,
        radius: Radius::from(radius),
    }
}

pub fn app_theme() -> Theme {
    Theme::custom(
        String::from("nvpanel-official-dark"),
        Palette {
            background: BG_APP,
            text: TEXT_PRIMARY,
            primary: ACCENT_NV,
            success: SEMANTIC_OK,
            danger: SEMANTIC_ERR,
        },
    )
}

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
        background: Some(Background::Color(if active { BG_PANEL } else { BG_SURFACE })),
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

pub fn nav_item_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (bg, text_color) = if active {
            match status {
                button::Status::Pressed => (ACCENT_NV_TINT, TEXT_PRIMARY),
                button::Status::Hovered => (ACCENT_NV_TINT, TEXT_PRIMARY),
                button::Status::Active => (ACCENT_NV_TINT, TEXT_PRIMARY),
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

pub fn status_pill_button_style(tone: BadgeTone) -> impl Fn(&Theme, button::Status) -> button::Style {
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
        button::Status::Active => (SEMANTIC_WARN, SEMANTIC_WARN, BG_BACKDROP),
        button::Status::Hovered => (SEMANTIC_WARN, SEMANTIC_WARN, BG_BACKDROP),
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
        toggler::Status::Active { is_toggled: false } => (BG_SURFACE, BORDER_STRONG, TEXT_SECONDARY),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_uniform_radius(radius: Radius, expected: f32, label: &str) {
        assert_eq!(radius.top_left, expected, "top_left em '{label}'");
        assert_eq!(radius.top_right, expected, "top_right em '{label}'");
        assert_eq!(radius.bottom_right, expected, "bottom_right em '{label}'");
        assert_eq!(radius.bottom_left, expected, "bottom_left em '{label}'");
    }

    fn assert_zero_shadow(shadow: Shadow, label: &str) {
        assert_eq!(shadow.blur_radius, 0.0, "sombra proibida em '{label}'");
        assert_eq!(shadow.offset.x, 0.0, "offset.x proibido em '{label}'");
        assert_eq!(shadow.offset.y, 0.0, "offset.y proibido em '{label}'");
        assert_eq!(shadow.color.a, 0.0, "alpha de sombra proibido em '{label}'");
    }

    fn assert_not_pure_white(color: Color, label: &str) {
        let is_pure_white = color.r >= 0.99 && color.g >= 0.99 && color.b >= 0.99;
        assert!(!is_pure_white, "cor '{label}' nao pode ser branco puro");
    }

    fn assert_flat_bg(bg: Option<Background>, label: &str) {
        match bg {
            Some(Background::Color(c)) => assert_not_pure_white(c, label),
            Some(Background::Gradient(_)) => panic!("gradiente proibido em '{label}'"),
            None => {}
        }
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
    fn all_styles_enforce_official_radii_flat_surfaces_and_zero_shadow() {
        let theme = app_theme();

        for (label, style, expected_r) in [
            ("app_bg", app_bg_style(&theme), 0.0),
            ("surface_bar", surface_bar_style(&theme), 0.0),
            ("sidebar", sidebar_style(&theme), 0.0),
            ("card", card_style(&theme), RADIUS_CARD),
            ("inset_surface", inset_surface_style(&theme), RADIUS_COMPACT),
            ("canvas_frame", canvas_frame_style(&theme), RADIUS_COMPACT),
            ("monitor_active", monitor_card_style(true)(&theme), RADIUS_CARD),
            ("monitor_inactive", monitor_card_style(false)(&theme), RADIUS_CARD),
            ("warning_banner", warning_banner_style(&theme), RADIUS_CARD),
            ("error_banner", error_banner_style(&theme), RADIUS_CARD),
            ("info_banner", info_banner_style(&theme), RADIUS_CARD),
            ("ok_banner", ok_banner_style(&theme), RADIUS_CARD),
            ("toast", toast_style(BORDER)(&theme), RADIUS_CARD),
            ("modal", modal_card_style(&theme), RADIUS_CARD),
            ("dropdown", dropdown_panel_style(&theme), RADIUS_CONTROL),
            ("badge_ok", status_badge_style(BadgeTone::Success)(&theme), RADIUS_COMPACT),
            ("badge_warn", status_badge_style(BadgeTone::Warning)(&theme), RADIUS_COMPACT),
            ("badge_err", status_badge_style(BadgeTone::Danger)(&theme), RADIUS_COMPACT),
            ("badge_nv", status_badge_style(BadgeTone::Accent)(&theme), RADIUS_COMPACT),
            ("badge_neutral", status_badge_style(BadgeTone::Neutral)(&theme), RADIUS_COMPACT),
        ] {
            assert_uniform_radius(style.border.radius, expected_r, label);
            assert_zero_shadow(style.shadow, label);
            assert_flat_bg(style.background, label);
            assert_not_pure_white(style.border.color, label);
        }

        for status in [
            button::Status::Active,
            button::Status::Hovered,
            button::Status::Pressed,
            button::Status::Disabled,
        ] {
            for (label, style, expected_r) in [
                ("nav_active", nav_item_style(true)(&theme, status), RADIUS_COMPACT),
                ("nav_inactive", nav_item_style(false)(&theme, status), RADIUS_COMPACT),
                ("primary", primary_button_style(&theme, status), RADIUS_CONTROL),
                ("secondary", secondary_button_style(&theme, status), RADIUS_CONTROL),
                ("danger", danger_button_style(&theme, status), RADIUS_CONTROL),
                ("warning", warning_button_style(&theme, status), RADIUS_CONTROL),
                ("segmented_on", segmented_button_style(true)(&theme, status), RADIUS_CONTROL),
                ("row_selected", selectable_row_style(true)(&theme, status), RADIUS_COMPACT),
            ] {
                assert_uniform_radius(style.border.radius, expected_r, label);
                assert_zero_shadow(style.shadow, label);
                assert_flat_bg(style.background, label);
                assert_not_pure_white(style.border.color, label);
            }
        }

        let s = slider_style(&theme, slider::Status::Active);
        match s.handle.shape {
            slider::HandleShape::Rectangle {
                width,
                border_radius,
            } => {
                assert_eq!(width, 13);
                assert_uniform_radius(border_radius, RADIUS_SLIDER_THUMB, "slider.thumb");
            }
            slider::HandleShape::Circle { .. } => panic!("slider handle deve ser retangular"),
        }

        let ti = text_input_style(&theme, text_input::Status::Focused);
        assert_uniform_radius(ti.border.radius, RADIUS_CONTROL, "text_input");
        let pl = pick_list_style(&theme, pick_list::Status::Opened);
        assert_uniform_radius(pl.border.radius, RADIUS_CONTROL, "pick_list");
        let pm = pick_list_menu_style(&theme);
        assert_uniform_radius(pm.border.radius, RADIUS_CONTROL, "pick_list_menu");
        let r = rule_style(&theme);
        assert_uniform_radius(r.radius, 0.0, "rule");
    }

    #[test]
    fn palette_backgrounds_never_use_pure_white() {
        for color in PALETTE_BACKGROUNDS {
            assert_not_pure_white(color, "PALETTE_BACKGROUNDS");
        }
    }

    #[test]
    fn wcag_aa_contrast_ratios_pass_across_official_semantic_pairs() {
        let pairs = [
            ("TEXT_PRIMARY/BG_APP", TEXT_PRIMARY, BG_APP),
            ("TEXT_PRIMARY/BG_SURFACE", TEXT_PRIMARY, BG_SURFACE),
            ("TEXT_PRIMARY/BG_PANEL", TEXT_PRIMARY, BG_PANEL),
            ("TEXT_PRIMARY/BG_HOVER", TEXT_PRIMARY, BG_HOVER),
            ("TEXT_SECONDARY/BG_APP", TEXT_SECONDARY, BG_APP),
            ("TEXT_SECONDARY/BG_SURFACE", TEXT_SECONDARY, BG_SURFACE),
            ("TEXT_SECONDARY/BG_PANEL", TEXT_SECONDARY, BG_PANEL),
            ("TEXT_SECONDARY/BG_HOVER", TEXT_SECONDARY, BG_HOVER),
            ("BG_BACKDROP/ACCENT_NV", BG_BACKDROP, ACCENT_NV),
            ("BG_BACKDROP/ACCENT_NV_HOVER", BG_BACKDROP, ACCENT_NV_HOVER),
            ("ACCENT_NV/BG_APP", ACCENT_NV, BG_APP),
            ("ACCENT_NV/BG_SURFACE", ACCENT_NV, BG_SURFACE),
            ("ACCENT_NV/BG_PANEL", ACCENT_NV, BG_PANEL),
            ("SEMANTIC_OK/BG_APP", SEMANTIC_OK, BG_APP),
            ("SEMANTIC_OK/BG_SURFACE", SEMANTIC_OK, BG_SURFACE),
            ("SEMANTIC_OK/BG_OK_TINT", SEMANTIC_OK, BG_OK_TINT),
            ("SEMANTIC_WARN/BG_APP", SEMANTIC_WARN, BG_APP),
            ("SEMANTIC_WARN/BG_SURFACE", SEMANTIC_WARN, BG_SURFACE),
            ("SEMANTIC_WARN/BG_WARN_TINT", SEMANTIC_WARN, BG_WARN_TINT),
            ("SEMANTIC_ERR/BG_APP", SEMANTIC_ERR, BG_APP),
            ("SEMANTIC_ERR/BG_SURFACE", SEMANTIC_ERR, BG_SURFACE),
            ("BG_BACKDROP/SEMANTIC_ERR", BG_BACKDROP, SEMANTIC_ERR),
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
