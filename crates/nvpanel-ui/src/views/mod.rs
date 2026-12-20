//! Helpers visuais compartilhados entre as 10 telas do `nvpanel-ui`.

pub mod app_profiles;
pub mod charts;
pub mod clocks_power;
pub mod daemon_logs;
pub mod desktop_color;
pub mod fan_control;
pub mod manage_3d;
pub mod overview;
pub mod realtime;
pub mod resolution;
pub mod vf_curve;

use crate::state::Message;
use crate::theme::{self, BadgeTone};
use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke};
use iced::widget::{button, column, container, row, text, Space};
use iced::{Alignment, Element, Length, Point, Rectangle, Renderer, Size, Theme};
use nvpanel_core::PendingDisplayChange;

pub fn yes_no(flag: bool) -> &'static str {
    if flag {
        "sim"
    } else {
        "nao"
    }
}

pub fn hairline<'a>() -> Element<'a, Message> {
    container(Space::new(Length::Fill, Length::Fixed(1.0)))
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(theme::hairline_h_style)
        .into()
}

pub fn section_card<'a>(
    title: &'a str,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    section_card_with_right(title, None, content)
}

pub fn section_card_with_right<'a>(
    title: &'a str,
    right: Option<Element<'a, Message>>,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut header_row = row![
        text(title)
            .font(theme::font_ui_semibold())
            .size(theme::TEXT_BODY)
            .color(theme::TEXT_PRIMARY),
        Space::with_width(Length::Fill),
    ]
    .align_y(Alignment::Center)
    .width(Length::Fill);

    if let Some(el) = right {
        header_row = header_row.push(el);
    }

    container(
        column![
            container(header_row)
                .padding([9.0, 14.0])
                .width(Length::Fill)
                .style(theme::card_header_style),
            hairline(),
            container(content.into())
                .padding(14)
                .width(Length::Fill),
        ]
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .style(theme::card_style)
    .into()
}

pub fn kpi_card<'a>(
    label: &'a str,
    value: String,
    detail: String,
    accent_value: bool,
) -> Element<'a, Message> {
    let value_color = if accent_value {
        theme::ACCENT_NV
    } else {
        theme::TEXT_PRIMARY
    };
    let mut col = column![
        text(label)
            .font(theme::font_ui())
            .size(theme::TEXT_LABEL)
            .color(theme::TEXT_MUTED),
        text(value)
            .font(theme::font_mono_semibold())
            .size(theme::TEXT_KPI)
            .color(value_color),
    ]
    .spacing(4)
    .width(Length::Fill);

    if !detail.is_empty() {
        col = col.push(
            text(detail)
                .font(theme::font_mono())
                .size(theme::TEXT_MICRO)
                .color(theme::TEXT_SECONDARY),
        );
    }

    container(col)
        .padding([12.0, 14.0])
        .width(Length::Fill)
        .style(theme::card_style)
        .into()
}

pub fn kv_row<'a>(key: &'a str, value: String, mono: bool) -> Element<'a, Message> {
    let val_text = if mono {
        text(value)
            .font(theme::font_mono())
            .size(theme::TEXT_BODY)
            .color(theme::TEXT_PRIMARY)
    } else {
        text(value)
            .font(theme::font_ui())
            .size(theme::TEXT_BODY)
            .color(theme::TEXT_PRIMARY)
    };
    row![
        text(key)
            .font(theme::font_ui())
            .size(theme::TEXT_BODY)
            .color(theme::TEXT_SECONDARY)
            .width(Length::FillPortion(5)),
        container(val_text)
            .width(Length::FillPortion(7))
            .align_x(iced::alignment::Horizontal::Right),
    ]
    .align_y(Alignment::Center)
    .padding([5.0, 0.0])
    .width(Length::Fill)
    .into()
}

pub fn status_badge<'a>(label: impl Into<String>, tone: BadgeTone) -> Element<'a, Message> {
    container(
        text(label.into())
            .font(theme::font_mono_medium())
            .size(theme::TEXT_MICRO),
    )
    .padding([2.0, 7.0])
    .style(theme::status_badge_style(tone))
    .into()
}

