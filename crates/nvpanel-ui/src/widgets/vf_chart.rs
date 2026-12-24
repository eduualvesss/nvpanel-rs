//! Curva Tensao / Frequencia (V/F) interativa (Tela 4) com `canvas::Cache` para camada base
//! e overlay leve para crosshair/tooltip.

use crate::state::Message;
use crate::theme;
use crate::widgets::{inner_plot_rect, map_to_plot, unmap_from_plot};
use iced::alignment;
use iced::event;
use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, LineDash, Path, Stroke, Text};
use iced::{Pixels, Point, Rectangle, Renderer, Size, Theme};
use nvpanel_core::{
    effective_vf_freq_khz, VfPoint, VF_PASCAL_CLOCK_STEP_KHZ, VF_POINT_OFFSET_MAX_KHZ,
    VF_POINT_OFFSET_MIN_KHZ,
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct VfChartBounds {
    pub min_mv: f32,
    pub max_mv: f32,
    pub min_mhz: f32,
    pub max_mhz: f32,
}

pub fn vf_chart_bounds(
    points: &[VfPoint],
    staged_offsets: &BTreeMap<u8, i32>,
) -> Option<VfChartBounds> {
    if points.is_empty() {
        return None;
    }
    let mut min_mv = f32::INFINITY;
    let mut max_mv = f32::NEG_INFINITY;
    let mut min_mhz = f32::INFINITY;
    let mut max_mhz = f32::NEG_INFINITY;

    for p in points {
        let mv = p.voltage_uv as f32 / 1000.0;
        let base_mhz = p.base_freq_khz as f32 / 1000.0;
        let eff_khz = effective_vf_khz(p, staged_offsets);
        let eff_mhz = eff_khz as f32 / 1000.0;
        min_mv = min_mv.min(mv);
        max_mv = max_mv.max(mv);
        min_mhz = min_mhz.min(base_mhz).min(eff_mhz);
        max_mhz = max_mhz.max(base_mhz).max(eff_mhz);
    }
    if (max_mv - min_mv).abs() < 1.0 {
        min_mv = (min_mv - 25.0).max(0.0);
        max_mv += 25.0;
    }
    let pad = ((max_mhz - min_mhz) * 0.1).max(60.0);
    Some(VfChartBounds {
        min_mv,
        max_mv,
        min_mhz: (min_mhz - pad).max(0.0),
        max_mhz: max_mhz + pad,
    })
}

pub fn effective_vf_khz(p: &VfPoint, staged_offsets: &BTreeMap<u8, i32>) -> u32 {
    if let Some(&off) = staged_offsets.get(&p.index) {
        effective_vf_freq_khz(p.base_freq_khz, off)
    } else {
        p.effective_freq_khz
    }
}

pub struct InteractiveVfCurveChart<'a> {
    pub points: &'a [VfPoint],
    pub staged_offsets: &'a BTreeMap<u8, i32>,
    pub selected_idx: Option<usize>,
    pub editable: bool,
    pub cache: &'a canvas::Cache,
}

#[derive(Default)]
pub struct VfDragState {
    dragging_point_idx: Option<usize>,
}

