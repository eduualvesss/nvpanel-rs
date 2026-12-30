//! Curva Tensao / Frequencia (V/F) interativa (Tela 4) com `canvas::Cache` puramente vetorial,
//! crosshair vetorial no hover e rotulos nativos externos para eixos X/Y e estado vazio.

use crate::state::Message;
use crate::theme;
use crate::widgets::{
    canvas_frame_size_for_bounds, compact_plot_rect, draw_dashed_h_line, draw_dashed_v_line,
    draw_h_line, draw_v_line, map_to_plot, stroke_dashed_polyline_safe, stroke_polyline_safe,
    unmap_from_plot, x_axis_labels, y_axis_labels, DashStyle,
};
use iced::event;
use iced::mouse;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path, Stroke};
use iced::widget::{column, container, row, stack, text, Space};
use iced::{Alignment, Element, Length, Point, Rectangle, Renderer, Theme};
use nvpanel_core::{
    effective_vf_freq_khz, VfPoint, VF_POINT_OFFSET_MAX_KHZ, VF_POINT_OFFSET_MIN_KHZ,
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
    pub clock_step_khz: i32,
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
        let Some(plot) = compact_plot_rect(bounds.size()) else {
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
                            let step = self.clock_step_khz.max(1) as f32;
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
        let frame_size = canvas_frame_size_for_bounds(bounds);
        let base_geom = self.cache.draw(renderer, frame_size, |frame| {
            frame.fill(
                &Path::rectangle(Point::ORIGIN, bounds.size()),
                theme::BG_APP,
            );

            let Some(plot) = compact_plot_rect(bounds.size()) else {
                return;
            };
            let Some(cb) = vf_chart_bounds(self.points, self.staged_offsets) else {
                frame.stroke(
                    &Path::rectangle(plot.position(), plot.size()),
                    Stroke::default().with_color(theme::BORDER).with_width(1.0),
                );
                return;
            };

            draw_vf_grid(frame, plot);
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

        let Some(plot) = compact_plot_rect(bounds.size()) else {
            return vec![base_geom];
        };
        if vf_chart_bounds(self.points, self.staged_offsets).is_none() {
            return vec![base_geom];
        }
        let Some(pos) = cursor.position_in(bounds).filter(|p| plot.contains(*p)) else {
            return vec![base_geom];
        };

        let mut overlay = Frame::new(renderer, frame_size);
        draw_vf_crosshair(&mut overlay, plot, pos);
        vec![base_geom, overlay.into_geometry()]
    }
}

fn draw_vf_grid(frame: &mut Frame, plot: Rectangle) {
    for i in 0..=4 {
        let t = i as f32 / 4.0;
        let y = plot.y + plot.height * (1.0 - t);
        draw_h_line(
            frame,
            plot.x,
            plot.x + plot.width,
            y,
            1.0,
            theme::CHART_GRID,
        );

        let x = plot.x + plot.width * t;
        draw_v_line(
            frame,
            x,
            plot.y,
            plot.y + plot.height,
            1.0,
            theme::CHART_GRID,
        );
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
        stroke_dashed_polyline_safe(
            frame,
            &stock_pts,
            DashStyle {
                thickness: 1.5,
                dash: 5.0,
                gap: 4.0,
                color: theme::CHART_REF_LINE,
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
        stroke_polyline_safe(frame, &active_pts, 2.0, theme::ACCENT_NV);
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

fn draw_vf_crosshair(frame: &mut Frame, plot: Rectangle, pos: Point) {
    draw_dashed_v_line(
        frame,
        pos.x,
        plot.y,
        plot.y + plot.height,
        DashStyle {
            thickness: 1.0,
            dash: 3.0,
            gap: 3.0,
            color: theme::BORDER_STRONG,
        },
    );
    draw_dashed_h_line(
        frame,
        plot.x,
        plot.x + plot.width,
        pos.y,
        DashStyle {
            thickness: 1.0,
            dash: 3.0,
            gap: 3.0,
            color: theme::BORDER,
        },
    );
}

/// Compoe `InteractiveVfCurveChart` puramente vetorial com rotulos nativos externos
/// para eixos MHz / mV e mensagem de estado vazio (sem texto dentro do `Canvas`).
pub fn view_vf_curve_chart<'a>(
    points: &'a [VfPoint],
    staged_offsets: &'a BTreeMap<u8, i32>,
    selected_idx: Option<usize>,
    editable: bool,
    clock_step_khz: i32,
    cache: &'a canvas::Cache,
) -> Element<'a, Message> {
    let chart_h = 310.0;
    let y_w = 48.0;

    let canvas_el: Element<'a, Message> = Canvas::new(InteractiveVfCurveChart {
        points,
        staged_offsets,
        selected_idx,
        editable,
        clock_step_khz,
        cache,
    })
    .width(Length::Fill)
    .height(Length::Fixed(chart_h))
    .into();

    let Some(cb) = vf_chart_bounds(points, staged_offsets) else {
        return stack![
            canvas_el,
            container(
                text("Nenhum ponto V/F lido via NvAPI.")
                    .font(theme::font_ui())
                    .size(theme::TEXT_BODY)
                    .color(theme::TEXT_MUTED),
            )
            .center_x(Length::Fill)
            .center_y(Length::Fixed(chart_h)),
        ]
        .width(Length::Fill)
        .height(Length::Fixed(chart_h))
        .into();
    };

    let mut y_col = column![].width(Length::Fill).height(Length::Fill);
    for (idx, lbl) in y_axis_labels(cb.min_mhz, cb.max_mhz, "")
        .into_iter()
        .enumerate()
    {
        if idx > 0 {
            y_col = y_col.push(Space::with_height(Length::Fill));
        }
        y_col = y_col.push(
            container(
                text(lbl)
                    .font(theme::font_mono())
                    .size(theme::TEXT_MICRO)
                    .color(theme::TEXT_MUTED),
            )
            .align_right(Length::Fill),
        );
    }
    let y_axis = container(y_col)
        .width(Length::Fixed(y_w))
        .height(Length::Fixed(chart_h))
        .padding([4.0, 0.0]);

    let mut x_row = row![Space::with_width(Length::Fixed(y_w + 6.0))]
        .align_y(Alignment::Center)
        .width(Length::Fill);
    for (idx, lbl) in x_axis_labels(cb.min_mv, cb.max_mv, " mV")
        .into_iter()
        .enumerate()
    {
        if idx > 0 {
            x_row = x_row.push(Space::with_width(Length::Fill));
        }
        x_row = x_row.push(
            text(lbl)
                .font(theme::font_mono())
                .size(theme::TEXT_MICRO)
                .color(theme::TEXT_MUTED),
        );
    }

    column![
        row![y_axis, canvas_el].spacing(6).width(Length::Fill),
        x_row,
    ]
    .spacing(6)
    .width(Length::Fill)
    .into()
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
