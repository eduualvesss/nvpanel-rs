//! Shell de 5 zonas fixas do `nvpanel-ui` alinhado ao Prototipo Oficial:
//! 1) Top Header (38px)
//! 2) Barra Utilitaria (34px)
//! 3) Sidebar em Arvore Expansivel (255px)
//! 4) Area Principal (Breadcrumb + Titulo + Badge + Corpo Rolavel max 960px)
//! 5) Rodape Persistente (48px) + Overlays via `stack!` (Dropdown, Modal, Toast)

use crate::app::NvPanelApp;
use crate::staged::compute_diff;
use crate::state::{
    remaining_rollback_secs, Category, Message, Screen, ServiceStatus, ToastLevel, TopMenuKind,
};
use crate::theme::{self, BadgeTone};
use crate::views::{self, LogoCanvas};
use iced::widget::{
    button, column, container, mouse_area, pick_list, row, scrollable, stack, text, text_input,
    toggler, Space,
};
use iced::{Alignment, Element, Length};

pub fn render_shell(app: &NvPanelApp) -> Element<'_, Message> {
    let diff = compute_diff(&app.applied, &app.staged);
    let pending_count = diff.len();

    let base_layout = column![
        zone_top_header(app),
        hairline_h(),
        zone_utility_bar(app),
        hairline_h(),
        row![
            zone_sidebar(app),
            hairline_v(),
            zone_main_area(app),
        ]
        .width(Length::Fill)
        .height(Length::Fill),
        hairline_h(),
        zone_footer(app, pending_count),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let mut layers: Vec<Element<'_, Message>> = vec![
        container(base_layout)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::app_bg_style)
            .into(),
    ];

    if let Some(menu) = app.open_menu {
        layers.push(render_top_menu_overlay(app, menu));
    }

    if app.new_profile_modal.open {
        layers.push(render_new_profile_modal(app));
    }

    if let Some(ref toast) = app.toast {
        layers.push(render_toast_overlay(toast));
    }

    stack(layers)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn hairline_h<'a>() -> Element<'a, Message> {
    container(Space::new(Length::Fill, Length::Fixed(1.0)))
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(theme::hairline_h_style)
        .into()
}

fn hairline_v<'a>() -> Element<'a, Message> {
    container(Space::new(Length::Fixed(1.0), Length::Fill))
        .width(Length::Fixed(1.0))
        .height(Length::Fill)
        .style(theme::hairline_v_style)
        .into()
}