impl canvas::Program<Message> for InteractiveVfCurveChart<'_> {
    type State = VfDragState;

    fn update(
        &self,
        state: &mut Self::State,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (event::Status, Option<Message>) {
        let Some(plot) = inner_plot_rect(bounds.size()) else {
            return (event::Status::Ignored, None);
        };
        let Some(chart_bounds) = vf_chart_bounds(self.points, self.staged_offsets) else {
            return (event::Status::Ignored, None);
        };

        let Some(pos) = cursor.position_in(bounds) else {
            if matches!(
                event,
                canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            ) {
                state.dragging_point_idx = None;
            }
            return (event::Status::Ignored, None);
        };

        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let mut best: Option<(usize, f32)> = None;
                for (i, p) in self.points.iter().enumerate() {
                    let eff_mhz = effective_vf_khz(p, self.staged_offsets) as f32 / 1000.0;
                    let pt = map_to_plot(
                        p.voltage_uv as f32 / 1000.0,
                        eff_mhz,
                        chart_bounds.min_mv,
                        chart_bounds.max_mv,
                        chart_bounds.min_mhz,
                        chart_bounds.max_mhz,
                        plot,
                    );
                    let dx = pt.x - pos.x;
                    let dy = pt.y - pos.y;
                    let dist = (dx * dx + dy * dy).sqrt();
                    if dist <= 16.0 && best.is_none_or(|(_, bd)| dist < bd) {
                        best = Some((i, dist));
                    }
                }
                if let Some((idx, _)) = best {
                    if self.editable {
                        state.dragging_point_idx = Some(idx);
                    }
                    return (event::Status::Captured, Some(Message::VfPointSelected(idx)));
                }
                (event::Status::Ignored, None)
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if self.editable {
                    if let Some(idx) = state.dragging_point_idx {
                        if let Some(p) = self.points.get(idx) {
                            let (_, new_mhz) = unmap_from_plot(
                                pos,
                                chart_bounds.min_mv,
                                chart_bounds.max_mv,
                                chart_bounds.min_mhz,
                                chart_bounds.max_mhz,
                                plot,
                            );
                            let base_mhz = p.base_freq_khz as f32 / 1000.0;
                            let raw_delta_khz = (new_mhz - base_mhz) * 1000.0;
                            let step = VF_PASCAL_CLOCK_STEP_KHZ as f32;
                            let offset_khz = ((raw_delta_khz / step).round() * step).round() as i32;
                            let clamped =
                                offset_khz.clamp(VF_POINT_OFFSET_MIN_KHZ, VF_POINT_OFFSET_MAX_KHZ);
                            return (
                                event::Status::Captured,
                                Some(Message::VfPointDragged(p.index, clamped)),
                            );
                        }
                    }
                }
                (event::Status::Ignored, None)
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.dragging_point_idx.take().is_some() {
                    return (event::Status::Captured, None);
                }
                (event::Status::Ignored, None)
            }
            _ => (event::Status::Ignored, None),
        }
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let base_geom = self.cache.draw(renderer, bounds.size(), |frame| {
            frame.fill(
                &Path::rectangle(Point::ORIGIN, bounds.size()),
                theme::BG_APP,
            );

            let Some(plot) = inner_plot_rect(bounds.size()) else {
                return;
            };
            let Some(cb) = vf_chart_bounds(self.points, self.staged_offsets) else {
                frame.fill_text(Text {
                    content: String::from("Nenhum ponto V/F lido via NvAPI."),
                    position: Point::new(plot.x + plot.width * 0.5, plot.y + plot.height * 0.5),
                    color: theme::TEXT_MUTED,
                    size: Pixels(theme::TEXT_BODY),
                    font: theme::font_ui(),
                    horizontal_alignment: alignment::Horizontal::Center,
                    vertical_alignment: alignment::Vertical::Center,
                    ..Text::default()
                });
                return;
            };

            draw_vf_grid(frame, plot, &cb);
            draw_vf_curves(
                frame,
                plot,
                &cb,
                self.points,
                self.staged_offsets,
                self.selected_idx,
            );

            frame.stroke(
                &Path::rectangle(plot.position(), plot.size()),
                Stroke::default().with_color(theme::BORDER).with_width(1.0),
            );
        });

        let Some(plot) = inner_plot_rect(bounds.size()) else {
            return vec![base_geom];
        };
        let Some(cb) = vf_chart_bounds(self.points, self.staged_offsets) else {
            return vec![base_geom];
        };
        let Some(pos) = cursor.position_in(bounds).filter(|p| plot.contains(*p)) else {
            return vec![base_geom];
        };

        let mut overlay = Frame::new(renderer, bounds.size());
        draw_vf_crosshair(&mut overlay, plot, &cb, pos);
        vec![base_geom, overlay.into_geometry()]
    }
}

fn draw_vf_grid(frame: &mut Frame, plot: Rectangle, cb: &VfChartBounds) {
    for i in 0..=4 {
        let t = i as f32 / 4.0;
        let mhz = cb.min_mhz + (cb.max_mhz - cb.min_mhz) * t;
        let y = plot.y + plot.height * (1.0 - t);
        frame.stroke(
            &Path::line(Point::new(plot.x, y), Point::new(plot.x + plot.width, y)),
            Stroke::default()
                .with_color(theme::CHART_GRID)
                .with_width(1.0),
        );
        frame.fill_text(Text {
            content: format!("{mhz:.0}"),
            position: Point::new(plot.x - 6.0, y),
            color: theme::TEXT_MUTED,
            size: Pixels(theme::TEXT_MICRO),
            font: theme::font_mono(),
            horizontal_alignment: alignment::Horizontal::Right,
            vertical_alignment: alignment::Vertical::Center,
            ..Text::default()
        });

        let mv = cb.min_mv + (cb.max_mv - cb.min_mv) * t;
        let x = plot.x + plot.width * t;
        frame.stroke(
            &Path::line(Point::new(x, plot.y), Point::new(x, plot.y + plot.height)),
            Stroke::default()
                .with_color(theme::CHART_GRID)
                .with_width(1.0),
        );
        frame.fill_text(Text {
            content: format!("{mv:.0} mV"),
            position: Point::new(x, plot.y + plot.height + 12.0),
            color: theme::TEXT_MUTED,
            size: Pixels(theme::TEXT_MICRO),
            font: theme::font_mono(),
            horizontal_alignment: alignment::Horizontal::Center,
            vertical_alignment: alignment::Vertical::Center,
            ..Text::default()
        });
    }
}

