//! E2E 08: Teste headless da UI (`nvpanel-ui`):
//! - Percorre as 10 telas em `NvPanelApp::new_headless()`.
//! - Verifica fluxo `staged` -> `Descartar` -> falha IPC (`BatchApplyFinished(Err)`)
//!   -> sucesso IPC (`BatchApplyFinished(Ok)`).
//! - Valida tokens oficiais de cores, raios e fontes de `nvpanel_ui::theme`.

use nvpanel_ui::app::NvPanelApp;
use nvpanel_ui::staged::compute_diff;
use nvpanel_ui::state::{BatchApplyOutcome, Message, Screen, ToastLevel};
use nvpanel_ui::theme;

fn assert_hex_rgb(name: &str, color_r: f32, color_g: f32, color_b: f32, hex: u32) {
    let er = ((hex >> 16) & 0xFF) as f32 / 255.0;
    let eg = ((hex >> 8) & 0xFF) as f32 / 255.0;
    let eb = (hex & 0xFF) as f32 / 255.0;
    assert!(
        (color_r - er).abs() < 1e-4 && (color_g - eg).abs() < 1e-4 && (color_b - eb).abs() < 1e-4,
        "token {name} divergiu do hex #{hex:06x}: obtido ({color_r}, {color_g}, {color_b})"
    );
}

