//! Calculadora deterministica de preview de timings VESA CVT 1.2 e CVT-RB (Reduced Blanking)
//! e parser decimal exato de taxa de atualizacao (Hz para mHz).
//!
//! Nota: no contrato existente `TimingStandard`, `TimingStandard::Reduced` representa
//! CVT-RB (Reduced Blanking v1) e `TimingStandard::Full` representa CVT 1.2 padrao.
//! Os valores calculados sao informativos para preview e estimativa de banda; no KDE Plasma 6,
//! o KWin 6 calcula os timings finais ao executar `kscreen-doctor addCustomMode`.

use crate::{validate_custom_mode_params, CoreError, TimingStandard};
use serde::{Deserialize, Serialize};
use zbus::zvariant::Type;

const CVT_CELL_GRAN: u32 = 8;
const CVT_CLOCK_STEP_KHZ: u64 = 250;

// Constantes CVT-RB v1 (`TimingStandard::Reduced`).
const RB_MIN_V_BLANK_US: f64 = 460.0;
const RB_H_BLANK: u32 = 160;
const RB_V_FPORCH: u32 = 3;
const RB_MIN_V_BPORCH: u32 = 6;

// Constantes CVT 1.2 padrao (`TimingStandard::Full`).
const FULL_MIN_VSYNC_BP_US: f64 = 550.0;
const FULL_MIN_V_PORCH_RND: u32 = 3;
const FULL_MIN_V_BPORCH: u32 = 6;
const FULL_C_PRIME: f64 = 30.0;
const FULL_M_PRIME: f64 = 300.0;
const FULL_MIN_BLANK_PCT: f64 = 20.0;
const FULL_H_BLANK_STEP: u32 = 16;

/// Resultado plano de preview de timings CVT (compativel com `zvariant::Type`, sem `Option<T>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CvtTimingPreview {
    pub width: u32,
    pub height: u32,
    pub refresh_mhz: u32,
    pub timing: TimingStandard,
    pub h_total: u32,
    pub v_total: u32,
    pub h_blank: u32,
    pub v_blank: u32,
    pub pixel_clock_khz: u64,
    pub horizontal_freq_hz: u32,
    pub actual_refresh_mhz: u32,
    pub bandwidth_rgb8_mbps: u64,
    pub bandwidth_rgb10_mbps: u64,
}

/// Parser decimal exato de unidade inteira para milesimos (ex.: Hz->mHz, W->mW)
/// sem multiplicacao em ponto flutuante.
/// Aceita `.` ou `,` como separador decimal, arredonda na 4a casa decimal e rejeita
/// entradas vazias, zero, negativas, multiplos separadores, caracteres nao numericos ou overflow.
pub fn parse_decimal_to_milli(input: &str, field_label: &str) -> Result<u32, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(format!("{field_label} nao pode ser vazio."));
    }

    let mut sep_index: Option<usize> = None;
    for (idx, byte) in trimmed.bytes().enumerate() {
        if byte == b'.' || byte == b',' {
            if sep_index.is_some() {
                return Err(format!(
                    "{field_label} com multiplos separadores decimais: '{trimmed}'"
                ));
            }
            sep_index = Some(idx);
        } else if !byte.is_ascii_digit() {
            return Err(format!("{field_label} invalido: '{trimmed}'"));
        }
    }

    let (int_str, frac_str) = match sep_index {
        Some(idx) => (&trimmed[..idx], &trimmed[idx + 1..]),
        None => (trimmed, ""),
    };

    if int_str.is_empty() || (sep_index.is_some() && frac_str.is_empty()) {
        return Err(format!("{field_label} malformado: '{trimmed}'"));
    }

    let int_part: u64 = int_str
        .parse()
        .map_err(|_| format!("{field_label} fora da faixa: '{trimmed}'"))?;

    let mut frac_milli: u64 = 0;
    let frac_bytes = frac_str.as_bytes();
    for pos in 0..3 {
        let digit = frac_bytes
            .get(pos)
            .map(|b| u64::from(b - b'0'))
            .unwrap_or(0);
        frac_milli = frac_milli * 10 + digit;
    }

    let round_up = match frac_bytes.get(3) {
        Some(&b) if b >= b'5' => 1u64,
        _ => 0u64,
    };

    let total_milli = int_part
        .checked_mul(1000)
        .and_then(|v| v.checked_add(frac_milli))
        .and_then(|v| v.checked_add(round_up))
        .ok_or_else(|| format!("{field_label} fora da faixa: '{trimmed}'"))?;

    if total_milli == 0 {
        return Err(format!("{field_label} deve ser positivo: '{trimmed}'"));
    }

    u32::try_from(total_milli).map_err(|_| format!("{field_label} fora da faixa: '{trimmed}'"))
}

