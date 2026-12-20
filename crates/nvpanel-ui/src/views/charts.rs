//! Widgets vetoriais flat (`iced::widget::canvas`) do `nvpanel-ui`:
//! - `RealtimeLineChart` (Tela 2: grid 2x2 de telemetria)
//! - `InteractiveVfCurveChart` (Tela 4: stock tracejada + ativa `#76b900` + tooltip/drag)
//! - `InteractiveFanCurveChart` (Tela 5: 5 nos arrastaveis + linha vertical temp atual)
//! - `ColorPreviewCanvas` (Tela 7: paisagem geometrica + 12 swatches RGBCMY/cinzas ao vivo)

use crate::state::Message;
use crate::theme;
use iced::alignment;
use iced::event;
use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, LineDash, Path, Stroke, Text};
use iced::{Color, Pixels, Point, Rectangle, Renderer, Size, Theme};
use nvpanel_core::{ColorCalibration, FanCurvePoint, VfPoint};
use std::collections::BTreeMap;

const PAD_LEFT: f32 = 48.0;
const PAD_RIGHT: f32 = 16.0;
const PAD_TOP: f32 = 18.0;
const PAD_BOTTOM: f32 = 26.0;

pub fn map_to_plot(
    x: f32,
    y: f32,
    x_min: f32,
    x_max: f32,
    y_min: f32,
    y_max: f32,
    plot: Rectangle,
) -> Point {
    let x_span = x_max - x_min;
    let y_span = y_max - y_min;
    let tx = if x_span.abs() <= f32::EPSILON {
        0.5
    } else {
        ((x - x_min) / x_span).clamp(0.0, 1.0)
    };
    let ty = if y_span.abs() <= f32::EPSILON {
        0.5
    } else {
        ((y - y_min) / y_span).clamp(0.0, 1.0)
    };
    Point::new(plot.x + tx * plot.width, plot.y + plot.height * (1.0 - ty))
}

fn unmap_from_plot(
    p: Point,
    x_min: f32,
    x_max: f32,
    y_min: f32,
    y_max: f32,
    plot: Rectangle,
) -> (f32, f32) {
    let tx = ((p.x - plot.x) / plot.width).clamp(0.0, 1.0);
    let ty = (1.0 - (p.y - plot.y) / plot.height).clamp(0.0, 1.0);
    (x_min + tx * (x_max - x_min), y_min + ty * (y_max - y_min))
}

fn inner_plot_rect(bounds: Size) -> Option<Rectangle> {
    let width = bounds.width - PAD_LEFT - PAD_RIGHT;
    let height = bounds.height - PAD_TOP - PAD_BOTTOM;
    if width < 24.0 || height < 24.0 {
        return None;
    }
    Some(Rectangle::new(
        Point::new(PAD_LEFT, PAD_TOP),
        Size::new(width, height),
    ))
}

// =========================================================================
// 1. Grafico de Linha em Tempo Real (Tela 2)
// =========================================================================

pub struct RealtimeLineChart {
    pub values: Vec<f32>,
    pub y_min: f32,
    pub y_max: f32,
    pub unit: &'static str,
    pub line_color: Color,
}

impl canvas::Program<Message> for RealtimeLineChart {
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
        let bg = Path::rectangle(Point::ORIGIN, bounds.size());
        frame.fill(&bg, theme::BG_APP);

        let Some(plot) = inner_plot_rect(bounds.size()) else {
            return vec![frame.into_geometry()];
        };

        let y_lo = self.y_min;
        let y_hi = (self.y_max).max(y_lo + 1.0);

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
                .map(|(idx, &v)| {
                    map_to_plot(idx as f32, v, 0.0, max_idx, y_lo, y_hi, plot)
                })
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

        vec![frame.into_geometry()]
    }
}

// =========================================================================
// 2. Curva Tensao / Frequencia Interativa (Tela 4)
// =========================================================================

#[derive(Debug, Clone, PartialEq)]
pub struct VfChartBounds {
    pub min_mv: f32,
    pub max_mv: f32,
    pub min_mhz: f32,
    pub max_mhz: f32,
}