#[test]
fn headless_ui_navigation_staged_workflow_and_design_tokens() {
    let mut app = NvPanelApp::new_headless();

    // 1. Percorre todas as 10 telas.
    assert_eq!(Screen::ALL.len(), 10);
    for screen in Screen::ALL {
        let _ = app.update(Message::SelectScreen(screen));
        assert_eq!(app.active_screen, screen);
        assert!(app.expanded_categories.contains(&screen.category()));
    }

    // 2. Estado inicial sem pendencias.
    assert_eq!(app.applied, app.staged);
    assert!(compute_diff(&app.applied, &app.staged).is_empty());

    // 3. Altera configuracoes -> contagem pendente > 0 -> Descartar zera.
    let _ = app.update(Message::CoreOffsetChanged(75));
    let _ = app.update(Message::MemOffsetChanged(250));
    let _ = app.update(Message::VibranceChanged(300));
    let diff = compute_diff(&app.applied, &app.staged);
    assert!(
        diff.len() >= 3,
        "esperava >= 3 pendencias, obteve {}",
        diff.len()
    );

    let _ = app.update(Message::DiscardStagedChanges);
    assert_eq!(app.applied, app.staged);
    assert!(compute_diff(&app.applied, &app.staged).is_empty());

    // 4. Altera novamente -> simula falha IPC -> staged preservado + toast de erro.
    let _ = app.update(Message::CoreOffsetChanged(55));
    let _ = app.update(Message::MemOffsetChanged(180));
    let staged_before_err = app.staged.clone();
    let applied_before_err = app.applied.clone();
    let epoch = app.daemon_epoch;
    app.apply_in_flight = true;

    let _ = app.update(Message::BatchApplyFinished(
        epoch,
        Err((String::from("falha simulada IPC"), false)),
    ));
    assert!(!app.apply_in_flight);
    assert_eq!(
        app.staged, staged_before_err,
        "erro IPC nao deve descartar staged"
    );
    assert_eq!(
        app.applied, applied_before_err,
        "erro IPC nao deve mutar applied"
    );
    assert!(!compute_diff(&app.applied, &app.staged).is_empty());
    let toast_err = app
        .toast
        .as_ref()
        .expect("toast de erro deve estar visivel");
    assert_eq!(toast_err.level, ToastLevel::Error);
    assert!(toast_err.message.contains("falha simulada IPC"));

    // 5. Simula sucesso IPC -> applied == staged e pendencias == 0.
    app.apply_in_flight = true;
    let _ = app.update(Message::BatchApplyFinished(
        epoch,
        Ok(BatchApplyOutcome {
            done: vec![String::from("Core Offset"), String::from("VRAM Offset")],
            pending_display_change: None,
        }),
    ));
    assert!(!app.apply_in_flight);
    assert_eq!(app.applied, app.staged);
    assert!(compute_diff(&app.applied, &app.staged).is_empty());
    let toast_ok = app
        .toast
        .as_ref()
        .expect("toast de sucesso deve estar visivel");
    assert_eq!(toast_ok.level, ToastLevel::Success);

    // 6. Valida tokens oficiais de cor, raios e fontes do tema.
    assert_hex_rgb(
        "BG_BACKDROP",
        theme::BG_BACKDROP.r,
        theme::BG_BACKDROP.g,
        theme::BG_BACKDROP.b,
        0x0B0D10,
    );
    assert_hex_rgb(
        "BG_APP",
        theme::BG_APP.r,
        theme::BG_APP.g,
        theme::BG_APP.b,
        0x121417,
    );
    assert_hex_rgb(
        "BG_SURFACE",
        theme::BG_SURFACE.r,
        theme::BG_SURFACE.g,
        theme::BG_SURFACE.b,
        0x171A1F,
    );
    assert_hex_rgb(
        "BG_PANEL",
        theme::BG_PANEL.r,
        theme::BG_PANEL.g,
        theme::BG_PANEL.b,
        0x1D2128,
    );
    assert_hex_rgb(
        "BG_HOVER",
        theme::BG_HOVER.r,
        theme::BG_HOVER.g,
        theme::BG_HOVER.b,
        0x242933,
    );
    assert_hex_rgb(
        "BORDER",
        theme::BORDER.r,
        theme::BORDER.g,
        theme::BORDER.b,
        0x2A303A,
    );
    assert_hex_rgb(
        "ACCENT_NV",
        theme::ACCENT_NV.r,
        theme::ACCENT_NV.g,
        theme::ACCENT_NV.b,
        0x76B900,
    );
    assert_hex_rgb(
        "ACCENT_NV_HOVER",
        theme::ACCENT_NV_HOVER.r,
        theme::ACCENT_NV_HOVER.g,
        theme::ACCENT_NV_HOVER.b,
        0x84CC08,
    );
    assert_hex_rgb(
        "ACCENT_NV_TINT",
        theme::ACCENT_NV_TINT.r,
        theme::ACCENT_NV_TINT.g,
        theme::ACCENT_NV_TINT.b,
        0x76B900,
    );
    assert!((theme::ACCENT_NV_TINT.a - 0.14).abs() < 1e-4);
    assert_hex_rgb(
        "TEXT_PRIMARY",
        theme::TEXT_PRIMARY.r,
        theme::TEXT_PRIMARY.g,
        theme::TEXT_PRIMARY.b,
        0xE8EDF2,
    );
    assert_hex_rgb(
        "TEXT_SECONDARY",
        theme::TEXT_SECONDARY.r,
        theme::TEXT_SECONDARY.g,
        theme::TEXT_SECONDARY.b,
        0x98A2B3,
    );
    assert_hex_rgb(
        "TEXT_MUTED",
        theme::TEXT_MUTED.r,
        theme::TEXT_MUTED.g,
        theme::TEXT_MUTED.b,
        0x667085,
    );
    assert_hex_rgb(
        "SEMANTIC_OK",
        theme::SEMANTIC_OK.r,
        theme::SEMANTIC_OK.g,
        theme::SEMANTIC_OK.b,
        0x3ECF8E,
    );
    assert_hex_rgb(
        "SEMANTIC_WARN",
        theme::SEMANTIC_WARN.r,
        theme::SEMANTIC_WARN.g,
        theme::SEMANTIC_WARN.b,
        0xF59E0B,
    );
    assert_hex_rgb(
        "SEMANTIC_ERR",
        theme::SEMANTIC_ERR.r,
        theme::SEMANTIC_ERR.g,
        theme::SEMANTIC_ERR.b,
        0xEF4444,
    );

    assert_eq!(theme::RADIUS_WINDOW, 10.0);
    assert_eq!(theme::RADIUS_CARD, 6.0);
    assert_eq!(theme::RADIUS_CONTROL, 5.0);
    assert_eq!(theme::RADIUS_COMPACT, 4.0);
    assert_eq!(theme::RADIUS_PILL, 9.0);
    assert_eq!(theme::RADIUS_SLIDER_THUMB, 3.0);

    let _fonts = theme::load_system_fonts();
    let _ui_font = theme::font_ui();
    let _mono_font = theme::font_mono();
    let app_theme = theme::app_theme();
    let palette = app_theme.palette();
    assert_hex_rgb(
        "theme.background",
        palette.background.r,
        palette.background.g,
        palette.background.b,
        0x121417,
    );
    assert_hex_rgb(
        "theme.primary",
        palette.primary.r,
        palette.primary.g,
        palette.primary.b,
        0x76B900,
    );
}