/// Parser decimal exato de taxa em Hz para mHz (delegado a `parse_decimal_to_milli`).
pub fn parse_hz_to_mhz(input: &str) -> Result<u32, String> {
    parse_decimal_to_milli(input, "taxa de atualizacao")
}

fn aspect_vsync_lines(width: u32, height: u32) -> u32 {
    let h_pixels_rnd = (width / CVT_CELL_GRAN) * CVT_CELL_GRAN;
    if height == (h_pixels_rnd * 3) / 4 {
        4
    } else if height == (h_pixels_rnd * 9) / 16 {
        5
    } else if height == (h_pixels_rnd * 10) / 16 {
        6
    } else if height == (h_pixels_rnd * 4) / 5 || height == (h_pixels_rnd * 9) / 15 {
        7
    } else {
        10
    }
}

fn checked_floor_u32(value: f64, ctx: &str) -> Result<u32, CoreError> {
    if !value.is_finite() || value < 0.0 || value > f64::from(u32::MAX) {
        return Err(CoreError::InvalidCvtTiming(format!(
            "{ctx} fora da faixa u32: {value}"
        )));
    }
    Ok(value.floor() as u32)
}

fn checked_floor_u64(value: f64, ctx: &str) -> Result<u64, CoreError> {
    // `u64::MAX as f64` arredonda para 2^64 em IEEE-754; rejeita `>=` para impedir saturacao.
    if !value.is_finite() || value < 0.0 || value >= u64::MAX as f64 {
        return Err(CoreError::InvalidCvtTiming(format!(
            "{ctx} fora da faixa u64: {value}"
        )));
    }
    Ok(value.floor() as u64)
}

