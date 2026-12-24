//! Tokens oficiais de paleta, espacamento, raios e tipografia do `nvpanel-ui`.

use iced::border::Radius;
use iced::font::{Family, Weight};
use iced::theme::Palette;
use iced::{Border, Color, Font, Theme};
use std::path::Path;
use std::sync::OnceLock;
use tracing::debug;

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
pub const BG_BACKDROP: Color = Color::from_rgb(
    0x0B as f32 / 255.0,
    0x0D as f32 / 255.0,
    0x10 as f32 / 255.0,
);
pub const BG_APP: Color = Color::from_rgb(
    0x12 as f32 / 255.0,
    0x14 as f32 / 255.0,
    0x17 as f32 / 255.0,
);
pub const BG_SURFACE: Color = Color::from_rgb(
    0x17 as f32 / 255.0,
    0x1A as f32 / 255.0,
    0x1F as f32 / 255.0,
);
pub const BG_PANEL: Color = Color::from_rgb(
    0x1D as f32 / 255.0,
    0x21 as f32 / 255.0,
    0x28 as f32 / 255.0,
);
pub const BG_HOVER: Color = Color::from_rgb(
    0x24 as f32 / 255.0,
    0x29 as f32 / 255.0,
    0x33 as f32 / 255.0,
);
pub const BG_PRESSED: Color = Color::from_rgb(
    0x19 as f32 / 255.0,
    0x1D as f32 / 255.0,
    0x24 as f32 / 255.0,
);

pub const BORDER: Color = Color::from_rgb(
    0x2A as f32 / 255.0,
    0x30 as f32 / 255.0,
    0x3A as f32 / 255.0,
);
pub const BORDER_STRONG: Color = Color::from_rgb(
    0x3B as f32 / 255.0,
    0x44 as f32 / 255.0,
    0x52 as f32 / 255.0,
);
pub const CHART_GRID: Color = Color::from_rgb(
    0x22 as f32 / 255.0,
    0x27 as f32 / 255.0,
    0x30 as f32 / 255.0,
);
pub const CHART_REF_LINE: Color = Color::from_rgb(
    0x3B as f32 / 255.0,
    0x44 as f32 / 255.0,
    0x52 as f32 / 255.0,
);

pub const ACCENT_NV: Color = Color::from_rgb(
    0x76 as f32 / 255.0,
    0xB9 as f32 / 255.0,
    0x00 as f32 / 255.0,
);
pub const ACCENT_NV_HOVER: Color = Color::from_rgb(
    0x84 as f32 / 255.0,
    0xCC as f32 / 255.0,
    0x08 as f32 / 255.0,
);
pub const ACCENT_NV_PRESSED: Color = Color::from_rgb(
    0x65 as f32 / 255.0,
    0x9E as f32 / 255.0,
    0x00 as f32 / 255.0,
);
pub const ACCENT_NV_TINT: Color =
    Color::from_rgba(0x76 as f32 / 255.0, 0xB9 as f32 / 255.0, 0.0, 0.14);
pub const ACCENT_NV_FILL: Color =
    Color::from_rgba(0x76 as f32 / 255.0, 0xB9 as f32 / 255.0, 0.0, 0.12);

pub const TEXT_PRIMARY: Color = Color::from_rgb(
    0xE8 as f32 / 255.0,
    0xED as f32 / 255.0,
    0xF2 as f32 / 255.0,
);
pub const TEXT_SECONDARY: Color = Color::from_rgb(
    0x98 as f32 / 255.0,
    0xA2 as f32 / 255.0,
    0xB3 as f32 / 255.0,
);
pub const TEXT_MUTED: Color = Color::from_rgb(
    0x66 as f32 / 255.0,
    0x70 as f32 / 255.0,
    0x85 as f32 / 255.0,
);

pub const SEMANTIC_OK: Color = Color::from_rgb(
    0x3E as f32 / 255.0,
    0xCF as f32 / 255.0,
    0x8E as f32 / 255.0,
);
pub const SEMANTIC_WARN: Color = Color::from_rgb(
    0xF5 as f32 / 255.0,
    0x9E as f32 / 255.0,
    0x0B as f32 / 255.0,
);
pub const SEMANTIC_ERR: Color = Color::from_rgb(
    0xEF as f32 / 255.0,
    0x44 as f32 / 255.0,
    0x44 as f32 / 255.0,
);
pub const SEMANTIC_ERR_HOVER: Color = Color::from_rgb(
    0xF8 as f32 / 255.0,
    0x5B as f32 / 255.0,
    0x5B as f32 / 255.0,
);

pub const BG_OK_TINT: Color = Color::from_rgb(
    0x14 as f32 / 255.0,
    0x26 as f32 / 255.0,
    0x1E as f32 / 255.0,
);
pub const BG_WARN_TINT: Color = Color::from_rgb(
    0x28 as f32 / 255.0,
    0x20 as f32 / 255.0,
    0x12 as f32 / 255.0,
);
pub const BG_ERR_TINT: Color = Color::from_rgb(
    0x29 as f32 / 255.0,
    0x16 as f32 / 255.0,
    0x18 as f32 / 255.0,
);
pub const MODAL_SCRIM: Color = Color::from_rgba(
    0x0B as f32 / 255.0,
    0x0D as f32 / 255.0,
    0x10 as f32 / 255.0,
    0.72,
);

pub const CHART_TEMP: Color = Color::from_rgb(
    0xF5 as f32 / 255.0,
    0x9E as f32 / 255.0,
    0x0B as f32 / 255.0,
);
pub const CHART_VRAM: Color = Color::from_rgb(
    0x3E as f32 / 255.0,
    0xCF as f32 / 255.0,
    0x8E as f32 / 255.0,
);
pub const CHART_POWER: Color = Color::from_rgb(
    0x60 as f32 / 255.0,
    0xA5 as f32 / 255.0,
    0xFA as f32 / 255.0,
);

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
            (
                &["/usr/share/fonts/inter/InterVariable.ttf"],
                "Inter Variable",
            ),
            (&["/usr/share/fonts/inter/Inter.ttc"], "Inter"),
        ];
        let mut chosen = None;
        for (paths, family) in ui_candidates {
            let mut loaded_any = false;
            for p in *paths {
                if Path::new(p).is_file() {
                    match std::fs::read(p) {
                        Ok(bytes) => {
                            buffers.push(bytes);
                            loaded_any = true;
                        }
                        Err(err) => {
                            debug!(error = %err, path = p, "falha ao carregar fonte de UI");
                        }
                    }
                }
            }
            if loaded_any {
                chosen = Some(*family);
                break;
            }
        }
        if UI_FONT_FAMILY.set(chosen).is_err() {
            debug!("UI_FONT_FAMILY ja inicializada");
        }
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
                    match std::fs::read(p) {
                        Ok(bytes) => {
                            buffers.push(bytes);
                            loaded_any = true;
                        }
                        Err(err) => {
                            debug!(error = %err, path = p, "falha ao carregar fonte monospace");
                        }
                    }
                }
            }
            if loaded_any {
                chosen = Some(*family);
                break;
            }
        }
        if MONO_FONT_FAMILY.set(chosen).is_err() {
            debug!("MONO_FONT_FAMILY ja inicializada");
        }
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
