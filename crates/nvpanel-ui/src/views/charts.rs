//! Graficos vetoriais flat (`iced::widget::canvas`) para Curva de Ventoinha e
//! Curva V/F (somente leitura). Seguem estritamente o design system do projeto:
//! dark mode flat, cantos retos, zero gradientes, zero sombras e zero branco puro.
//!
//! Nota sobre `canvas::Cache`: nao foi adicionado porque `FanCurveChart` e
//! `VfCurveChart` sao recriados por valor dentro de `view()` a cada renderizacao
//! sem estado persistente em `NvPanelApp`. Introduzir `canvas::Cache` exigiria
//! mover estado de renderizacao para `NvPanelApp` sem ganho justificavel para
//! polilinhas estaticas pequenas (ate 32 pontos de fan e 80 pontos V/F).

use crate::app::Message;
use crate::theme;
use iced::alignment;
use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke, Text};
use iced::{Pixels, Point, Rectangle, Renderer, Size, Theme};
use nvpanel_core::{FanCurvePoint, VfPoint};

const PAD_LEFT: f32 = 52.0;
const PAD_RIGHT: f32 = 18.0;
const PAD_TOP: f32 = 24.0;
const PAD_BOTTOM: f32 = 28.0;

pub(crate) fn map_to_plot(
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

fn inner_plot_rect(bounds: Size) -> Option<Rectangle> {
    let width = bounds.width - PAD_LEFT - PAD_RIGHT;
    let height = bounds.height - PAD_TOP - PAD_BOTTOM;
    if width < 20.0 || height < 20.0 {
        return None;
    }
    Some(Rectangle::new(
        Point::new(PAD_LEFT, PAD_TOP),
        Size::new(width, height),
    ))
}

#[derive(Debug, Clone, PartialEq)]
pub struct VfChartBounds {
    pub min_mv: f32,
    pub max_mv: f32,
    pub min_mhz: f32,
    pub max_mhz: f32,
    pub has_offset: bool,
}

pub fn vf_chart_bounds(points: &[VfPoint]) -> Option<VfChartBounds> {
    if points.is_empty() {
        return None;
    }

    let mut min_mv = f32::INFINITY;
    let mut max_mv = f32::NEG_INFINITY;
    let mut min_mhz = f32::INFINITY;
    let mut max_mhz = f32::NEG_INFINITY;
    let mut has_offset = false;

    for p in points {
        let mv = p.voltage_uv as f32 / 1000.0;
        let base_mhz = p.base_freq_khz as f32 / 1000.0;
        let eff_mhz = p.effective_freq_khz as f32 / 1000.0;
        if p.offset_khz != 0 || p.base_freq_khz != p.effective_freq_khz {
            has_offset = true;
        }
        min_mv = min_mv.min(mv);
        max_mv = max_mv.max(mv);
        min_mhz = min_mhz.min(base_mhz).min(eff_mhz);
        max_mhz = max_mhz.max(base_mhz).max(eff_mhz);
    }

    if (max_mv - min_mv).abs() < 1.0 {
        min_mv = (min_mv - 25.0).max(0.0);
        max_mv += 25.0;
    }
    let mhz_pad = ((max_mhz - min_mhz) * 0.08).max(50.0);
    min_mhz = (min_mhz - mhz_pad).max(0.0);
    max_mhz += mhz_pad;

    Some(VfChartBounds {
        min_mv,
        max_mv,
        min_mhz,
        max_mhz,
        has_offset,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct FanCurveGeometry {
    pub curve_points: Vec<Point>,
    pub markers: Vec<Point>,
    pub critical_bottom: Point,
    pub critical_top: Point,
    pub live_marker: Option<Point>,
}

/// Prepara em passagem unica (apos ordenacao compacta) toda a geometria pura da
/// curva de ventoinha, testavel sem renderer grafico.
pub fn build_fan_curve_geometry(
    points: &[FanCurvePoint],
    critical_temp_c: u8,
    live_temp_c: Option<u32>,
    live_fan_percent: Option<u8>,
    plot: Rectangle,
) -> FanCurveGeometry {
    let crit_temp = f32::from(critical_temp_c.min(100));
    let critical_bottom = map_to_plot(crit_temp, 0.0, 0.0, 100.0, 0.0, 100.0, plot);
    let critical_top = map_to_plot(crit_temp, 100.0, 0.0, 100.0, 0.0, 100.0, plot);

    let (curve_points, markers) = if points.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        let mut sorted: Vec<(u8, u8)> = Vec::with_capacity(points.len());
        for p in points {
            sorted.push((p.temp_c, p.speed_percent));
        }
        sorted.sort_by_key(|&(temp_c, _)| temp_c);

        let first = sorted[0];
        let last = sorted[sorted.len() - 1];
        let mut curve_points = Vec::with_capacity(sorted.len() + 4);
        let mut markers = Vec::with_capacity(sorted.len());

        curve_points.push(map_to_plot(
            0.0,
            f32::from(first.1.min(100)),
            0.0,
            100.0,
            0.0,
            100.0,
            plot,
        ));
        for &(temp_c, speed_percent) in &sorted {
            let pt = map_to_plot(
                f32::from(temp_c.min(100)),
                f32::from(speed_percent.min(100)),
                0.0,
                100.0,
                0.0,
                100.0,
                plot,
            );
            curve_points.push(pt);
            markers.push(pt);
        }
        if critical_temp_c > last.0 {
            curve_points.push(map_to_plot(
                crit_temp,
                f32::from(last.1.min(100)),
                0.0,
                100.0,
                0.0,
                100.0,
                plot,
            ));
            curve_points.push(map_to_plot(crit_temp, 100.0, 0.0, 100.0, 0.0, 100.0, plot));
            curve_points.push(map_to_plot(100.0, 100.0, 0.0, 100.0, 0.0, 100.0, plot));
        } else {
            curve_points.push(map_to_plot(
                100.0,
                f32::from(last.1.min(100)),
                0.0,
                100.0,
                0.0,
                100.0,
                plot,
            ));
        }
        (curve_points, markers)
    };

    let live_marker = match (live_temp_c, live_fan_percent) {
        (Some(temp_c), Some(fan_pct)) => Some(map_to_plot(
            (temp_c as f32).clamp(0.0, 100.0),
            f32::from(fan_pct.min(100)),
            0.0,
            100.0,
            0.0,
            100.0,
            plot,
        )),
        _ => None,
    };

    FanCurveGeometry {
        curve_points,
        markers,
        critical_bottom,
        critical_top,
        live_marker,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct VfCurveGeometry {
    pub bounds: VfChartBounds,
    pub base_points: Vec<Point>,
    pub effective_points: Vec<Point>,
}

/// Prepara em passagem unica (apos ordenacao por indices sem clonar `VfPoint`)
/// toda a geometria pura da curva V/F, testavel sem renderer grafico.
pub fn build_vf_curve_geometry(points: &[VfPoint], plot: Rectangle) -> Option<VfCurveGeometry> {
    let bounds = vf_chart_bounds(points)?;

    let mut order: Vec<usize> = (0..points.len()).collect();
    order.sort_by_key(|&idx| points[idx].voltage_uv);

    let mut base_points = Vec::with_capacity(points.len());
    let mut effective_points = Vec::with_capacity(points.len());
    for idx in order {
        let p = &points[idx];
        let mv = p.voltage_uv as f32 / 1000.0;
        base_points.push(map_to_plot(
            mv,
            p.base_freq_khz as f32 / 1000.0,
            bounds.min_mv,
            bounds.max_mv,
            bounds.min_mhz,
            bounds.max_mhz,
            plot,
        ));
        effective_points.push(map_to_plot(
            mv,
            p.effective_freq_khz as f32 / 1000.0,
            bounds.min_mv,
            bounds.max_mv,
            bounds.min_mhz,
            bounds.max_mhz,
            plot,
        ));
    }

    Some(VfCurveGeometry {
        bounds,
        base_points,
        effective_points,
    })
}

pub struct FanCurveChart {
    pub points: Vec<FanCurvePoint>,
    pub critical_temp_c: u8,
    pub hysteresis_c: u8,
    pub live_temp_c: Option<u32>,
    pub live_fan_percent: Option<u8>,
}

impl canvas::Program<Message> for FanCurveChart {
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
        frame.fill(&bg, theme::BG_MAIN);
        frame.stroke(
            &bg,
            Stroke::default()
                .with_color(theme::BORDER_SUBTLE)
                .with_width(1.0),
        );

        let Some(plot) = inner_plot_rect(bounds.size()) else {
            return vec![frame.into_geometry()];
        };

        let grid_stroke = Stroke::default()
            .with_color(theme::BORDER_SUBTLE)
            .with_width(1.0);

        for pct in [0u8, 25, 50, 75, 100] {
            let p_left = map_to_plot(0.0, f32::from(pct), 0.0, 100.0, 0.0, 100.0, plot);
            let p_right = map_to_plot(100.0, f32::from(pct), 0.0, 100.0, 0.0, 100.0, plot);
            frame.stroke(&Path::line(p_left, p_right), grid_stroke);
            frame.fill_text(Text {
                content: format!("{pct}%"),
                position: Point::new(plot.x - 6.0, p_left.y),
                color: theme::TEXT_SECONDARY,
                size: Pixels(11.0),
                horizontal_alignment: alignment::Horizontal::Right,
                vertical_alignment: alignment::Vertical::Center,
                ..Text::default()
            });
        }

        for temp in [0u8, 20, 40, 60, 80, 100] {
            let p_bot = map_to_plot(f32::from(temp), 0.0, 0.0, 100.0, 0.0, 100.0, plot);
            let p_top = map_to_plot(f32::from(temp), 100.0, 0.0, 100.0, 0.0, 100.0, plot);
            frame.stroke(&Path::line(p_bot, p_top), grid_stroke);
            frame.fill_text(Text {
                content: format!("{temp}C"),
                position: Point::new(p_bot.x, plot.y + plot.height + 6.0),
                color: theme::TEXT_SECONDARY,
                size: Pixels(11.0),
                horizontal_alignment: alignment::Horizontal::Center,
                vertical_alignment: alignment::Vertical::Top,
                ..Text::default()
            });
        }

        frame.fill_text(Text {
            content: format!("Histerese: {}C | Critica: {}C", self.hysteresis_c, self.critical_temp_c),
            position: Point::new(plot.x, 6.0),
            color: theme::TEXT_SECONDARY,
            size: Pixels(11.0),
            horizontal_alignment: alignment::Horizontal::Left,
            vertical_alignment: alignment::Vertical::Top,
            ..Text::default()
        });

        let geom = build_fan_curve_geometry(
            &self.points,
            self.critical_temp_c,
            self.live_temp_c,
            self.live_fan_percent,
            plot,
        );

        frame.stroke(
            &Path::line(geom.critical_bottom, geom.critical_top),
            Stroke::default()
                .with_color(theme::ACCENT_DANGER)
                .with_width(1.5),
        );
        frame.fill_text(Text {
            content: format!("Crit {}C", self.critical_temp_c),
            position: Point::new((geom.critical_top.x - 4.0).max(plot.x + 2.0), plot.y + 4.0),
            color: theme::ACCENT_DANGER,
            size: Pixels(11.0),
            horizontal_alignment: alignment::Horizontal::Right,
            vertical_alignment: alignment::Vertical::Top,
            ..Text::default()
        });

        if !geom.curve_points.is_empty() {
            let curve_path = Path::new(|builder| {
                builder.move_to(geom.curve_points[0]);
                for &pt in &geom.curve_points[1..] {
                    builder.line_to(pt);
                }
            });

            frame.stroke(
                &curve_path,
                Stroke::default()
                    .with_color(theme::ACCENT_PRIMARY)
                    .with_width(2.0),
            );

            for &pt in &geom.markers {
                let marker = Path::rectangle(Point::new(pt.x - 3.0, pt.y - 3.0), Size::new(6.0, 6.0));
                frame.fill(&marker, theme::ACCENT_PRIMARY);
            }
        } else {
            frame.fill_text(Text {
                content: String::from("Adicione pontos validos para visualizar a curva."),
                position: Point::new(plot.x + plot.width / 2.0, plot.y + plot.height / 2.0),
                color: theme::TEXT_SECONDARY,
                size: Pixels(12.0),
                horizontal_alignment: alignment::Horizontal::Center,
                vertical_alignment: alignment::Vertical::Center,
                ..Text::default()
            });
        }

        if let (Some(live), Some(temp_c), Some(fan_pct)) =
            (geom.live_marker, self.live_temp_c, self.live_fan_percent)
        {
            let live_stroke = Stroke::default()
                .with_color(theme::ACCENT_WARNING)
                .with_width(1.0);
            frame.stroke(
                &Path::line(Point::new(live.x, plot.y), Point::new(live.x, plot.y + plot.height)),
                live_stroke,
            );
            frame.stroke(
                &Path::line(Point::new(plot.x, live.y), Point::new(plot.x + plot.width, live.y)),
                live_stroke,
            );
            let square =
                Path::rectangle(Point::new(live.x - 4.0, live.y - 4.0), Size::new(8.0, 8.0));
            frame.fill(&square, theme::ACCENT_WARNING);
            frame.fill_text(Text {
                content: format!("Atual: {temp_c}C / {fan_pct}%"),
                position: Point::new(plot.x + plot.width, 6.0),
                color: theme::ACCENT_WARNING,
                size: Pixels(11.0),
                horizontal_alignment: alignment::Horizontal::Right,
                vertical_alignment: alignment::Vertical::Top,
                ..Text::default()
            });
        }

        vec![frame.into_geometry()]
    }
}

pub struct VfCurveChart {
    pub points: Vec<VfPoint>,
    pub clock_domain_divisor: u32,
}

impl canvas::Program<Message> for VfCurveChart {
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
        frame.fill(&bg, theme::BG_MAIN);
        frame.stroke(
            &bg,
            Stroke::default()
                .with_color(theme::BORDER_SUBTLE)
                .with_width(1.0),
        );

        let Some(plot) = inner_plot_rect(bounds.size()) else {
            return vec![frame.into_geometry()];
        };

        let Some(geom) = build_vf_curve_geometry(&self.points, plot) else {
            frame.fill_text(Text {
                content: String::from("Nenhum ponto V/F carregado."),
                position: Point::new(plot.x + plot.width / 2.0, plot.y + plot.height / 2.0),
                color: theme::TEXT_SECONDARY,
                size: Pixels(12.0),
                horizontal_alignment: alignment::Horizontal::Center,
                vertical_alignment: alignment::Vertical::Center,
                ..Text::default()
            });
            return vec![frame.into_geometry()];
        };
        let range = &geom.bounds;

        let grid_stroke = Stroke::default()
            .with_color(theme::BORDER_SUBTLE)
            .with_width(1.0);

        for step in 0..=4 {
            let t = step as f32 / 4.0;
            let y_val = range.min_mhz + t * (range.max_mhz - range.min_mhz);
            let p_left = map_to_plot(
                range.min_mv,
                y_val,
                range.min_mv,
                range.max_mv,
                range.min_mhz,
                range.max_mhz,
                plot,
            );
            let p_right = map_to_plot(
                range.max_mv,
                y_val,
                range.min_mv,
                range.max_mv,
                range.min_mhz,
                range.max_mhz,
                plot,
            );
            frame.stroke(&Path::line(p_left, p_right), grid_stroke);
            frame.fill_text(Text {
                content: format!("{y_val:.0}"),
                position: Point::new(plot.x - 6.0, p_left.y),
                color: theme::TEXT_SECONDARY,
                size: Pixels(11.0),
                horizontal_alignment: alignment::Horizontal::Right,
                vertical_alignment: alignment::Vertical::Center,
                ..Text::default()
            });

            let x_val = range.min_mv + t * (range.max_mv - range.min_mv);
            let p_bot = map_to_plot(
                x_val,
                range.min_mhz,
                range.min_mv,
                range.max_mv,
                range.min_mhz,
                range.max_mhz,
                plot,
            );
            let p_top = map_to_plot(
                x_val,
                range.max_mhz,
                range.min_mv,
                range.max_mv,
                range.min_mhz,
                range.max_mhz,
                plot,
            );
            frame.stroke(&Path::line(p_bot, p_top), grid_stroke);
            frame.fill_text(Text {
                content: format!("{x_val:.0}mV"),
                position: Point::new(p_bot.x, plot.y + plot.height + 6.0),
                color: theme::TEXT_SECONDARY,
                size: Pixels(11.0),
                horizontal_alignment: alignment::Horizontal::Center,
                vertical_alignment: alignment::Vertical::Top,
                ..Text::default()
            });
        }

        let base_path = Path::new(|builder| {
            for (idx, &pt) in geom.base_points.iter().enumerate() {
                if idx == 0 {
                    builder.move_to(pt);
                } else {
                    builder.line_to(pt);
                }
            }
        });
        frame.stroke(
            &base_path,
            Stroke::default()
                .with_color(theme::TEXT_SECONDARY)
                .with_width(1.5),
        );

        let eff_path = Path::new(|builder| {
            for (idx, &pt) in geom.effective_points.iter().enumerate() {
                if idx == 0 {
                    builder.move_to(pt);
                } else {
                    builder.line_to(pt);
                }
            }
        });
        frame.stroke(
            &eff_path,
            Stroke::default()
                .with_color(theme::ACCENT_PRIMARY)
                .with_width(2.0),
        );

        for &pt in &geom.effective_points {
            let sq = Path::rectangle(Point::new(pt.x - 2.0, pt.y - 2.0), Size::new(4.0, 4.0));
            frame.fill(&sq, theme::ACCENT_PRIMARY);
        }

        let legend = if range.has_offset {
            format!(
                "GPCCLK MHz (divisor {}x) | Cinza: Base | Verde: Efetivo",
                self.clock_domain_divisor.max(1)
            )
        } else {
            format!(
                "GPCCLK MHz (divisor {}x) | Verde: Efetivo (sem offset)",
                self.clock_domain_divisor.max(1)
            )
        };
        frame.fill_text(Text {
            content: legend,
            position: Point::new(plot.x, 6.0),
            color: theme::TEXT_SECONDARY,
            size: Pixels(11.0),
            horizontal_alignment: alignment::Horizontal::Left,
            vertical_alignment: alignment::Vertical::Top,
            ..Text::default()
        });

        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_to_plot_handles_bounds_and_degenerate_ranges() {
        let plot = Rectangle::new(Point::new(50.0, 20.0), Size::new(200.0, 100.0));
        let p_min = map_to_plot(0.0, 0.0, 0.0, 100.0, 0.0, 100.0, plot);
        assert_eq!(p_min, Point::new(50.0, 120.0));

        let p_max = map_to_plot(100.0, 100.0, 0.0, 100.0, 0.0, 100.0, plot);
        assert_eq!(p_max, Point::new(250.0, 20.0));

        let p_deg = map_to_plot(500.0, 1500.0, 500.0, 500.0, 1500.0, 1500.0, plot);
        assert_eq!(p_deg, Point::new(150.0, 70.0));
    }

    #[test]
    fn vf_chart_bounds_computes_ranges_and_detects_offsets() {
        assert!(vf_chart_bounds(&[]).is_none());

        let points = vec![
            VfPoint {
                index: 0,
                voltage_uv: 650_000,
                base_freq_khz: 1_200_000,
                effective_freq_khz: 1_200_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 1,
                voltage_uv: 1_050_000,
                base_freq_khz: 1_800_000,
                effective_freq_khz: 1_875_000,
                offset_khz: 75_000,
            },
        ];
        let b = vf_chart_bounds(&points).unwrap();
        assert!(b.has_offset);
        assert!((b.min_mv - 650.0).abs() < 0.01);
        assert!((b.max_mv - 1050.0).abs() < 0.01);
        assert!(b.min_mhz < 1200.0);
        assert!(b.max_mhz > 1875.0);
    }

    #[test]
    fn fan_curve_geometry_handles_zero_one_32_points_unsorted_and_clamped_limits() {
        let plot = Rectangle::new(Point::new(52.0, 24.0), Size::new(400.0, 200.0));

        // 0 pontos
        let empty = build_fan_curve_geometry(&[], 90, None, None, plot);
        assert!(empty.curve_points.is_empty());
        assert!(empty.markers.is_empty());
        assert!(empty.live_marker.is_none());
        assert_eq!(empty.critical_top.y, plot.y);
        assert_eq!(empty.critical_bottom.y, plot.y + plot.height);

        // 1 ponto abaixo da critica -> degrau para 100% na temperatura critica
        let single = build_fan_curve_geometry(
            &[FanCurvePoint {
                temp_c: 50,
                speed_percent: 40,
            }],
            85,
            Some(120), // acima de 100 deve clampar
            Some(120), // acima de 100 deve clampar
            plot,
        );
        assert_eq!(single.markers.len(), 1);
        // start(0C,40%) + p(50C,40%) + pre_crit(85C,40%) + crit_100(85C,100%) + end(100C,100%)
        assert_eq!(single.curve_points.len(), 5);
        assert_eq!(single.live_marker, Some(Point::new(plot.x + plot.width, plot.y)));

        // 32 pontos fora de ordem + ultimo ponto >= critica (cauda reta ate 100C)
        let mut pts32 = Vec::new();
        for i in (0..32u8).rev() {
            pts32.push(FanCurvePoint {
                temp_c: 30 + i * 2,
                speed_percent: (20 + i * 2).min(100),
            });
        }
        let geom32 = build_fan_curve_geometry(&pts32, 90, Some(64), Some(58), plot);
        assert_eq!(geom32.markers.len(), 32);
        // ultimo ponto = 92C >= crit 90C -> start + 32 + end(100C, last_speed)
        assert_eq!(geom32.curve_points.len(), 34);
        assert!(geom32.live_marker.is_some());
        for w in geom32.markers.windows(2) {
            assert!(w[0].x <= w[1].x, "marcadores devem estar ordenados por temperatura");
        }
    }

    #[test]
    fn vf_curve_geometry_handles_zero_one_80_points_and_degenerate_ranges() {
        let plot = Rectangle::new(Point::new(52.0, 24.0), Size::new(500.0, 240.0));

        // 0 pontos
        assert!(build_vf_curve_geometry(&[], plot).is_none());

        // 1 ponto (range degenerado em mV e MHz)
        let single = build_vf_curve_geometry(
            &[VfPoint {
                index: 0,
                voltage_uv: 800_000,
                base_freq_khz: 1_500_000,
                effective_freq_khz: 1_500_000,
                offset_khz: 0,
            }],
            plot,
        )
        .unwrap();
        assert!(!single.bounds.has_offset);
        assert_eq!(single.base_points.len(), 1);
        assert_eq!(single.effective_points.len(), 1);
        assert_eq!(single.base_points[0], single.effective_points[0]);
        assert!(single.bounds.min_mv < 800.0 && single.bounds.max_mv > 800.0);

        // 80 pontos (GTX 1060) em ordem embaralhada
        let mut pts80 = Vec::with_capacity(80);
        for i in (0..80u32).rev() {
            let offset_khz = if i % 2 == 0 { 50_000 } else { 0 };
            let base = 139_000 + i * 22_000;
            pts80.push(VfPoint {
                index: i as u8,
                voltage_uv: 450_000 + i * 10_000,
                base_freq_khz: base,
                effective_freq_khz: (base as i32 + offset_khz) as u32,
                offset_khz,
            });
        }
        let geom80 = build_vf_curve_geometry(&pts80, plot).unwrap();
        assert!(geom80.bounds.has_offset);
        assert_eq!(geom80.base_points.len(), 80);
        assert_eq!(geom80.effective_points.len(), 80);
        for w in geom80.effective_points.windows(2) {
            assert!(w[0].x <= w[1].x, "pontos V/F devem estar ordenados por tensao");
        }
    }

    #[test]
    fn benchmark_chart_geometry_before_vs_after() {
        use std::hint::black_box;
        use std::time::Instant;

        let plot = Rectangle::new(Point::new(52.0, 24.0), Size::new(500.0, 240.0));
        let fan_pts: Vec<FanCurvePoint> = (0..32u8)
            .rev()
            .map(|i| FanCurvePoint {
                temp_c: 30 + i * 2,
                speed_percent: (20 + i * 2).min(100),
            })
            .collect();
        let vf_pts: Vec<VfPoint> = (0..80u32)
            .rev()
            .map(|i| VfPoint {
                index: i as u8,
                voltage_uv: 450_000 + i * 10_000,
                base_freq_khz: 139_000 + i * 22_000,
                effective_freq_khz: 189_000 + i * 22_000,
                offset_khz: 50_000,
            })
            .collect();

        let iters = 20_000u32;

        // Baseline "antes": clone completo + sort + mapeamento duplicado (Vf: base + eff + markers)
        let t_fan_before = Instant::now();
        for _ in 0..iters {
            let mut sorted = fan_pts.clone();
            sorted.sort_by_key(|p| p.temp_c);
            let mut pts = Vec::new();
            let first = sorted[0];
            let last = sorted[sorted.len() - 1];
            pts.push(map_to_plot(0.0, f32::from(first.speed_percent.min(100)), 0.0, 100.0, 0.0, 100.0, plot));
            for p in &sorted {
                pts.push(map_to_plot(f32::from(p.temp_c.min(100)), f32::from(p.speed_percent.min(100)), 0.0, 100.0, 0.0, 100.0, plot));
            }
            pts.push(map_to_plot(100.0, f32::from(last.speed_percent.min(100)), 0.0, 100.0, 0.0, 100.0, plot));
            let mut markers = Vec::new();
            for p in &sorted {
                markers.push(map_to_plot(f32::from(p.temp_c.min(100)), f32::from(p.speed_percent.min(100)), 0.0, 100.0, 0.0, 100.0, plot));
            }
            black_box((pts, markers));
        }
        let fan_before_us = t_fan_before.elapsed().as_micros();

        let t_fan_after = Instant::now();
        for _ in 0..iters {
            let g = build_fan_curve_geometry(&fan_pts, 90, Some(64), Some(58), plot);
            black_box(g);
        }
        let fan_after_us = t_fan_after.elapsed().as_micros();

        let t_vf_before = Instant::now();
        for _ in 0..iters {
            let range = vf_chart_bounds(&vf_pts).unwrap();
            let mut sorted = vf_pts.clone();
            sorted.sort_by_key(|p| p.voltage_uv);
            let mut base = Vec::new();
            for p in &sorted {
                base.push(map_to_plot(p.voltage_uv as f32 / 1000.0, p.base_freq_khz as f32 / 1000.0, range.min_mv, range.max_mv, range.min_mhz, range.max_mhz, plot));
            }
            let mut eff = Vec::new();
            for p in &sorted {
                eff.push(map_to_plot(p.voltage_uv as f32 / 1000.0, p.effective_freq_khz as f32 / 1000.0, range.min_mv, range.max_mv, range.min_mhz, range.max_mhz, plot));
            }
            let mut markers = Vec::new();
            for p in &sorted {
                markers.push(map_to_plot(p.voltage_uv as f32 / 1000.0, p.effective_freq_khz as f32 / 1000.0, range.min_mv, range.max_mv, range.min_mhz, range.max_mhz, plot));
            }
            black_box((base, eff, markers));
        }
        let vf_before_us = t_vf_before.elapsed().as_micros();

        let t_vf_after = Instant::now();
        for _ in 0..iters {
            let g = build_vf_curve_geometry(&vf_pts, plot);
            black_box(g);
        }
        let vf_after_us = t_vf_after.elapsed().as_micros();

        println!(
            "CHART_BENCH iters={iters} fan_before_us={fan_before_us} fan_after_us={fan_after_us} vf_before_us={vf_before_us} vf_after_us={vf_after_us}"
        );
    }
}