pub fn vf_chart_bounds(points: &[VfPoint], staged_offsets: &BTreeMap<u8, i32>) -> Option<VfChartBounds> {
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
        if off >= 0 {
            p.base_freq_khz.saturating_add(off as u32)
        } else {
            p.base_freq_khz.saturating_sub(off.unsigned_abs())
        }
    } else {
        p.effective_freq_khz
    }
}

pub struct InteractiveVfCurveChart<'a> {
    pub points: &'a [VfPoint],
    pub staged_offsets: &'a BTreeMap<u8, i32>,
    pub selected_idx: Option<usize>,
    pub editable: bool,
}

#[derive(Default)]
pub struct VfDragState {
    dragging_point_idx: Option<usize>,
}

impl<'a> canvas::Program<Message> for InteractiveVfCurveChart<'a> {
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
            if matches!(event, canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))) {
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
                            let raw_delta_mhz = new_mhz - base_mhz;
                            let snapped_mhz = (raw_delta_mhz / 13.0).round() * 13.0;
                            let offset_khz = (snapped_mhz * 1000.0).round() as i32;
                            let clamped = offset_khz.clamp(-500_000, 300_000);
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
        let mut frame = Frame::new(renderer, bounds.size());
        frame.fill(&Path::rectangle(Point::ORIGIN, bounds.size()), theme::BG_APP);

        let Some(plot) = inner_plot_rect(bounds.size()) else {
            return vec![frame.into_geometry()];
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
            return vec![frame.into_geometry()];
        };

        // Grid
        for i in 0..=4 {
            let t = i as f32 / 4.0;
            let mhz = cb.min_mhz + (cb.max_mhz - cb.min_mhz) * t;
            let y = plot.y + plot.height * (1.0 - t);
            frame.stroke(
                &Path::line(Point::new(plot.x, y), Point::new(plot.x + plot.width, y)),
                Stroke::default().with_color(theme::CHART_GRID).with_width(1.0),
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
                Stroke::default().with_color(theme::CHART_GRID).with_width(1.0),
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

        // Curva stock tracejada (#3b4452)
        let stock_pts: Vec<Point> = self
            .points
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

        // Curva ativa (#76b900)
        let active_pts: Vec<Point> = self
            .points
            .iter()
            .map(|p| {
                map_to_plot(
                    p.voltage_uv as f32 / 1000.0,
                    effective_vf_khz(p, self.staged_offsets) as f32 / 1000.0,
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
                Stroke::default().with_color(theme::ACCENT_NV).with_width(2.0),
            );
        }

        // Pontos selecionaveis (amostra espacada se > 32 ou selecionado)
        let step = if active_pts.len() > 40 { 2 } else { 1 };
        for (i, &pt) in active_pts.iter().enumerate() {
            let is_sel = self.selected_idx == Some(i);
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
                    Stroke::default().with_color(theme::ACCENT_NV).with_width(2.0),
                );
            }
        }

        // Crosshair e tooltip no cursor
        if let Some(pos) = cursor.position_in(bounds) {
            if plot.contains(pos) {
                frame.stroke(
                    &Path::line(Point::new(pos.x, plot.y), Point::new(pos.x, plot.y + plot.height)),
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
                    Stroke::default().with_color(theme::BORDER_STRONG).with_width(1.0),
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
        }

        frame.stroke(
            &Path::rectangle(plot.position(), plot.size()),
            Stroke::default().with_color(theme::BORDER).with_width(1.0),
        );
        vec![frame.into_geometry()]
    }
}

// =========================================================================
// 3. Curva de Ventoinha Interativa (Tela 5)
// =========================================================================

pub struct InteractiveFanCurveChart<'a> {
    pub points: &'a [FanCurvePoint],
    pub critical_temp_c: u8,
    pub live_temp_c: Option<u32>,
    pub live_fan_percent: Option<u8>,
}

#[derive(Default)]
pub struct FanDragState {
    dragging_idx: Option<usize>,
}

impl<'a> canvas::Program<Message> for InteractiveFanCurveChart<'a> {
    type State = FanDragState;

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
        let Some(pos) = cursor.position_in(bounds) else {
            if matches!(event, canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))) {
                state.dragging_idx = None;
            }
            return (event::Status::Ignored, None);
        };

        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let mut hit = None;
                for (i, p) in self.points.iter().enumerate() {
                    let pt = map_to_plot(
                        f32::from(p.temp_c),
                        f32::from(p.speed_percent),
                        20.0,
                        100.0,
                        0.0,
                        100.0,
                        plot,
                    );
                    let dx = pt.x - pos.x;
                    let dy = pt.y - pos.y;
                    let dist = (dx * dx + dy * dy).sqrt();
                    if dist <= 16.0 {
                        hit = Some(i);
                        break;
                    }
                }
                if let Some(idx) = hit {
                    state.dragging_idx = Some(idx);
                    return (event::Status::Captured, None);
                }
                (event::Status::Ignored, None)
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(idx) = state.dragging_idx {
                    let (t_f, s_f) = unmap_from_plot(pos, 20.0, 100.0, 0.0, 100.0, plot);
                    let min_t = if idx == 0 {
                        20
                    } else {
                        self.points[idx - 1].temp_c.saturating_add(2)
                    };
                    let max_t = if idx + 1 >= self.points.len() {
                        self.critical_temp_c.saturating_sub(2).max(min_t)
                    } else {
                        self.points[idx + 1].temp_c.saturating_sub(2).max(min_t)
                    };
                    let new_temp = (t_f.round() as u8).clamp(min_t, max_t);
                    let new_speed = (s_f.round() as u8).clamp(0, 100);
                    return (
                        event::Status::Captured,
                        Some(Message::FanCurveNodeDragged(idx, new_temp, new_speed)),
                    );
                }
                (event::Status::Ignored, None)
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.dragging_idx.take().is_some() {
                    return (event::Status::Captured, None);
                }
                (event::Status::Ignored, None)
            }
            _ => (event::Status::Ignored, None),
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        frame.fill(&Path::rectangle(Point::ORIGIN, bounds.size()), theme::BG_APP);

        let Some(plot) = inner_plot_rect(bounds.size()) else {
            return vec![frame.into_geometry()];
        };

        for i in 0..=4 {
            let t = i as f32 / 4.0;
            let pct = t * 100.0;
            let y = plot.y + plot.height * (1.0 - t);
            frame.stroke(
                &Path::line(Point::new(plot.x, y), Point::new(plot.x + plot.width, y)),
                Stroke::default().with_color(theme::CHART_GRID).with_width(1.0),
            );
            frame.fill_text(Text {
                content: format!("{pct:.0}%"),
                position: Point::new(plot.x - 6.0, y),
                color: theme::TEXT_MUTED,
                size: Pixels(theme::TEXT_MICRO),
                font: theme::font_mono(),
                horizontal_alignment: alignment::Horizontal::Right,
                vertical_alignment: alignment::Vertical::Center,
                ..Text::default()
            });

            let deg = 20.0 + t * 80.0;
            let x = plot.x + plot.width * t;
            frame.stroke(
                &Path::line(Point::new(x, plot.y), Point::new(x, plot.y + plot.height)),
                Stroke::default().with_color(theme::CHART_GRID).with_width(1.0),
            );
            frame.fill_text(Text {
                content: format!("{deg:.0} C"),
                position: Point::new(x, plot.y + plot.height + 12.0),
                color: theme::TEXT_MUTED,
                size: Pixels(theme::TEXT_MICRO),
                font: theme::font_mono(),
                horizontal_alignment: alignment::Horizontal::Center,
                vertical_alignment: alignment::Vertical::Center,
                ..Text::default()
            });
        }

        // Linha critica tracejada (#ef4444)
        let crit_x = map_to_plot(
            f32::from(self.critical_temp_c.clamp(20, 100)),
            0.0,
            20.0,
            100.0,
            0.0,
            100.0,
            plot,
        )
        .x;
        frame.stroke(
            &Path::line(Point::new(crit_x, plot.y), Point::new(crit_x, plot.y + plot.height)),
            Stroke {
                style: canvas::Style::Solid(theme::SEMANTIC_ERR),
                width: 1.25,
                line_dash: LineDash {
                    segments: &[4.0, 3.0],
                    offset: 0,
                },
                ..Stroke::default()
            },
        );

        // Linha vertical da temperatura atual (#f59e0b)
        if let Some(temp) = self.live_temp_c {
            let live_x = map_to_plot(
                (temp as f32).clamp(20.0, 100.0),
                0.0,
                20.0,
                100.0,
                0.0,
                100.0,
                plot,
            )
            .x;
            frame.stroke(
                &Path::line(Point::new(live_x, plot.y), Point::new(live_x, plot.y + plot.height)),
                Stroke {
                    style: canvas::Style::Solid(theme::SEMANTIC_WARN),
                    width: 1.5,
                    line_dash: LineDash {
                        segments: &[5.0, 3.0],
                        offset: 0,
                    },
                    ..Stroke::default()
                },
            );
            if let Some(fan_pct) = self.live_fan_percent {
                let live_pt = map_to_plot(
                    (temp as f32).clamp(20.0, 100.0),
                    f32::from(fan_pct.min(100)),
                    20.0,
                    100.0,
                    0.0,
                    100.0,
                    plot,
                );
                frame.fill(&Path::circle(live_pt, 4.0), theme::SEMANTIC_WARN);
            }
        }

        // Polilinha + area sutil
        let pts: Vec<Point> = self
            .points
            .iter()
            .map(|p| {
                map_to_plot(
                    f32::from(p.temp_c.clamp(20, 100)),
                    f32::from(p.speed_percent.min(100)),
                    20.0,
                    100.0,
                    0.0,
                    100.0,
                    plot,
                )
            })
            .collect();

        if let Some(first) = pts.first() {
            let fill = Path::new(|b| {
                b.move_to(Point::new(plot.x, plot.y + plot.height));
                b.line_to(Point::new(plot.x, first.y));
                for &pt in &pts {
                    b.line_to(pt);
                }
                if let Some(last) = pts.last() {
                    b.line_to(Point::new(plot.x + plot.width, last.y));
                }
                b.line_to(Point::new(plot.x + plot.width, plot.y + plot.height));
                b.close();
            });
            frame.fill(&fill, theme::ACCENT_NV_FILL);

            let line = Path::new(|b| {
                b.move_to(Point::new(plot.x, first.y));
                for &pt in &pts {
                    b.line_to(pt);
                }
                if let Some(last) = pts.last() {
                    b.line_to(Point::new(crit_x, last.y));
                }
                b.line_to(Point::new(crit_x, plot.y));
                b.line_to(Point::new(plot.x + plot.width, plot.y));
            });
            frame.stroke(
                &line,
                Stroke::default().with_color(theme::ACCENT_NV).with_width(2.0),
            );
        }

        // Nos arrastaveis
        for (i, &pt) in pts.iter().enumerate() {
            let active = state.dragging_idx == Some(i);
            let node = Path::rounded_rectangle(
                Point::new(pt.x - 5.5, pt.y - 5.5),
                Size::new(11.0, 11.0),
                3.0.into(),
            );
            frame.fill(
                &node,
                if active {
                    theme::ACCENT_NV_HOVER
                } else {
                    theme::ACCENT_NV
                },
            );
            frame.stroke(
                &node,
                Stroke::default().with_color(theme::BG_APP).with_width(1.5),
            );
            if let Some(p) = self.points.get(i) {
                frame.fill_text(Text {
                    content: format!("{}C/{}%", p.temp_c, p.speed_percent),
                    position: Point::new(pt.x, (pt.y - 14.0).max(plot.y + 8.0)),
                    color: theme::TEXT_SECONDARY,
                    size: Pixels(theme::TEXT_MICRO),
                    font: theme::font_mono(),
                    horizontal_alignment: alignment::Horizontal::Center,
                    vertical_alignment: alignment::Vertical::Center,
                    ..Text::default()
                });
            }
        }

        frame.stroke(
            &Path::rectangle(plot.position(), plot.size()),
            Stroke::default().with_color(theme::BORDER).with_width(1.0),
        );
        vec![frame.into_geometry()]
    }
}

