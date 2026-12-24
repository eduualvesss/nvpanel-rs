//! E2E 05: Validacao do EDID real do Philips 24M2N3200L
//! (`tests/fixtures/philips_24m2n3200l.edid`):
//! - Valida checksums, nome do monitor e range limits (V=48..180, H=200 kHz, PClk=600 MHz).
//! - Comprova bloqueio de `1280x1024@180Hz` (CVT Full) acima de `max_h_khz`.
//! - Calcula de forma independente a maior taxa segura VESA CVT-RB e compara
//!   exatamente com `nvpanel_core::max_cvt_refresh_mhz_for_limits`.

use nvpanel_core::{compute_cvt_timing, max_cvt_refresh_mhz_for_limits, TimingStandard};
use nvpanel_e2e::workspace_root;
use std::fs;

#[derive(Debug, PartialEq, Eq)]
struct ParsedRangeLimits {
    min_v_hz: u32,
    max_v_hz: u32,
    min_h_khz: u32,
    max_h_khz: u32,
    max_pclk_mhz: u32,
}

fn parse_edid_range_limits(edid: &[u8]) -> Option<ParsedRangeLimits> {
    if edid.len() < 128 || edid[0..8] != [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00] {
        return None;
    }
    for slot in 0..4 {
        let off = 54 + slot * 18;
        let desc = &edid[off..off + 18];
        if desc[0] == 0 && desc[1] == 0 && desc[2] == 0 && desc[3] == 0xFD {
            let flags = desc[4];
            let min_v_hz = u32::from(desc[5]) + if (flags & 0x01) != 0 { 255 } else { 0 };
            let max_v_hz = u32::from(desc[6]) + if (flags & 0x02) != 0 { 255 } else { 0 };
            let min_h_khz = u32::from(desc[7]) + if (flags & 0x04) != 0 { 255 } else { 0 };
            let max_h_khz = u32::from(desc[8]) + if (flags & 0x08) != 0 { 255 } else { 0 };
            let max_pclk_mhz = u32::from(desc[9]) * 10;
            return Some(ParsedRangeLimits {
                min_v_hz,
                max_v_hz,
                min_h_khz,
                max_h_khz,
                max_pclk_mhz,
            });
        }
    }
    None
}

fn parse_monitor_name(edid: &[u8]) -> Option<String> {
    for slot in 0..4 {
        let off = 54 + slot * 18;
        let desc = &edid[off..off + 18];
        if desc[0] == 0 && desc[1] == 0 && desc[2] == 0 && desc[3] == 0xFC {
            let raw = std::str::from_utf8(&desc[5..18]).ok()?;
            return Some(raw.trim().to_owned());
        }
    }
    None
}

/// Implementacao independente da especificacao VESA CVT-RB v1 para checar se
/// `(width, height, hz)` cabe em `(max_hfreq_hz, max_pclk_khz)`.
fn independent_cvt_rb_fits(
    width: u32,
    height: u32,
    hz: u32,
    max_hfreq_hz: u32,
    max_pclk_khz: u64,
) -> bool {
    let h_rnd = (width / 8) * 8;
    let v_sync = if height == (h_rnd * 3) / 4 {
        4u32
    } else if height == (h_rnd * 9) / 16 {
        5
    } else if height == (h_rnd * 10) / 16 {
        6
    } else if height == (h_rnd * 4) / 5 || height == (h_rnd * 9) / 15 {
        7
    } else {
        10
    };

    let h_period_est = ((1_000_000.0 / f64::from(hz)) - 460.0) / f64::from(height);
    let vbi_lines = (460.0 / h_period_est).floor() as u32 + 1;
    let v_blank = vbi_lines.max(3 + v_sync + 6);
    let v_total = height + v_blank;
    let h_total = width + 160;

    let ideal_pclk_khz = f64::from(hz) * f64::from(v_total) * f64::from(h_total) / 1000.0;
    let pclk_steps = (ideal_pclk_khz / 250.0).floor() as u64;
    let pclk_khz = pclk_steps.max(1) * 250;
    let hfreq_hz = (u128::from(pclk_khz) * 1000 / u128::from(h_total)) as u32;

    hfreq_hz <= max_hfreq_hz && pclk_khz <= max_pclk_khz
}

