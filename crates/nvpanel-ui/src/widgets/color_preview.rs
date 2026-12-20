//! Pre-visualizacao flat de calibracao de cor (Tela 7) com `canvas::Cache`.

use crate::state::Message;
use crate::theme;
use iced::mouse;
use iced::widget::canvas::{self, Geometry, Path, Stroke};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme};
use nvpanel_core::ColorCalibration;

pub fn apply_color_preview_rgb(base: Color, vibrance: i32, cal: &ColorCalibration) -> Color {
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

pub struct ColorPreviewCanvas<'a> {
    pub vibrance: i32,
    pub calibration: ColorCalibration,
    pub cache: &'a canvas::Cache,
}

impl canvas::Program<Message> for ColorPreviewCanvas<'_> {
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
                    &Path::rectangle(
                        Point::new(0.0, i as f32 * band_h),
                        Size::new(w, band_h + 1.0),
                    ),
                    xf(c),
                );
            }

            frame.fill(
                &Path::circle(
                    Point::new(w * 0.72, split_y * 0.42),
                    (split_y * 0.20).min(28.0),
                ),
                xf(Color::from_rgb(0.95, 0.72, 0.28)),
            );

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
        });

        vec![geom]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
