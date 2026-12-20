//! Grafico de linha flat em tempo real (Tela 2: grid 2x2 de telemetria) com `canvas::Cache`.

use crate::state::Message;
use crate::theme;
use crate::widgets::{inner_plot_rect, map_to_plot};
use iced::alignment;
use iced::mouse;
use iced::widget::canvas::{self, Geometry, Path, Stroke, Text};
use iced::{Color, Pixels, Point, Rectangle, Renderer, Theme};

pub struct RealtimeLineChart<'a> {
    pub values: Vec<f32>,
    pub y_min: f32,
    pub y_max: f32,
    pub unit: &'static str,
    pub line_color: Color,
    pub cache: &'a canvas::Cache,
}

impl canvas::Program<Message> for RealtimeLineChart<'_> {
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
            let bg = Path::rectangle(Point::ORIGIN, bounds.size());
            frame.fill(&bg, theme::BG_APP);

            let Some(plot) = inner_plot_rect(bounds.size()) else {
                return;
            };

            let y_lo = self.y_min;
            let y_hi = self.y_max.max(y_lo + 1.0);

            for i in 0..=4 {
                let t = i as f32 / 4.0;
                let val = y_lo + (y_hi - y_lo) * t;
                let y = plot.y + plot.height * (1.0 - t);
                let line = Path::line(Point::new(plot.x, y), Point::new(plot.x + plot.width, y));
                frame.stroke(
                    &line,
                    Stroke::default()
                        .with_color(theme::CHART_GRID)
                        .with_width(1.0),
                );
                frame.fill_text(Text {
                    content: format!("{val:.0}{}", self.unit),
                    position: Point::new(plot.x - 6.0, y),
                    color: theme::TEXT_MUTED,
                    size: Pixels(theme::TEXT_MICRO),
                    font: theme::font_mono(),
                    horizontal_alignment: alignment::Horizontal::Right,
                    vertical_alignment: alignment::Vertical::Center,
                    ..Text::default()
                });
            }

            if self.values.len() >= 2 {
                let max_idx = (self.values.len() - 1) as f32;
                let pts: Vec<Point> = self
                    .values
                    .iter()
                    .enumerate()
                    .map(|(idx, &v)| map_to_plot(idx as f32, v, 0.0, max_idx, y_lo, y_hi, plot))
                    .collect();

                let fill_color = Color::from_rgba(
                    self.line_color.r,
                    self.line_color.g,
                    self.line_color.b,
                    0.14,
                );
                let fill_path = Path::new(|b| {
                    b.move_to(Point::new(pts[0].x, plot.y + plot.height));
                    for &pt in &pts {
                        b.line_to(pt);
                    }
                    if let Some(last) = pts.last() {
                        b.line_to(Point::new(last.x, plot.y + plot.height));
                    }
                    b.close();
                });
                frame.fill(&fill_path, fill_color);

                let stroke_path = Path::new(|b| {
                    b.move_to(pts[0]);
                    for &pt in pts.iter().skip(1) {
                        b.line_to(pt);
                    }
                });
                frame.stroke(
                    &stroke_path,
                    Stroke::default()
                        .with_color(self.line_color)
                        .with_width(1.75),
                );
            } else {
                frame.fill_text(Text {
                    content: String::from("Aguardando amostras de telemetria..."),
                    position: Point::new(plot.x + plot.width * 0.5, plot.y + plot.height * 0.5),
                    color: theme::TEXT_MUTED,
                    size: Pixels(theme::TEXT_LABEL),
                    font: theme::font_ui(),
                    horizontal_alignment: alignment::Horizontal::Center,
                    vertical_alignment: alignment::Vertical::Center,
                    ..Text::default()
                });
            }

            let border = Path::rectangle(plot.position(), plot.size());
            frame.stroke(
                &border,
                Stroke::default().with_color(theme::BORDER).with_width(1.0),
            );
        });

        vec![geom]
    }
}