/// Calcula timings informativos VESA CVT 1.2 (`Full`) ou CVT-RB v1 (`Reduced`).
///
/// Reutiliza os mesmos limites de `CustomModeRequest::validate` (`width`, `height`,
/// `refresh_mhz`) e garante ausencia de `NaN` e overflow em todas as etapas.
pub fn compute_cvt_timing(
    width: u32,
    height: u32,
    refresh_mhz: u32,
    timing: TimingStandard,
) -> Result<CvtTimingPreview, CoreError> {
    validate_custom_mode_params(width, height, refresh_mhz)?;

    let refresh_hz = f64::from(refresh_mhz) / 1000.0;
    if !refresh_hz.is_finite() || refresh_hz <= 0.0 {
        return Err(CoreError::InvalidCvtTiming(String::from(
            "taxa de atualizacao nao finita ou nao positiva",
        )));
    }

    let v_sync_rnd = aspect_vsync_lines(width, height);

    let (h_blank, v_blank, h_total, v_total, pixel_clock_khz) = match timing {
        TimingStandard::Reduced => {
            let h_period_est = ((1_000_000.0 / refresh_hz) - RB_MIN_V_BLANK_US) / f64::from(height);
            if !h_period_est.is_finite() || h_period_est <= 0.0 {
                return Err(CoreError::InvalidCvtTiming(String::from(
                    "periodo horizontal CVT-RB invalido",
                )));
            }

            let vbi_lines =
                checked_floor_u32(RB_MIN_V_BLANK_US / h_period_est, "vbi_lines")?.saturating_add(1);
            let min_rb_vbi = RB_V_FPORCH
                .saturating_add(v_sync_rnd)
                .saturating_add(RB_MIN_V_BPORCH);
            let v_blank = vbi_lines.max(min_rb_vbi);
            let v_total = height
                .checked_add(v_blank)
                .ok_or_else(|| CoreError::InvalidCvtTiming(String::from("overflow em v_total")))?;

            let h_blank = RB_H_BLANK;
            let h_total = width
                .checked_add(h_blank)
                .ok_or_else(|| CoreError::InvalidCvtTiming(String::from("overflow em h_total")))?;

            let ideal_pclk_khz = refresh_hz * f64::from(v_total) * f64::from(h_total) / 1000.0;
            let steps =
                checked_floor_u64(ideal_pclk_khz / CVT_CLOCK_STEP_KHZ as f64, "pclk_steps")?.max(1);
            let pixel_clock_khz = steps.checked_mul(CVT_CLOCK_STEP_KHZ).ok_or_else(|| {
                CoreError::InvalidCvtTiming(String::from("overflow em pixel_clock_khz"))
            })?;

            (h_blank, v_blank, h_total, v_total, pixel_clock_khz)
        }
        TimingStandard::Full => {
            let h_period_est = ((1_000_000.0 / refresh_hz) - FULL_MIN_VSYNC_BP_US)
                / (f64::from(height) + f64::from(FULL_MIN_V_PORCH_RND));
            if !h_period_est.is_finite() || h_period_est <= 0.0 {
                return Err(CoreError::InvalidCvtTiming(String::from(
                    "periodo horizontal CVT Full invalido",
                )));
            }

            let v_sync_bp = checked_floor_u32(FULL_MIN_VSYNC_BP_US / h_period_est, "v_sync_bp")?
                .saturating_add(1)
                .max(v_sync_rnd.saturating_add(FULL_MIN_V_BPORCH));
            let v_blank = FULL_MIN_V_PORCH_RND.saturating_add(v_sync_bp);
            let v_total = height
                .checked_add(v_blank)
                .ok_or_else(|| CoreError::InvalidCvtTiming(String::from("overflow em v_total")))?;

            let ideal_duty_cycle =
                (FULL_C_PRIME - (FULL_M_PRIME * h_period_est / 1000.0)).max(FULL_MIN_BLANK_PCT);
            if !ideal_duty_cycle.is_finite() || ideal_duty_cycle >= 100.0 {
                return Err(CoreError::InvalidCvtTiming(String::from(
                    "duty cycle horizontal CVT Full invalido",
                )));
            }

            let raw_h_blank = f64::from(width) * ideal_duty_cycle / (100.0 - ideal_duty_cycle);
            let h_blank_steps =
                checked_floor_u32(raw_h_blank / f64::from(FULL_H_BLANK_STEP), "h_blank_steps")?
                    .max(1);
            let h_blank = h_blank_steps
                .checked_mul(FULL_H_BLANK_STEP)
                .ok_or_else(|| CoreError::InvalidCvtTiming(String::from("overflow em h_blank")))?;
            let h_total = width
                .checked_add(h_blank)
                .ok_or_else(|| CoreError::InvalidCvtTiming(String::from("overflow em h_total")))?;

            let ideal_pclk_khz = (f64::from(h_total) / h_period_est) * 1000.0;
            let steps =
                checked_floor_u64(ideal_pclk_khz / CVT_CLOCK_STEP_KHZ as f64, "pclk_steps")?.max(1);
            let pixel_clock_khz = steps.checked_mul(CVT_CLOCK_STEP_KHZ).ok_or_else(|| {
                CoreError::InvalidCvtTiming(String::from("overflow em pixel_clock_khz"))
            })?;

            (h_blank, v_blank, h_total, v_total, pixel_clock_khz)
        }
    };

    let pclk_u128 = u128::from(pixel_clock_khz);
    let h_total_u128 = u128::from(h_total);
    let v_total_u128 = u128::from(v_total);
    let total_pixels_u128 = h_total_u128
        .checked_mul(v_total_u128)
        .ok_or_else(|| CoreError::InvalidCvtTiming(String::from("overflow em total_pixels")))?;

    let horizontal_freq_raw = pclk_u128
        .checked_mul(1000)
        .and_then(|v| v.checked_div(h_total_u128))
        .ok_or_else(|| {
            CoreError::InvalidCvtTiming(String::from("overflow em horizontal_freq_hz"))
        })?;
    let horizontal_freq_hz = u32::try_from(horizontal_freq_raw)
        .map_err(|_| CoreError::InvalidCvtTiming(String::from("horizontal_freq_hz excede u32")))?;

    let actual_refresh_raw = pclk_u128
        .checked_mul(1_000_000)
        .and_then(|v| v.checked_div(total_pixels_u128))
        .ok_or_else(|| {
            CoreError::InvalidCvtTiming(String::from("overflow em actual_refresh_mhz"))
        })?;
    let actual_refresh_mhz = u32::try_from(actual_refresh_raw)
        .map_err(|_| CoreError::InvalidCvtTiming(String::from("actual_refresh_mhz excede u32")))?;

    let bandwidth_rgb8_raw = pclk_u128
        .checked_mul(24)
        .and_then(|v| v.checked_add(500))
        .map(|v| v / 1000)
        .ok_or_else(|| {
            CoreError::InvalidCvtTiming(String::from("overflow em bandwidth_rgb8_mbps"))
        })?;
    let bandwidth_rgb8_mbps = u64::try_from(bandwidth_rgb8_raw)
        .map_err(|_| CoreError::InvalidCvtTiming(String::from("bandwidth_rgb8_mbps excede u64")))?;

    let bandwidth_rgb10_raw = pclk_u128
        .checked_mul(30)
        .and_then(|v| v.checked_add(500))
        .map(|v| v / 1000)
        .ok_or_else(|| {
            CoreError::InvalidCvtTiming(String::from("overflow em bandwidth_rgb10_mbps"))
        })?;
    let bandwidth_rgb10_mbps = u64::try_from(bandwidth_rgb10_raw).map_err(|_| {
        CoreError::InvalidCvtTiming(String::from("bandwidth_rgb10_mbps excede u64"))
    })?;

    Ok(CvtTimingPreview {
        width,
        height,
        refresh_mhz,
        timing,
        h_total,
        v_total,
        h_blank,
        v_blank,
        pixel_clock_khz,
        horizontal_freq_hz,
        actual_refresh_mhz,
        bandwidth_rgb8_mbps,
        bandwidth_rgb10_mbps,
    })
}