// =========================================================================
// 4. Pre-visualizacao de Calibracao de Cor em Tempo Real (Tela 7)
// =========================================================================

pub fn apply_color_preview_rgb(
    base: Color,
    vibrance: i32,
    cal: &ColorCalibration,
) -> Color {
    // Mesmo principio de `vcgt`: brilho + contraste + gamma por canal + vibrance.
    let sat = 1.0 + (vibrance.clamp(-1024, 1023) as f32 / 1024.0) * 0.85;
    let br = cal.brightness_milli as f32 / 1000.0;
    let ct = cal.contrast_milli as f32 / 1000.0;
    let gr = (cal.gamma_r_milli as f32 / 1000.0).max(0.2);
    let gg = (cal.gamma_g_milli as f32 / 1000.0).max(0.2);
    let gb = (cal.gamma_b_milli as f32 / 1000.0).max(0.2);

    let luma = 0.2126 * base.r + 0.7152 * base.g + 0.0722 * base.b;
    let apply_ch = |c: f32, gamma: f32| -> f32 {
        let s = (luma + (c - luma) * sat).clamp(0.0, 1.0);
        let bc = ((s - 0.5) * ct + 0.5 + br).clamp(0.0, 1.0);
        bc.powf(1.0 / gamma).clamp(0.0, 0.98)
    };
    Color::from_rgb(
        apply_ch(base.r, gr),
        apply_ch(base.g, gg),
        apply_ch(base.b, gb),
    )
}