pub fn safe_mode_banner<'a>(reason: &'a str) -> Element<'a, Message> {
    container(
        row![
            status_badge("Modo Seguro", BadgeTone::Warning),
            column![
                text("O daemon iniciou em modo seguro e ignorou o perfil de boot.")
                    .font(theme::font_ui_medium())
                    .size(theme::TEXT_BODY)
                    .color(theme::SEMANTIC_WARN),
                text(format!("Motivo: {reason}"))
                    .font(theme::font_mono())
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_PRIMARY),
            ]
            .spacing(2)
            .width(Length::Fill),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding(12)
    .width(Length::Fill)
    .style(theme::warning_banner_style)
    .into()
}

pub fn rollback_banner<'a>(
    pending: &'a PendingDisplayChange,
    secs: u64,
    busy: bool,
) -> Element<'a, Message> {
    container(
        row![
            status_badge(format!("Rollback em {secs}s"), BadgeTone::Warning),
            column![
                text("Confirmar novo modo de display?")
                    .font(theme::font_ui_semibold())
                    .size(theme::TEXT_BODY)
                    .color(theme::TEXT_PRIMARY),
                text(&pending.summary)
                    .font(theme::font_mono())
                    .size(theme::TEXT_LABEL)
                    .color(theme::TEXT_SECONDARY),
            ]
            .spacing(2)
            .width(Length::Fill),
            button(text("Reverter agora").size(theme::TEXT_BODY))
                .padding([5.0, 12.0])
                .style(theme::secondary_button_style)
                .on_press_maybe((!busy).then_some(Message::RevertDisplayChange)),
            button(
                text("Manter configuracao")
                    .font(theme::font_ui_semibold())
                    .size(theme::TEXT_BODY),
            )
            .padding([5.0, 12.0])
            .style(theme::primary_button_style)
            .on_press_maybe((!busy).then_some(Message::ConfirmDisplayChange)),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding(12)
    .width(Length::Fill)
    .style(theme::warning_banner_style)
    .into()
}

pub fn offline_service_banner<'a>(
    title: &'a str,
    err: &'a str,
    hint: &'a str,
    reconnect_msg: Message,
) -> Element<'a, Message> {
    container(
        column![
            text(title)
                .font(theme::font_ui_semibold())
                .size(theme::TEXT_APP_TITLE)
                .color(theme::SEMANTIC_ERR),
            text(err)
                .font(theme::font_mono())
                .size(theme::TEXT_LABEL)
                .color(theme::TEXT_PRIMARY)
                .width(Length::Fill),
            text(hint)
                .font(theme::font_ui())
                .size(theme::TEXT_LABEL)
                .color(theme::TEXT_SECONDARY)
                .width(Length::Fill),
            button(
                text("Tentar reconectar")
                    .font(theme::font_ui_medium())
                    .size(theme::TEXT_BODY),
            )
            .padding([6.0, 14.0])
            .style(theme::primary_button_style)
            .on_press(reconnect_msg),
        ]
        .spacing(8)
        .width(Length::Fill),
    )
    .padding(16)
    .width(Length::Fill)
    .style(theme::error_banner_style)
    .into()
}

/// Logo geometrico minimalista `N` (moldura `#1d2128` + borda `#76b900` + `N` verde).
pub struct LogoCanvas;

impl LogoCanvas {
    pub fn element<'a>(size: f32) -> Element<'a, Message> {
        canvas::Canvas::new(Self)
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .into()
    }
}

impl canvas::Program<Message> for LogoCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let s = bounds.width.min(bounds.height);
        let pad = s * 0.08;
        let rect_size = s - pad * 2.0;

        let outer = Path::rounded_rectangle(
            Point::new(pad, pad),
            Size::new(rect_size, rect_size),
            (s * 0.16).into(),
        );
        frame.fill(&outer, theme::BG_PANEL);
        frame.stroke(
            &outer,
            Stroke::default()
                .with_color(theme::ACCENT_NV)
                .with_width((s * 0.07).max(1.2)),
        );

        let left = s * 0.30;
        let right = s * 0.70;
        let top = s * 0.27;
        let bottom = s * 0.73;
        let n_path = Path::new(|b| {
            b.move_to(Point::new(left, bottom));
            b.line_to(Point::new(left, top));
            b.line_to(Point::new(right, bottom));
            b.line_to(Point::new(right, top));
        });
        frame.stroke(
            &n_path,
            Stroke::default()
                .with_color(theme::ACCENT_NV)
                .with_width((s * 0.12).max(2.0)),
        );

        vec![frame.into_geometry()]
    }
}