fn independent_max_cvt_rb_mhz(
    width: u32,
    height: u32,
    max_hfreq_hz: u32,
    max_vfreq_hz: u32,
    max_pclk_khz: u64,
) -> Option<u32> {
    let mut best = None;
    for hz in 24..=max_vfreq_hz.min(540) {
        if independent_cvt_rb_fits(width, height, hz, max_hfreq_hz, max_pclk_khz) {
            best = Some(hz * 1000);
        }
    }
    best
}

#[test]
fn philips_24m2n3200l_edid_range_limits_and_cvt_blocking() {
    let path = workspace_root()
        .unwrap()
        .join("tests")
        .join("fixtures")
        .join("philips_24m2n3200l.edid");
    let edid = fs::read(&path).unwrap();
    assert_eq!(edid.len(), 256);

    let sum_block0: u32 = edid[..128].iter().map(|&b| u32::from(b)).sum();
    let sum_block1: u32 = edid[128..256].iter().map(|&b| u32::from(b)).sum();
    assert_eq!(sum_block0 % 256, 0, "checksum do bloco 0 invalido");
    assert_eq!(sum_block1 % 256, 0, "checksum do bloco 1 invalido");

    assert_eq!(parse_monitor_name(&edid).as_deref(), Some("24M2N3200L"));

    let limits = parse_edid_range_limits(&edid).expect("descritor 0xFD ausente no EDID");
    assert_eq!(limits.min_v_hz, 48);
    assert_eq!(limits.max_v_hz, 180);
    assert_eq!(limits.max_h_khz, 200);
    assert_eq!(limits.max_pclk_mhz, 600);

    let max_hfreq_hz = limits.max_h_khz * 1000;
    let max_pclk_khz = u64::from(limits.max_pclk_mhz) * 1000;

    // 1280x1024@180Hz em CVT Padrao (Full Blanking) deve ultrapassar 200 kHz horizontal.
    let full_180 = compute_cvt_timing(1280, 1024, 180_000, TimingStandard::Full).unwrap();
    assert!(
        full_180.horizontal_freq_hz > max_hfreq_hz,
        "esperava 1280x1024@180Hz Full acima de {max_hfreq_hz} Hz, obteve {} Hz",
        full_180.horizontal_freq_hz
    );

    // Compara formula independente CVT-RB contra `max_cvt_refresh_mhz_for_limits`.
    for (w, h) in [(1280, 1024), (1920, 1080), (2560, 1440)] {
        let expected_mhz =
            independent_max_cvt_rb_mhz(w, h, max_hfreq_hz, limits.max_v_hz, max_pclk_khz);
        let actual_mhz = max_cvt_refresh_mhz_for_limits(
            w,
            h,
            TimingStandard::Reduced,
            max_hfreq_hz,
            limits.max_v_hz,
            max_pclk_khz,
        );
        assert_eq!(
            actual_mhz, expected_mhz,
            "divergencia em max_cvt_refresh_mhz_for_limits para {w}x{h} CVT-RB"
        );
    }

    // 1280x1024 CVT-RB deve ter taxa segura bem abaixo ou igual a 180 Hz e dentro dos limites.
    let safe_1280 = max_cvt_refresh_mhz_for_limits(
        1280,
        1024,
        TimingStandard::Reduced,
        max_hfreq_hz,
        limits.max_v_hz,
        max_pclk_khz,
    )
    .expect("deve existir taxa segura CVT-RB para 1280x1024");
    let preview = compute_cvt_timing(1280, 1024, safe_1280, TimingStandard::Reduced).unwrap();
    assert!(preview.horizontal_freq_hz <= max_hfreq_hz);
    assert!(preview.pixel_clock_khz <= max_pclk_khz);
    assert!(safe_1280 <= limits.max_v_hz * 1000);
}