pub struct ColorPreviewCanvas {
    pub vibrance: i32,
    pub calibration: ColorCalibration,
}

impl canvas::Program<Message> for ColorPreviewCanvas {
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
        let w = bounds.width;
        let h = bounds.height;
        let split_y = h * 0.62;
        let xf = |c: Color| apply_color_preview_rgb(c, self.vibrance, &self.calibration);

        // Paisagem geometrica flat reagindo em tempo real (sem gradientes)
        let sky_bands = [
            Color::from_rgb(0.14, 0.24, 0.42),
            Color::from_rgb(0.20, 0.34, 0.56),
            Color::from_rgb(0.32, 0.48, 0.68),
            Color::from_rgb(0.56, 0.52, 0.46),
        ];
        let band_h = split_y / sky_bands.len() as f32;
        for (i, &c) in sky_bands.iter().enumerate() {
            frame.fill(
                &Path::rectangle(Point::new(0.0, i as f32 * band_h), Size::new(w, band_h + 1.0)),
                xf(c),
            );
        }

        // Disco solar
        frame.fill(
            &Path::circle(Point::new(w * 0.72, split_y * 0.42), (split_y * 0.20).min(28.0)),
            xf(Color::from_rgb(0.95, 0.72, 0.28)),
        );

        // Montanhas em camadas flat
        let far_mtn = Path::new(|b| {
            b.move_to(Point::new(0.0, split_y));
            b.line_to(Point::new(w * 0.18, split_y * 0.46));
            b.line_to(Point::new(w * 0.36, split_y * 0.76));
            b.line_to(Point::new(w * 0.58, split_y * 0.38));
            b.line_to(Point::new(w * 0.80, split_y * 0.72));
            b.line_to(Point::new(w, split_y * 0.50));
            b.line_to(Point::new(w, split_y));
            b.close();
        });
        frame.fill(&far_mtn, xf(Color::from_rgb(0.18, 0.29, 0.38)));

