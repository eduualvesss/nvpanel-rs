//! Design system flat dark-mode do `nvpanel-ui` alinhado ao Prototipo Oficial.
//! Regras: zero sombras projetadas, zero gradientes na interface, zero branco puro,
//! raios controlados oficiais (`4/5/6/9/10px`, thumb `3px`), tipografia `Inter` +
//! `JetBrains Mono` e contraste WCAG AA (>= 4.5:1) em todos os pares semanticos.

pub mod containers;
pub mod controls;
pub mod tokens;

pub use containers::*;
pub use controls::*;
pub use tokens::*;

#[cfg(test)]
mod tests {
    use super::*;
    use iced::border::Radius;
    use iced::widget::{button, pick_list, slider, text_input};
    use iced::{Background, Color, Shadow};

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
        let is_gradient = matches!(bg, Some(Background::Gradient(_)));
        assert!(!is_gradient, "gradiente proibido em '{label}'");
        if let Some(Background::Color(c)) = bg {
            assert_not_pure_white(c, label);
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

    fn color_hex(c: Color) -> String {
        let r = (c.r * 255.0).round() as u8;
        let g = (c.g * 255.0).round() as u8;
        let b = (c.b * 255.0).round() as u8;
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    #[test]
    fn official_hex_palette_radii_and_fonts_match_specification() {
        assert_eq!(color_hex(BG_BACKDROP), "#0b0d10");
        assert_eq!(color_hex(BG_APP), "#121417");
        assert_eq!(color_hex(BG_SURFACE), "#171a1f");
        assert_eq!(color_hex(BG_PANEL), "#1d2128");
        assert_eq!(color_hex(BG_HOVER), "#242933");
        assert_eq!(color_hex(BORDER), "#2a303a");
        assert_eq!(color_hex(ACCENT_NV), "#76b900");
        assert_eq!(color_hex(ACCENT_NV_HOVER), "#84cc08");
        assert_eq!(color_hex(TEXT_PRIMARY), "#e8edf2");
        assert_eq!(color_hex(TEXT_SECONDARY), "#98a2b3");
        assert_eq!(color_hex(TEXT_MUTED), "#667085");
        assert_eq!(color_hex(SEMANTIC_OK), "#3ecf8e");
        assert_eq!(color_hex(SEMANTIC_WARN), "#f59e0b");
        assert_eq!(color_hex(SEMANTIC_ERR), "#ef4444");

        assert_eq!(RADIUS_WINDOW, 10.0);
        assert_eq!(RADIUS_CARD, 6.0);
        assert_eq!(RADIUS_CONTROL, 5.0);
        assert_eq!(RADIUS_COMPACT, 4.0);
        assert_eq!(RADIUS_PILL, 9.0);
        assert_eq!(RADIUS_SLIDER_THUMB, 3.0);

        let ui_font = font_ui();
        let mono_font = font_mono();
        assert_eq!(ui_font.weight, iced::font::Weight::Normal);
        assert_eq!(mono_font.weight, iced::font::Weight::Normal);
        assert_eq!(font_ui_semibold().weight, iced::font::Weight::Semibold);
        assert_eq!(font_mono_semibold().weight, iced::font::Weight::Semibold);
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
            (
                "monitor_active",
                monitor_card_style(true)(&theme),
                RADIUS_CARD,
            ),
            (
                "monitor_inactive",
                monitor_card_style(false)(&theme),
                RADIUS_CARD,
            ),
            ("warning_banner", warning_banner_style(&theme), RADIUS_CARD),
            ("error_banner", error_banner_style(&theme), RADIUS_CARD),
            ("info_banner", info_banner_style(&theme), RADIUS_CARD),
            ("ok_banner", ok_banner_style(&theme), RADIUS_CARD),
            ("toast", toast_style(BORDER)(&theme), RADIUS_CARD),
            ("modal", modal_card_style(&theme), RADIUS_CARD),
            ("dropdown", dropdown_panel_style(&theme), RADIUS_CONTROL),
            (
                "badge_ok",
                status_badge_style(BadgeTone::Success)(&theme),
                RADIUS_COMPACT,
            ),
            (
                "badge_warn",
                status_badge_style(BadgeTone::Warning)(&theme),
                RADIUS_COMPACT,
            ),
            (
                "badge_err",
                status_badge_style(BadgeTone::Danger)(&theme),
                RADIUS_COMPACT,
            ),
            (
                "badge_nv",
                status_badge_style(BadgeTone::Accent)(&theme),
                RADIUS_COMPACT,
            ),
            (
                "badge_neutral",
                status_badge_style(BadgeTone::Neutral)(&theme),
                RADIUS_COMPACT,
            ),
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
                (
                    "nav_active",
                    nav_item_style(true)(&theme, status),
                    RADIUS_COMPACT,
                ),
                (
                    "nav_inactive",
                    nav_item_style(false)(&theme, status),
                    RADIUS_COMPACT,
                ),
                (
                    "primary",
                    primary_button_style(&theme, status),
                    RADIUS_CONTROL,
                ),
                (
                    "secondary",
                    secondary_button_style(&theme, status),
                    RADIUS_CONTROL,
                ),
                (
                    "danger",
                    danger_button_style(&theme, status),
                    RADIUS_CONTROL,
                ),
                (
                    "warning",
                    warning_button_style(&theme, status),
                    RADIUS_CONTROL,
                ),
                (
                    "segmented_on",
                    segmented_button_style(true)(&theme, status),
                    RADIUS_CONTROL,
                ),
                (
                    "row_selected",
                    selectable_row_style(true)(&theme, status),
                    RADIUS_COMPACT,
                ),
            ] {
                assert_uniform_radius(style.border.radius, expected_r, label);
                assert_zero_shadow(style.shadow, label);
                assert_flat_bg(style.background, label);
                assert_not_pure_white(style.border.color, label);
            }
        }

        let s = slider_style(&theme, slider::Status::Active);
        assert!(
            matches!(s.handle.shape, slider::HandleShape::Rectangle { .. }),
            "slider handle deve ser retangular"
        );
        if let slider::HandleShape::Rectangle {
            width,
            border_radius,
        } = s.handle.shape
        {
            assert_eq!(width, 13);
            assert_uniform_radius(border_radius, RADIUS_SLIDER_THUMB, "slider.thumb");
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
