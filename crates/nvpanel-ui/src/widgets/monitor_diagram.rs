//! Diagrama flat dos monitores conectados (Tela 6) com `canvas::Cache`.

use crate::app::NvPanelApp;
use crate::state::Message;
use crate::theme::{self, BadgeTone};
use crate::views::status_badge;
use iced::alignment;
use iced::mouse;
use iced::widget::canvas::{self, Canvas, Geometry, Path, Stroke, Text};
use iced::widget::{button, column, container, row, text, Space};
use iced::{Alignment, Element, Length, Pixels, Point, Rectangle, Renderer, Size, Theme};
use nvpanel_core::DisplayOutputInfo;

pub struct MonitorDiagramCanvas<'a> {
    pub outputs: &'a [DisplayOutputInfo],
    pub selected_output: Option<&'a str>,
    pub cache: &'a canvas::Cache,
}

impl canvas::Program<Message> for MonitorDiagramCanvas<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let geom = self.cache.draw(renderer, bounds.size(), |frame| {
            frame.fill(
                &Path::rectangle(Point::ORIGIN, bounds.size()),
                theme::BG_APP,
            );

            let visible: Vec<&DisplayOutputInfo> = self
                .outputs
                .iter()
                .filter(|o| o.connected || self.outputs.len() <= 1)
                .collect();
            if visible.is_empty() {
                return;
            }

            let count = visible.len() as f32;
            let gap = 16.0;
            let pad_x = 18.0;
            let pad_y = 14.0;
            let max_card_w = 210.0;
            let avail_w = (bounds.width - pad_x * 2.0 - gap * (count - 1.0)).max(80.0);
            let card_w = (avail_w / count).min(max_card_w);
            let card_h = (bounds.height - pad_y * 2.0).clamp(52.0, 86.0);
            let total_w = card_w * count + gap * (count - 1.0);
            let start_x = (bounds.width - total_w) * 0.5;
            let start_y = (bounds.height - card_h) * 0.5;

            for (i, out) in visible.iter().enumerate() {
                let selected = self.selected_output == Some(out.name.as_str());
                let x = start_x + i as f32 * (card_w + gap);
                let rect = Path::rounded_rectangle(
                    Point::new(x, start_y),
                    Size::new(card_w, card_h),
                    theme::RADIUS_CARD.into(),
                );
                frame.fill(
                    &rect,
                    if selected {
                        theme::BG_PANEL
                    } else {
                        theme::BG_SURFACE
                    },
                );
                frame.stroke(
                    &rect,
                    Stroke::default()
                        .with_color(if selected {
                            theme::ACCENT_NV
                        } else {
                            theme::BORDER
                        })
                        .with_width(if selected { 2.0 } else { 1.0 }),
                );

                // Pequeno pedestal geometrico flat abaixo do monitor
                let stand_w = 28.0;
                let stand = Path::rectangle(
                    Point::new(x + (card_w - stand_w) * 0.5, start_y + card_h),
                    Size::new(stand_w, 4.0),
                );
                frame.fill(&stand, theme::BORDER_STRONG);

                let mode_str = out
                    .modes
                    .iter()
                    .find(|m| m.id == out.current_mode_id)
                    .map(|m| {
                        format!(
                            "{}x{} @ {:.0} Hz",
                            m.width,
                            m.height,
                            f64::from(m.refresh_mhz) / 1000.0
                        )
                    })
                    .unwrap_or_else(|| String::from("Sem modo"));

                frame.fill_text(Text {
                    content: format!("{} · {}", out.id, out.name),
                    position: Point::new(x + card_w * 0.5, start_y + card_h * 0.36),
                    color: if selected {
                        theme::ACCENT_NV
                    } else {
                        theme::TEXT_PRIMARY
                    },
                    size: Pixels(theme::TEXT_BODY),
                    font: theme::font_mono_semibold(),
                    horizontal_alignment: alignment::Horizontal::Center,
                    vertical_alignment: alignment::Vertical::Center,
                    ..Text::default()
                });
                frame.fill_text(Text {
                    content: mode_str,
                    position: Point::new(x + card_w * 0.5, start_y + card_h * 0.68),
                    color: theme::TEXT_SECONDARY,
                    size: Pixels(theme::TEXT_MICRO),
                    font: theme::font_mono(),
                    horizontal_alignment: alignment::Horizontal::Center,
                    vertical_alignment: alignment::Vertical::Center,
                    ..Text::default()
                });
            }

            frame.stroke(
                &Path::rectangle(Point::ORIGIN, bounds.size()),
                Stroke::default().with_color(theme::BORDER).with_width(1.0),
            );
        });

        vec![geom]
    }
}

/// Secao completa de selecao de monitores com diagrama flat cacheado + cards clicaveis.
pub fn view_monitors_section(app: &NvPanelApp) -> Element<'_, Message> {
    let diagram = Canvas::new(MonitorDiagramCanvas {
        outputs: &app.outputs,
        selected_output: app.selected_output.as_deref(),
        cache: &app.chart_caches.monitor_diagram,
    })
    .width(Length::Fill)
    .height(Length::Fixed(110.0));

    let mut monitors_row = row![].spacing(12).width(Length::Fill);
    for out in &app.outputs {
        if !out.connected && app.outputs.len() > 1 {
            continue;
        }
        let selected = app.selected_output.as_deref() == Some(out.name.as_str());
        let cur_mode_str = out
            .modes
            .iter()
            .find(|m| m.id == out.current_mode_id)
            .map(|m| {
                format!(
                    "{}x{} @ {:.0} Hz",
                    m.width,
                    m.height,
                    f64::from(m.refresh_mhz) / 1000.0
                )
            })
            .unwrap_or_else(|| String::from("Sem modo"));
        let role_label = if out.enabled {
            format!("{} · {} · Principal", out.id, out.name)
        } else {
            format!("{} · {} · Desativado", out.id, out.name)
        };
        let card = button(
            container(
                column![
                    row![
                        text(role_label)
                            .font(theme::font_mono_semibold())
                            .size(theme::TEXT_BODY)
                            .color(if selected {
                                theme::ACCENT_NV
                            } else {
                                theme::TEXT_PRIMARY
                            }),
                        Space::with_width(Length::Fill),
                        if out.hdr_enabled {
                            status_badge("HDR", BadgeTone::Accent)
                        } else {
                            status_badge("SDR", BadgeTone::Neutral)
                        },
                    ]
                    .align_y(Alignment::Center),
                    text(cur_mode_str)
                        .font(theme::font_mono())
                        .size(theme::TEXT_LABEL)
                        .color(theme::TEXT_SECONDARY),
                ]
                .spacing(6)
                .width(Length::Fill),
            )
            .padding(12)
            .width(Length::Fixed(280.0))
            .style(theme::monitor_card_style(selected)),
        )
        .padding(0)
        .style(theme::ghost_button_style(false))
        .on_press(Message::SelectOutput(out.name.clone()));

        monitors_row = monitors_row.push(card);
    }

    column![diagram, monitors_row]
        .spacing(12)
        .width(Length::Fill)
        .into()
}