        let near_mtn = Path::new(|b| {
            b.move_to(Point::new(0.0, split_y));
            b.line_to(Point::new(w * 0.14, split_y * 0.68));
            b.line_to(Point::new(w * 0.34, split_y * 0.88));
            b.line_to(Point::new(w * 0.52, split_y * 0.64));
            b.line_to(Point::new(w * 0.74, split_y * 0.85));
            b.line_to(Point::new(w * 0.90, split_y * 0.70));
            b.line_to(Point::new(w, split_y * 0.82));
            b.line_to(Point::new(w, split_y));
            b.close();
        });
        frame.fill(&near_mtn, xf(Color::from_rgb(0.16, 0.36, 0.22)));

        // Faixa de 12 swatches (RGBCMY + 6 tons de cinza)
        let swatches = [
            Color::from_rgb(0.88, 0.20, 0.20),
            Color::from_rgb(0.20, 0.78, 0.26),
            Color::from_rgb(0.20, 0.42, 0.90),
            Color::from_rgb(0.16, 0.78, 0.84),
            Color::from_rgb(0.86, 0.24, 0.78),
            Color::from_rgb(0.92, 0.82, 0.16),
            Color::from_rgb(0.08, 0.08, 0.08),
            Color::from_rgb(0.22, 0.22, 0.22),
            Color::from_rgb(0.38, 0.38, 0.38),
            Color::from_rgb(0.56, 0.56, 0.56),
            Color::from_rgb(0.74, 0.74, 0.74),
            Color::from_rgb(0.90, 0.90, 0.90),
        ];
        let sw_h = h - split_y;
        let sw_w = w / swatches.len() as f32;
        for (i, &c) in swatches.iter().enumerate() {
            frame.fill(
                &Path::rectangle(
                    Point::new(i as f32 * sw_w, split_y),
                    Size::new(sw_w + 0.5, sw_h),
                ),
                xf(c),
            );
        }