fn draw_vf_curves(
    frame: &mut Frame,
    plot: Rectangle,
    cb: &VfChartBounds,
    points: &[VfPoint],
    staged_offsets: &BTreeMap<u8, i32>,
    selected_idx: Option<usize>,
) {
    let stock_pts: Vec<Point> = points
        .iter()
        .map(|p| {
            map_to_plot(
                p.voltage_uv as f32 / 1000.0,
                p.base_freq_khz as f32 / 1000.0,
                cb.min_mv,
                cb.max_mv,
                cb.min_mhz,
                cb.max_mhz,
                plot,
            )
        })
        .collect();
    if stock_pts.len() >= 2 {
        let stock_path = Path::new(|b| {
            b.move_to(stock_pts[0]);
            for &pt in stock_pts.iter().skip(1) {
                b.line_to(pt);
            }
        });
        frame.stroke(
            &stock_path,
            Stroke {
                style: canvas::Style::Solid(theme::CHART_REF_LINE),
                width: 1.5,
                line_dash: LineDash {
                    segments: &[5.0, 4.0],
                    offset: 0,
                },
                ..Stroke::default()
            },
        );
    }

    let active_pts: Vec<Point> = points
        .iter()
        .map(|p| {
            map_to_plot(
                p.voltage_uv as f32 / 1000.0,
                effective_vf_khz(p, staged_offsets) as f32 / 1000.0,
                cb.min_mv,
                cb.max_mv,
                cb.min_mhz,
                cb.max_mhz,
                plot,
            )
        })
        .collect();
    if active_pts.len() >= 2 {
        let active_path = Path::new(|b| {
            b.move_to(active_pts[0]);
            for &pt in active_pts.iter().skip(1) {
                b.line_to(pt);
            }
        });
        frame.stroke(
            &active_path,
            Stroke::default()
                .with_color(theme::ACCENT_NV)
                .with_width(2.0),
        );
    }

    let step = if active_pts.len() > 40 { 2 } else { 1 };
    for (i, &pt) in active_pts.iter().enumerate() {
        let is_sel = selected_idx == Some(i);
        if !is_sel && i % step != 0 {
            continue;
        }
        let r = if is_sel { 5.0 } else { 2.8 };
        let c = if is_sel {
            theme::TEXT_PRIMARY
        } else {
            theme::ACCENT_NV
        };
        let dot = Path::circle(pt, r);
        frame.fill(&dot, c);
        if is_sel {
            frame.stroke(
                &dot,
                Stroke::default()
                    .with_color(theme::ACCENT_NV)
                    .with_width(2.0),
            );
        }
    }
}

fn draw_vf_crosshair(frame: &mut Frame, plot: Rectangle, cb: &VfChartBounds, pos: Point) {
    frame.stroke(
        &Path::line(
            Point::new(pos.x, plot.y),
            Point::new(pos.x, plot.y + plot.height),
        ),
        Stroke {
            style: canvas::Style::Solid(theme::BORDER_STRONG),
            width: 1.0,
            line_dash: LineDash {
                segments: &[3.0, 3.0],
                offset: 0,
            },
            ..Stroke::default()
        },
    );
    let (mv, mhz) = unmap_from_plot(pos, cb.min_mv, cb.max_mv, cb.min_mhz, cb.max_mhz, plot);
    let tip_text = format!("{mv:.0} mV | {mhz:.0} MHz");
    let tip_w = 136.0;
    let tip_x = (pos.x + 10.0).min(plot.x + plot.width - tip_w);
    let tip_y = (pos.y - 26.0).max(plot.y + 4.0);
    let tip_box = Path::rounded_rectangle(
        Point::new(tip_x, tip_y),
        Size::new(tip_w, 20.0),
        theme::RADIUS_COMPACT.into(),
    );
    frame.fill(&tip_box, theme::BG_PANEL);
    frame.stroke(
        &tip_box,
        Stroke::default()
            .with_color(theme::BORDER_STRONG)
            .with_width(1.0),
    );
    frame.fill_text(Text {
        content: tip_text,
        position: Point::new(tip_x + 6.0, tip_y + 10.0),
        color: theme::TEXT_PRIMARY,
        size: Pixels(theme::TEXT_MICRO),
        font: theme::font_mono(),
        vertical_alignment: alignment::Vertical::Center,
        ..Text::default()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vf_bounds_and_effective_khz_work_deterministically() {
        let pts = vec![VfPoint {
            index: 0,
            voltage_uv: 800_000,
            base_freq_khz: 1_500_000,
            effective_freq_khz: 1_500_000,
            offset_khz: 0,
        }];
        let staged = BTreeMap::from([(0u8, 52_000i32)]);
        assert!(vf_chart_bounds(&pts, &staged)
            .is_some_and(|b| b.max_mv > b.min_mv && b.max_mhz > b.min_mhz));
        assert_eq!(effective_vf_khz(&pts[0], &staged), 1_552_000);
    }
}
