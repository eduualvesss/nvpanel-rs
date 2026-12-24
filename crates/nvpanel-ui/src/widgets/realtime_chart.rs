//! Grafico de linha flat em tempo real (Tela 2: grid 2x2 de telemetria) com `canvas::Cache`.

use crate::state::Message;
use crate::theme;
use crate::widgets::{inner_plot_rect, map_to_plot};
use iced::alignment;
use iced::mouse;
use iced::widget::canvas::{self, Geometry, LineDash, Path, Stroke, Text};
use iced::{Color, Pixels, Point, Rectangle, Renderer, Theme};

/// Dados sanitizados e projetados para renderizacao do grafico em tempo real.
#[derive(Debug, Clone, PartialEq)]
pub struct RealtimePlotData {
    pub y_lo: f32,
    pub y_hi: f32,
    pub points: Vec<Point>,
    pub reference_y: Option<f32>,
}

fn sanitize_y_bounds(y_min: f32, y_max: f32) -> (f32, f32) {
    let raw_lo = if y_min.is_finite() { y_min } else { 0.0 };
    let raw_hi = if y_max.is_finite() {
        y_max
    } else {
        raw_lo + 1.0
    };
    if raw_hi.is_finite() && raw_hi > raw_lo {
        (raw_lo, raw_hi)
    } else if (raw_lo + 1.0).is_finite() && raw_lo + 1.0 > raw_lo {
        (raw_lo, raw_lo + 1.0)
    } else {
        (0.0, 1.0)
    }
}