/// Busca a maior taxa inteira em Hz (retornada em mHz) cujo timing CVT permanece
/// dentro dos limites informados de frequencia horizontal, vertical e pixel clock.
pub fn max_cvt_refresh_mhz_for_limits(
    width: u32,
    height: u32,
    timing: TimingStandard,
    max_hfreq_hz: u32,
    max_vfreq_hz: u32,
    max_pclk_khz: u64,
) -> Option<u32> {
    let mut lo = 24u32;
    let mut hi = max_vfreq_hz.min(540);
    if hi < lo {
        return None;
    }

    let fits = |hz: u32| -> bool {
        let Ok(preview) = compute_cvt_timing(width, height, hz * 1000, timing) else {
            return false;
        };
        let h_ok = max_hfreq_hz == 0 || preview.horizontal_freq_hz <= max_hfreq_hz;
        let p_ok = max_pclk_khz == 0 || preview.pixel_clock_khz <= max_pclk_khz;
        h_ok && p_ok
    };

    if !fits(lo) {
        return None;
    }

    let mut best = lo;
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        if fits(mid) {
            best = mid;
            if mid == u32::MAX {
                break;
            }
            lo = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            hi = mid - 1;
        }
    }

    Some(best * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspect_vsync_lines_covers_all_standard_ratios() {
        assert_eq!(aspect_vsync_lines(640, 480), 4);
        assert_eq!(aspect_vsync_lines(1024, 768), 4);
        assert_eq!(aspect_vsync_lines(320, 240), 4);

        assert_eq!(aspect_vsync_lines(1920, 1080), 5);
        assert_eq!(aspect_vsync_lines(2560, 1440), 5);
        assert_eq!(aspect_vsync_lines(3840, 2160), 5);

        assert_eq!(aspect_vsync_lines(1920, 1200), 6);
        assert_eq!(aspect_vsync_lines(2560, 1600), 6);

        assert_eq!(aspect_vsync_lines(1280, 1024), 7);
        assert_eq!(aspect_vsync_lines(1280, 768), 7);

        assert_eq!(aspect_vsync_lines(3440, 1440), 10);
        assert_eq!(aspect_vsync_lines(5120, 2160), 10);
        assert_eq!(aspect_vsync_lines(1000, 1000), 10);
    }

    #[test]
    fn checked_floor_helpers_reject_nan_inf_negative_and_overflow() {
        assert_eq!(checked_floor_u32(0.0, "ctx").unwrap(), 0);
        assert_eq!(checked_floor_u32(12.99, "ctx").unwrap(), 12);
        assert_eq!(
            checked_floor_u32(f64::from(u32::MAX), "ctx").unwrap(),
            u32::MAX
        );

        for bad in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -0.001,
            f64::from(u32::MAX) + 1.0,
        ] {
            assert!(matches!(
                checked_floor_u32(bad, "ctx"),
                Err(CoreError::InvalidCvtTiming(_))
            ));
        }

        assert_eq!(checked_floor_u64(0.0, "ctx").unwrap(), 0);
        assert_eq!(checked_floor_u64(99.99, "ctx").unwrap(), 99);

        for bad in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -1.0,
            u64::MAX as f64,
            1e20,
        ] {
            assert!(matches!(
                checked_floor_u64(bad, "ctx"),
                Err(CoreError::InvalidCvtTiming(_))
            ));
        }
    }

    #[test]
    fn compute_cvt_timing_accepts_exact_min_and_max_valid_boundaries() {
        for (w, h, r) in [(320u32, 240u32, 24_000u32), (15_360, 8_640, 540_000)] {
            for timing in [TimingStandard::Reduced, TimingStandard::Full] {
                let preview = compute_cvt_timing(w, h, r, timing).unwrap();
                assert_eq!(preview.width, w);
                assert_eq!(preview.height, h);
                assert_eq!(preview.refresh_mhz, r);
                assert!(preview.h_total > w);
                assert!(preview.v_total > h);
                assert!(preview.pixel_clock_khz > 0);
                assert!(preview.horizontal_freq_hz > 0);
                assert!(preview.actual_refresh_mhz > 0);
                assert!(preview.bandwidth_rgb8_mbps > 0);
                assert!(preview.bandwidth_rgb10_mbps >= preview.bandwidth_rgb8_mbps);
            }
        }
    }

    #[test]
    fn compute_cvt_timing_fractional_refresh_rates_reduced_and_full() {
        let fractional_rates = [59_940u32, 119_880, 143_855, 179_999];
        let resolutions = [(1920u32, 1080u32), (2560, 1440), (3440, 1440)];

        for (w, h) in resolutions {
            for refresh_mhz in fractional_rates {
                let rb = compute_cvt_timing(w, h, refresh_mhz, TimingStandard::Reduced).unwrap();
                let full = compute_cvt_timing(w, h, refresh_mhz, TimingStandard::Full).unwrap();

                assert_eq!(rb.width, w);
                assert_eq!(rb.height, h);
                assert_eq!(rb.refresh_mhz, refresh_mhz);
                assert_eq!(rb.timing, TimingStandard::Reduced);
                assert_eq!(rb.h_blank, RB_H_BLANK);
                assert_eq!(rb.h_total, w + rb.h_blank);
                assert_eq!(rb.v_total, h + rb.v_blank);
                assert_eq!(rb.pixel_clock_khz % CVT_CLOCK_STEP_KHZ, 0);

                assert_eq!(full.width, w);
                assert_eq!(full.height, h);
                assert_eq!(full.refresh_mhz, refresh_mhz);
                assert_eq!(full.timing, TimingStandard::Full);
                assert_eq!(full.h_blank % FULL_H_BLANK_STEP, 0);
                assert_eq!(full.h_total, w + full.h_blank);
                assert_eq!(full.v_total, h + full.v_blank);
                assert_eq!(full.pixel_clock_khz % CVT_CLOCK_STEP_KHZ, 0);

                assert!(rb.pixel_clock_khz < full.pixel_clock_khz);
                assert!(rb.bandwidth_rgb8_mbps < full.bandwidth_rgb8_mbps);
                assert!(rb.bandwidth_rgb10_mbps < full.bandwidth_rgb10_mbps);
                assert!(rb.bandwidth_rgb10_mbps >= rb.bandwidth_rgb8_mbps);
                assert!(full.bandwidth_rgb10_mbps >= full.bandwidth_rgb8_mbps);

                let rb_delta = rb.actual_refresh_mhz.abs_diff(refresh_mhz);
                let full_delta = full.actual_refresh_mhz.abs_diff(refresh_mhz);
                assert!(
                    rb_delta <= 500,
                    "RB {w}x{h}@{refresh_mhz}: actual {} (delta {rb_delta})",
                    rb.actual_refresh_mhz
                );
                assert!(
                    full_delta <= 1_000,
                    "Full {w}x{h}@{refresh_mhz}: actual {} (delta {full_delta})",
                    full.actual_refresh_mhz
                );
            }
        }
    }

    #[test]
    fn compute_cvt_timing_rejects_zero_and_u32_max_bounds() {
        for timing in [TimingStandard::Reduced, TimingStandard::Full] {
            for bad_w in [0, 319, 15_361, u32::MAX] {
                assert!(matches!(
                    compute_cvt_timing(bad_w, 1080, 60_000, timing),
                    Err(CoreError::InvalidCustomModeResolution { width, height: 1080 })
                        if width == bad_w
                ));
            }
            for bad_h in [0, 239, 8_641, u32::MAX] {
                assert!(matches!(
                    compute_cvt_timing(1920, bad_h, 60_000, timing),
                    Err(CoreError::InvalidCustomModeResolution { width: 1920, height })
                        if height == bad_h
                ));
            }
            for bad_r in [0, 23_999, 540_001, u32::MAX] {
                assert!(matches!(
                    compute_cvt_timing(1920, 1080, bad_r, timing),
                    Err(CoreError::InvalidCustomModeRefresh(r)) if r == bad_r
                ));
            }
        }
    }

    #[test]
    fn parse_decimal_to_milli_exhaustive_edge_cases() {
        let valid_cases = [
            ("1", 1_000),
            ("0060.05", 60_050),
            ("0000.1", 100),
            ("  144.000  ", 144_000),
            ("\t60,5\n", 60_500),
            ("59.94", 59_940),
            ("59,940", 59_940),
            ("60.0004", 60_000),
            ("60.0004999", 60_000),
            ("60.0005", 60_001),
            ("60,0005", 60_001),
            ("60.0005001", 60_001),
            ("0.0005", 1),
            ("59.9995", 60_000),
            ("143.855", 143_855),
            ("179.999", 179_999),
            ("4294967.295", u32::MAX),
            ("4294967.2954", u32::MAX),
        ];
        for (input, expected) in valid_cases {
            assert_eq!(
                parse_decimal_to_milli(input, "Campo").unwrap(),
                expected,
                "entrada valida falhou: {input:?}"
            );
        }

        let invalid_cases = [
            "",
            "   ",
            "0",
            "0.0",
            "0,000",
            "0.0004",
            "-0",
            "-0.5",
            "-60",
            "+60",
            "+0.5",
            ".",
            ",",
            "120.",
            "120,",
            ".5",
            ",5",
            "1.2.3",
            "1,2.3",
            "1,2,3",
            "60 0",
            "60 .5",
            "60. 5",
            "120Hz",
            "1e3",
            "60_000",
            "abc",
            "4294967.2955",
            "4294967.296",
            "18446744073709551.615",
            "99999999999999999999999",
        ];
        for input in invalid_cases {
            let err = parse_decimal_to_milli(input, "TaxaTeste")
                .expect_err(&format!("esperava erro para {input:?}"));
            assert!(
                err.contains("TaxaTeste"),
                "rotulo ausente no erro de {input:?}: {err}"
            );
        }
    }

    #[test]
    fn parse_hz_to_mhz_fractional_and_invalid_edge_cases() {
        assert_eq!(parse_hz_to_mhz("59.940").unwrap(), 59_940);
        assert_eq!(parse_hz_to_mhz("59,94").unwrap(), 59_940);
        assert_eq!(parse_hz_to_mhz("119.880").unwrap(), 119_880);
        assert_eq!(parse_hz_to_mhz("143.855").unwrap(), 143_855);
        assert_eq!(parse_hz_to_mhz("179.999").unwrap(), 179_999);
        assert_eq!(parse_hz_to_mhz("180.0005").unwrap(), 180_001);

        for bad in [
            "-59.94",
            "+144",
            "0,0004",
            "144.000.1",
            " 144 Hz ",
            "4294967.2955",
        ] {
            assert!(parse_hz_to_mhz(bad).is_err(), "esperava erro para {bad:?}");
        }
    }
}