        frame.stroke(
            &Path::rectangle(Point::ORIGIN, bounds.size()),
            Stroke::default().with_color(theme::BORDER).with_width(1.0),
        );
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_to_plot_and_vf_bounds_work_deterministically() {
        let plot = Rectangle::new(Point::new(10.0, 20.0), Size::new(100.0, 50.0));
        let p0 = map_to_plot(0.0, 0.0, 0.0, 100.0, 0.0, 100.0, plot);
        let p1 = map_to_plot(100.0, 100.0, 0.0, 100.0, 0.0, 100.0, plot);
        assert_eq!(p0, Point::new(10.0, 70.0));
        assert_eq!(p1, Point::new(110.0, 20.0));

        let pts = vec![VfPoint {
            index: 0,
            voltage_uv: 800_000,
            base_freq_khz: 1_500_000,
            effective_freq_khz: 1_500_000,
            offset_khz: 0,
        }];
        let staged = BTreeMap::from([(0u8, 52_000i32)]);
        let b = vf_chart_bounds(&pts, &staged).unwrap();
        assert!(b.max_mv > b.min_mv);
        assert!(b.max_mhz > b.min_mhz);
        assert_eq!(effective_vf_khz(&pts[0], &staged), 1_552_000);
    }

    #[test]
    fn apply_color_preview_rgb_clamps_and_responds_to_vibrance_and_gamma() {
        let sample = Color::from_rgb(0.8, 0.3, 0.2);
        let base = apply_color_preview_rgb(sample, 0, &ColorCalibration::identity());
        let vivid = apply_color_preview_rgb(sample, 800, &ColorCalibration::identity());
        let bright = apply_color_preview_rgb(
            sample,
            0,
            &ColorCalibration {
                brightness_milli: 150,
                contrast_milli: 1000,
                gamma_r_milli: 1300,
                gamma_g_milli: 1300,
                gamma_b_milli: 1300,
            },
        );
        assert!(vivid.r >= base.r);
        assert!(bright.g > base.g);
        assert!(bright.r <= 0.98 && bright.g <= 0.98 && bright.b <= 0.98);
    }
}