/// Sanitiza entradas (`NaN`/`Inf` e faixa Y degenerada) e projeta pontos dentro de `plot`.
pub fn build_realtime_plot_data(
    values: &[f32],
    y_min: f32,
    y_max: f32,
    plot: Rectangle,
) -> RealtimePlotData {
    let (y_lo, y_hi) = sanitize_y_bounds(y_min, y_max);
    let plot_valid = plot.x.is_finite()
        && plot.y.is_finite()
        && plot.width.is_finite()
        && plot.height.is_finite()
        && plot.width > 0.0
        && plot.height > 0.0;
    if !plot_valid {
        return RealtimePlotData {
            y_lo,
            y_hi,
            points: Vec::new(),
            reference_y: None,
        };
    }

    let finite_values: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
    match finite_values.as_slice() {
        [] => RealtimePlotData {
            y_lo,
            y_hi,
            points: Vec::new(),
            reference_y: None,
        },
        [single] => {
            let pt = map_to_plot(0.5, *single, 0.0, 1.0, y_lo, y_hi, plot);
            RealtimePlotData {
                y_lo,
                y_hi,
                points: vec![pt],
                reference_y: Some(pt.y),
            }
        }
        many => {
            let max_idx = (many.len() - 1) as f32;
            let points = many
                .iter()
                .enumerate()
                .map(|(idx, &v)| map_to_plot(idx as f32, v, 0.0, max_idx, y_lo, y_hi, plot))
                .collect();
            RealtimePlotData {
                y_lo,
                y_hi,
                points,
                reference_y: None,
            }
        }
    }
}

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

            let data = build_realtime_plot_data(&self.values, self.y_min, self.y_max, plot);
            let max_x = (bounds.width - 4.0).max(0.0);
            let max_tick_y = (bounds.height - theme::TEXT_MICRO - 1.0).max(0.0);

            for i in 0..=4 {
                let t = i as f32 / 4.0;
                let val = data.y_lo + (data.y_hi - data.y_lo) * t;
                let y = plot.y + plot.height * (1.0 - t);
                let line = Path::line(Point::new(plot.x, y), Point::new(plot.x + plot.width, y));
                frame.stroke(
                    &line,
                    Stroke::default()
                        .with_color(theme::CHART_GRID)
                        .with_width(1.0),
                );
                // Defesa contra panic no fallback tiny-skia: usar apenas Left/Top com coordenadas locais.
                let label_x = (plot.x - 44.0).clamp(2.0, max_x.max(2.0));
                let label_y = (y - theme::TEXT_MICRO * 0.6).clamp(0.0, max_tick_y);
                frame.fill_text(Text {
                    content: format!("{val:.0}{}", self.unit),
                    position: Point::new(label_x, label_y),
                    color: theme::TEXT_MUTED,
                    size: Pixels(theme::TEXT_MICRO),
                    font: theme::font_mono(),
                    horizontal_alignment: alignment::Horizontal::Left,
                    vertical_alignment: alignment::Vertical::Top,
                    ..Text::default()
                });
            }

            if data.points.len() >= 2 {
                if let (Some(&first), Some(&last)) = (data.points.first(), data.points.last()) {
                    let fill_color = Color::from_rgba(
                        self.line_color.r,
                        self.line_color.g,
                        self.line_color.b,
                        0.14,
                    );
                    let fill_path = Path::new(|b| {
                        b.move_to(Point::new(first.x, plot.y + plot.height));
                        for &pt in &data.points {
                            b.line_to(pt);
                        }
                        b.line_to(Point::new(last.x, plot.y + plot.height));
                        b.close();
                    });
                    frame.fill(&fill_path, fill_color);

                    let stroke_path = Path::new(|b| {
                        b.move_to(first);
                        for &pt in data.points.iter().skip(1) {
                            b.line_to(pt);
                        }
                    });
                    frame.stroke(
                        &stroke_path,
                        Stroke::default()
                            .with_color(self.line_color)
                            .with_width(1.75),
                    );

                    let last_dot = Path::circle(last, 3.5);
                    frame.fill(&last_dot, self.line_color);
                }
            } else if let (Some(&pt), Some(ref_y)) = (data.points.first(), data.reference_y) {
                let ref_line = Path::line(
                    Point::new(plot.x, ref_y),
                    Point::new(plot.x + plot.width, ref_y),
                );
                frame.stroke(
                    &ref_line,
                    Stroke {
                        style: canvas::Style::Solid(self.line_color),
                        width: 1.25,
                        line_dash: LineDash {
                            segments: &[4.0, 4.0],
                            offset: 0,
                        },
                        ..Stroke::default()
                    },
                );
                let dot = Path::circle(pt, 4.0);
                frame.fill(&dot, self.line_color);
            } else {
                let est_msg_w = 216.0_f32.min(plot.width);
                let msg_min_x = plot.x + 4.0;
                let msg_x = (plot.x + (plot.width - est_msg_w) * 0.5)
                    .clamp(msg_min_x, max_x.max(msg_min_x));
                let max_msg_y = (bounds.height - theme::TEXT_LABEL - 4.0).max(0.0);
                let msg_min_y = plot.y + 4.0;
                let msg_y = (plot.y + (plot.height - theme::TEXT_LABEL) * 0.5)
                    .clamp(msg_min_y, max_msg_y.max(msg_min_y));
                frame.fill_text(Text {
                    content: String::from("Aguardando amostras de telemetria..."),
                    position: Point::new(msg_x, msg_y),
                    color: theme::TEXT_MUTED,
                    size: Pixels(theme::TEXT_LABEL),
                    font: theme::font_ui(),
                    horizontal_alignment: alignment::Horizontal::Left,
                    vertical_alignment: alignment::Vertical::Top,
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

#[cfg(test)]
mod tests {
    use super::*;
    use iced::Size;

    fn test_plot() -> Rectangle {
        Rectangle::new(Point::new(48.0, 18.0), Size::new(300.0, 140.0))
    }

    fn assert_in_plot(pt: Point, plot: Rectangle) {
        assert!(
            pt.x.is_finite() && pt.y.is_finite(),
            "ponto nao finito: {pt:?}"
        );
        assert!(
            pt.x >= plot.x - 1e-4 && pt.x <= plot.x + plot.width + 1e-4,
            "x fora do plot: {pt:?} em {plot:?}"
        );
        assert!(
            pt.y >= plot.y - 1e-4 && pt.y <= plot.y + plot.height + 1e-4,
            "y fora do plot: {pt:?} em {plot:?}"
        );
    }

    #[test]
    fn build_plot_data_handles_zero_samples() {
        let plot = test_plot();
        let data = build_realtime_plot_data(&[], 20.0, 95.0, plot);
        assert_eq!(data.y_lo, 20.0);
        assert_eq!(data.y_hi, 95.0);
        assert!(data.points.is_empty());
        assert_eq!(data.reference_y, None);
    }

    #[test]
    fn build_plot_data_handles_single_sample_with_reference_line() {
        let plot = test_plot();
        let data = build_realtime_plot_data(&[57.5], 20.0, 95.0, plot);
        assert_eq!(data.points.len(), 1);
        assert!(data.reference_y.is_some());
        let pt = data.points[0];
        assert_in_plot(pt, plot);
        assert!((pt.x - (plot.x + plot.width * 0.5)).abs() < 1e-3);
        assert_eq!(data.reference_y, Some(pt.y));
    }

    #[test]
    fn build_plot_data_handles_multiple_samples() {
        let plot = test_plot();
        let data = build_realtime_plot_data(&[20.0, 57.5, 95.0], 20.0, 95.0, plot);
        assert_eq!(data.points.len(), 3);
        assert_eq!(data.reference_y, None);
        for &pt in &data.points {
            assert_in_plot(pt, plot);
        }
        assert!((data.points[0].x - plot.x).abs() < 1e-3);
        assert!((data.points[2].x - (plot.x + plot.width)).abs() < 1e-3);
        assert!((data.points[0].y - (plot.y + plot.height)).abs() < 1e-3);
        assert!((data.points[2].y - plot.y).abs() < 1e-3);
    }

    #[test]
    fn build_plot_data_sanitizes_nan_inf_and_degenerate_bounds() {
        let plot = test_plot();
        let mixed = [f32::NAN, 50.0, f32::INFINITY, f32::NEG_INFINITY, 80.0];
        let data = build_realtime_plot_data(&mixed, 50.0, 50.0, plot);
        assert!(data.y_lo.is_finite() && data.y_hi.is_finite() && data.y_hi > data.y_lo);
        assert_eq!(data.points.len(), 2);
        for &pt in &data.points {
            assert_in_plot(pt, plot);
        }

        let nan_bounds =
            build_realtime_plot_data(&[f32::NAN, f32::INFINITY], f32::NAN, f32::INFINITY, plot);
        assert!(nan_bounds.y_lo.is_finite() && nan_bounds.y_hi.is_finite());
        assert!(nan_bounds.y_hi > nan_bounds.y_lo);
        assert!(nan_bounds.points.is_empty());
        assert_eq!(nan_bounds.reference_y, None);

        let inverted = build_realtime_plot_data(&[10.0, 20.0], 100.0, 50.0, plot);
        assert!(inverted.y_lo.is_finite() && inverted.y_hi.is_finite());
        assert!(inverted.y_hi > inverted.y_lo);
        assert_eq!(inverted.points.len(), 2);
        for &pt in &inverted.points {
            assert_in_plot(pt, plot);
        }
    }
}