fn zone_top_header(app: &NvPanelApp) -> Element<'_, Message> {
    let gpu_name = app
        .telemetry
        .as_ref()
        .map(|t| t.name.as_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("Detectando GPU NVIDIA");

    let (daemon_label, daemon_tone) = match &app.daemon_status {
        ServiceStatus::Connected => ("nvpaneld · zbus ativo", BadgeTone::Success),
        ServiceStatus::Connecting => ("nvpaneld · conectando", BadgeTone::Warning),
        ServiceStatus::Offline(_) => ("nvpaneld · offline", BadgeTone::Danger),
    };
    let dot_color = match daemon_tone {
        BadgeTone::Success => theme::SEMANTIC_OK,
        BadgeTone::Warning => theme::SEMANTIC_WARN,
        BadgeTone::Danger => theme::SEMANTIC_ERR,
        _ => theme::TEXT_SECONDARY,
    };

    let status_pill = button(
        row![
            container(Space::new(6.0, 6.0)).style(theme::dot_style(dot_color)),
            text(daemon_label)
                .font(theme::font_mono_medium())
                .size(theme::TEXT_LABEL),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([4.0, 10.0])
    .style(theme::status_pill_button_style(daemon_tone))
    .on_press(Message::SelectScreen(Screen::DaemonLogs));

    let gpu_pill = container(
        text(gpu_name)
            .font(theme::font_mono())
            .size(theme::TEXT_LABEL)
            .color(theme::TEXT_SECONDARY),
    )
    .padding([3.0, 8.0])
    .style(theme::inset_surface_style);

    container(
        row![
            LogoCanvas::element(22.0),
            text("nvpanel-rs")
                .font(theme::font_ui_semibold())
                .size(theme::TEXT_APP_TITLE)
                .color(theme::TEXT_PRIMARY),
            gpu_pill,
            Space::with_width(Length::Fill),
            status_pill,
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .padding([0.0, 12.0])
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(theme::HEADER_HEIGHT))
    .style(theme::surface_bar_style)
    .into()
}

fn zone_utility_bar(app: &NvPanelApp) -> Element<'_, Message> {
    let menu_btn = |kind: TopMenuKind, label: &'static str| {
        let active = app.open_menu == Some(kind);
        button(
            text(label)
                .font(theme::font_ui_medium())
                .size(theme::TEXT_BODY),
        )
        .padding([4.0, 10.0])
        .style(theme::ghost_button_style(active))
        .on_press(Message::ToggleTopMenu(kind))
    };

    let mut profile_options = vec![String::from("stock")];
    for p in &app.saved_profiles {
        if !profile_options.contains(p) {
            profile_options.push(p.clone());
        }
    }
    let selected_quick = if app.staged.tuning.profile_name.is_empty() {
        String::from("stock")
    } else {
        app.staged.tuning.profile_name.clone()
    };

    container(
        row![
            menu_btn(TopMenuKind::File, "Arquivo"),
            menu_btn(TopMenuKind::View, "Visualizar"),
            menu_btn(TopMenuKind::Profiles, "Perfis"),
            Space::with_width(Length::Fill),
            text("Perfil Ativo")
                .font(theme::font_ui())
                .size(theme::TEXT_LABEL)
                .color(theme::TEXT_MUTED),
            pick_list(profile_options, Some(selected_quick), Message::QuickProfileSelected)
                .text_size(theme::TEXT_LABEL)
                .padding([3.0, 8.0])
                .style(theme::pick_list_style)
                .menu_style(theme::pick_list_menu_style),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .padding([0.0, 12.0])
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(theme::UTILITY_BAR_HEIGHT))
    .style(theme::surface_bar_style)
    .into()
}

fn zone_sidebar(app: &NvPanelApp) -> Element<'_, Message> {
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

    let header = container(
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
        body = body.push(views::rollback_banner(&app.pending_change, secs, app.busy_action));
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
        header,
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

fn zone_footer(app: &NvPanelApp, pending_count: usize) -> Element<'_, Message> {
    let (dot_color, status_text, text_color) = if app.apply_in_flight {
        (
            theme::SEMANTIC_WARN,
            String::from("Enviando alteracoes via zbus..."),
            theme::SEMANTIC_WARN,
        )
    } else if pending_count == 0 {
        (
            theme::SEMANTIC_OK,
            String::from("Sincronizado com nvpaneld"),
            theme::SEMANTIC_OK,
        )
    } else {
        (
            theme::SEMANTIC_WARN,
            format!("{pending_count} alteracao(oes) pendente(s) - pronto para envio via zbus"),
            theme::SEMANTIC_WARN,
        )
    };

    let can_discard = pending_count > 0 && !app.apply_in_flight;
    let can_apply = pending_count > 0 && !app.apply_in_flight;

    container(
        row![
            container(Space::new(7.0, 7.0)).style(theme::dot_style(dot_color)),
            text(status_text)
                .font(theme::font_mono())
                .size(theme::TEXT_LABEL)
                .color(text_color),
            Space::with_width(Length::Fill),
            button(
                text("Restaurar Padroes")
                    .font(theme::font_ui_medium())
                    .size(theme::TEXT_BODY),
            )
            .padding([6.0, 12.0])
            .style(theme::secondary_button_style)
            .on_press_maybe((!app.apply_in_flight).then_some(Message::RestoreDefaultsStaged)),
            button(
                text("Descartar")
                    .font(theme::font_ui_medium())
                    .size(theme::TEXT_BODY),
            )
            .padding([6.0, 12.0])
            .style(theme::secondary_button_style)
            .on_press_maybe(can_discard.then_some(Message::DiscardStagedChanges)),
            button(
                text("Aplicar")
                    .font(theme::font_ui_semibold())
                    .size(theme::TEXT_BODY),
            )
            .padding([6.0, 16.0])
            .style(theme::primary_button_style)
            .on_press_maybe(can_apply.then_some(Message::ApplyStagedChanges)),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .padding([0.0, 16.0])
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(theme::FOOTER_HEIGHT))
    .style(theme::surface_bar_style)
    .into()
}

fn render_top_menu_overlay(app: &NvPanelApp, kind: TopMenuKind) -> Element<'_, Message> {
    let menu_item = |label: &'static str, msg: Message| {
        button(
            text(label)
                .font(theme::font_ui())
                .size(theme::TEXT_BODY),
        )
        .padding([6.0, 12.0])
        .width(Length::Fill)
        .style(theme::ghost_button_style(false))
        .on_press(msg)
    };

    let (left_offset, items) = match kind {
        TopMenuKind::File => (
            12.0,
            column![
                menu_item("Reconectar IPC", Message::ReconnectAll),
                menu_item("Exportar Diagnostico", Message::ExportDiagnostics),
                hairline_h(),
                menu_item("Sair", Message::QuitApp),
            ]
            .spacing(2),
        ),
        TopMenuKind::View => (
            84.0,
            column![
                menu_item("Visao Geral", Message::SelectScreen(Screen::Overview)),
                menu_item("Monitoramento Live", Message::SelectScreen(Screen::Realtime)),
                menu_item("Servico e Logs", Message::SelectScreen(Screen::DaemonLogs)),
            ]
            .spacing(2),
        ),
        TopMenuKind::Profiles => {
            let mut c = column![
                menu_item("Novo Perfil...", Message::OpenNewProfileModal),
                menu_item("Gerenciar Perfis", Message::SelectScreen(Screen::AppProfiles)),
                hairline_h(),
                menu_item("Aplicar Stock", Message::QuickProfileSelected(String::from("stock"))),
            ]
            .spacing(2);
            for p in app.saved_profiles.iter().take(6) {
                c = c.push(
                    button(
                        text(p.as_str())
                            .font(theme::font_mono())
                            .size(theme::TEXT_LABEL),
                    )
                    .padding([5.0, 12.0])
                    .width(Length::Fill)
                    .style(theme::ghost_button_style(false))
                    .on_press(Message::QuickProfileSelected(p.clone())),
                );
            }
            (172.0, c)
        }
    };

    let dropdown = container(items.width(Length::Fixed(210.0)))
        .padding(4)
        .style(theme::dropdown_panel_style);

    let positioned = column![
        Space::with_height(Length::Fixed(theme::HEADER_HEIGHT + theme::UTILITY_BAR_HEIGHT + 2.0)),
        row![Space::with_width(Length::Fixed(left_offset)), dropdown],
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    mouse_area(
        container(positioned)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(Message::CloseOverlays)
    .into()
}

fn render_new_profile_modal(app: &NvPanelApp) -> Element<'_, Message> {
    let modal = &app.new_profile_modal;
    let mut presets = vec![String::from("stock")];
    for p in &app.saved_profiles {
        if !presets.contains(p) {
            presets.push(p.clone());
        }
    }

    let mut form = column![
        row![
            text("Novo Perfil por Aplicativo")
                .font(theme::font_ui_semibold())
                .size(theme::TEXT_APP_TITLE)
                .color(theme::TEXT_PRIMARY),
            Space::with_width(Length::Fill),
            button(text("X").font(theme::font_mono()).size(theme::TEXT_LABEL))
                .padding([2.0, 8.0])
                .style(theme::ghost_button_style(false))
                .on_press(Message::CloseNewProfileModal),
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill),
        hairline_h(),
        text("Nome do perfil ([a-zA-Z0-9_-])")
            .size(theme::TEXT_LABEL)
            .color(theme::TEXT_SECONDARY),
        text_input("ex.: cs2_competitivo", &modal.name)
            .on_input(Message::ModalProfileNameChanged)
            .font(theme::font_mono())
            .size(theme::TEXT_BODY)
            .padding(8)
            .style(theme::text_input_style),
        text("Executavel alvo (opcional, ex.: cs2.exe)")
            .size(theme::TEXT_LABEL)
            .color(theme::TEXT_SECONDARY),
        text_input("ex.: cs2", &modal.executable)
            .on_input(Message::ModalProfileExecChanged)
            .font(theme::font_mono())
            .size(theme::TEXT_BODY)
            .padding(8)
            .style(theme::text_input_style),
        row![
            column![
                text("Preset base")
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_SECONDARY),
                pick_list(presets, Some(modal.preset.clone()), Message::ModalProfilePresetChanged)
                    .text_size(theme::TEXT_BODY)
                    .padding(6)
                    .width(Length::Fill)
                    .style(theme::pick_list_style)
                    .menu_style(theme::pick_list_menu_style),
            ]
            .spacing(4)
            .width(Length::Fill),
            column![
                text("Override Vibrance (-1024..1023)")
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_SECONDARY),
                text_input("vazio = nao alterar", &modal.vibrance_override)
                    .on_input(Message::ModalProfileVibranceChanged)
                    .font(theme::font_mono())
                    .size(theme::TEXT_BODY)
                    .padding(6)
                    .style(theme::text_input_style),
            ]
            .spacing(4)
            .width(Length::Fill),
        ]
        .spacing(12)
        .width(Length::Fill),
        toggler(modal.auto_switch)
            .label("Troca automatica ao detectar processo")
            .on_toggle(Message::ModalProfileAutoSwitchToggled)
            .text_size(theme::TEXT_BODY)
            .style(theme::toggler_style),
        toggler(modal.gamescope_enabled)
            .label("Habilitar Gamescope stretch (1280x1024 -> 1920x1080)")
            .on_toggle(Message::ModalProfileGamescopeToggled)
            .text_size(theme::TEXT_BODY)
            .style(theme::toggler_style),
    ]
    .spacing(10)
    .width(Length::Fill);

    if let Some(ref err) = modal.error {
        form = form.push(
            text(err)
                .size(theme::TEXT_LABEL)
                .color(theme::SEMANTIC_ERR),
        );
    }

    form = form.push(hairline_h());
    form = form.push(
        row![
            Space::with_width(Length::Fill),
            button(text("Cancelar").size(theme::TEXT_BODY))
                .padding([6.0, 14.0])
                .style(theme::secondary_button_style)
                .on_press(Message::CloseNewProfileModal),
            button(
                text("Criar Perfil")
                    .font(theme::font_ui_semibold())
                    .size(theme::TEXT_BODY),
            )
            .padding([6.0, 16.0])
            .style(theme::primary_button_style)
            .on_press(Message::ConfirmCreateProfile),
        ]
        .spacing(8),
    );

    let card = container(form)
        .padding(16)
        .width(Length::Fixed(460.0))
        .style(theme::modal_card_style);

    container(card)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(theme::scrim_style)
        .into()
}

