//! Shell de 5 zonas fixas do `nvpanel-ui` alinhado ao Prototipo Oficial:
//! 1) Top Header (38px) e Barra Utilitaria (34px) em `header.rs`
//! 2) Sidebar em Arvore Expansivel (255px) em `sidebar.rs`
//! 3) Area Principal (Breadcrumb + Titulo + Badge + Corpo Rolavel max 960px)
//! 4) Rodape Persistente (48px) em `header.rs`
//! 5) Overlays via `stack!` (Dropdown, Modal, Toast) em `overlays.rs`

mod header;
mod overlays;
mod sidebar;

use crate::app::NvPanelApp;
use crate::staged::compute_diff;
use crate::state::{remaining_rollback_secs, Message, Screen};
use crate::theme;
use crate::views;
use iced::widget::{column, container, row, scrollable, stack, text, Space};
use iced::{Alignment, Element, Length};

pub fn render_shell(app: &NvPanelApp) -> Element<'_, Message> {
    let diff = compute_diff(&app.applied, &app.staged);
    let pending_count = diff.len();

    let base_layout = column![
        header::zone_top_header(app),
        hairline_h(),
        header::zone_utility_bar(app),
        hairline_h(),
        row![
            sidebar::zone_sidebar(app),
            hairline_v(),
            zone_main_area(app),
        ]
        .width(Length::Fill)
        .height(Length::Fill),
        hairline_h(),
        header::zone_footer(app, pending_count),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let mut layers: Vec<Element<'_, Message>> = vec![container(base_layout)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::app_bg_style)
        .into()];

    if let Some(menu) = app.open_menu {
        layers.push(overlays::render_top_menu_overlay(app, menu));
    }

    if app.new_profile_modal.open {
        layers.push(overlays::render_new_profile_modal(app));
    }

    if let Some(ref toast) = app.toast {
        layers.push(overlays::render_toast_overlay(toast));
    }

    stack(layers)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

pub(crate) fn hairline_h<'a>() -> Element<'a, Message> {
    container(Space::new(Length::Fill, Length::Fixed(1.0)))
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(theme::hairline_h_style)
        .into()
}

pub(crate) fn hairline_v<'a>() -> Element<'a, Message> {
    container(Space::new(Length::Fixed(1.0), Length::Fill))
        .width(Length::Fixed(1.0))
        .height(Length::Fill)
        .style(theme::hairline_v_style)
        .into()
}

fn zone_main_area(app: &NvPanelApp) -> Element<'_, Message> {
    let screen = app.active_screen;
    let cat_label = screen.category().label();
    let driver = app
        .telemetry
        .as_ref()
        .map(|t| t.driver_version.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("N/D");
    let session = app
        .kde_diagnostics
        .as_ref()
        .map(|k| {
            if k.session_type.eq_ignore_ascii_case("wayland") {
                "Wayland"
            } else if k.session_type.is_empty() {
                "Sessao"
            } else {
                k.session_type.as_str()
            }
        })
        .unwrap_or("Wayland");

    let main_header = container(
        column![
            row![
                text(format!("{cat_label}  >  {}", screen.label()))
                    .font(theme::font_ui())
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_MUTED),
                Space::with_width(Length::Fill),
                container(
                    text(format!("{session} · NVML {driver}"))
                        .font(theme::font_mono())
                        .size(theme::TEXT_MICRO)
                        .color(theme::TEXT_SECONDARY),
                )
                .padding([2.0, 8.0])
                .style(theme::inset_surface_style),
            ]
            .align_y(Alignment::Center)
            .width(Length::Fill),
            text(screen.label())
                .font(theme::font_ui_semibold())
                .size(theme::TEXT_PAGE)
                .color(theme::TEXT_PRIMARY),
            text(screen.subtitle())
                .font(theme::font_ui())
                .size(theme::TEXT_BODY)
                .color(theme::TEXT_SECONDARY),
        ]
        .spacing(4)
        .width(Length::Fill),
    )
    .padding([14.0, 20.0])
    .width(Length::Fill)
    .style(theme::app_bg_style);

    let mut body = column![].spacing(16).width(Length::Fill);

    if let Some(diag) = &app.daemon_diagnostics {
        if diag.safe_mode_active {
            body = body.push(views::safe_mode_banner(&diag.safe_mode_reason));
        }
    }

    if app.pending_change.active {
        let secs = remaining_rollback_secs(app.pending_change.expires_unix_secs, app.now_unix_secs);
        body = body.push(views::rollback_banner(
            &app.pending_change,
            secs,
            app.busy_action,
        ));
    }

    if let Some(ref err) = app.last_apply_error {
        body = body.push(views::apply_error_banner(err));
    }

    let screen_content: Element<'_, Message> = match screen {
        Screen::Overview => views::overview::view(app),
        Screen::Realtime => views::realtime::view(app),
        Screen::ClocksPower => views::clocks_power::view(app),
        Screen::VfCurve => views::vf_curve::view(app),
        Screen::FanControl => views::fan_control::view(app),
        Screen::Resolution => views::resolution::view(app),
        Screen::DesktopColor => views::desktop_color::view(app),
        Screen::Manage3d => views::manage_3d::view(app),
        Screen::AppProfiles => views::app_profiles::view(app),
        Screen::DaemonLogs => views::daemon_logs::view(app),
    };
    body = body.push(screen_content);

    let centered_body = container(
        container(body)
            .max_width(theme::CONTENT_MAX_WIDTH)
            .width(Length::Fill),
    )
    .padding(20)
    .width(Length::Fill)
    .center_x(Length::Fill);

    column![
        main_header,
        hairline_h(),
        scrollable(centered_body)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::scrollable_style),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