fn render_toast_overlay(toast: &crate::state::ToastState) -> Element<'_, Message> {
    let (dot, border) = match toast.level {
        ToastLevel::Success => (theme::ACCENT_NV, theme::BORDER_STRONG),
        ToastLevel::Info => (theme::SEMANTIC_OK, theme::BORDER_STRONG),
        ToastLevel::Warning => (theme::SEMANTIC_WARN, theme::SEMANTIC_WARN),
        ToastLevel::Error => (theme::SEMANTIC_ERR, theme::SEMANTIC_ERR),
    };

    let pill = container(
        row![
            container(Space::new(7.0, 7.0)).style(theme::dot_style(dot)),
            text(&toast.message)
                .font(theme::font_ui())
                .size(theme::TEXT_BODY)
                .color(theme::TEXT_PRIMARY),
            button(text("x").font(theme::font_mono()).size(theme::TEXT_LABEL))
                .padding([0.0, 4.0])
                .style(theme::ghost_button_style(false))
                .on_press(Message::DismissToast),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([10.0, 14.0])
    .max_width(420.0)
    .style(theme::toast_style(border));

    container(
        column![
            Space::with_height(Length::Fill),
            row![Space::with_width(Length::Fill), pill],
            Space::with_height(Length::Fixed(theme::FOOTER_HEIGHT + 12.0)),
        ]
        .padding([0.0, 16.0])
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
